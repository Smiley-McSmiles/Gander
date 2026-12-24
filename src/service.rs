use crate::camera::{
    discover_audio_sources, discover_v4l2_devices, find_rpicam_bins, read_cpu_temp_c,
    resolve_audio_source, resolve_camera_backend, CameraError, ContinuousRingRecorder,
    RecordingResult, WebcamController,
};
use crate::cluster::SatelliteClient;
use crate::config::{
    apply_dict_to_config, config_to_dict, deep_merge_values, extract_camera_config,
    filter_camera_config_patch, hash_password, save_config, Config, DEFAULT_PBKDF2_ITERATIONS,
};
use crate::motion::{
    compare_frames, is_schedule_armed, prepare_frame_from_jpeg, GrayFrame, MotionResult,
};
use crate::qr::{qr_backend_available, BuiltinHandler, QRMatch, QRTriggerEngine};
use crate::store::{MediaItem, MediaStore};
use crate::ward::WardManager;
use crate::VERSION;
use anyhow::{bail, Context, Result};
use base64::{
    engine::general_purpose::{STANDARD as B64_STANDARD, URL_SAFE_NO_PAD as B64_URL},
    Engine as _,
};
use chrono::Local;
use rand::RngCore;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::env;
use std::ffi::CString;
use std::fs;
use std::net::UdpSocket;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static GLOBAL_SIGNAL_STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_posix_signal(_sig: libc::c_int) {
    GLOBAL_SIGNAL_STOP.store(true, Ordering::SeqCst);
}

fn now_unix() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn generate_cluster_token() -> String {
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    B64_URL.encode(bytes)
}

/// 32-bit ARM safe free disk space check via `statvfs`.
pub fn disk_free_bytes(path: &Path) -> u64 {
    let target = if path.exists() {
        path
    } else {
        path.parent().unwrap_or_else(|| Path::new("/"))
    };
    let Ok(c_path) = CString::new(target.as_os_str().as_bytes()) else {
        return 0;
    };
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c_path.as_ptr(), &mut stat) == 0 {
            (stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64)
        } else {
            0
        }
    }
}

fn capture_config_changed(old: &Config, new: &Config) -> bool {
    old.camera_enabled != new.camera_enabled
        || old.backend != new.backend
        || old.device != new.device
        || old.input_format != new.input_format
        || old.width != new.width
        || old.height != new.height
        || old.framerate != new.framerate
        || old.capture_mode != new.capture_mode
        || (old.segment_seconds - new.segment_seconds).abs() > 1e-9
        || (old.continuous_check_fps - new.continuous_check_fps).abs() > 1e-9
        || old.video_crf != new.video_crf
        || old.video_preset != new.video_preset
        || old.video_maxrate != new.video_maxrate
        || old.rpicam_camera_index != new.rpicam_camera_index
        || old.rpicam_autofocus_mode != new.rpicam_autofocus_mode
        || old.rpicam_hdr != new.rpicam_hdr
        || old.rpicam_rotation != new.rpicam_rotation
        || old.rpicam_hflip != new.rpicam_hflip
        || old.rpicam_vflip != new.rpicam_vflip
        || old.rpicam_awb != new.rpicam_awb
        || old.audio_enabled != new.audio_enabled
        || old.audio_backend != new.audio_backend
        || old.audio_device != new.audio_device
        || old.audio_bitrate != new.audio_bitrate
        || old.audio_sample_rate != new.audio_sample_rate
        || (old.audio_gain - new.audio_gain).abs() > 1e-9
}

enum UploadJob {
    Send {
        path: PathBuf,
        caption: String,
        media_id: Option<i64>,
        kind: String,
    },
    Stop,
}

enum AlertJob {
    Send {
        body: String,
        camera_id: Option<String>,
        camera_name: Option<String>,
    },
    Stop,
}

struct TelemetryState {
    state: String,
    latest_jpeg: Option<Vec<u8>>,
    last_poll_metrics: Value,
    motion_history: VecDeque<Value>,
    active_recording_since: Option<f64>,
    last_qr_scan: Option<Instant>,
    last_prune: Option<Instant>,
    last_error: String,
    sent_clips: VecDeque<PathBuf>,
    last_remote_cfg_hash: String,
    live_view_until: HashMap<String, Instant>,
    running: bool,
}

pub struct TrailCamService {
    pub config: RwLock<Config>,
    pub config_path: Option<PathBuf>,
    pub dry_run: bool,
    enable_webui_override: Option<bool>,
    pub store: Arc<MediaStore>,
    pub camera: Mutex<WebcamController>,
    pub ring: Mutex<Option<Arc<ContinuousRingRecorder>>>,
    pub ward: Arc<WardManager>,
    pub qr_engine: QRTriggerEngine,
    pub satellite: Mutex<Option<Arc<SatelliteClient>>>,
    pub stop_event: Arc<AtomicBool>,
    capture_stop: Mutex<Arc<AtomicBool>>,
    capture_thread: Mutex<Option<JoinHandle<()>>>,
    upload_tx: Mutex<Option<Sender<UploadJob>>>,
    upload_thread: Mutex<Option<JoinHandle<()>>>,
    alert_tx: Mutex<Option<Sender<AlertJob>>>,
    alert_thread: Mutex<Option<JoinHandle<()>>>,
    sync_thread: Mutex<Option<JoinHandle<()>>>,
    cfg_lock: Mutex<()>,
    manual_record_lock: Mutex<()>,
    telemetry: RwLock<TelemetryState>,
    started_at: f64,
    on_webui_pw_changed: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl TrailCamService {
    pub fn new(
        config: Config,
        dry_run: bool,
        config_path: Option<PathBuf>,
        enable_webui_override: Option<bool>,
    ) -> Result<Arc<Self>> {
        let abs_cfg_path = config_path.map(|p| fs::canonicalize(&p).unwrap_or(p));
        Self::ensure_dirs_for(&config);
        let db_path = Self::resolve_db_path(&config.data_dir);
        let store = Arc::new(MediaStore::open(&db_path)?);
        let camera = WebcamController::new(config.clone());
        let ward = Arc::new(WardManager::new(config.clone()));

        Ok(Arc::new(Self {
            config: RwLock::new(config),
            config_path: abs_cfg_path,
            dry_run,
            enable_webui_override,
            store,
            camera: Mutex::new(camera),
            ring: Mutex::new(None),
            ward,
            qr_engine: QRTriggerEngine::new(),
            satellite: Mutex::new(None),
            stop_event: Arc::new(AtomicBool::new(false)),
            capture_stop: Mutex::new(Arc::new(AtomicBool::new(false))),
            capture_thread: Mutex::new(None),
            upload_tx: Mutex::new(None),
            upload_thread: Mutex::new(None),
            alert_tx: Mutex::new(None),
            alert_thread: Mutex::new(None),
            sync_thread: Mutex::new(None),
            cfg_lock: Mutex::new(()),
            manual_record_lock: Mutex::new(()),
            telemetry: RwLock::new(TelemetryState {
                state: "starting".to_string(),
                latest_jpeg: None,
                last_poll_metrics: json!({}),
                motion_history: VecDeque::with_capacity(120),
                active_recording_since: None,
                last_qr_scan: None,
                last_prune: None,
                last_error: String::new(),
                sent_clips: VecDeque::new(),
                last_remote_cfg_hash: String::new(),
                live_view_until: HashMap::new(),
                running: false,
            }),
            started_at: now_unix(),
            on_webui_pw_changed: Mutex::new(None),
        }))
    }

    pub fn set_on_webui_password_changed<F>(&self, cb: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        *self
            .on_webui_pw_changed
            .lock()
            .expect("pw callback mutex poisoned") = Some(Box::new(cb));
    }

    pub fn config_snapshot(&self) -> Config {
        self.config.read().expect("config rwlock poisoned").clone()
    }

    pub fn want_webui(&self) -> bool {
        self.enable_webui_override
            .unwrap_or_else(|| self.config_snapshot().webui_enabled)
    }

    fn resolve_db_path(data_dir: &Path) -> PathBuf {
        let db_path = data_dir.join("gander.db");
        let legacy = data_dir.join("seccam.db");
        if !db_path.exists() && legacy.is_file() {
            match fs::rename(&legacy, &db_path) {
                Ok(_) => {
                    for suffix in ["-wal", "-shm"] {
                        let leg_aux = data_dir.join(format!("seccam.db{suffix}"));
                        if leg_aux.is_file() {
                            let _ = fs::rename(&leg_aux, data_dir.join(format!("gander.db{suffix}")));
                        }
                    }
                    tracing::info!(
                        "Migrated legacy database {} -> {}",
                        legacy.display(),
                        db_path.display()
                    );
                }
                Err(e) => {
                    tracing::warn!("Could not migrate legacy database {}: {}", legacy.display(), e);
                    return legacy;
                }
            }
        }
        db_path
    }

    fn ensure_dirs_for(cfg: &Config) {
        for d in [&cfg.recordings_dir, &cfg.stills_dir, &cfg.data_dir] {
            let _ = fs::create_dir_all(d);
            let _ = fs::set_permissions(d, fs::Permissions::from_mode(0o700));
        }
        let _ = fs::create_dir_all(cfg.data_dir.join("nodes"));
    }

    fn ensure_cluster_token(&self) {
        let _guard = self.cfg_lock.lock().expect("cfg_lock poisoned");
        let mut cfg = self.config.write().expect("config rwlock poisoned");
        if cfg.mode == "host" && cfg.cluster_token.trim().is_empty() {
            cfg.cluster_token = generate_cluster_token();
            self.persist_config_locked(&cfg);
        }
    }

    fn persist_config_locked(&self, cfg: &Config) {
        if let Some(ref p) = self.config_path {
            if let Err(e) = save_config(cfg, p) {
                tracing::warn!("Failed to save config to {}: {}", p.display(), e);
            }
        }
    }

    pub fn install_signal_handlers() {
        GLOBAL_SIGNAL_STOP.store(false, Ordering::SeqCst);
        unsafe {
            libc::signal(
                libc::SIGINT,
                handle_posix_signal as *const () as libc::sighandler_t,
            );
            libc::signal(
                libc::SIGTERM,
                handle_posix_signal as *const () as libc::sighandler_t,
            );
        }
    }

    fn log_event(
        &self,
        category: &str,
        message: &str,
        level: &str,
        details: Option<&Value>,
        camera_id: Option<&str>,
        camera_name: Option<&str>,
    ) {
        let cfg = self.config_snapshot();
        let cid = camera_id
            .map(ToString::to_string)
            .unwrap_or_else(|| cfg.effective_camera_id());
        let cname = camera_name
            .map(ToString::to_string)
            .unwrap_or_else(|| cfg.effective_camera_name());
        if let Err(e) = self
            .store
            .add_event(&cid, category, message, level, &cname, details, None)
        {
            tracing::debug!("Failed adding event: {}", e);
        }
    }

    fn is_effectively_armed(&self) -> bool {
        let cfg = self.config_snapshot();
        if !cfg.armed {
            return false;
        }
        is_schedule_armed(cfg.schedule_enabled, &cfg.schedule_grid, None)
    }

    fn record_motion_metric(&self, res: &MotionResult) {
        let entry = json!({
            "timestamp": now_unix(),
            "changed_ratio": (res.changed_ratio * 100000.0).round() / 100000.0,
            "mean_diff": (res.mean_diff * 1000.0).round() / 1000.0,
            "brightness_delta": (res.brightness_delta * 1000.0).round() / 1000.0,
            "triggered": res.triggered,
            "reason": res.reason,
        });
        let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
        tel.last_poll_metrics = entry.clone();
        if tel.motion_history.len() >= 120 {
            tel.motion_history.pop_front();
        }
        tel.motion_history.push_back(entry);
    }

    fn format_caption(&self, duration_s: f64, camera_name: Option<&str>) -> String {
        let cfg = self.config_snapshot();
        let ts_str = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let cam = camera_name
            .map(ToString::to_string)
            .unwrap_or_else(|| cfg.effective_camera_name());
        let dur_1 = format!("{duration_s:.1}");
        let mut out = cfg
            .caption_template
            .replace("{timestamp}", &ts_str)
            .replace("{camera}", &cam)
            .replace("{duration:.1f}", &dur_1)
            .replace("{duration}", &dur_1);
        if out.trim().is_empty() {
            out = format!("[{cam}] Motion detected at {ts_str} ({duration_s:.1}s)");
        }
        out
    }

    fn format_motion_notify(
        &self,
        reason: &str,
        changed_ratio: f64,
        camera_name: Option<&str>,
    ) -> String {
        let cfg = self.config_snapshot();
        let ts_str = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let cam = camera_name
            .map(ToString::to_string)
            .unwrap_or_else(|| cfg.effective_camera_name());
        let changed_str = format!("{:.1}%", changed_ratio * 100.0);
        let out = cfg
            .motion_notify_template
            .replace("{timestamp}", &ts_str)
            .replace("{camera}", &cam)
            .replace("{reason}", reason)
            .replace("{changed}", &changed_str);
        if out.trim().is_empty() {
            format!("[{cam}] Movement detected at {ts_str} — recording started")
        } else {
            out
        }
    }

    fn save_still_bytes(
        &self,
        jpeg_bytes: &[u8],
        trigger_reason: &str,
        caption: &str,
        camera_id: Option<&str>,
        camera_name: Option<&str>,
    ) -> Result<MediaItem> {
        let cfg = self.config_snapshot();
        Self::ensure_dirs_for(&cfg);
        let cid = camera_id
            .map(ToString::to_string)
            .unwrap_or_else(|| cfg.effective_camera_id());
        let cname = camera_name
            .map(ToString::to_string)
            .unwrap_or_else(|| cfg.effective_camera_name());
        let ts = Local::now().format("%Y%m%d_%H%M%S_%3f").to_string();
        let fname = format!("still_{cid}_{ts}.jpg");
        let out_path = cfg.stills_dir.join(fname);
        fs::write(&out_path, jpeg_bytes)?;
        self.store.add_media(
            &cid,
            &cname,
            "still",
            &out_path,
            0.0,
            trigger_reason,
            caption,
            false,
            None,
        )
    }

    fn apply_retention(&self, sent_path: &Path) {
        let cfg = self.config_snapshot();
        if cfg.delete_after_send {
            match fs::remove_file(sent_path) {
                Ok(_) => tracing::info!(
                    "Deleted sent clip {}",
                    sent_path.file_name().and_then(|s| s.to_str()).unwrap_or("")
                ),
                Err(e) => tracing::warn!("Failed to delete {}: {}", sent_path.display(), e),
            }
            return;
        }
        let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
        tel.sent_clips.push_back(sent_path.to_path_buf());
        let limit = cfg.max_local_recordings;
        if limit > 0 {
            while tel.sent_clips.len() > limit {
                if let Some(oldest) = tel.sent_clips.pop_front() {
                    if oldest.exists() {
                        let _ = fs::remove_file(&oldest);
                    }
                }
            }
        }
    }

    fn maybe_prune_store(&self, force: bool) -> usize {
        {
            let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
            if !force {
                if let Some(last) = tel.last_prune {
                    if last.elapsed().as_secs_f64() < 300.0 {
                        return 0;
                    }
                }
            }
            tel.last_prune = Some(Instant::now());
        }
        let cfg = self.config_snapshot();
        if cfg.max_local_recordings == 0 && cfg.max_storage_mb == 0 && cfg.retention_days == 0 {
            return 0;
        }
        match self
            .store
            .prune_media(cfg.max_local_recordings, cfg.max_storage_mb, cfg.retention_days)
        {
            Ok(removed) => {
                if removed > 0 {
                    self.log_event(
                        "system",
                        &format!("Pruned {removed} old media item(s)"),
                        "info",
                        None,
                        None,
                        None,
                    );
                }
                removed
            }
            Err(_) => 0,
        }
    }

    fn start_upload_worker(self: &Arc<Self>) {
        let (tx, rx) = mpsc::channel::<UploadJob>();
        *self.upload_tx.lock().expect("upload_tx poisoned") = Some(tx);
        let svc = Arc::clone(self);
        let handle = thread::Builder::new()
            .name("ward-uploader".to_string())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        UploadJob::Stop => break,
                        UploadJob::Send {
                            path,
                            caption,
                            media_id,
                            kind,
                        } => {
                            if !svc.config_snapshot().ward_enabled {
                                continue;
                            }
                            let fname = path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("file")
                                .to_string();
                            match svc.ward.send_video(&path, &caption, None) {
                                Ok(_) => {
                                    if let Some(id) = media_id {
                                        let _ = svc.store.mark_media_sent(id, true);
                                    }
                                    svc.log_event(
                                        "ward",
                                        &format!("Sent {kind} {fname} via Ward"),
                                        "info",
                                        None,
                                        None,
                                        None,
                                    );
                                    if kind == "video" {
                                        svc.apply_retention(&path);
                                    }
                                }
                                Err(e) => {
                                    tracing::error!(
                                        "Failed to deliver {} via Ward (keeping local file): {}",
                                        path.display(),
                                        e
                                    );
                                    svc.log_event(
                                        "ward",
                                        &format!("Ward delivery failed for {fname}: {e}"),
                                        "error",
                                        None,
                                        None,
                                        None,
                                    );
                                }
                            }
                        }
                    }
                }
            })
            .expect("failed spawning ward-uploader");
        *self.upload_thread.lock().expect("upload_thread poisoned") = Some(handle);
    }

    fn start_alert_worker(self: &Arc<Self>) {
        let (tx, rx) = mpsc::channel::<AlertJob>();
        *self.alert_tx.lock().expect("alert_tx poisoned") = Some(tx);
        let svc = Arc::clone(self);
        let handle = thread::Builder::new()
            .name("ward-alerts".to_string())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        AlertJob::Stop => break,
                        AlertJob::Send {
                            body,
                            camera_id,
                            camera_name,
                        } => {
                            if !svc.config_snapshot().ward_enabled {
                                continue;
                            }
                            match svc.ward.send_text(&body, None) {
                                Ok(_) => svc.log_event(
                                    "ward",
                                    "Sent initial motion alert via Ward",
                                    "info",
                                    None,
                                    camera_id.as_deref(),
                                    camera_name.as_deref(),
                                ),
                                Err(e) => {
                                    tracing::error!(
                                        "Failed to send initial motion alert via Ward: {}",
                                        e
                                    );
                                    svc.log_event(
                                        "ward",
                                        &format!("Initial motion alert failed: {e}"),
                                        "error",
                                        None,
                                        camera_id.as_deref(),
                                        camera_name.as_deref(),
                                    );
                                }
                            }
                        }
                    }
                }
            })
            .expect("failed spawning ward-alerts");
        *self.alert_thread.lock().expect("alert_thread poisoned") = Some(handle);
    }

    fn enqueue_upload(&self, path: PathBuf, caption: String, media_id: Option<i64>, kind: &str) {
        if let Some(ref tx) = *self.upload_tx.lock().expect("upload_tx poisoned") {
            let _ = tx.send(UploadJob::Send {
                path,
                caption,
                media_id,
                kind: kind.to_string(),
            });
        }
    }

    fn enqueue_text_alert(
        self: &Arc<Self>,
        body: String,
        camera_id: Option<String>,
        camera_name: Option<String>,
    ) {
        let sent = if let Some(ref tx) = *self.alert_tx.lock().expect("alert_tx poisoned") {
            tx.send(AlertJob::Send {
                body: body.clone(),
                camera_id,
                camera_name,
            })
            .is_ok()
        } else {
            false
        };
        if !sent {
            let ward = Arc::clone(&self.ward);
            thread::spawn(move || {
                if let Err(e) = ward.send_text(&body, None) {
                    tracing::warn!("Failed sending XMPP alert: {}", e);
                }
            });
        }
    }

    fn get_or_create_satellite(&self, cfg: &Config) -> Arc<SatelliteClient> {
        let mut guard = self.satellite.lock().expect("satellite mutex poisoned");
        if let Some(ref sat) = *guard {
            sat.update_config(cfg.clone());
            return Arc::clone(sat);
        }
        let sat = Arc::new(SatelliteClient::new(cfg.clone()));
        *guard = Some(Arc::clone(&sat));
        sat
    }

    fn handle_completed_clip(
        self: &Arc<Self>,
        rec: &RecordingResult,
        trigger_reason: &str,
        still_bytes: Option<&[u8]>,
        send_via_ward: bool,
    ) -> Result<MediaItem> {
        let cfg = self.config_snapshot();
        let caption = self.format_caption(rec.duration_s, None);
        let media = self.store.add_media(
            &cfg.effective_camera_id(),
            &cfg.effective_camera_name(),
            "video",
            &rec.path,
            rec.duration_s,
            trigger_reason,
            &caption,
            false,
            None,
        )?;
        let fname = rec
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("clip.mp4");
        self.log_event(
            "recording",
            &format!("Saved clip {fname} ({:.1}s, {})", rec.duration_s, rec.stop_reason),
            "info",
            Some(&json!({
                "media_id": media.id,
                "size_bytes": rec.file_size,
                "reason": trigger_reason,
            })),
            None,
            None,
        );

        let still_media = if cfg.save_still_on_motion {
            if let Some(sb) = still_bytes {
                self.save_still_bytes(sb, trigger_reason, &caption, None, None)
                    .ok()
            } else {
                None
            }
        } else {
            None
        };

        if self.dry_run {
            tracing::info!("[dry-run] Would send {} (caption={:?})", rec.path.display(), caption);
            return Ok(media);
        }

        if cfg.mode == "dumb" {
            let sat = self.get_or_create_satellite(&cfg);
            sat.enqueue_media(
                rec.path.clone(),
                "video".to_string(),
                caption.clone(),
                rec.duration_s,
                trigger_reason.to_string(),
            );
            if let Some(ref sm) = still_media {
                sat.enqueue_media(
                    PathBuf::from(&sm.path),
                    "still".to_string(),
                    caption,
                    0.0,
                    trigger_reason.to_string(),
                );
            }
            return Ok(media);
        }

        if send_via_ward && cfg.ward_enabled && cfg.send_video_on_motion {
            self.enqueue_upload(
                rec.path.clone(),
                caption.clone(),
                Some(media.id),
                "video",
            );
        }
        if send_via_ward && cfg.ward_enabled && cfg.send_snapshot_on_trigger {
            if let Some(ref sm) = still_media {
                self.enqueue_upload(
                    PathBuf::from(&sm.path),
                    caption,
                    Some(sm.id),
                    "still",
                );
            }
        }
        self.maybe_prune_store(false);
        Ok(media)
    }

    fn qr_builtin_handler(self: &Arc<Self>, action_type: &str, m: &QRMatch) -> (bool, String) {
        let cfg = self.config_snapshot();
        match action_type {
            "arm" => {
                let _ = self.set_armed(true);
                (true, "Camera armed".to_string())
            }
            "disarm" => {
                let _ = self.set_armed(false);
                (true, "Camera disarmed".to_string())
            }
            "toggle_arm" => {
                let new_state = !cfg.armed;
                let _ = self.set_armed(new_state);
                (
                    true,
                    format!("Camera {}", if new_state { "armed" } else { "disarmed" }),
                )
            }
            "record_clip" => {
                let svc = Arc::clone(self);
                thread::spawn(move || {
                    let _ = svc.trigger_manual_recording(None, "qr");
                });
                (true, "Manual recording started".to_string())
            }
            "save_buffer" => {
                if self.ring.lock().unwrap().is_none() {
                    return (false, "Continuous ring buffer is not active".to_string());
                }
                let svc = Arc::clone(self);
                thread::spawn(move || {
                    let _ = svc.save_ring_buffer_now(None, true, "qr");
                });
                (true, "Ring buffer save queued".to_string())
            }
            "send_snapshot" => match self.take_manual_snapshot(true, "qr") {
                Ok(snap) => {
                    if cfg.ward_enabled && !self.dry_run && cfg.mode == "host" {
                        if let (Some(p), Some(id)) = (
                            snap.get("path").and_then(|v| v.as_str()),
                            snap.get("id").and_then(|v| v.as_i64()),
                        ) {
                            self.enqueue_upload(
                                PathBuf::from(p),
                                format!(
                                    "[{}] QR snapshot ({})",
                                    cfg.effective_camera_name(),
                                    m.rule.name
                                ),
                                Some(id),
                                "still",
                            );
                        }
                    }
                    let fname = snap
                        .get("filename")
                        .and_then(|v| v.as_str())
                        .unwrap_or("still.jpg");
                    (true, format!("Snapshot saved: {fname}"))
                }
                Err(e) => (false, e.to_string()),
            },
            "notify_xmpp" => {
                if cfg.mode == "host" && cfg.ward_enabled && !self.dry_run {
                    match self.ward.send_text(
                        &format!(
                            "[{}] QR triggered: {} ({})",
                            cfg.effective_camera_name(),
                            m.rule.name,
                            m.raw_text
                        ),
                        None,
                    ) {
                        Ok(_) => (true, "XMPP alert sent".to_string()),
                        Err(e) => (false, e.to_string()),
                    }
                } else {
                    (false, "Ward XMPP not active on this node".to_string())
                }
            }
            other => (false, format!("Unknown action: {other}")),
        }
    }

    fn maybe_scan_qr(self: &Arc<Self>, jpeg_bytes: &[u8], force: bool) {
        let cfg = self.config_snapshot();
        if !cfg.qr_enabled || cfg.qr_rules.is_empty() || jpeg_bytes.is_empty() {
            return;
        }
        {
            let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
            if !force {
                if let Some(last) = tel.last_qr_scan {
                    if last.elapsed().as_secs_f64() < cfg.qr_scan_interval {
                        return;
                    }
                }
            }
            tel.last_qr_scan = Some(Instant::now());
        }

        let svc = Arc::clone(self);
        let handler = move |action: &str, m: &QRMatch| -> (bool, String) {
            svc.qr_builtin_handler(action, m)
        };
        let bh: BuiltinHandler<'_> = &handler;
        let results = self.qr_engine.process_frame(
            jpeg_bytes,
            &cfg.qr_rules,
            &cfg.effective_camera_id(),
            Some(bh),
        );

        for res in results {
            let level = if res.ok { "info" } else { "warning" };
            let details = serde_json::to_value(&res).ok();
            self.log_event(
                "qr",
                &format!(
                    "QR rule '{}' ({}): {}",
                    res.rule_name,
                    res.action_type,
                    if res.ok { "OK" } else { "FAILED" }
                ),
                level,
                details.as_ref(),
                None,
                None,
            );
            if cfg.send_qr_alerts
                && cfg.ward_enabled
                && cfg.mode == "host"
                && !self.dry_run
                && res.action_type != "notify_xmpp"
            {
                if let Some(matching_rule) = cfg.qr_rules.iter().find(|r| r.id == res.rule_id) {
                    if matching_rule.notify_xmpp {
                        let status_str = if res.ok {
                            "OK".to_string()
                        } else {
                            format!("ERR {}", res.returncode)
                        };
                        let msg = format!(
                            "[{}] QR rule '{}' fired ({}) -> {}",
                            cfg.effective_camera_name(),
                            res.rule_name,
                            res.action_type,
                            status_str
                        );
                        let ward = Arc::clone(&self.ward);
                        thread::spawn(move || {
                            let _ = ward.send_text(&msg, None);
                        });
                    }
                }
            }
        }
    }

    fn on_motion_started(self: &Arc<Self>, res: &MotionResult) {
        let cfg = self.config_snapshot();
        let msg = self.format_motion_notify(&res.reason, res.changed_ratio, None);
        if self.dry_run {
            if cfg.notify_on_motion_start {
                tracing::info!("[dry-run] Would send initial motion notification: {}", msg);
            }
            return;
        }

        if cfg.mode == "dumb" {
            let sat = self.get_or_create_satellite(&cfg);
            let reason = res.reason.clone();
            let changed_ratio = res.changed_ratio;
            let mean_diff = res.mean_diff;
            thread::Builder::new()
                .name("sat-motion-notify".to_string())
                .spawn(move || {
                    if let Err(e) = sat.notify_motion(&reason, changed_ratio, mean_diff) {
                        tracing::debug!("Satellite motion-start notification failed: {}", e);
                    }
                })
                .ok();
            return;
        }

        if cfg.ward_enabled && cfg.notify_on_motion_start {
            self.enqueue_text_alert(msg, None, None);
        }
    }

    fn poll_loop(self: Arc<Self>, stop_ev: Arc<AtomicBool>) {
        let mut baseline: Option<GrayFrame> = None;
        while !stop_ev.load(Ordering::Relaxed) && !self.stop_event.load(Ordering::Relaxed) {
            let cfg = self.config_snapshot();
            let poll_start = Instant::now();

            let snap_res = {
                let cam = self.camera.lock().expect("camera mutex poisoned").clone();
                cam.capture_snapshot(15.0)
            };

            let jpeg_bytes = match snap_res {
                Ok(b) => {
                    {
                        let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
                        tel.latest_jpeg = Some(b.clone());
                        tel.last_error.clear();
                    }
                    b
                }
                Err(e) => {
                    tracing::warn!("Snapshot failed: {}", e);
                    {
                        let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
                        tel.last_error = e.to_string();
                        tel.state = "error".to_string();
                    }
                    Self::sleep_interruptible(&stop_ev, &self.stop_event, cfg.poll_interval);
                    continue;
                }
            };

            let curr = match prepare_frame_from_jpeg(
                &jpeg_bytes,
                cfg.analysis_width,
                cfg.analysis_height,
                cfg.blur_radius as f32,
            ) {
                Ok(f) => f,
                Err(e) => {
                    tracing::warn!("Failed decoding snapshot: {}", e);
                    {
                        let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
                        tel.last_error = e.to_string();
                        tel.state = "error".to_string();
                    }
                    Self::sleep_interruptible(&stop_ev, &self.stop_event, cfg.poll_interval);
                    continue;
                }
            };

            self.maybe_scan_qr(&jpeg_bytes, true);

            let effectively_armed = self.is_effectively_armed();
            {
                let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
                tel.state = if !cfg.armed {
                    "disarmed".to_string()
                } else if !effectively_armed {
                    "scheduled_off".to_string()
                } else {
                    "watching".to_string()
                };
            }

            if let Some(ref base) = baseline {
                if let Ok(res) = compare_frames(
                    base,
                    &curr,
                    cfg.pixel_threshold,
                    cfg.motion_area_threshold,
                    cfg.brightness_jump_threshold,
                    &cfg.masks,
                ) {
                    self.record_motion_metric(&res);
                    tracing::info!(
                        "Poll: changed={:.4} mean_diff={:.2} brightness_delta={:.2} triggered={} ({})",
                        res.changed_ratio,
                        res.mean_diff,
                        res.brightness_delta,
                        res.triggered,
                        res.reason
                    );
                    if res.triggered && effectively_armed {
                        self.log_event(
                            "motion",
                            &format!(
                                "Motion detected (changed={:.3}, {})",
                                res.changed_ratio, res.reason
                            ),
                            "info",
                            Some(&json!({
                                "changed_ratio": (res.changed_ratio * 10000.0).round() / 10000.0,
                                "mean_diff": (res.mean_diff * 100.0).round() / 100.0,
                                "reason": res.reason,
                            })),
                            None,
                            None,
                        );
                        self.on_motion_started(&res);

                        let clip_name =
                            format!("motion_{}.mp4", Local::now().format("%Y%m%d_%H%M%S"));
                        let clip_path = cfg.recordings_dir.join(clip_name);
                        {
                            let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
                            tel.state = "recording".to_string();
                            tel.active_recording_since = Some(now_unix());
                        }
                        let cam = self.camera.lock().expect("camera mutex poisoned").clone();
                        let rec_res = cam.record_until_still::<fn(&MotionResult)>(
                            &clip_path,
                            &stop_ev,
                            None,
                        );
                        match rec_res {
                            Ok(rec) => {
                                let _ = self.handle_completed_clip(
                                    &rec,
                                    &res.reason,
                                    Some(&jpeg_bytes),
                                    true,
                                );
                                baseline = rec.last_analysis_frame;
                            }
                            Err(e) => {
                                tracing::error!("Recording failed: {}", e);
                                self.log_event(
                                    "recording",
                                    &format!("Recording failed: {e}"),
                                    "error",
                                    None,
                                    None,
                                    None,
                                );
                                baseline = Some(curr);
                            }
                        }
                        {
                            let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
                            tel.active_recording_since = None;
                            tel.state = if self.is_effectively_armed() {
                                "watching".to_string()
                            } else {
                                "disarmed".to_string()
                            };
                        }
                    } else {
                        baseline = Some(curr);
                    }
                } else {
                    baseline = Some(curr);
                }
            } else {
                baseline = Some(curr);
                tracing::info!("Captured initial baseline frame");
                self.log_event(
                    "system",
                    "Captured initial baseline frame",
                    "info",
                    None,
                    None,
                    None,
                );
            }

            let elapsed = poll_start.elapsed().as_secs_f64();
            let sleep_for = (cfg.poll_interval - elapsed).max(0.1);
            Self::sleep_interruptible(&stop_ev, &self.stop_event, sleep_for);
        }
    }

    fn continuous_loop(self: Arc<Self>, stop_ev: Arc<AtomicBool>) {
        let cfg = self.config_snapshot();
        let ring = Arc::new(ContinuousRingRecorder::new(cfg.clone()));
        *self.ring.lock().expect("ring mutex poisoned") = Some(Arc::clone(&ring));

        {
            let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
            tel.state = if self.is_effectively_armed() {
                "watching".to_string()
            } else {
                "disarmed".to_string()
            };
        }
        self.log_event(
            "system",
            &format!(
                "Continuous ring buffer started (pre-buffer={:.0}s, seg={:.0}s)",
                cfg.pre_buffer_seconds, cfg.segment_seconds
            ),
            "info",
            None,
            None,
            None,
        );

        while !stop_ev.load(Ordering::Relaxed) && !self.stop_event.load(Ordering::Relaxed) {
            let svc_armed = Arc::clone(&self);
            let svc_frame = Arc::clone(&self);
            let svc_clip = Arc::clone(&self);
            let ring_clip = Arc::clone(&ring);
            let svc_start = Arc::clone(&self);

            let res = ring.run_loop(
                &stop_ev,
                move || svc_armed.is_effectively_armed(),
                move |m_res, jpeg_opt| {
                    if let Some(ref jb) = jpeg_opt {
                        {
                            let mut tel =
                                svc_frame.telemetry.write().expect("telemetry rwlock poisoned");
                            tel.latest_jpeg = Some(jb.clone());
                        }
                        svc_frame.maybe_scan_qr(jb, false);
                    }
                    svc_frame.record_motion_metric(m_res);
                    let armed = svc_frame.config_snapshot().armed;
                    let eff_armed = svc_frame.is_effectively_armed();
                    let mut tel = svc_frame.telemetry.write().expect("telemetry rwlock poisoned");
                    tel.state = if !armed {
                        "disarmed".to_string()
                    } else if !eff_armed {
                        "scheduled_off".to_string()
                    } else if m_res.triggered {
                        "recording".to_string()
                    } else {
                        "watching".to_string()
                    };
                },
                move |rec, reason| {
                    let still = ring_clip.get_latest_jpeg();
                    let _ = svc_clip.handle_completed_clip(&rec, &reason, still.as_deref(), true);
                },
                Some(move |m_res: &MotionResult| {
                    svc_start.log_event(
                        "motion",
                        &format!(
                            "Motion detected (changed={:.3}, {})",
                            m_res.changed_ratio, m_res.reason
                        ),
                        "info",
                        Some(&json!({
                            "changed_ratio": (m_res.changed_ratio * 10000.0).round() / 10000.0,
                            "mean_diff": (m_res.mean_diff * 100.0).round() / 100.0,
                            "reason": m_res.reason,
                        })),
                        None,
                        None,
                    );
                    svc_start.on_motion_started(m_res);
                }),
            );

            if let Err(e) = res {
                tracing::error!("Continuous ring error: {}", e);
                self.log_event(
                    "system",
                    &format!("Ring buffer error: {e}"),
                    "error",
                    None,
                    None,
                    None,
                );
                {
                    let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
                    tel.last_error = e.to_string();
                    tel.state = "error".to_string();
                }
                Self::sleep_interruptible(&stop_ev, &self.stop_event, 5.0);
            }
        }
        *self.ring.lock().expect("ring mutex poisoned") = None;
    }

    fn sleep_interruptible(stop_a: &AtomicBool, stop_b: &AtomicBool, secs: f64) {
        let deadline = Instant::now() + Duration::from_secs_f64(secs.max(0.0));
        while Instant::now() < deadline {
            if stop_a.load(Ordering::Relaxed)
                || stop_b.load(Ordering::Relaxed)
                || GLOBAL_SIGNAL_STOP.load(Ordering::Relaxed)
            {
                break;
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            thread::sleep(rem.min(Duration::from_millis(200)));
        }
    }

    fn start_capture_worker(self: &Arc<Self>) {
        let cfg = self.config_snapshot();
        if !cfg.camera_enabled {
            let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
            tel.state = "disabled".to_string();
            tel.latest_jpeg = None;
            tel.active_recording_since = None;
            tracing::info!("Camera feed is disabled; capture worker not started");
            return;
        }
        let stop_ev = Arc::new(AtomicBool::new(false));
        *self.capture_stop.lock().expect("capture_stop poisoned") = Arc::clone(&stop_ev);
        let svc = Arc::clone(self);
        let name = if cfg.capture_mode == "continuous" {
            "cam-continuous"
        } else {
            "cam-poll"
        };
        let is_cont = cfg.capture_mode == "continuous";
        let handle = thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                if is_cont {
                    svc.continuous_loop(stop_ev);
                } else {
                    svc.poll_loop(stop_ev);
                }
            })
            .expect("failed spawning capture thread");
        *self.capture_thread.lock().expect("capture_thread poisoned") = Some(handle);
    }

    fn stop_capture_worker(&self) {
        self.capture_stop
            .lock()
            .expect("capture_stop poisoned")
            .store(true, Ordering::Relaxed);
        let handle = self
            .capture_thread
            .lock()
            .expect("capture_thread poisoned")
            .take();
        if let Some(h) = handle {
            let _ = h.join();
        }
    }

    pub fn camera_capabilities(&self) -> Value {
        let cfg = self.config_snapshot();
        let (still_bin, vid_bin) = find_rpicam_bins();
        let rpicam_ok = still_bin.is_some() && vid_bin.is_some();
        let eff_backend = resolve_camera_backend(&cfg.backend, &cfg.device);
        let audio_sources = discover_audio_sources();
        let audio_available = !audio_sources.is_empty();
        let rpi_or_ok = rpicam_ok || eff_backend == "rpicam";
        json!({
            "backend": eff_backend,
            "rpicam_available": rpicam_ok,
            "v4l2_devices": discover_v4l2_devices(),
            "audio_sources": audio_sources,
            "audio_available": audio_available,
            "qr_backend": qr_backend_available(),
            "supports_awb": rpi_or_ok,
            "supports_autofocus": rpi_or_ok,
            "supports_hdr": rpi_or_ok,
            "supports_denoise": rpi_or_ok,
            "supports_ev": rpi_or_ok,
            "supports_ring_buffer": true,
            "supports_image_adjust": true,
            "version": VERSION,
        })
    }

    fn execute_remote_command(self: &Arc<Self>, cmd: &Value) {
        let action = cmd
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let params = cmd.get("params").cloned().unwrap_or_else(|| json!({}));
        let res: Result<()> = match action {
            "arm" => self.set_armed(true).map(|_| ()),
            "disarm" => self.set_armed(false).map(|_| ()),
            "enable" => self.set_camera_enabled(true).map(|_| ()),
            "disable" => self.set_camera_enabled(false).map(|_| ()),
            "snapshot" => {
                let save_still = params
                    .get("save_still")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                self.take_manual_snapshot(save_still, "remote").map(|_| ())
            }
            "record" => {
                let dur = params.get("duration_s").and_then(|v| v.as_f64());
                let svc = Arc::clone(self);
                thread::spawn(move || {
                    let _ = svc.trigger_manual_recording(dur, "remote");
                });
                Ok(())
            }
            "save_buffer" => {
                let secs = params.get("seconds").and_then(|v| v.as_f64());
                let svc = Arc::clone(self);
                thread::spawn(move || {
                    let _ = svc.save_ring_buffer_now(secs, true, "remote");
                });
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(e) = res {
            tracing::warn!("Remote command '{}' failed: {}", action, e);
        }
    }

    fn sync_loop(self: Arc<Self>) {
        let mut registered = false;
        while !self.stop_event.load(Ordering::Relaxed)
            && !GLOBAL_SIGNAL_STOP.load(Ordering::Relaxed)
        {
            let cfg = self.config_snapshot();
            if cfg.mode != "dumb" || cfg.host_url.trim().is_empty() {
                Self::sleep_interruptible(&self.stop_event, &self.stop_event, 2.0);
                continue;
            }
            let sat = self.get_or_create_satellite(&cfg);
            let mut live_active = false;

            let step_res: Result<(), String> = (|| {
                let caps = self.camera_capabilities();
                let rep_cfg = extract_camera_config(&cfg);
                if !registered {
                    sat.register(caps.clone(), Some(rep_cfg.clone()))
                        .map_err(|e| e.to_string())?;
                    registered = true;
                    self.log_event(
                        "node",
                        &format!("Registered with host {}", cfg.host_url),
                        "info",
                        None,
                        None,
                        None,
                    );
                }

                let latest_jpeg = self
                    .telemetry
                    .read()
                    .expect("telemetry rwlock poisoned")
                    .latest_jpeg
                    .clone();
                let hb = sat
                    .heartbeat(
                        self.local_camera_status(),
                        latest_jpeg.as_deref(),
                        Some(rep_cfg),
                        Some(caps),
                    )
                    .map_err(|e| e.to_string())?;

                live_active = hb
                    .get("live_view_active")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let cur_state = self
                    .telemetry
                    .read()
                    .expect("telemetry rwlock poisoned")
                    .state
                    .clone();
                if live_active
                    && cfg.camera_enabled
                    && cfg.capture_mode == "poll"
                    && cur_state != "recording"
                {
                    let cam = self.camera.lock().expect("camera mutex poisoned").clone();
                    if let Ok(jpeg) = cam.capture_snapshot(15.0) {
                        self.telemetry
                            .write()
                            .expect("telemetry rwlock poisoned")
                            .latest_jpeg = Some(jpeg);
                    }
                }

                if let Some(cmds) = hb.get("commands").and_then(|v| v.as_array()) {
                    for cmd in cmds {
                        if cmd.is_object() {
                            self.execute_remote_command(cmd);
                        }
                    }
                }

                let cfg_ver = hb
                    .get("config_version")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let last_hash = self
                    .telemetry
                    .read()
                    .expect("telemetry rwlock poisoned")
                    .last_remote_cfg_hash
                    .clone();
                if !cfg_ver.is_empty() && cfg_ver != last_hash {
                    if let Ok(remote) = sat.fetch_remote_config() {
                        if let Some(overrides) = remote.get("config_overrides") {
                            if overrides.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
                                let clean = filter_camera_config_patch(overrides);
                                if clean.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
                                    let _ = self.apply_config(&clean, true);
                                    self.log_event(
                                        "node",
                                        "Synced updated settings from host",
                                        "info",
                                        None,
                                        None,
                                        None,
                                    );
                                }
                            }
                        }
                    }
                    self.telemetry
                        .write()
                        .expect("telemetry rwlock poisoned")
                        .last_remote_cfg_hash = cfg_ver.to_string();
                }
                Ok(())
            })();

            if let Err(e) = step_res {
                tracing::warn!("Host sync failed: {}", e);
                registered = false;
            }

            let wait_s = if live_active {
                1.0
            } else {
                cfg.sync_interval.max(2.0)
            };
            Self::sleep_interruptible(&self.stop_event, &self.stop_event, wait_s);
        }
    }

    // ------------------------------------------------------------------ Web UI / RPC Actions
    pub fn mark_live_view_active(&self, camera_id: &str, ttl_secs: f64) {
        let cfg = self.config_snapshot();
        let cid = if camera_id.is_empty() || camera_id == "local" {
            cfg.effective_camera_id()
        } else {
            camera_id.to_string()
        };
        let until = Instant::now() + Duration::from_secs_f64(ttl_secs.max(1.0));
        self.telemetry
            .write()
            .expect("telemetry rwlock poisoned")
            .live_view_until
            .insert(cid, until);
    }

    pub fn is_live_view_active(&self, camera_id: &str) -> bool {
        let tel = self.telemetry.read().expect("telemetry rwlock poisoned");
        tel.live_view_until
            .get(camera_id)
            .map(|&until| until > Instant::now())
            .unwrap_or(false)
    }

    pub fn local_camera_status(&self) -> Value {
        let cfg = self.config_snapshot();
        let (state, metrics, rec_since, last_err) = {
            let tel = self.telemetry.read().expect("telemetry rwlock poisoned");
            (
                tel.state.clone(),
                tel.last_poll_metrics.clone(),
                tel.active_recording_since,
                tel.last_error.clone(),
            )
        };
        let caps = self.camera_capabilities();
        let cid = cfg.effective_camera_id();
        let audio_src = resolve_audio_source(&cfg);
        let audio_source_str = audio_src
            .as_ref()
            .map(|(b, d)| format!("{b}:{d}"))
            .unwrap_or_default();
        let buf_ready = self
            .ring
            .lock()
            .expect("ring mutex poisoned")
            .as_ref()
            .map(|r| r.buffer_seconds_ready())
            .unwrap_or(0.0);

        json!({
            "camera_id": cid,
            "name": cfg.effective_camera_name(),
            "is_local": true,
            "mode": cfg.mode,
            "webui_port": cfg.webui_port,
            "backend": caps["backend"],
            "rpicam_available": caps["rpicam_available"],
            "capabilities": caps,
            "device": cfg.device,
            "capture_mode": cfg.capture_mode,
            "enabled": cfg.camera_enabled,
            "audio_enabled": cfg.audio_enabled,
            "audio_available": caps["audio_available"],
            "audio_source": audio_source_str,
            "audio_active": cfg.camera_enabled && audio_src.is_some(),
            "state": if !cfg.camera_enabled { "disabled" } else { &state },
            "armed": cfg.armed,
            "schedule_enabled": cfg.schedule_enabled,
            "effectively_armed": self.is_effectively_armed(),
            "last_metrics": metrics,
            "recording_since": rec_since,
            "buffer_seconds_ready": buf_ready,
            "pre_buffer_seconds": cfg.pre_buffer_seconds,
            "resolution": format!("{}x{}", cfg.width, cfg.height),
            "framerate": cfg.framerate,
            "last_error": last_err,
            "qr_enabled": cfg.qr_enabled,
            "qr_backend": caps["qr_backend"],
            "cpu_temp_c": read_cpu_temp_c(),
            "masks_count": cfg.masks.len(),
            "in_tile_view": cfg.webui_tile_cameras.contains(&cid),
            "last_seen": now_unix(),
            "online": true,
        })
    }

    pub fn list_cameras(&self) -> Vec<Value> {
        let cfg = self.config_snapshot();
        let local_id = cfg.effective_camera_id();
        let mut cams = vec![self.local_camera_status()];
        let now = now_unix();
        let tile_set: HashSet<String> = cfg.webui_tile_cameras.iter().cloned().collect();

        if let Ok(nodes) = self.store.list_nodes() {
            for node in nodes {
                if node.camera_id == local_id {
                    continue;
                }
                let online = (now - node.last_seen) < (cfg.sync_interval * 4.0).max(60.0);
                let st = &node.status;
                let eff_cfg = deep_merge_values(&node.reported_config, &node.config_overrides);
                let caps = if node.capabilities.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
                    node.capabilities.clone()
                } else {
                    st.get("capabilities").cloned().unwrap_or_else(|| json!({}))
                };
                let masks_count = eff_cfg
                    .get("motion")
                    .and_then(|m| m.get("masks"))
                    .and_then(|v| v.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                let cam_enabled = eff_cfg
                    .get("camera")
                    .and_then(|c| c.get("enabled"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or_else(|| st.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true));
                let audio_en = eff_cfg
                    .get("camera")
                    .and_then(|c| c.get("audio_enabled"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or_else(|| {
                        st.get("audio_enabled")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true)
                    });
                let audio_avail = caps
                    .get("audio_available")
                    .and_then(|v| v.as_bool())
                    .unwrap_or_else(|| {
                        st.get("audio_available")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false)
                    });
                let audio_dev = eff_cfg
                    .get("camera")
                    .and_then(|c| c.get("audio_device"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("auto");
                let audio_active =
                    cam_enabled && audio_en && (audio_avail || (!audio_dev.is_empty() && audio_dev != "auto"));
                let raw_state = st
                    .get("state")
                    .and_then(|v| v.as_str())
                    .unwrap_or(if online { "watching" } else { "offline" });
                let eff_state = if !online {
                    "offline"
                } else if !cam_enabled {
                    "disabled"
                } else {
                    raw_state
                };
                let name = eff_cfg
                    .get("node")
                    .and_then(|n| n.get("camera_name"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        if node.name.is_empty() {
                            &node.camera_id
                        } else {
                            &node.name
                        }
                    });
                let armed = eff_cfg
                    .get("node")
                    .and_then(|n| n.get("armed"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or_else(|| st.get("armed").and_then(|v| v.as_bool()).unwrap_or(true));
                let backend = caps
                    .get("backend")
                    .and_then(|v| v.as_str())
                    .unwrap_or_else(|| {
                        st.get("backend")
                            .and_then(|v| v.as_str())
                            .unwrap_or("unknown")
                    });
                let rpicam_avail = caps
                    .get("rpicam_available")
                    .and_then(|v| v.as_bool())
                    .unwrap_or_else(|| {
                        st.get("rpicam_available")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false)
                    });
                let capture_mode = eff_cfg
                    .get("recording")
                    .and_then(|r| r.get("capture_mode"))
                    .and_then(|v| v.as_str())
                    .unwrap_or_else(|| {
                        st.get("capture_mode")
                            .and_then(|v| v.as_str())
                            .unwrap_or("poll")
                    });
                let pre_buf = eff_cfg
                    .get("recording")
                    .and_then(|r| r.get("pre_buffer_seconds"))
                    .and_then(|v| v.as_f64())
                    .unwrap_or_else(|| {
                        st.get("pre_buffer_seconds")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(0.0)
                    });

                cams.push(json!({
                    "camera_id": node.camera_id,
                    "name": name,
                    "is_local": false,
                    "mode": node.mode,
                    "ip_address": node.ip_address,
                    "webui_port": st.get("webui_port").and_then(|v| v.as_u64()).unwrap_or(8420),
                    "last_seen": node.last_seen,
                    "online": online,
                    "enabled": cam_enabled,
                    "audio_enabled": audio_en,
                    "audio_available": audio_avail,
                    "audio_source": st.get("audio_source").and_then(|v| v.as_str()).unwrap_or(""),
                    "audio_active": audio_active,
                    "state": eff_state,
                    "armed": armed,
                    "effectively_armed": st.get("effectively_armed").and_then(|v| v.as_bool()).unwrap_or(true),
                    "backend": backend,
                    "rpicam_available": rpicam_avail,
                    "capabilities": caps,
                    "capture_mode": capture_mode,
                    "resolution": st.get("resolution").and_then(|v| v.as_str()).unwrap_or("-"),
                    "buffer_seconds_ready": st.get("buffer_seconds_ready").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    "pre_buffer_seconds": pre_buf,
                    "last_metrics": st.get("last_metrics").cloned().unwrap_or_else(|| json!({})),
                    "cpu_temp_c": st.get("cpu_temp_c").cloned().unwrap_or(Value::Null),
                    "masks_count": masks_count,
                    "in_tile_view": tile_set.contains(&node.camera_id),
                    "reported_config": node.reported_config,
                    "config_overrides": node.config_overrides,
                    "effective_config": eff_cfg,
                    "config_version": node.config_version,
                }));
            }
        }
        cams
    }

    pub fn get_full_status(&self) -> Value {
        let cfg = self.config_snapshot();
        let ward_st = if cfg.ward_enabled {
            self.ward.get_cached_status(5.0)
        } else {
            json!({ "online": false, "enabled": false })
        };
        let ward_online = if cfg.ward_enabled {
            ward_st
                .get("accounts")
                .and_then(|v| v.as_array())
                .map(|accs| {
                    accs.iter().any(|a| {
                        a.get("jid")
                            .and_then(|v| v.as_str())
                            .map(|j| j.eq_ignore_ascii_case(&cfg.sender_jid))
                            .unwrap_or(false)
                            && a.get("online").and_then(|v| v.as_bool()).unwrap_or(false)
                    })
                })
                .unwrap_or(false)
        } else {
            false
        };

        let history: Vec<Value> = self
            .telemetry
            .read()
            .expect("telemetry rwlock poisoned")
            .motion_history
            .iter()
            .cloned()
            .collect();
        let stats = self.store.stats_summary().ok();
        let mut storage_val = stats
            .and_then(|s| serde_json::to_value(s).ok())
            .unwrap_or_else(|| json!({}));
        if let Some(obj) = storage_val.as_object_mut() {
            obj.insert(
                "disk_free_bytes".to_string(),
                json!(disk_free_bytes(&cfg.recordings_dir)),
            );
            obj.insert(
                "recordings_dir".to_string(),
                json!(cfg.recordings_dir.to_string_lossy()),
            );
            obj.insert(
                "stills_dir".to_string(),
                json!(cfg.stills_dir.to_string_lossy()),
            );
        }

        let (still_b, vid_b) = find_rpicam_bins();
        json!({
            "version": VERSION,
            "uptime_s": (now_unix() - self.started_at).max(0.0),
            "mode": cfg.mode,
            "camera": self.local_camera_status(),
            "cameras_count": self.list_cameras().len(),
            "ward": {
                "enabled": cfg.ward_enabled,
                "online": ward_online,
                "sender_jid": cfg.sender_jid,
                "recipient_jid": cfg.recipient_jid,
                "profile": cfg.ward_profile,
                "raw": ward_st,
            },
            "storage": storage_val,
            "motion_history": history,
            "qr_backend": qr_backend_available(),
            "rpicam_available": still_b.is_some() && vid_b.is_some(),
            "cluster_host_url": cfg.host_url,
            "dry_run": self.dry_run,
        })
    }

    pub fn set_armed(&self, armed: bool) -> Result<Value> {
        {
            let _guard = self.cfg_lock.lock().expect("cfg_lock poisoned");
            let mut cfg = self.config.write().expect("config rwlock poisoned");
            cfg.armed = armed;
            self.persist_config_locked(&cfg);
        }
        let eff = self.is_effectively_armed();
        if self.config_snapshot().camera_enabled {
            self.telemetry.write().expect("telemetry rwlock poisoned").state = if eff {
                "watching".to_string()
            } else {
                "disarmed".to_string()
            };
        }
        self.log_event(
            "system",
            &format!("Camera {}", if armed { "armed" } else { "disarmed" }),
            "info",
            None,
            None,
            None,
        );
        Ok(json!({ "armed": armed, "effectively_armed": eff }))
    }

    pub fn set_camera_enabled(self: &Arc<Self>, enabled: bool) -> Result<Value> {
        self.apply_config(&json!({ "camera": { "enabled": enabled } }), true)?;
        self.log_event(
            "system",
            &format!("Camera feed {}", if enabled { "enabled" } else { "disabled" }),
            "info",
            None,
            None,
            None,
        );
        let state = self
            .telemetry
            .read()
            .expect("telemetry rwlock poisoned")
            .state
            .clone();
        Ok(json!({ "enabled": enabled, "state": state }))
    }

    pub fn take_manual_snapshot(&self, save_still: bool, trigger_reason: &str) -> Result<Value> {
        let cfg = self.config_snapshot();
        if !cfg.camera_enabled {
            return Err(CameraError::Other("Camera is disabled".to_string()).into());
        }
        let ring_opt = self.ring.lock().expect("ring mutex poisoned").clone();
        let jpeg_bytes = if let Some(ref r) = ring_opt {
            match r.get_latest_jpeg() {
                Some(b) => b,
                None => self
                    .camera
                    .lock()
                    .expect("camera mutex poisoned")
                    .capture_snapshot(15.0)?,
            }
        } else {
            self.camera
                .lock()
                .expect("camera mutex poisoned")
                .capture_snapshot(15.0)?
        };

        self.telemetry
            .write()
            .expect("telemetry rwlock poisoned")
            .latest_jpeg = Some(jpeg_bytes.clone());

        if !save_still {
            return Ok(json!({ "ok": true, "size_bytes": jpeg_bytes.len() }));
        }
        let media = self.save_still_bytes(
            &jpeg_bytes,
            trigger_reason,
            &format!("[{}] Manual snapshot", cfg.effective_camera_name()),
            None,
            None,
        )?;
        self.log_event(
            "system",
            &format!("Captured snapshot {}", media.filename),
            "info",
            Some(&json!({ "media_id": media.id })),
            None,
            None,
        );
        Ok(serde_json::to_value(media)?)
    }

    pub fn trigger_manual_recording(
        self: &Arc<Self>,
        duration_s: Option<f64>,
        trigger_reason: &str,
    ) -> Result<Value> {
        let cfg = self.config_snapshot();
        if !cfg.camera_enabled {
            return Err(CameraError::Other("Camera is disabled".to_string()).into());
        }
        if self.ring.lock().expect("ring mutex poisoned").is_some() {
            return self.save_ring_buffer_now(
                Some(duration_s.unwrap_or(15.0)),
                true,
                trigger_reason,
            );
        }

        let Ok(_guard) = self.manual_record_lock.try_lock() else {
            return Err(CameraError::Other("A recording is already in progress".to_string()).into());
        };
        let dur = duration_s.unwrap_or(10.0).clamp(2.0, 120.0);
        let mut rec_cfg = cfg.clone();
        rec_cfg.min_record_seconds = dur;
        rec_cfg.max_record_seconds = dur;
        rec_cfg.no_motion_timeout = dur + 5.0;

        let cam = WebcamController::new(rec_cfg);
        let clip_name = format!("manual_{}.mp4", Local::now().format("%Y%m%d_%H%M%S"));
        let clip_path = cfg.recordings_dir.join(clip_name);
        {
            let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
            tel.state = "recording".to_string();
            tel.active_recording_since = Some(now_unix());
        }
        let rec_res = cam.record_until_still::<fn(&MotionResult)>(
            &clip_path,
            &self.stop_event,
            None,
        );
        {
            let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
            tel.active_recording_since = None;
            tel.state = if self.is_effectively_armed() {
                "watching".to_string()
            } else {
                "disarmed".to_string()
            };
        }
        let rec = rec_res?;
        let media = self.handle_completed_clip(&rec, trigger_reason, None, true)?;
        Ok(serde_json::to_value(media)?)
    }

    pub fn save_ring_buffer_now(
        self: &Arc<Self>,
        seconds: Option<f64>,
        send_via_ward: bool,
        trigger_reason: &str,
    ) -> Result<Value> {
        let ring = self
            .ring
            .lock()
            .expect("ring mutex poisoned")
            .clone()
            .ok_or_else(|| {
                CameraError::Other(
                    "Continuous ring buffer is not running (switch Capture Mode to 'continuous')"
                        .to_string(),
                )
            })?;
        let cfg = self.config_snapshot();
        let dur = seconds.unwrap_or(cfg.pre_buffer_seconds);
        let clip_name = format!("buffer_{}.mp4", Local::now().format("%Y%m%d_%H%M%S"));
        let clip_path = cfg.recordings_dir.join(clip_name);
        let rec = ring.save_last_seconds(dur, &clip_path)?;
        let still = ring.get_latest_jpeg();
        let media = self.handle_completed_clip(
            &rec,
            trigger_reason,
            still.as_deref(),
            send_via_ward,
        )?;
        Ok(serde_json::to_value(media)?)
    }

    pub fn send_test_message(&self, body: &str) -> Result<Value> {
        let cfg = self.config_snapshot();
        let msg = if body.trim().is_empty() {
            format!(
                "[{}] Test message from Gander v{}",
                cfg.effective_camera_name(),
                VERSION
            )
        } else {
            body.trim().to_string()
        };
        let results = self.ward.send_text(&msg, None)?;
        self.log_event(
            "ward",
            &format!("Sent test message to {}", cfg.recipient_jid),
            "info",
            None,
            None,
            None,
        );
        Ok(json!({ "ok": true, "results": results }))
    }

    pub fn send_media_via_ward(&self, media_id: i64) -> Result<Value> {
        let item = self
            .store
            .get_media(media_id)?
            .with_context(|| format!("Media {media_id} not found"))?;
        let path = PathBuf::from(&item.path);
        if !path.is_file() {
            bail!("Media file missing on disk: {}", path.display());
        }
        let caption = if item.caption.is_empty() {
            format!("[{}] {}", item.camera_name, item.filename)
        } else {
            item.caption.clone()
        };
        let res = self.ward.send_video(&path, &caption, None)?;
        self.store.mark_media_sent(media_id, true)?;
        self.log_event(
            "ward",
            &format!("Manually sent {} via Ward", item.filename),
            "info",
            None,
            None,
            None,
        );
        Ok(json!({ "ok": true, "result": res }))
    }

    pub fn test_qr_rule(
        self: &Arc<Self>,
        rule_id: &str,
        sample_raw: Option<&str>,
    ) -> Result<Value> {
        let cfg = self.config_snapshot();
        let rule = cfg
            .qr_rules
            .iter()
            .find(|r| r.id == rule_id)
            .cloned()
            .with_context(|| format!("QR rule '{rule_id}' not found"))?;
        let svc = Arc::clone(self);
        let handler = move |action: &str, m: &QRMatch| -> (bool, String) {
            svc.qr_builtin_handler(action, m)
        };
        let bh: BuiltinHandler<'_> = &handler;
        let res = self.qr_engine.test_rule(
            &rule,
            &cfg.effective_camera_id(),
            Some(bh),
            sample_raw,
        );
        let details = serde_json::to_value(&res)?;
        self.log_event(
            "qr",
            &format!(
                "Tested QR rule '{}': {}",
                rule.name,
                if res.ok { "OK" } else { "FAILED" }
            ),
            if res.ok { "info" } else { "warning" },
            Some(&details),
            None,
            None,
        );
        Ok(details)
    }

    pub fn get_camera_snapshot(&self, camera_id: &str) -> Option<Vec<u8>> {
        let cfg = self.config_snapshot();
        if camera_id.is_empty() || camera_id == "local" || camera_id == cfg.effective_camera_id() {
            if let Some(ref r) = *self.ring.lock().expect("ring mutex poisoned") {
                if let Some(data) = r.get_latest_jpeg() {
                    return Some(data);
                }
            }
            return self
                .telemetry
                .read()
                .expect("telemetry rwlock poisoned")
                .latest_jpeg
                .clone();
        }
        if let Ok(Some(node)) = self.store.get_node(camera_id) {
            if !node.last_snapshot_path.is_empty() {
                let p = Path::new(&node.last_snapshot_path);
                if p.is_file() {
                    return fs::read(p).ok();
                }
            }
        }
        None
    }

    // ------------------------------------------------------------------ Host Cluster Handlers
    pub fn handle_node_register(&self, payload: &Value, ip_address: &str) -> Result<Value> {
        let cid = payload
            .get("camera_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if cid.is_empty() {
            bail!("camera_id is required");
        }
        let name = payload
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(cid);
        let mode = payload
            .get("mode")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("dumb");
        let caps = payload
            .get("capabilities")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        let rep_cfg = payload
            .get("reported_config")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));

        let node = self.store.upsert_node(
            cid,
            name,
            mode,
            Some(&caps),
            None,
            ip_address,
            None,
            Some(&rep_cfg),
            Some(&caps),
        )?;
        self.log_event(
            "node",
            &format!("Satellite camera '{name}' ({cid}) registered from {ip_address}"),
            "info",
            None,
            Some(cid),
            Some(name),
        );
        Ok(json!({ "ok": true, "node": node }))
    }

    pub fn handle_node_heartbeat(&self, payload: &Value, ip_address: &str) -> Result<Value> {
        let cid = payload
            .get("camera_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if cid.is_empty() {
            bail!("camera_id is required");
        }
        let name = payload
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(cid);

        let mut snap_path = String::new();
        if let Some(snap_b64) = payload.get("snapshot_b64").and_then(|v| v.as_str()) {
            if let Ok(raw) = B64_STANDARD.decode(snap_b64) {
                if raw.starts_with(b"\xff\xd8") {
                    let nodes_dir = self.config_snapshot().data_dir.join("nodes");
                    let _ = fs::create_dir_all(&nodes_dir);
                    let p = nodes_dir.join(format!("{cid}.jpg"));
                    if fs::write(&p, &raw).is_ok() {
                        snap_path = p.to_string_lossy().into_owned();
                    }
                }
            }
        }

        let rep_cfg = payload.get("reported_config").filter(|v| v.is_object());
        let caps = payload.get("capabilities").filter(|v| v.is_object());
        let status = payload.get("status").filter(|v| v.is_object());
        let node = self.store.upsert_node(
            cid,
            name,
            "dumb",
            status,
            if snap_path.is_empty() {
                None
            } else {
                Some(&snap_path)
            },
            ip_address,
            None,
            rep_cfg,
            caps,
        )?;
        let cmds = self.store.pop_node_commands(cid)?;
        Ok(json!({
            "ok": true,
            "config_version": node.config_version,
            "commands": cmds,
            "live_view_active": self.is_live_view_active(cid),
        }))
    }

    pub fn get_node_config(&self, camera_id: &str) -> Value {
        match self.store.get_node(camera_id) {
            Ok(Some(node)) => json!({
                "camera_id": camera_id,
                "config_overrides": node.config_overrides,
                "config_version": node.config_version,
            }),
            _ => json!({
                "camera_id": camera_id,
                "config_overrides": {},
                "config_version": "",
            }),
        }
    }

    pub fn update_satellite_config(&self, camera_id: &str, overrides: &Value) -> Result<Value> {
        let clean = filter_camera_config_patch(overrides);
        let existing = self
            .store
            .get_node(camera_id)?
            .with_context(|| format!("Satellite '{camera_id}' not found"))?;
        let merged = deep_merge_values(&existing.config_overrides, &clean);
        let node = self
            .store
            .set_node_config_overrides(camera_id, &merged)?
            .with_context(|| format!("Satellite '{camera_id}' not found"))?;
        self.log_event(
            "node",
            &format!("Updated remote settings for satellite '{}'", node.name),
            "info",
            None,
            Some(camera_id),
            Some(&node.name),
        );
        Ok(serde_json::to_value(node)?)
    }

    pub fn get_camera_config(&self, camera_id: &str) -> Result<Value> {
        let cfg = self.config_snapshot();
        let local_id = cfg.effective_camera_id();
        if camera_id.is_empty() || camera_id == "local" || camera_id == local_id {
            return Ok(json!({
                "camera_id": local_id,
                "name": cfg.effective_camera_name(),
                "is_local": true,
                "capabilities": self.camera_capabilities(),
                "config": extract_camera_config(&cfg),
                "config_overrides": {},
                "config_version": "",
            }));
        }
        let node = self
            .store
            .get_node(camera_id)?
            .with_context(|| format!("Camera '{camera_id}' not found"))?;
        let eff = deep_merge_values(&node.reported_config, &node.config_overrides);
        Ok(json!({
            "camera_id": node.camera_id,
            "name": if node.name.is_empty() { &node.camera_id } else { &node.name },
            "is_local": false,
            "capabilities": node.capabilities,
            "config": eff,
            "config_overrides": node.config_overrides,
            "config_version": node.config_version,
        }))
    }

    pub fn save_camera_config(self: &Arc<Self>, camera_id: &str, patch: &Value) -> Result<Value> {
        let clean = filter_camera_config_patch(patch);
        let local_id = self.config_snapshot().effective_camera_id();
        if camera_id.is_empty() || camera_id == "local" || camera_id == local_id {
            self.apply_config(&clean, true)?;
            return self.get_camera_config(&local_id);
        }
        let node = self.update_satellite_config(camera_id, &clean)?;
        let cid = node
            .get("camera_id")
            .and_then(|v| v.as_str())
            .unwrap_or(camera_id);
        self.get_camera_config(cid)
    }

    pub fn dispatch_camera_action(
        self: &Arc<Self>,
        camera_id: &str,
        action: &str,
        params: Option<&Value>,
    ) -> Result<Value> {
        let local_id = self.config_snapshot().effective_camera_id();
        let p = params.cloned().unwrap_or_else(|| json!({}));
        if camera_id.is_empty() || camera_id == "local" || camera_id == local_id {
            return match action {
                "arm" => self.set_armed(true),
                "disarm" => self.set_armed(false),
                "enable" => self.set_camera_enabled(true),
                "disable" => self.set_camera_enabled(false),
                "snapshot" => {
                    let save_still = p
                        .get("save_still")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                    self.take_manual_snapshot(save_still, "manual")
                }
                "record" => {
                    let dur = p.get("duration_s").and_then(|v| v.as_f64());
                    self.trigger_manual_recording(dur, "manual")
                }
                "save_buffer" => {
                    let secs = p.get("seconds").and_then(|v| v.as_f64());
                    let send = p
                        .get("send_via_ward")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                    self.save_ring_buffer_now(secs, send, "buffer_save")
                }
                _ => bail!("Unknown camera action: {action}"),
            };
        }

        if action == "arm" || action == "disarm" {
            self.update_satellite_config(camera_id, &json!({ "node": { "armed": action == "arm" } }))?;
        }
        if action == "enable" || action == "disable" {
            self.update_satellite_config(
                camera_id,
                &json!({ "camera": { "enabled": action == "enable" } }),
            )?;
        }
        let cmd = self
            .store
            .enqueue_node_command(camera_id, action, Some(&p))?;
        self.log_event(
            "node",
            &format!("Queued '{action}' on satellite '{camera_id}'"),
            "info",
            None,
            Some(camera_id),
            None,
        );
        Ok(json!({ "ok": true, "queued": true, "command": cmd }))
    }

    pub fn toggle_tile_camera(&self, camera_id: &str, enabled: Option<bool>) -> Vec<String> {
        let _guard = self.cfg_lock.lock().expect("cfg_lock poisoned");
        let mut cfg = self.config.write().expect("config rwlock poisoned");
        let cid = if camera_id.is_empty() || camera_id == "local" {
            cfg.effective_camera_id()
        } else {
            camera_id.to_string()
        };
        let currently = cfg.webui_tile_cameras.contains(&cid);
        let want = enabled.unwrap_or(!currently);
        if want && !currently {
            cfg.webui_tile_cameras.push(cid);
        } else if !want && currently {
            cfg.webui_tile_cameras.retain(|x| x != &cid);
        }
        self.persist_config_locked(&cfg);
        cfg.webui_tile_cameras.clone()
    }

    pub fn set_tile_cameras(&self, camera_ids: &[String]) -> Vec<String> {
        let mut clean = Vec::new();
        for cid in camera_ids {
            let s = cid.trim();
            if !s.is_empty() && !clean.iter().any(|x| x == s) {
                clean.push(s.to_string());
            }
        }
        let _guard = self.cfg_lock.lock().expect("cfg_lock poisoned");
        let mut cfg = self.config.write().expect("config rwlock poisoned");
        cfg.webui_tile_cameras = clean.clone();
        self.persist_config_locked(&cfg);
        clean
    }

    pub fn get_cluster_setup_info(&self) -> Value {
        let cfg = self.config_snapshot();
        let scheme = if cfg.webui_https { "https" } else { "http" };
        let mut ips = Vec::new();
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            if sock.connect("8.8.8.8:80").is_ok() {
                if let Ok(addr) = sock.local_addr() {
                    let ip = addr.ip().to_string();
                    if !ip.starts_with("127.") {
                        ips.push(ip);
                    }
                }
            }
        }
        let host_name = hostname::get()
            .ok()
            .and_then(|s| s.into_string().ok())
            .unwrap_or_default();
        let mut urls: Vec<String> = ips
            .iter()
            .map(|ip| format!("{scheme}://{ip}:{}", cfg.webui_port))
            .collect();
        if !host_name.is_empty() {
            urls.push(format!("{scheme}://{host_name}.local:{}", cfg.webui_port));
        }
        let primary_url = urls
            .first()
            .cloned()
            .unwrap_or_else(|| format!("{scheme}://<HOST_IP>:{}", cfg.webui_port));
        let sample_toml = format!(
            "[node]\nmode = \"dumb\"\ncamera_id = \"pi-cam-01\"\ncamera_name = \"Porch Pi\"\nhost_url = \"{primary_url}\"\ncluster_token = \"{}\"\n\n[camera]\nbackend = \"auto\"\n",
            cfg.cluster_token
        );
        json!({
            "mode": cfg.mode,
            "camera_id": cfg.effective_camera_id(),
            "urls": urls,
            "cluster_token": cfg.cluster_token,
            "sample_config_toml": sample_toml,
            "sample_cli": "gander run --mode dumb --backend auto",
        })
    }

    pub fn remove_node(&self, camera_id: &str) -> bool {
        self.store.delete_node(camera_id).unwrap_or(false)
    }

    pub fn handle_node_motion(self: &Arc<Self>, camera_id: &str, payload: &Value) -> Value {
        let camera_name = payload
            .get("camera_name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(camera_id)
            .to_string();
        let reason = payload
            .get("reason")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("motion")
            .to_string();
        let changed_ratio = payload
            .get("changed_ratio")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let mean_diff = payload
            .get("mean_diff")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);

        self.log_event(
            "motion",
            &format!("Motion detected on satellite '{camera_name}' (changed={changed_ratio:.3}, {reason})"),
            "info",
            Some(&json!({
                "changed_ratio": (changed_ratio * 10000.0).round() / 10000.0,
                "mean_diff": (mean_diff * 100.0).round() / 100.0,
                "reason": reason,
            })),
            Some(camera_id),
            Some(&camera_name),
        );

        let cfg = self.config_snapshot();
        let mut notified = false;
        if cfg.ward_enabled && cfg.notify_on_motion_start && !self.dry_run {
            let msg = self.format_motion_notify(&reason, changed_ratio, Some(&camera_name));
            self.enqueue_text_alert(msg, Some(camera_id.to_string()), Some(camera_name));
            notified = true;
        }
        json!({ "ok": true, "notified": notified })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_node_upload(
        &self,
        camera_id: &str,
        camera_name: &str,
        kind: &str,
        filename: &str,
        data: &[u8],
        caption: &str,
        duration_s: f64,
        trigger_reason: &str,
    ) -> Result<Value> {
        let cfg = self.config_snapshot();
        let safe_name = Path::new(if filename.is_empty() {
            "upload.bin"
        } else {
            filename
        })
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("upload.bin");
        let safe_kind = if kind == "still" { "still" } else { "video" };
        let target_dir = if safe_kind == "still" {
            &cfg.stills_dir
        } else {
            &cfg.recordings_dir
        };
        fs::create_dir_all(target_dir)?;
        let out_name = format!("{camera_id}_{safe_name}");
        let out_path = target_dir.join(&out_name);
        fs::write(&out_path, data)?;

        let eff_name = if camera_name.is_empty() {
            camera_id
        } else {
            camera_name
        };
        let eff_cap = if caption.is_empty() {
            format!("[{eff_name}] Motion detected")
        } else {
            caption.to_string()
        };
        let media = self.store.add_media(
            camera_id,
            eff_name,
            safe_kind,
            &out_path,
            duration_s,
            trigger_reason,
            &eff_cap,
            false,
            None,
        )?;
        self.log_event(
            if safe_kind == "video" {
                "recording"
            } else {
                "motion"
            },
            &format!("Received {safe_kind} {out_name} from satellite '{eff_name}'"),
            "info",
            Some(&json!({ "media_id": media.id, "size_bytes": data.len() })),
            Some(camera_id),
            Some(eff_name),
        );
        if cfg.ward_enabled
            && !self.dry_run
            && ((safe_kind == "video" && cfg.send_video_on_motion)
                || (safe_kind == "still" && cfg.send_snapshot_on_trigger))
        {
            self.enqueue_upload(out_path, media.caption.clone(), Some(media.id), safe_kind);
        }
        self.maybe_prune_store(false);
        Ok(json!({ "ok": true, "media": media }))
    }

    // ------------------------------------------------------------------ Config Hot-Reload
    pub fn apply_config(self: &Arc<Self>, patch: &Value, persist: bool) -> Result<Value> {
        let (old_cfg, new_cfg) = {
            let _guard = self.cfg_lock.lock().expect("cfg_lock poisoned");
            let old_cfg = self.config_snapshot();
            let resolve_root = self
                .config_path
                .as_ref()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            let mut new_cfg = apply_dict_to_config(&old_cfg, patch, Some(&resolve_root));
            if new_cfg.mode == "host" && new_cfg.cluster_token.trim().is_empty() {
                new_cfg.cluster_token = generate_cluster_token();
            }
            Self::ensure_dirs_for(&new_cfg);
            *self.config.write().expect("config rwlock poisoned") = new_cfg.clone();
            self.camera.lock().expect("camera mutex poisoned").config = new_cfg.clone();
            self.ward.update_config(new_cfg.clone());
            if let Some(ref sat) = *self.satellite.lock().expect("satellite mutex poisoned") {
                sat.update_config(new_cfg.clone());
            }
            if persist {
                self.persist_config_locked(&new_cfg);
            }
            (old_cfg, new_cfg)
        };

        let is_running = self
            .telemetry
            .read()
            .expect("telemetry rwlock poisoned")
            .running;
        if capture_config_changed(&old_cfg, &new_cfg)
            && is_running
            && !self.stop_event.load(Ordering::Relaxed)
        {
            tracing::info!("Capture configuration changed; restarting capture worker");
            self.stop_capture_worker();
            self.start_capture_worker();
        } else if !new_cfg.camera_enabled {
            let mut tel = self.telemetry.write().expect("telemetry rwlock poisoned");
            tel.state = "disabled".to_string();
            tel.latest_jpeg = None;
        }

        if new_cfg.mode == "host" && new_cfg.ward_enabled && !self.dry_run {
            if !old_cfg.ward_enabled || old_cfg.mode != "host" {
                let svc = Arc::clone(self);
                thread::spawn(move || {
                    if let Err(e) = svc.ward.ensure_running(None) {
                        tracing::warn!("Ward startup error: {}", e);
                        svc.log_event(
                            "ward",
                            &format!("Ward startup error: {e}"),
                            "error",
                            None,
                            None,
                            None,
                        );
                    }
                });
            }
        } else if old_cfg.ward_enabled && (!new_cfg.ward_enabled || new_cfg.mode == "dumb") {
            self.ward.stop();
        }

        self.log_event("system", "Configuration updated", "info", None, None, None);
        Ok(config_to_dict(&new_cfg, false))
    }

    pub fn set_ward_password(&self, new_password: &str, sender_jid: Option<&str>) -> Result<Value> {
        let st = self.ward.update_account_password(new_password, sender_jid)?;
        let cur_jid = if let Some(j) = sender_jid {
            let _guard = self.cfg_lock.lock().expect("cfg_lock poisoned");
            let mut cfg = self.config.write().expect("config rwlock poisoned");
            cfg.sender_jid = j.trim().to_string();
            self.persist_config_locked(&cfg);
            cfg.sender_jid.clone()
        } else {
            self.config_snapshot().sender_jid
        };
        self.log_event(
            "ward",
            &format!("Updated password for {cur_jid}"),
            "info",
            None,
            None,
            None,
        );
        Ok(json!({ "ok": true, "status": st }))
    }

    pub fn set_webui_password(&self, new_password: &str) -> Result<Value> {
        let pw_hash = if new_password.is_empty() {
            String::new()
        } else {
            hash_password(new_password, DEFAULT_PBKDF2_ITERATIONS)
        };
        {
            let _guard = self.cfg_lock.lock().expect("cfg_lock poisoned");
            let mut cfg = self.config.write().expect("config rwlock poisoned");
            cfg.webui_password_hash = pw_hash.clone();
            self.persist_config_locked(&cfg);
        }
        if let Some(ref cb) = *self
            .on_webui_pw_changed
            .lock()
            .expect("pw callback mutex poisoned")
        {
            cb();
        }
        self.log_event(
            "system",
            if pw_hash.is_empty() {
                "Web UI password cleared"
            } else {
                "Web UI password updated"
            },
            "info",
            None,
            None,
            None,
        );
        Ok(json!({ "ok": true, "password_set": !pw_hash.is_empty() }))
    }

    pub fn regenerate_cluster_token(&self) -> Result<Value> {
        let token = generate_cluster_token();
        {
            let _guard = self.cfg_lock.lock().expect("cfg_lock poisoned");
            let mut cfg = self.config.write().expect("config rwlock poisoned");
            cfg.cluster_token = token.clone();
            self.persist_config_locked(&cfg);
        }
        self.log_event(
            "node",
            "Regenerated cluster pairing token",
            "info",
            None,
            None,
            None,
        );
        Ok(json!({ "ok": true, "cluster_token": token }))
    }

    pub fn reconnect_ward(&self) -> Result<Value> {
        self.ward.stop();
        let st = self.ward.ensure_running(None)?;
        self.log_event("ward", "Reconnected Ward daemon", "info", None, None, None);
        Ok(st)
    }

    // ------------------------------------------------------------------ Lifecycle
    pub fn start_background(self: &Arc<Self>) -> Result<()> {
        let cfg = self.config_snapshot();
        Self::ensure_dirs_for(&cfg);
        self.ensure_cluster_token();

        if !self.dry_run && cfg.mode == "host" && cfg.ward_enabled {
            self.ward.ensure_running(None)?;
        }
        if !self.dry_run {
            self.start_upload_worker();
            self.start_alert_worker();
        }

        if cfg.mode == "dumb" {
            let _ = self.get_or_create_satellite(&cfg);
            let svc = Arc::clone(self);
            let handle = thread::Builder::new()
                .name("cluster-sync".to_string())
                .spawn(move || svc.sync_loop())
                .expect("failed spawning cluster-sync");
            *self.sync_thread.lock().expect("sync_thread poisoned") = Some(handle);
        }

        tracing::info!(
            "Gander v{} started (mode={}, backend={}, capture={}, device={}, poll={:.1}s, area>={:.3}, webui={})",
            VERSION,
            cfg.mode,
            resolve_camera_backend(&cfg.backend, &cfg.device),
            cfg.capture_mode,
            cfg.device,
            cfg.poll_interval,
            cfg.motion_area_threshold,
            if self.want_webui() {
                format!("http://{}:{}", cfg.webui_host, cfg.webui_port)
            } else {
                "off".to_string()
            }
        );
        self.log_event(
            "system",
            &format!("Service started (mode={}, capture={})", cfg.mode, cfg.capture_mode),
            "info",
            None,
            None,
            None,
        );

        self.telemetry
            .write()
            .expect("telemetry rwlock poisoned")
            .running = true;
        self.start_capture_worker();
        Ok(())
    }

    pub fn request_shutdown(&self) {
        self.stop_event.store(true, Ordering::Relaxed);
        self.capture_stop
            .lock()
            .expect("capture_stop poisoned")
            .store(true, Ordering::Relaxed);
    }

    pub fn wait_for_shutdown(&self) {
        while !self.stop_event.load(Ordering::Relaxed)
            && !GLOBAL_SIGNAL_STOP.load(Ordering::Relaxed)
        {
            thread::sleep(Duration::from_secs(1));
            self.maybe_prune_store(false);
        }
        self.request_shutdown();
    }

    pub fn shutdown(&self) {
        self.telemetry
            .write()
            .expect("telemetry rwlock poisoned")
            .running = false;
        self.request_shutdown();
        self.stop_capture_worker();

        if let Some(ref sat) = *self.satellite.lock().expect("satellite mutex poisoned") {
            sat.stop();
        }
        if let Some(h) = self.sync_thread.lock().expect("sync_thread poisoned").take() {
            let _ = h.join();
        }
        if let Some(tx) = self.alert_tx.lock().expect("alert_tx poisoned").take() {
            let _ = tx.send(AlertJob::Stop);
        }
        if let Some(h) = self
            .alert_thread
            .lock()
            .expect("alert_thread poisoned")
            .take()
        {
            let _ = h.join();
        }
        if let Some(tx) = self.upload_tx.lock().expect("upload_tx poisoned").take() {
            let _ = tx.send(UploadJob::Stop);
        }
        if let Some(h) = self
            .upload_thread
            .lock()
            .expect("upload_thread poisoned")
            .take()
        {
            let _ = h.join();
        }
        if !self.dry_run {
            self.ward.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config(tmp: &Path) -> Config {
        Config {
            recordings_dir: tmp.join("recordings"),
            stills_dir: tmp.join("stills"),
            data_dir: tmp.join("data"),
            camera_enabled: false,
            ward_enabled: false,
            webui_enabled: false,
            ..Default::default()
        }
    }

    #[test]
    fn test_seccam_db_auto_migration() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let legacy = data_dir.join("seccam.db");
        fs::write(&legacy, b"").unwrap();

        let cfg = test_config(tmp.path());
        let _svc = TrailCamService::new(cfg, true, None, Some(false)).unwrap();
        assert!(!legacy.exists());
        assert!(data_dir.join("gander.db").is_file());
    }

    #[test]
    fn test_service_arm_disarm_and_tile_cameras() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = test_config(tmp.path());
        let svc = TrailCamService::new(cfg, true, None, Some(false)).unwrap();

        let res = svc.set_armed(false).unwrap();
        assert_eq!(res["armed"], false);
        assert_eq!(res["effectively_armed"], false);

        let tiles = svc.toggle_tile_camera("local", Some(true));
        assert_eq!(tiles.len(), 1);
        let tiles = svc.toggle_tile_camera("local", Some(false));
        assert!(tiles.is_empty());
    }

    #[test]
    fn test_service_cluster_handlers() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = test_config(tmp.path());
        let svc = TrailCamService::new(cfg, true, None, Some(false)).unwrap();

        let reg = svc
            .handle_node_register(
                &json!({"camera_id": "sat-1", "name": "Porch", "capabilities": {"backend": "v4l2"}}),
                "192.168.1.50",
            )
            .unwrap();
        assert_eq!(reg["ok"], true);

        let hb = svc
            .handle_node_heartbeat(
                &json!({"camera_id": "sat-1", "name": "Porch", "status": {"state": "watching"}}),
                "192.168.1.50",
            )
            .unwrap();
        assert_eq!(hb["ok"], true);
        assert_eq!(svc.list_cameras().len(), 2);

        let disp = svc
            .dispatch_camera_action("sat-1", "arm", None)
            .unwrap();
        assert_eq!(disp["queued"], true);
        assert!(svc.remove_node("sat-1"));
    }

    #[test]
    fn test_disk_free_bytes_nonzero() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(disk_free_bytes(tmp.path()) > 0);
    }
}
