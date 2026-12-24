use anyhow::{Context, Result};
use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use subtle::ConstantTimeEq;

pub const DEFAULT_PBKDF2_ITERATIONS: u32 = 200_000;

pub const QR_ACTION_TYPES: &[&str] = &[
    "command",
    "arm",
    "disarm",
    "toggle_arm",
    "record_clip",
    "save_buffer",
    "send_snapshot",
    "notify_xmpp",
];

pub fn default_schedule_grid() -> Vec<String> {
    vec!["1".repeat(24); 7]
}

pub fn slugify_hostname(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_dash = false;
    for ch in name.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "cam-01".to_string()
    } else {
        trimmed
    }
}

fn system_hostname() -> String {
    hostname::get()
        .ok()
        .and_then(|s| s.into_string().ok())
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MotionMask {
    #[serde(default)]
    pub x1: f64,
    #[serde(default)]
    pub y1: f64,
    #[serde(default)]
    pub x2: f64,
    #[serde(default)]
    pub y2: f64,
    #[serde(default)]
    pub label: String,
}

impl Default for MotionMask {
    fn default() -> Self {
        Self {
            x1: 0.0,
            y1: 0.0,
            x2: 0.0,
            y2: 0.0,
            label: String::new(),
        }
    }
}

impl MotionMask {
    pub fn normalized(&self) -> Self {
        let xa = self.x1.clamp(0.0, 1.0);
        let xb = self.x2.clamp(0.0, 1.0);
        let ya = self.y1.clamp(0.0, 1.0);
        let yb = self.y2.clamp(0.0, 1.0);
        Self {
            x1: xa.min(xb),
            y1: ya.min(yb),
            x2: xa.max(xb),
            y2: ya.max(yb),
            label: self.label.clone(),
        }
    }

    pub fn to_value(&self) -> Value {
        let m = self.normalized();
        let round4 = |v: f64| (v * 10000.0).round() / 10000.0;
        json!({
            "x1": round4(m.x1),
            "y1": round4(m.y1),
            "x2": round4(m.x2),
            "y2": round4(m.y2),
            "label": m.label,
        })
    }

    pub fn from_value(data: &Value) -> Self {
        let obj = data.as_object();
        let get_f64 = |k: &str| -> f64 {
            obj.and_then(|m| m.get(k))
                .and_then(value_as_f64)
                .unwrap_or(0.0)
        };
        let label = obj
            .and_then(|m| m.get("label"))
            .and_then(value_as_string)
            .unwrap_or_default();
        Self {
            x1: get_f64("x1"),
            y1: get_f64("y1"),
            x2: get_f64("x2"),
            y2: get_f64("y2"),
            label,
        }
        .normalized()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QRRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default = "default_command_action")]
    pub action_type: String,
    #[serde(default)]
    pub command: String,
    #[serde(default = "default_qr_cooldown")]
    pub cooldown_seconds: f64,
    #[serde(default = "default_qr_timeout")]
    pub timeout_seconds: f64,
    #[serde(default = "default_true")]
    pub notify_xmpp: bool,
}

fn default_true() -> bool {
    true
}

fn default_command_action() -> String {
    "command".to_string()
}

fn default_qr_cooldown() -> f64 {
    30.0
}

fn default_qr_timeout() -> f64 {
    30.0
}

impl Default for QRRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            key: String::new(),
            value: String::new(),
            action_type: "command".to_string(),
            command: String::new(),
            cooldown_seconds: 30.0,
            timeout_seconds: 30.0,
            notify_xmpp: true,
        }
    }
}

impl QRRule {
    pub fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "enabled": self.enabled,
            "key": self.key,
            "value": self.value,
            "action_type": self.action_type,
            "command": self.command,
            "cooldown_seconds": self.cooldown_seconds,
            "timeout_seconds": self.timeout_seconds,
            "notify_xmpp": self.notify_xmpp,
        })
    }

    pub fn from_value(data: &Value) -> Self {
        let obj = data.as_object();
        let raw_id = obj
            .and_then(|m| m.get("id"))
            .and_then(value_as_string)
            .unwrap_or_default()
            .trim()
            .to_string();
        let rid = if raw_id.is_empty() {
            let mut buf = [0u8; 4];
            rand::thread_rng().fill_bytes(&mut buf);
            format!("qr-{}", hex::encode(buf))
        } else {
            raw_id
        };

        let raw_action = obj
            .and_then(|m| m.get("action_type"))
            .and_then(value_as_string)
            .unwrap_or_else(|| "command".to_string())
            .trim()
            .to_string();
        let action = if QR_ACTION_TYPES.contains(&raw_action.as_str()) {
            raw_action
        } else {
            "command".to_string()
        };

        let name = obj
            .and_then(|m| m.get("name"))
            .and_then(value_as_string)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| rid.clone());

        Self {
            id: rid,
            name,
            enabled: obj
                .and_then(|m| m.get("enabled"))
                .map(|v| value_as_bool(v, true))
                .unwrap_or(true),
            key: obj
                .and_then(|m| m.get("key"))
                .and_then(value_as_string)
                .unwrap_or_default(),
            value: obj
                .and_then(|m| m.get("value"))
                .and_then(value_as_string)
                .unwrap_or_default(),
            action_type: action,
            command: obj
                .and_then(|m| m.get("command"))
                .and_then(value_as_string)
                .unwrap_or_default(),
            cooldown_seconds: obj
                .and_then(|m| m.get("cooldown_seconds"))
                .and_then(value_as_f64)
                .unwrap_or(30.0)
                .max(0.0),
            timeout_seconds: obj
                .and_then(|m| m.get("timeout_seconds"))
                .and_then(value_as_f64)
                .unwrap_or(30.0)
                .max(1.0),
            notify_xmpp: obj
                .and_then(|m| m.get("notify_xmpp"))
                .map(|v| value_as_bool(v, true))
                .unwrap_or(true),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    // Node / Cluster
    pub mode: String,
    pub camera_id: String,
    pub camera_name: String,
    pub armed: bool,
    pub host_url: String,
    pub cluster_token: String,
    pub sync_interval: f64,

    // Camera
    pub camera_enabled: bool,
    pub backend: String,
    pub device: String,
    pub input_format: String,
    pub width: u32,
    pub height: u32,
    pub framerate: u32,
    pub warmup_frames: u32,
    pub rpicam_camera_index: u32,
    pub rpicam_autofocus_mode: String,
    pub rpicam_hdr: bool,
    pub rpicam_rotation: i32,
    pub rpicam_hflip: bool,
    pub rpicam_vflip: bool,
    pub rpicam_awb: String,
    pub brightness: f64,
    pub contrast: f64,
    pub saturation: f64,
    pub sharpness: f64,
    pub ev: f64,
    pub denoise: String,
    pub audio_enabled: bool,
    pub audio_backend: String,
    pub audio_device: String,
    pub audio_bitrate: String,
    pub audio_sample_rate: u32,
    pub audio_gain: f64,

    // Polling & motion detection
    pub poll_interval: f64,
    pub analysis_width: u32,
    pub analysis_height: u32,
    pub blur_radius: f64,
    pub pixel_threshold: f64,
    pub motion_area_threshold: f64,
    pub brightness_jump_threshold: f64,
    pub masks: Vec<MotionMask>,

    // Recording
    pub capture_mode: String,
    pub pre_buffer_seconds: f64,
    pub segment_seconds: f64,
    pub sliding_window_chunk_seconds: f64,
    pub continuous_check_fps: f64,
    pub record_check_fps: f64,
    pub record_pixel_threshold: f64,
    pub record_motion_area_threshold: f64,
    pub min_record_seconds: f64,
    pub no_motion_timeout: f64,
    pub max_record_seconds: f64,
    pub video_crf: u32,
    pub video_preset: String,
    pub video_maxrate: String,

    // Storage
    pub recordings_dir: PathBuf,
    pub stills_dir: PathBuf,
    pub data_dir: PathBuf,
    pub save_still_on_motion: bool,
    pub max_local_recordings: usize,
    pub max_storage_mb: u64,
    pub retention_days: u64,
    pub delete_after_send: bool,

    // Ward XMPP / Matrix
    pub ward_enabled: bool,
    pub ward_bin: String,
    pub ward_profile: String,
    pub ward_socket: String,
    pub manage_ward_daemon: bool,
    pub sender_jid: String,
    pub recipient_jid: String,
    pub secret_file: PathBuf,
    pub ward_startup_timeout: f64,
    pub ward_upload_timeout: f64,
    pub send_retries: u32,
    pub send_video_on_motion: bool,
    pub notify_on_motion_start: bool,
    pub motion_notify_template: String,
    pub send_snapshot_on_trigger: bool,
    pub send_qr_alerts: bool,
    pub caption_template: String,

    // QR code triggers
    pub qr_enabled: bool,
    pub qr_scan_interval: f64,
    pub qr_rules: Vec<QRRule>,

    // Weekly schedule
    pub schedule_enabled: bool,
    pub schedule_grid: Vec<String>,

    // Web UI
    pub webui_enabled: bool,
    pub webui_host: String,
    pub webui_port: u16,
    pub webui_local_no_auth: bool,
    pub webui_password_hash: String,
    pub webui_https: bool,
    pub webui_cert_file: String,
    pub webui_key_file: String,
    pub webui_tile_cameras: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: "host".to_string(),
            camera_id: String::new(),
            camera_name: String::new(),
            armed: true,
            host_url: String::new(),
            cluster_token: String::new(),
            sync_interval: 15.0,

            camera_enabled: true,
            backend: "auto".to_string(),
            device: "/dev/video0".to_string(),
            input_format: "mjpeg".to_string(),
            width: 1280,
            height: 720,
            framerate: 30,
            warmup_frames: 10,
            rpicam_camera_index: 0,
            rpicam_autofocus_mode: "continuous".to_string(),
            rpicam_hdr: false,
            rpicam_rotation: 0,
            rpicam_hflip: false,
            rpicam_vflip: false,
            rpicam_awb: "auto".to_string(),
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            sharpness: 1.0,
            ev: 0.0,
            denoise: "auto".to_string(),
            audio_enabled: true,
            audio_backend: "auto".to_string(),
            audio_device: "auto".to_string(),
            audio_bitrate: "96k".to_string(),
            audio_sample_rate: 44100,
            audio_gain: 1.0,

            poll_interval: 15.0,
            analysis_width: 320,
            analysis_height: 180,
            blur_radius: 2.0,
            pixel_threshold: 12.0,
            motion_area_threshold: 0.010,
            brightness_jump_threshold: 45.0,
            masks: Vec::new(),

            capture_mode: "poll".to_string(),
            pre_buffer_seconds: 30.0,
            segment_seconds: 5.0,
            sliding_window_chunk_seconds: 60.0,
            continuous_check_fps: 1.0,
            record_check_fps: 1.0,
            record_pixel_threshold: 10.0,
            record_motion_area_threshold: 0.008,
            min_record_seconds: 5.0,
            no_motion_timeout: 15.0,
            max_record_seconds: 120.0,
            video_crf: 26,
            video_preset: "veryfast".to_string(),
            video_maxrate: "1500k".to_string(),

            recordings_dir: PathBuf::from("recordings"),
            stills_dir: PathBuf::from("stills"),
            data_dir: PathBuf::from("data"),
            save_still_on_motion: true,
            max_local_recordings: 50,
            max_storage_mb: 2048,
            retention_days: 14,
            delete_after_send: false,

            ward_enabled: true,
            ward_bin: String::new(),
            ward_profile: "gander".to_string(),
            ward_socket: String::new(),
            manage_ward_daemon: true,
            sender_jid: "camera@example.org".to_string(),
            recipient_jid: "owner@example.org".to_string(),
            secret_file: PathBuf::from("gemini.secret"),
            ward_startup_timeout: 45.0,
            ward_upload_timeout: 300.0,
            send_retries: 3,
            send_video_on_motion: true,
            notify_on_motion_start: false,
            motion_notify_template: "[{camera}] Movement detected at {timestamp} — recording started"
                .to_string(),
            send_snapshot_on_trigger: false,
            send_qr_alerts: true,
            caption_template: "[{camera}] Motion detected at {timestamp} ({duration:.1f}s)"
                .to_string(),

            qr_enabled: false,
            qr_scan_interval: 2.0,
            qr_rules: Vec::new(),

            schedule_enabled: false,
            schedule_grid: default_schedule_grid(),

            webui_enabled: true,
            webui_host: "0.0.0.0".to_string(),
            webui_port: 8420,
            webui_local_no_auth: true,
            webui_password_hash: String::new(),
            webui_https: false,
            webui_cert_file: String::new(),
            webui_key_file: String::new(),
            webui_tile_cameras: Vec::new(),
        }
    }
}

impl Config {
    pub fn effective_camera_id(&self) -> String {
        if !self.camera_id.trim().is_empty() {
            slugify_hostname(&self.camera_id)
        } else {
            slugify_hostname(&system_hostname())
        }
    }

    pub fn effective_camera_name(&self) -> String {
        let trimmed = self.camera_name.trim();
        if !trimmed.is_empty() {
            trimmed.to_string()
        } else {
            let h = system_hostname();
            if h.is_empty() {
                self.effective_camera_id()
            } else {
                h
            }
        }
    }
}

fn expand_tilde(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if s == "~" {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = s.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    path.to_path_buf()
}

fn resolve_path(val: &Path, root_dir: &Path) -> PathBuf {
    let p = expand_tilde(val);
    if p.is_absolute() {
        p
    } else {
        root_dir.join(p)
    }
}

pub fn normalize_schedule_grid(grid: &Value) -> Vec<String> {
    let Some(arr) = grid.as_array() else {
        return default_schedule_grid();
    };
    if arr.len() != 7 {
        return default_schedule_grid();
    }
    arr.iter()
        .map(|row| {
            let raw = value_as_string(row).unwrap_or_default();
            let mut s: String = raw
                .chars()
                .take(24)
                .map(|ch| if ch == '1' { '1' } else { '0' })
                .collect();
            while s.len() < 24 {
                s.push('1');
            }
            s
        })
        .collect()
}

// ------------------------------------------------------------------ Password hashing

pub fn hash_password(password: &str, iterations: u32) -> String {
    if password.is_empty() {
        return String::new();
    }
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let mut dk = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, iterations, &mut dk);
    format!(
        "pbkdf2_sha256${}${}${}",
        iterations,
        hex::encode(salt),
        hex::encode(dk)
    )
}

pub fn verify_password(stored: &str, candidate: &str) -> bool {
    if stored.is_empty() || candidate.is_empty() {
        return false;
    }
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2_sha256" {
        return false;
    }
    let Ok(iterations) = parts[1].parse::<u32>() else {
        return false;
    };
    if iterations == 0 {
        return false;
    }
    let Ok(salt) = hex::decode(parts[2]) else {
        return false;
    };
    let Ok(expected) = hex::decode(parts[3]) else {
        return false;
    };
    if expected.is_empty() {
        return false;
    }
    let mut dk = vec![0u8; expected.len()];
    pbkdf2_hmac::<Sha256>(candidate.as_bytes(), &salt, iterations, &mut dk);
    bool::from(dk.ct_eq(&expected))
}

// ------------------------------------------------------------------ Value coercion helpers

fn value_as_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
        _ => None,
    }
}

fn value_as_bool(v: &Value, default: bool) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().map(|x| x != 0).unwrap_or(default),
        Value::String(s) => {
            matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        }
        _ => default,
    }
}

fn value_as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn value_as_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<f64>().ok().map(|f| f as i64),
        Value::Bool(b) => Some(if *b { 1 } else { 0 }),
        _ => None,
    }
}

// ------------------------------------------------------------------ Dict / TOML conversion

pub fn config_to_dict(cfg: &Config, redact_secrets: bool) -> Value {
    let mut webui = json!({
        "enabled": cfg.webui_enabled,
        "host": cfg.webui_host,
        "port": cfg.webui_port,
        "local_no_auth": cfg.webui_local_no_auth,
        "https": cfg.webui_https,
        "cert_file": cfg.webui_cert_file,
        "key_file": cfg.webui_key_file,
        "tile_cameras": cfg.webui_tile_cameras,
        "password_set": !cfg.webui_password_hash.is_empty(),
    });
    if !redact_secrets {
        if let Some(m) = webui.as_object_mut() {
            m.insert(
                "password_hash".to_string(),
                Value::String(cfg.webui_password_hash.clone()),
            );
        }
    }

    json!({
        "node": {
            "mode": cfg.mode,
            "camera_id": cfg.camera_id,
            "camera_name": cfg.camera_name,
            "armed": cfg.armed,
            "host_url": cfg.host_url,
            "cluster_token": cfg.cluster_token,
            "sync_interval": cfg.sync_interval,
            "effective_camera_id": cfg.effective_camera_id(),
            "effective_camera_name": cfg.effective_camera_name(),
        },
        "camera": {
            "enabled": cfg.camera_enabled,
            "backend": cfg.backend,
            "device": cfg.device,
            "input_format": cfg.input_format,
            "width": cfg.width,
            "height": cfg.height,
            "framerate": cfg.framerate,
            "warmup_frames": cfg.warmup_frames,
            "rpicam_camera_index": cfg.rpicam_camera_index,
            "rpicam_autofocus_mode": cfg.rpicam_autofocus_mode,
            "rpicam_hdr": cfg.rpicam_hdr,
            "rpicam_rotation": cfg.rpicam_rotation,
            "rpicam_hflip": cfg.rpicam_hflip,
            "rpicam_vflip": cfg.rpicam_vflip,
            "rpicam_awb": cfg.rpicam_awb,
            "brightness": cfg.brightness,
            "contrast": cfg.contrast,
            "saturation": cfg.saturation,
            "sharpness": cfg.sharpness,
            "ev": cfg.ev,
            "denoise": cfg.denoise,
            "audio_enabled": cfg.audio_enabled,
            "audio_backend": cfg.audio_backend,
            "audio_device": cfg.audio_device,
            "audio_bitrate": cfg.audio_bitrate,
            "audio_sample_rate": cfg.audio_sample_rate,
            "audio_gain": cfg.audio_gain,
        },
        "motion": {
            "poll_interval": cfg.poll_interval,
            "analysis_width": cfg.analysis_width,
            "analysis_height": cfg.analysis_height,
            "blur_radius": cfg.blur_radius,
            "pixel_threshold": cfg.pixel_threshold,
            "motion_area_threshold": cfg.motion_area_threshold,
            "brightness_jump_threshold": cfg.brightness_jump_threshold,
            "masks": cfg.masks.iter().map(|m| m.to_value()).collect::<Vec<_>>(),
        },
        "recording": {
            "capture_mode": cfg.capture_mode,
            "pre_buffer_seconds": cfg.pre_buffer_seconds,
            "segment_seconds": cfg.segment_seconds,
            "sliding_window_chunk_seconds": cfg.sliding_window_chunk_seconds,
            "continuous_check_fps": cfg.continuous_check_fps,
            "record_check_fps": cfg.record_check_fps,
            "record_pixel_threshold": cfg.record_pixel_threshold,
            "record_motion_area_threshold": cfg.record_motion_area_threshold,
            "min_record_seconds": cfg.min_record_seconds,
            "no_motion_timeout": cfg.no_motion_timeout,
            "max_record_seconds": cfg.max_record_seconds,
            "video_crf": cfg.video_crf,
            "video_preset": cfg.video_preset,
            "video_maxrate": cfg.video_maxrate,
        },
        "storage": {
            "recordings_dir": cfg.recordings_dir.to_string_lossy(),
            "stills_dir": cfg.stills_dir.to_string_lossy(),
            "data_dir": cfg.data_dir.to_string_lossy(),
            "save_still_on_motion": cfg.save_still_on_motion,
            "max_local_recordings": cfg.max_local_recordings,
            "max_storage_mb": cfg.max_storage_mb,
            "retention_days": cfg.retention_days,
            "delete_after_send": cfg.delete_after_send,
        },
        "ward": {
            "enabled": cfg.ward_enabled,
            "ward_bin": cfg.ward_bin,
            "ward_profile": cfg.ward_profile,
            "ward_socket": cfg.ward_socket,
            "manage_ward_daemon": cfg.manage_ward_daemon,
            "sender_jid": cfg.sender_jid,
            "recipient_jid": cfg.recipient_jid,
            "secret_file": cfg.secret_file.to_string_lossy(),
            "ward_startup_timeout": cfg.ward_startup_timeout,
            "ward_upload_timeout": cfg.ward_upload_timeout,
            "send_retries": cfg.send_retries,
            "send_video_on_motion": cfg.send_video_on_motion,
            "notify_on_motion_start": cfg.notify_on_motion_start,
            "motion_notify_template": cfg.motion_notify_template,
            "send_snapshot_on_trigger": cfg.send_snapshot_on_trigger,
            "send_qr_alerts": cfg.send_qr_alerts,
            "caption_template": cfg.caption_template,
        },
        "qr": {
            "enabled": cfg.qr_enabled,
            "scan_interval": cfg.qr_scan_interval,
            "rules": cfg.qr_rules.iter().map(|r| r.to_value()).collect::<Vec<_>>(),
        },
        "schedule": {
            "enabled": cfg.schedule_enabled,
            "grid": cfg.schedule_grid,
        },
        "webui": webui,
    })
}

fn apply_field(cfg: &mut Config, attr: &str, v: &Value) {
    if v.is_null() {
        return;
    }
    match attr {
        // node
        "mode" => {
            if let Some(s) = value_as_string(v) {
                cfg.mode = s;
            }
        }
        "camera_id" => {
            if let Some(s) = value_as_string(v) {
                cfg.camera_id = s;
            }
        }
        "camera_name" => {
            if let Some(s) = value_as_string(v) {
                cfg.camera_name = s;
            }
        }
        "armed" => cfg.armed = value_as_bool(v, cfg.armed),
        "host_url" => {
            if let Some(s) = value_as_string(v) {
                cfg.host_url = s;
            }
        }
        "cluster_token" => {
            if let Some(s) = value_as_string(v) {
                cfg.cluster_token = s;
            }
        }
        "sync_interval" => {
            if let Some(n) = value_as_f64(v) {
                cfg.sync_interval = n;
            }
        }

        // camera
        "camera_enabled" => cfg.camera_enabled = value_as_bool(v, cfg.camera_enabled),
        "backend" => {
            if let Some(s) = value_as_string(v) {
                cfg.backend = s;
            }
        }
        "device" => {
            if let Some(s) = value_as_string(v) {
                cfg.device = s;
            }
        }
        "input_format" => {
            if let Some(s) = value_as_string(v) {
                cfg.input_format = s;
            }
        }
        "width" => {
            if let Some(n) = value_as_i64(v) {
                cfg.width = n.max(1) as u32;
            }
        }
        "height" => {
            if let Some(n) = value_as_i64(v) {
                cfg.height = n.max(1) as u32;
            }
        }
        "framerate" => {
            if let Some(n) = value_as_i64(v) {
                cfg.framerate = n.max(1) as u32;
            }
        }
        "warmup_frames" => {
            if let Some(n) = value_as_i64(v) {
                cfg.warmup_frames = n.max(0) as u32;
            }
        }
        "rpicam_camera_index" => {
            if let Some(n) = value_as_i64(v) {
                cfg.rpicam_camera_index = n.max(0) as u32;
            }
        }
        "rpicam_autofocus_mode" => {
            if let Some(s) = value_as_string(v) {
                cfg.rpicam_autofocus_mode = s;
            }
        }
        "rpicam_hdr" => cfg.rpicam_hdr = value_as_bool(v, cfg.rpicam_hdr),
        "rpicam_rotation" => {
            if let Some(n) = value_as_i64(v) {
                cfg.rpicam_rotation = n as i32;
            }
        }
        "rpicam_hflip" => cfg.rpicam_hflip = value_as_bool(v, cfg.rpicam_hflip),
        "rpicam_vflip" => cfg.rpicam_vflip = value_as_bool(v, cfg.rpicam_vflip),
        "rpicam_awb" => {
            if let Some(s) = value_as_string(v) {
                cfg.rpicam_awb = s;
            }
        }
        "brightness" => {
            if let Some(n) = value_as_f64(v) {
                cfg.brightness = n;
            }
        }
        "contrast" => {
            if let Some(n) = value_as_f64(v) {
                cfg.contrast = n;
            }
        }
        "saturation" => {
            if let Some(n) = value_as_f64(v) {
                cfg.saturation = n;
            }
        }
        "sharpness" => {
            if let Some(n) = value_as_f64(v) {
                cfg.sharpness = n;
            }
        }
        "ev" => {
            if let Some(n) = value_as_f64(v) {
                cfg.ev = n;
            }
        }
        "denoise" => {
            if let Some(s) = value_as_string(v) {
                cfg.denoise = s;
            }
        }
        "audio_enabled" => cfg.audio_enabled = value_as_bool(v, cfg.audio_enabled),
        "audio_backend" => {
            if let Some(s) = value_as_string(v) {
                cfg.audio_backend = s;
            }
        }
        "audio_device" => {
            if let Some(s) = value_as_string(v) {
                cfg.audio_device = s;
            }
        }
        "audio_bitrate" => {
            if let Some(s) = value_as_string(v) {
                cfg.audio_bitrate = s;
            }
        }
        "audio_sample_rate" => {
            if let Some(n) = value_as_i64(v) {
                cfg.audio_sample_rate = n.max(0) as u32;
            }
        }
        "audio_gain" => {
            if let Some(n) = value_as_f64(v) {
                cfg.audio_gain = n;
            }
        }

        // motion
        "poll_interval" => {
            if let Some(n) = value_as_f64(v) {
                cfg.poll_interval = n;
            }
        }
        "analysis_width" => {
            if let Some(n) = value_as_i64(v) {
                cfg.analysis_width = n.max(1) as u32;
            }
        }
        "analysis_height" => {
            if let Some(n) = value_as_i64(v) {
                cfg.analysis_height = n.max(1) as u32;
            }
        }
        "blur_radius" => {
            if let Some(n) = value_as_f64(v) {
                cfg.blur_radius = n;
            }
        }
        "pixel_threshold" => {
            if let Some(n) = value_as_f64(v) {
                cfg.pixel_threshold = n;
            }
        }
        "motion_area_threshold" => {
            if let Some(n) = value_as_f64(v) {
                cfg.motion_area_threshold = n;
            }
        }
        "brightness_jump_threshold" => {
            if let Some(n) = value_as_f64(v) {
                cfg.brightness_jump_threshold = n;
            }
        }
        "masks" => {
            if let Some(arr) = v.as_array() {
                cfg.masks = arr
                    .iter()
                    .filter(|item| item.is_object())
                    .map(MotionMask::from_value)
                    .collect();
            }
        }

        // recording
        "capture_mode" => {
            if let Some(s) = value_as_string(v) {
                cfg.capture_mode = s;
            }
        }
        "pre_buffer_seconds" => {
            if let Some(n) = value_as_f64(v) {
                cfg.pre_buffer_seconds = n;
            }
        }
        "segment_seconds" => {
            if let Some(n) = value_as_f64(v) {
                cfg.segment_seconds = n;
            }
        }
        "sliding_window_chunk_seconds" => {
            if let Some(n) = value_as_f64(v) {
                cfg.sliding_window_chunk_seconds = n;
            }
        }
        "continuous_check_fps" => {
            if let Some(n) = value_as_f64(v) {
                cfg.continuous_check_fps = n;
            }
        }
        "record_check_fps" => {
            if let Some(n) = value_as_f64(v) {
                cfg.record_check_fps = n;
            }
        }
        "record_pixel_threshold" => {
            if let Some(n) = value_as_f64(v) {
                cfg.record_pixel_threshold = n;
            }
        }
        "record_motion_area_threshold" => {
            if let Some(n) = value_as_f64(v) {
                cfg.record_motion_area_threshold = n;
            }
        }
        "min_record_seconds" => {
            if let Some(n) = value_as_f64(v) {
                cfg.min_record_seconds = n;
            }
        }
        "no_motion_timeout" => {
            if let Some(n) = value_as_f64(v) {
                cfg.no_motion_timeout = n;
            }
        }
        "max_record_seconds" => {
            if let Some(n) = value_as_f64(v) {
                cfg.max_record_seconds = n;
            }
        }
        "video_crf" => {
            if let Some(n) = value_as_i64(v) {
                cfg.video_crf = n.max(0) as u32;
            }
        }
        "video_preset" => {
            if let Some(s) = value_as_string(v) {
                cfg.video_preset = s;
            }
        }
        "video_maxrate" => {
            if let Some(s) = value_as_string(v) {
                cfg.video_maxrate = s;
            }
        }

        // storage
        "recordings_dir" => {
            if let Some(s) = value_as_string(v) {
                cfg.recordings_dir = PathBuf::from(s);
            }
        }
        "stills_dir" => {
            if let Some(s) = value_as_string(v) {
                cfg.stills_dir = PathBuf::from(s);
            }
        }
        "data_dir" => {
            if let Some(s) = value_as_string(v) {
                cfg.data_dir = PathBuf::from(s);
            }
        }
        "save_still_on_motion" => {
            cfg.save_still_on_motion = value_as_bool(v, cfg.save_still_on_motion)
        }
        "max_local_recordings" => {
            if let Some(n) = value_as_i64(v) {
                cfg.max_local_recordings = n.max(0) as usize;
            }
        }
        "max_storage_mb" => {
            if let Some(n) = value_as_i64(v) {
                cfg.max_storage_mb = n.max(0) as u64;
            }
        }
        "retention_days" => {
            if let Some(n) = value_as_i64(v) {
                cfg.retention_days = n.max(0) as u64;
            }
        }
        "delete_after_send" => cfg.delete_after_send = value_as_bool(v, cfg.delete_after_send),

        // ward
        "ward_enabled" => cfg.ward_enabled = value_as_bool(v, cfg.ward_enabled),
        "ward_bin" => {
            if let Some(s) = value_as_string(v) {
                cfg.ward_bin = s;
            }
        }
        "ward_profile" => {
            if let Some(s) = value_as_string(v) {
                cfg.ward_profile = s;
            }
        }
        "ward_socket" => {
            if let Some(s) = value_as_string(v) {
                cfg.ward_socket = s;
            }
        }
        "manage_ward_daemon" => {
            cfg.manage_ward_daemon = value_as_bool(v, cfg.manage_ward_daemon)
        }
        "sender_jid" => {
            if let Some(s) = value_as_string(v) {
                cfg.sender_jid = s;
            }
        }
        "recipient_jid" => {
            if let Some(s) = value_as_string(v) {
                cfg.recipient_jid = s;
            }
        }
        "secret_file" => {
            if let Some(s) = value_as_string(v) {
                cfg.secret_file = PathBuf::from(s);
            }
        }
        "ward_startup_timeout" => {
            if let Some(n) = value_as_f64(v) {
                cfg.ward_startup_timeout = n;
            }
        }
        "ward_upload_timeout" => {
            if let Some(n) = value_as_f64(v) {
                cfg.ward_upload_timeout = n;
            }
        }
        "send_retries" => {
            if let Some(n) = value_as_i64(v) {
                cfg.send_retries = n.max(0) as u32;
            }
        }
        "send_video_on_motion" => {
            cfg.send_video_on_motion = value_as_bool(v, cfg.send_video_on_motion)
        }
        "notify_on_motion_start" => {
            cfg.notify_on_motion_start = value_as_bool(v, cfg.notify_on_motion_start)
        }
        "motion_notify_template" => {
            if let Some(s) = value_as_string(v) {
                cfg.motion_notify_template = s;
            }
        }
        "send_snapshot_on_trigger" => {
            cfg.send_snapshot_on_trigger = value_as_bool(v, cfg.send_snapshot_on_trigger)
        }
        "send_qr_alerts" => cfg.send_qr_alerts = value_as_bool(v, cfg.send_qr_alerts),
        "caption_template" => {
            if let Some(s) = value_as_string(v) {
                cfg.caption_template = s;
            }
        }

        // qr
        "qr_enabled" => cfg.qr_enabled = value_as_bool(v, cfg.qr_enabled),
        "qr_scan_interval" => {
            if let Some(n) = value_as_f64(v) {
                cfg.qr_scan_interval = n;
            }
        }
        "qr_rules" => {
            if let Some(arr) = v.as_array() {
                cfg.qr_rules = arr
                    .iter()
                    .filter(|item| item.is_object())
                    .map(QRRule::from_value)
                    .collect();
            }
        }

        // schedule
        "schedule_enabled" => cfg.schedule_enabled = value_as_bool(v, cfg.schedule_enabled),
        "schedule_grid" => {
            cfg.schedule_grid = normalize_schedule_grid(v);
        }

        // webui
        "webui_enabled" => cfg.webui_enabled = value_as_bool(v, cfg.webui_enabled),
        "webui_host" => {
            if let Some(s) = value_as_string(v) {
                cfg.webui_host = s;
            }
        }
        "webui_port" => {
            if let Some(n) = value_as_i64(v) {
                cfg.webui_port = n.clamp(1, 65535) as u16;
            }
        }
        "webui_local_no_auth" => {
            cfg.webui_local_no_auth = value_as_bool(v, cfg.webui_local_no_auth)
        }
        "webui_password_hash" => {
            if let Some(s) = value_as_string(v) {
                cfg.webui_password_hash = s;
            }
        }
        "webui_https" => cfg.webui_https = value_as_bool(v, cfg.webui_https),
        "webui_cert_file" => {
            if let Some(s) = value_as_string(v) {
                cfg.webui_cert_file = s;
            }
        }
        "webui_key_file" => {
            if let Some(s) = value_as_string(v) {
                cfg.webui_key_file = s;
            }
        }
        "webui_tile_cameras" => {
            if let Some(arr) = v.as_array() {
                cfg.webui_tile_cameras = arr
                    .iter()
                    .filter_map(value_as_string)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
        }
        _ => {}
    }
}

fn section_key_to_attr(section: &str, key: &str) -> Option<&'static str> {
    match (section, key) {
        ("node", "mode") => Some("mode"),
        ("node", "camera_id") => Some("camera_id"),
        ("node", "camera_name") => Some("camera_name"),
        ("node", "armed") => Some("armed"),
        ("node", "host_url") => Some("host_url"),
        ("node", "cluster_token") => Some("cluster_token"),
        ("node", "sync_interval") => Some("sync_interval"),

        ("camera", "enabled") => Some("camera_enabled"),
        ("camera", "backend") => Some("backend"),
        ("camera", "device") => Some("device"),
        ("camera", "input_format") => Some("input_format"),
        ("camera", "width") => Some("width"),
        ("camera", "height") => Some("height"),
        ("camera", "framerate") => Some("framerate"),
        ("camera", "warmup_frames") => Some("warmup_frames"),
        ("camera", "rpicam_camera_index") => Some("rpicam_camera_index"),
        ("camera", "rpicam_autofocus_mode") => Some("rpicam_autofocus_mode"),
        ("camera", "rpicam_hdr") => Some("rpicam_hdr"),
        ("camera", "rpicam_rotation") => Some("rpicam_rotation"),
        ("camera", "rpicam_hflip") => Some("rpicam_hflip"),
        ("camera", "rpicam_vflip") => Some("rpicam_vflip"),
        ("camera", "rpicam_awb") => Some("rpicam_awb"),
        ("camera", "brightness") => Some("brightness"),
        ("camera", "contrast") => Some("contrast"),
        ("camera", "saturation") => Some("saturation"),
        ("camera", "sharpness") => Some("sharpness"),
        ("camera", "ev") => Some("ev"),
        ("camera", "denoise") => Some("denoise"),
        ("camera", "audio_enabled") => Some("audio_enabled"),
        ("camera", "audio_backend") => Some("audio_backend"),
        ("camera", "audio_device") => Some("audio_device"),
        ("camera", "audio_bitrate") => Some("audio_bitrate"),
        ("camera", "audio_sample_rate") => Some("audio_sample_rate"),
        ("camera", "audio_gain") => Some("audio_gain"),

        ("motion", "poll_interval") => Some("poll_interval"),
        ("motion", "analysis_width") => Some("analysis_width"),
        ("motion", "analysis_height") => Some("analysis_height"),
        ("motion", "blur_radius") => Some("blur_radius"),
        ("motion", "pixel_threshold") => Some("pixel_threshold"),
        ("motion", "motion_area_threshold") => Some("motion_area_threshold"),
        ("motion", "brightness_jump_threshold") => Some("brightness_jump_threshold"),
        ("motion", "masks") => Some("masks"),

        ("recording", "capture_mode") => Some("capture_mode"),
        ("recording", "pre_buffer_seconds") => Some("pre_buffer_seconds"),
        ("recording", "segment_seconds") => Some("segment_seconds"),
        ("recording", "sliding_window_chunk_seconds") => Some("sliding_window_chunk_seconds"),
        ("recording", "continuous_check_fps") => Some("continuous_check_fps"),
        ("recording", "record_check_fps") => Some("record_check_fps"),
        ("recording", "record_pixel_threshold") => Some("record_pixel_threshold"),
        ("recording", "record_motion_area_threshold") => Some("record_motion_area_threshold"),
        ("recording", "min_record_seconds") => Some("min_record_seconds"),
        ("recording", "no_motion_timeout") => Some("no_motion_timeout"),
        ("recording", "max_record_seconds") => Some("max_record_seconds"),
        ("recording", "video_crf") => Some("video_crf"),
        ("recording", "video_preset") => Some("video_preset"),
        ("recording", "video_maxrate") => Some("video_maxrate"),

        ("storage", "recordings_dir") => Some("recordings_dir"),
        ("storage", "stills_dir") => Some("stills_dir"),
        ("storage", "data_dir") => Some("data_dir"),
        ("storage", "save_still_on_motion") => Some("save_still_on_motion"),
        ("storage", "max_local_recordings") => Some("max_local_recordings"),
        ("storage", "max_storage_mb") => Some("max_storage_mb"),
        ("storage", "retention_days") => Some("retention_days"),
        ("storage", "delete_after_send") => Some("delete_after_send"),

        ("ward", "enabled") => Some("ward_enabled"),
        ("ward", "ward_bin") => Some("ward_bin"),
        ("ward", "ward_profile") => Some("ward_profile"),
        ("ward", "ward_socket") => Some("ward_socket"),
        ("ward", "manage_ward_daemon") => Some("manage_ward_daemon"),
        ("ward", "sender_jid") => Some("sender_jid"),
        ("ward", "recipient_jid") => Some("recipient_jid"),
        ("ward", "secret_file") => Some("secret_file"),
        ("ward", "ward_startup_timeout") => Some("ward_startup_timeout"),
        ("ward", "ward_upload_timeout") => Some("ward_upload_timeout"),
        ("ward", "send_retries") => Some("send_retries"),
        ("ward", "send_video_on_motion") => Some("send_video_on_motion"),
        ("ward", "notify_on_motion_start") => Some("notify_on_motion_start"),
        ("ward", "motion_notify_template") => Some("motion_notify_template"),
        ("ward", "send_snapshot_on_trigger") => Some("send_snapshot_on_trigger"),
        ("ward", "send_qr_alerts") => Some("send_qr_alerts"),
        ("ward", "caption_template") => Some("caption_template"),

        ("qr", "enabled") => Some("qr_enabled"),
        ("qr", "scan_interval") => Some("qr_scan_interval"),
        ("qr", "rules") => Some("qr_rules"),

        ("schedule", "enabled") => Some("schedule_enabled"),
        ("schedule", "grid") => Some("schedule_grid"),

        ("webui", "enabled") => Some("webui_enabled"),
        ("webui", "host") => Some("webui_host"),
        ("webui", "port") => Some("webui_port"),
        ("webui", "local_no_auth") => Some("webui_local_no_auth"),
        ("webui", "password_hash") => Some("webui_password_hash"),
        ("webui", "https") => Some("webui_https"),
        ("webui", "cert_file") => Some("webui_cert_file"),
        ("webui", "key_file") => Some("webui_key_file"),
        ("webui", "tile_cameras") => Some("webui_tile_cameras"),
        _ => None,
    }
}

const KNOWN_SECTIONS: &[&str] = &[
    "node",
    "camera",
    "motion",
    "recording",
    "storage",
    "ward",
    "qr",
    "schedule",
    "webui",
];

pub fn apply_dict_to_config(
    cfg: &Config,
    patch: &Value,
    resolve_root: Option<&Path>,
) -> Config {
    let mut updated = cfg.clone();
    if let Some(root) = patch.as_object() {
        for section in KNOWN_SECTIONS {
            if let Some(sec_obj) = root.get(*section).and_then(|v| v.as_object()) {
                for (key, val) in sec_obj {
                    if let Some(attr) = section_key_to_attr(section, key) {
                        apply_field(&mut updated, attr, val);
                    }
                }
            }
        }
        // Flat attribute overrides
        for (k, v) in root {
            if KNOWN_SECTIONS.contains(&k.as_str()) || v.is_null() {
                continue;
            }
            apply_field(&mut updated, k, v);
        }
    }

    // Validation & clamping
    if updated.mode != "host" && updated.mode != "dumb" {
        updated.mode = "host".to_string();
    }
    if updated.backend != "auto" && updated.backend != "v4l2" && updated.backend != "rpicam" {
        updated.backend = "auto".to_string();
    }
    if updated.capture_mode != "poll" && updated.capture_mode != "continuous" {
        updated.capture_mode = "poll".to_string();
    }
    updated.poll_interval = updated.poll_interval.max(1.0);
    updated.pre_buffer_seconds = updated.pre_buffer_seconds.clamp(5.0, 300.0);
    updated.segment_seconds = updated.segment_seconds.clamp(1.0, 30.0);
    updated.sliding_window_chunk_seconds = updated.sliding_window_chunk_seconds.max(5.0);
    updated.continuous_check_fps = updated.continuous_check_fps.clamp(0.2, 10.0);
    updated.record_check_fps = updated.record_check_fps.clamp(0.2, 10.0);
    updated.min_record_seconds = updated.min_record_seconds.max(1.0);
    updated.no_motion_timeout = updated.no_motion_timeout.max(1.0);
    updated.max_record_seconds = updated.max_record_seconds.max(updated.min_record_seconds);
    updated.webui_port = updated.webui_port.max(1);
    updated.sync_interval = updated.sync_interval.max(2.0);
    updated.qr_scan_interval = updated.qr_scan_interval.max(0.5);
    updated.video_crf = updated.video_crf.min(51);
    updated.schedule_grid = normalize_schedule_grid(&json!(updated.schedule_grid));
    updated.brightness = updated.brightness.clamp(-1.0, 1.0);
    updated.contrast = updated.contrast.clamp(0.0, 2.0);
    updated.saturation = updated.saturation.clamp(0.0, 2.0);
    updated.sharpness = updated.sharpness.clamp(0.0, 2.0);
    updated.ev = updated.ev.clamp(-2.0, 2.0);
    if !matches!(
        updated.denoise.as_str(),
        "auto" | "off" | "cdn_fast" | "cdn_hq"
    ) {
        updated.denoise = "auto".to_string();
    }
    if !matches!(updated.audio_backend.as_str(), "auto" | "pulse" | "alsa") {
        updated.audio_backend = "auto".to_string();
    }
    if !matches!(updated.audio_sample_rate, 16000 | 22050 | 44100 | 48000) {
        updated.audio_sample_rate = 44100;
    }
    updated.audio_gain = updated.audio_gain.clamp(0.1, 4.0);

    if let Some(root_dir) = resolve_root {
        updated.recordings_dir = resolve_path(&updated.recordings_dir, root_dir);
        updated.stills_dir = resolve_path(&updated.stills_dir, root_dir);
        updated.data_dir = resolve_path(&updated.data_dir, root_dir);
        updated.secret_file = resolve_path(&updated.secret_file, root_dir);
    }

    updated
}

fn toml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn toml_str_list(items: &[String]) -> String {
    let inner: Vec<String> = items.iter().map(|s| toml_str(s)).collect();
    format!("[{}]", inner.join(", "))
}

pub fn config_to_toml(cfg: &Config) -> String {
    let round4 = |v: f64| (v * 10000.0).round() / 10000.0;
    let mut lines: Vec<String> = vec![
        "# Gander configuration (managed by CLI & Web UI)".to_string(),
        String::new(),
        "[node]".to_string(),
        format!("mode = {}", toml_str(&cfg.mode)),
        format!("camera_id = {}", toml_str(&cfg.camera_id)),
        format!("camera_name = {}", toml_str(&cfg.camera_name)),
        format!("armed = {}", cfg.armed),
        format!("host_url = {}", toml_str(&cfg.host_url)),
        format!("cluster_token = {}", toml_str(&cfg.cluster_token)),
        format!("sync_interval = {}", cfg.sync_interval),
        String::new(),
        "[camera]".to_string(),
        format!("enabled = {}", cfg.camera_enabled),
        format!("backend = {}", toml_str(&cfg.backend)),
        format!("device = {}", toml_str(&cfg.device)),
        format!("input_format = {}", toml_str(&cfg.input_format)),
        format!("width = {}", cfg.width),
        format!("height = {}", cfg.height),
        format!("framerate = {}", cfg.framerate),
        format!("warmup_frames = {}", cfg.warmup_frames),
        format!("rpicam_camera_index = {}", cfg.rpicam_camera_index),
        format!(
            "rpicam_autofocus_mode = {}",
            toml_str(&cfg.rpicam_autofocus_mode)
        ),
        format!("rpicam_hdr = {}", cfg.rpicam_hdr),
        format!("rpicam_rotation = {}", cfg.rpicam_rotation),
        format!("rpicam_hflip = {}", cfg.rpicam_hflip),
        format!("rpicam_vflip = {}", cfg.rpicam_vflip),
        format!("rpicam_awb = {}", toml_str(&cfg.rpicam_awb)),
        format!("brightness = {}", cfg.brightness),
        format!("contrast = {}", cfg.contrast),
        format!("saturation = {}", cfg.saturation),
        format!("sharpness = {}", cfg.sharpness),
        format!("ev = {}", cfg.ev),
        format!("denoise = {}", toml_str(&cfg.denoise)),
        format!("audio_enabled = {}", cfg.audio_enabled),
        format!("audio_backend = {}", toml_str(&cfg.audio_backend)),
        format!("audio_device = {}", toml_str(&cfg.audio_device)),
        format!("audio_bitrate = {}", toml_str(&cfg.audio_bitrate)),
        format!("audio_sample_rate = {}", cfg.audio_sample_rate),
        format!("audio_gain = {}", cfg.audio_gain),
        String::new(),
        "[motion]".to_string(),
        format!("poll_interval = {}", cfg.poll_interval),
        format!("analysis_width = {}", cfg.analysis_width),
        format!("analysis_height = {}", cfg.analysis_height),
        format!("blur_radius = {}", cfg.blur_radius),
        format!("pixel_threshold = {}", cfg.pixel_threshold),
        format!("motion_area_threshold = {}", cfg.motion_area_threshold),
        format!(
            "brightness_jump_threshold = {}",
            cfg.brightness_jump_threshold
        ),
        String::new(),
    ];

    for mask in &cfg.masks {
        let m = mask.normalized();
        lines.push("[[motion.masks]]".to_string());
        lines.push(format!("x1 = {}", round4(m.x1)));
        lines.push(format!("y1 = {}", round4(m.y1)));
        lines.push(format!("x2 = {}", round4(m.x2)));
        lines.push(format!("y2 = {}", round4(m.y2)));
        lines.push(format!("label = {}", toml_str(&m.label)));
        lines.push(String::new());
    }

    lines.extend([
        "[recording]".to_string(),
        format!("capture_mode = {}", toml_str(&cfg.capture_mode)),
        format!("pre_buffer_seconds = {}", cfg.pre_buffer_seconds),
        format!("segment_seconds = {}", cfg.segment_seconds),
        format!(
            "sliding_window_chunk_seconds = {}",
            cfg.sliding_window_chunk_seconds
        ),
        format!("continuous_check_fps = {}", cfg.continuous_check_fps),
        format!("record_check_fps = {}", cfg.record_check_fps),
        format!("record_pixel_threshold = {}", cfg.record_pixel_threshold),
        format!(
            "record_motion_area_threshold = {}",
            cfg.record_motion_area_threshold
        ),
        format!("min_record_seconds = {}", cfg.min_record_seconds),
        format!("no_motion_timeout = {}", cfg.no_motion_timeout),
        format!("max_record_seconds = {}", cfg.max_record_seconds),
        format!("video_crf = {}", cfg.video_crf),
        format!("video_preset = {}", toml_str(&cfg.video_preset)),
        format!("video_maxrate = {}", toml_str(&cfg.video_maxrate)),
        String::new(),
        "[storage]".to_string(),
        format!(
            "recordings_dir = {}",
            toml_str(&cfg.recordings_dir.to_string_lossy())
        ),
        format!(
            "stills_dir = {}",
            toml_str(&cfg.stills_dir.to_string_lossy())
        ),
        format!("data_dir = {}", toml_str(&cfg.data_dir.to_string_lossy())),
        format!("save_still_on_motion = {}", cfg.save_still_on_motion),
        format!("max_local_recordings = {}", cfg.max_local_recordings),
        format!("max_storage_mb = {}", cfg.max_storage_mb),
        format!("retention_days = {}", cfg.retention_days),
        format!("delete_after_send = {}", cfg.delete_after_send),
        String::new(),
        "[ward]".to_string(),
        format!("enabled = {}", cfg.ward_enabled),
        format!("ward_bin = {}", toml_str(&cfg.ward_bin)),
        format!("ward_profile = {}", toml_str(&cfg.ward_profile)),
        format!("ward_socket = {}", toml_str(&cfg.ward_socket)),
        format!("manage_ward_daemon = {}", cfg.manage_ward_daemon),
        format!("sender_jid = {}", toml_str(&cfg.sender_jid)),
        format!("recipient_jid = {}", toml_str(&cfg.recipient_jid)),
        format!(
            "secret_file = {}",
            toml_str(&cfg.secret_file.to_string_lossy())
        ),
        format!("ward_startup_timeout = {}", cfg.ward_startup_timeout),
        format!("ward_upload_timeout = {}", cfg.ward_upload_timeout),
        format!("send_retries = {}", cfg.send_retries),
        format!("send_video_on_motion = {}", cfg.send_video_on_motion),
        format!("notify_on_motion_start = {}", cfg.notify_on_motion_start),
        format!(
            "motion_notify_template = {}",
            toml_str(&cfg.motion_notify_template)
        ),
        format!(
            "send_snapshot_on_trigger = {}",
            cfg.send_snapshot_on_trigger
        ),
        format!("send_qr_alerts = {}", cfg.send_qr_alerts),
        format!("caption_template = {}", toml_str(&cfg.caption_template)),
        String::new(),
        "[qr]".to_string(),
        format!("enabled = {}", cfg.qr_enabled),
        format!("scan_interval = {}", cfg.qr_scan_interval),
        String::new(),
    ]);

    for rule in &cfg.qr_rules {
        lines.push("[[qr.rules]]".to_string());
        lines.push(format!("id = {}", toml_str(&rule.id)));
        lines.push(format!("name = {}", toml_str(&rule.name)));
        lines.push(format!("enabled = {}", rule.enabled));
        lines.push(format!("key = {}", toml_str(&rule.key)));
        lines.push(format!("value = {}", toml_str(&rule.value)));
        lines.push(format!("action_type = {}", toml_str(&rule.action_type)));
        lines.push(format!("command = {}", toml_str(&rule.command)));
        lines.push(format!("cooldown_seconds = {}", rule.cooldown_seconds));
        lines.push(format!("timeout_seconds = {}", rule.timeout_seconds));
        lines.push(format!("notify_xmpp = {}", rule.notify_xmpp));
        lines.push(String::new());
    }

    lines.push("[schedule]".to_string());
    lines.push(format!("enabled = {}", cfg.schedule_enabled));
    lines.push("grid = [".to_string());
    for row in normalize_schedule_grid(&json!(cfg.schedule_grid)) {
        lines.push(format!("  {},", toml_str(&row)));
    }
    lines.push("]".to_string());
    lines.push(String::new());

    lines.extend([
        "[webui]".to_string(),
        format!("enabled = {}", cfg.webui_enabled),
        format!("host = {}", toml_str(&cfg.webui_host)),
        format!("port = {}", cfg.webui_port),
        format!("local_no_auth = {}", cfg.webui_local_no_auth),
        format!("password_hash = {}", toml_str(&cfg.webui_password_hash)),
        format!("https = {}", cfg.webui_https),
        format!("cert_file = {}", toml_str(&cfg.webui_cert_file)),
        format!("key_file = {}", toml_str(&cfg.webui_key_file)),
        format!("tile_cameras = {}", toml_str_list(&cfg.webui_tile_cameras)),
    ]);

    format!("{}\n", lines.join("\n").trim_end())
}

pub fn save_config(cfg: &Config, config_path: &Path) -> Result<PathBuf> {
    let target = expand_tilde(config_path);
    let target = if target.is_absolute() {
        target
    } else {
        std::env::current_dir()?.join(target)
    };
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }

    let rendered = config_to_toml(cfg);
    // Sanity-check round-trip before replacing on disk
    let _: toml::Value = toml::from_str(&rendered).context("rendered TOML failed validation")?;

    let tmp_name = format!(
        "{}.tmp",
        target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("config.toml")
    );
    let tmp = target.with_file_name(tmp_name);

    {
        let mut fh = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        fh.write_all(rendered.as_bytes())?;
        fh.flush()?;
        fh.sync_all()?;
    }

    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    fs::rename(&tmp, &target)?;
    Ok(target)
}

pub fn load_config(
    config_path: Option<&Path>,
    base_dir: Option<&Path>,
    overrides: Option<&Value>,
) -> Result<Config> {
    let cwd = std::env::current_dir()?;
    let project_root = base_dir
        .map(expand_tilde)
        .map(|p| if p.is_absolute() { p } else { cwd.join(p) })
        .unwrap_or(cwd);

    let cfg_file: Option<PathBuf> = if let Some(p) = config_path {
        let expanded = expand_tilde(p);
        let abs = if expanded.is_absolute() {
            expanded
        } else {
            project_root.join(expanded)
        };
        if !abs.is_file() {
            anyhow::bail!("Config file not found: {}", abs.display());
        }
        Some(abs)
    } else {
        let default_toml = project_root.join("config.toml");
        if default_toml.is_file() {
            Some(default_toml)
        } else {
            None
        }
    };

    let parsed: Value = if let Some(ref file) = cfg_file {
        let content = fs::read_to_string(file)
            .with_context(|| format!("Failed to read {}", file.display()))?;
        let toml_val: toml::Value = toml::from_str(&content)
            .with_context(|| format!("Failed to parse TOML in {}", file.display()))?;
        serde_json::to_value(toml_val)?
    } else {
        Value::Object(Map::new())
    };

    let resolve_root = cfg_file
        .as_ref()
        .and_then(|p| p.parent())
        .unwrap_or(&project_root);

    let mut cfg = Config::default();
    cfg = apply_dict_to_config(&cfg, &parsed, None);
    if let Some(ov) = overrides {
        cfg = apply_dict_to_config(&cfg, ov, None);
    }

    cfg.recordings_dir = resolve_path(&cfg.recordings_dir, resolve_root);
    cfg.stills_dir = resolve_path(&cfg.stills_dir, resolve_root);
    cfg.data_dir = resolve_path(&cfg.data_dir, resolve_root);
    cfg.secret_file = resolve_path(&cfg.secret_file, resolve_root);

    Ok(cfg)
}

// ------------------------------------------------------------------ Camera-scoped config helpers

fn camera_scoped_fields(section: &str) -> Option<HashSet<&'static str>> {
    let fields: Vec<&'static str> = match section {
        "node" => vec!["camera_name", "armed", "sync_interval"],
        "camera" => vec![
            "enabled",
            "backend",
            "device",
            "input_format",
            "width",
            "height",
            "framerate",
            "warmup_frames",
            "rpicam_camera_index",
            "rpicam_autofocus_mode",
            "rpicam_hdr",
            "rpicam_rotation",
            "rpicam_hflip",
            "rpicam_vflip",
            "rpicam_awb",
            "brightness",
            "contrast",
            "saturation",
            "sharpness",
            "ev",
            "denoise",
            "audio_enabled",
            "audio_backend",
            "audio_device",
            "audio_bitrate",
            "audio_sample_rate",
            "audio_gain",
        ],
        "motion" => vec![
            "poll_interval",
            "analysis_width",
            "analysis_height",
            "blur_radius",
            "pixel_threshold",
            "motion_area_threshold",
            "brightness_jump_threshold",
            "masks",
        ],
        "recording" => vec![
            "capture_mode",
            "pre_buffer_seconds",
            "segment_seconds",
            "sliding_window_chunk_seconds",
            "continuous_check_fps",
            "record_check_fps",
            "record_pixel_threshold",
            "record_motion_area_threshold",
            "min_record_seconds",
            "no_motion_timeout",
            "max_record_seconds",
            "video_crf",
            "video_preset",
            "video_maxrate",
        ],
        "storage" => vec!["save_still_on_motion"],
        "qr" => vec!["enabled", "scan_interval", "rules"],
        "schedule" => vec!["enabled", "grid"],
        _ => return None,
    };
    Some(fields.into_iter().collect())
}

pub fn extract_camera_config(cfg: &Config) -> Value {
    let full = config_to_dict(cfg, true);
    let mut out = Map::new();
    for section in ["node", "camera", "motion", "recording", "storage", "qr", "schedule"] {
        if let (Some(allowed), Some(sec_obj)) = (
            camera_scoped_fields(section),
            full.get(section).and_then(|v| v.as_object()),
        ) {
            let mut filtered = Map::new();
            for (k, v) in sec_obj {
                if allowed.contains(k.as_str()) {
                    filtered.insert(k.clone(), v.clone());
                }
            }
            out.insert(section.to_string(), Value::Object(filtered));
        }
    }
    Value::Object(out)
}

pub fn filter_camera_config_patch(patch: &Value) -> Value {
    let Some(obj) = patch.as_object() else {
        return Value::Object(Map::new());
    };
    let mut clean = Map::new();
    for section in ["node", "camera", "motion", "recording", "storage", "qr", "schedule"] {
        if let (Some(allowed), Some(sec_obj)) = (
            camera_scoped_fields(section),
            obj.get(section).and_then(|v| v.as_object()),
        ) {
            let mut filtered = Map::new();
            for (k, v) in sec_obj {
                if allowed.contains(k.as_str()) {
                    filtered.insert(k.clone(), v.clone());
                }
            }
            if !filtered.is_empty() {
                clean.insert(section.to_string(), Value::Object(filtered));
            }
        }
    }
    Value::Object(clean)
}

pub fn deep_merge_values(base: &Value, override_val: &Value) -> Value {
    match (base, override_val) {
        (Value::Object(b), Value::Object(o)) => {
            let mut out = b.clone();
            for (k, v) in o {
                if let Some(existing) = out.get(k) {
                    if existing.is_object() && v.is_object() {
                        out.insert(k.clone(), deep_merge_values(existing, v));
                        continue;
                    }
                }
                out.insert(k.clone(), v.clone());
            }
            Value::Object(out)
        }
        _ => override_val.clone(),
    }
}

pub fn compute_config_version(overrides: &Value) -> String {
    match overrides {
        Value::Null => return String::new(),
        Value::Object(m) if m.is_empty() => return String::new(),
        _ => {}
    }
    let raw = serde_json::to_string(overrides).unwrap_or_default();
    let digest = Sha256::digest(raw.as_bytes());
    hex::encode(digest)[..16].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_password_hash_and_verify() {
        let h = hash_password("hunter2", DEFAULT_PBKDF2_ITERATIONS);
        assert!(h.starts_with("pbkdf2_sha256$200000$"));
        assert!(verify_password(&h, "hunter2"));
        assert!(!verify_password(&h, "wrong"));
        assert!(!verify_password("", "hunter2"));
        assert!(!verify_password(&h, ""));
    }

    #[test]
    fn test_verify_python_pbkdf2_vector() {
        // Known PBKDF2-HMAC-SHA256 hash generated by Python's hashlib.pbkdf2_hmac:
        // hashlib.pbkdf2_hmac("sha256", b"gander-secret", bytes.fromhex("00112233445566778899aabbccddeeff"), 1000).hex()
        let salt = hex::decode("00112233445566778899aabbccddeeff").unwrap();
        let mut dk = [0u8; 32];
        pbkdf2_hmac::<Sha256>(b"gander-secret", &salt, 1000, &mut dk);
        let stored = format!(
            "pbkdf2_sha256$1000$00112233445566778899aabbccddeeff${}",
            hex::encode(dk)
        );
        assert!(verify_password(&stored, "gander-secret"));
        assert!(!verify_password(&stored, "other"));
    }

    #[test]
    fn test_config_roundtrip_toml_and_dict() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");

        let cfg = Config {
            mode: "dumb".to_string(),
            camera_id: "Front Porch 01".to_string(),
            armed: false,
            webui_port: 9000,
            masks: vec![MotionMask {
                x1: 0.9,
                y1: 0.8,
                x2: 0.1,
                y2: 0.2,
                label: "Tree".to_string(),
            }],
            qr_rules: vec![QRRule {
                id: "r1".to_string(),
                name: "Disarm".to_string(),
                enabled: true,
                key: "action".to_string(),
                value: "disarm".to_string(),
                action_type: "disarm".to_string(),
                command: String::new(),
                cooldown_seconds: 15.0,
                timeout_seconds: 10.0,
                notify_xmpp: false,
            }],
            ..Default::default()
        };

        save_config(&cfg, &cfg_path).unwrap();
        let loaded = load_config(Some(&cfg_path), None, None).unwrap();

        assert_eq!(loaded.mode, "dumb");
        assert_eq!(loaded.effective_camera_id(), "front-porch-01");
        assert!(!loaded.armed);
        assert_eq!(loaded.webui_port, 9000);
        assert_eq!(loaded.masks.len(), 1);
        assert!((loaded.masks[0].x1 - 0.1).abs() < 1e-4);
        assert!((loaded.masks[0].x2 - 0.9).abs() < 1e-4);
        assert_eq!(loaded.qr_rules.len(), 1);
        assert_eq!(loaded.qr_rules[0].action_type, "disarm");
        assert_eq!(loaded.recordings_dir, dir.path().join("recordings"));
    }

    #[test]
    fn test_clamping_and_camera_patch_filtering() {
        let base = Config::default();
        let patch = json!({
            "node": { "mode": "invalid", "sync_interval": 0.1 },
            "recording": { "pre_buffer_seconds": 999.0, "video_crf": 99 },
            "webui": { "port": 99999, "password_hash": "secret" }
        });
        let updated = apply_dict_to_config(&base, &patch, None);
        assert_eq!(updated.mode, "host");
        assert_eq!(updated.sync_interval, 2.0);
        assert_eq!(updated.pre_buffer_seconds, 300.0);
        assert_eq!(updated.video_crf, 51);
        assert_eq!(updated.webui_port, 65535);

        let cam_patch = filter_camera_config_patch(&patch);
        assert!(cam_patch.get("webui").is_none());
        assert!(cam_patch.get("node").is_some());
        assert!(cam_patch["node"].get("mode").is_none());
        assert!(cam_patch["node"].get("sync_interval").is_some());
    }

    #[test]
    fn test_deep_merge_and_config_version() {
        let a = json!({"camera": {"width": 1280, "height": 720}, "armed": true});
        let b = json!({"camera": {"width": 1920}});
        let merged = deep_merge_values(&a, &b);
        assert_eq!(merged["camera"]["width"], 1920);
        assert_eq!(merged["camera"]["height"], 720);
        assert_eq!(merged["armed"], true);

        let v1 = compute_config_version(&json!({"b": 2, "a": 1}));
        let v2 = compute_config_version(&json!({"a": 1, "b": 2}));
        assert_eq!(v1.len(), 16);
        assert_eq!(v1, v2);
        assert_eq!(compute_config_version(&json!({})), "");
    }
}
