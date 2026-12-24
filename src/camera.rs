use crate::config::Config;
use crate::motion::{compare_frames, prepare_frame_from_raw_gray, GrayFrame, MotionResult};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CameraError {
    #[error("Camera is busy: {0}")]
    Busy(String),
    #[error("{0}")]
    Other(String),
}

impl CameraError {
    pub fn is_busy(&self) -> bool {
        matches!(self, CameraError::Busy(_))
    }
}

#[derive(Debug, Clone)]
pub struct RecordingResult {
    pub path: PathBuf,
    pub duration_s: f64,
    pub file_size: u64,
    pub stop_reason: String,
    pub motion_frames: usize,
    pub analysis_frames: usize,
    pub last_analysis_frame: Option<GrayFrame>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AudioSource {
    pub id: String,
    pub backend: String,
    pub device: String,
    pub label: String,
}

fn find_in_path(bin: &str) -> Option<String> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}

/// Locate `(rpicam-still|libcamera-still, rpicam-vid|libcamera-vid)`.
pub fn find_rpicam_bins() -> (Option<String>, Option<String>) {
    let still = find_in_path("rpicam-still").or_else(|| find_in_path("libcamera-still"));
    let vid = find_in_path("rpicam-vid").or_else(|| find_in_path("libcamera-vid"));
    (still, vid)
}

/// Return sorted `/dev/video*` device paths available on this host.
pub fn discover_v4l2_devices() -> Vec<String> {
    let dev_dir = Path::new("/dev");
    if !dev_dir.is_dir() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dev_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with("video") {
                let p = entry.path();
                if p.exists() {
                    out.push(p.to_string_lossy().into_owned());
                }
            }
        }
    }
    out.sort();
    out
}

/// Read SoC/CPU temperature in Celsius from `thermal_zone0` if available.
pub fn read_cpu_temp_c() -> Option<f64> {
    let raw = fs::read_to_string("/sys/class/thermal/thermal_zone0/temp").ok()?;
    let val: f64 = raw.trim().parse().ok()?;
    let c = if val > 200.0 { val / 1000.0 } else { val };
    Some((c * 10.0).round() / 10.0)
}

/// Build ffmpeg video filters for rotation, flips, and image tuning on V4L2.
pub fn build_v4l2_transform_filters(cfg: &Config) -> Vec<String> {
    let mut filters = Vec::new();
    match cfg.rpicam_rotation {
        90 => filters.push("transpose=1".to_string()),
        180 => {
            filters.push("hflip".to_string());
            filters.push("vflip".to_string());
        }
        270 => filters.push("transpose=2".to_string()),
        _ => {}
    }
    if cfg.rpicam_hflip {
        filters.push("hflip".to_string());
    }
    if cfg.rpicam_vflip {
        filters.push("vflip".to_string());
    }

    let b = cfg.brightness;
    let c = cfg.contrast;
    let s = cfg.saturation;
    if b.abs() > 1e-3 || (c - 1.0).abs() > 1e-3 || (s - 1.0).abs() > 1e-3 {
        filters.push(format!("eq=brightness={b:.3}:contrast={c:.3}:saturation={s:.3}"));
    }
    filters
}

fn run_command_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
) -> Result<std::process::Output, CameraError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| CameraError::Other(format!("Failed to spawn command: {e}")))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stdout_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stderr_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(CameraError::Other(format!(
                        "Command timed out after {:.1}s",
                        timeout.as_secs_f64()
                    )));
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CameraError::Other(format!("Failed waiting on command: {e}")));
            }
        }
    };

    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

/// Auto-detect available PulseAudio/PipeWire and ALSA capture devices.
pub fn discover_audio_sources() -> Vec<AudioSource> {
    let mut sources = Vec::new();
    let mut seen_ids = HashSet::new();

    if let Some(pactl) = find_in_path("pactl") {
        let mut cmd = Command::new(&pactl);
        cmd.args(["list", "short", "sources"]);
        if let Ok(out) = run_command_with_timeout(&mut cmd, Duration::from_secs(3)) {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut pulse_items = Vec::new();
            for line in stdout.lines() {
                let parts: Vec<&str> = line.split('\t').collect();
                if parts.len() < 2 {
                    continue;
                }
                let name = parts[1].trim();
                if name.is_empty() || name.ends_with(".monitor") {
                    continue;
                }
                pulse_items.push(AudioSource {
                    id: format!("pulse:{name}"),
                    backend: "pulse".to_string(),
                    device: name.to_string(),
                    label: format!("Pulse: {name}"),
                });
            }
            if !pulse_items.is_empty() {
                sources.push(AudioSource {
                    id: "pulse:default".to_string(),
                    backend: "pulse".to_string(),
                    device: "default".to_string(),
                    label: "Default Microphone (PipeWire/Pulse)".to_string(),
                });
                seen_ids.insert("pulse:default".to_string());
                for item in pulse_items {
                    if seen_ids.insert(item.id.clone()) {
                        sources.push(item);
                    }
                }
            }
        }
    }

    if let Some(arecord) = find_in_path("arecord") {
        let mut cmd = Command::new(&arecord);
        cmd.arg("-l");
        if let Ok(out) = run_command_with_timeout(&mut cmd, Duration::from_secs(3)) {
            let stdout = String::from_utf8_lossy(&out.stdout);
            for line in stdout.lines() {
                if let Some((card_idx, card_desc, dev_idx, dev_desc)) = parse_arecord_line(line.trim())
                {
                    let dev = format!("plughw:{card_idx},{dev_idx}");
                    let sid = format!("alsa:{dev}");
                    if seen_ids.insert(sid.clone()) {
                        sources.push(AudioSource {
                            id: sid,
                            backend: "alsa".to_string(),
                            device: dev,
                            label: format!("ALSA: {} ({})", card_desc.trim(), dev_desc.trim()),
                        });
                    }
                }
            }
        }
    }

    sources
}

fn parse_arecord_line(line: &str) -> Option<(String, String, String, String)> {
    // Format: "card 0: PCH [HDA Intel PCH], device 0: ALC257 Analog [ALC257 Analog]"
    let rest = line.strip_prefix("card ")?;
    let (card_idx_str, after_card) = rest.split_once(':')?;
    let card_idx = card_idx_str.trim();
    if card_idx.is_empty() || !card_idx.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (card_desc, after_dev_kw) = after_card.split_once(", device ")?;
    let (dev_idx_str, dev_desc) = after_dev_kw.split_once(':')?;
    let dev_idx = dev_idx_str.trim();
    if dev_idx.is_empty() || !dev_idx.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((
        card_idx.to_string(),
        card_desc.trim().to_string(),
        dev_idx.to_string(),
        dev_desc.trim().to_string(),
    ))
}

/// Resolve `(backend, device)` for audio capture, or `None` if disabled/unavailable.
pub fn resolve_audio_source(cfg: &Config) -> Option<(String, String)> {
    if !cfg.audio_enabled {
        return None;
    }
    let dev = cfg.audio_device.trim();
    let dev = if dev.is_empty() { "auto" } else { dev };
    let backend = cfg.audio_backend.trim().to_lowercase();
    let backend = if backend.is_empty() {
        "auto".to_string()
    } else {
        backend
    };

    if let Some(rest) = dev.strip_prefix("pulse:") {
        let target = if rest.is_empty() { "default" } else { rest };
        return Some(("pulse".to_string(), target.to_string()));
    }
    if let Some(rest) = dev.strip_prefix("alsa:") {
        let target = if rest.is_empty() { "default" } else { rest };
        return Some(("alsa".to_string(), target.to_string()));
    }
    if (backend == "pulse" || backend == "alsa") && dev != "auto" {
        return Some((backend, dev.to_string()));
    }

    let sources = discover_audio_sources();
    if sources.is_empty() {
        return None;
    }
    if backend == "pulse" || backend == "alsa" {
        if let Some(s) = sources.iter().find(|s| s.backend == backend) {
            return Some((s.backend.clone(), s.device.clone()));
        }
    }
    if let Some(s) = sources.iter().find(|s| s.backend == "pulse") {
        return Some((s.backend.clone(), s.device.clone()));
    }
    Some((sources[0].backend.clone(), sources[0].device.clone()))
}

/// Build ffmpeg input arguments for ALSA or PulseAudio capture.
pub fn build_audio_input_args(backend: &str, device: &str, sample_rate: u32) -> Vec<String> {
    vec![
        "-f".to_string(),
        backend.to_string(),
        "-thread_queue_size".to_string(),
        "1024".to_string(),
        "-ac".to_string(),
        "1".to_string(),
        "-ar".to_string(),
        sample_rate.to_string(),
        "-i".to_string(),
        device.to_string(),
    ]
}

/// Build ffmpeg audio filter ensuring monotonic timestamps and optional gain.
pub fn build_audio_filter(gain: f64) -> String {
    let mut flt = "aresample=async=1:first_pts=0".to_string();
    if (gain - 1.0).abs() > 1e-2 {
        flt.push_str(&format!(",volume={gain:.2}"));
    }
    flt
}

/// Build ffmpeg command streaming live MP3 audio from the camera's audio source.
pub fn build_live_audio_cmd(cfg: &Config) -> Result<Vec<String>, CameraError> {
    let (backend, dev) = resolve_audio_source(cfg)
        .ok_or_else(|| CameraError::Other("No audio source enabled or detected for this camera".to_string()))?;
    let bitrate = if cfg.audio_bitrate.trim().is_empty() {
        "96k"
    } else {
        cfg.audio_bitrate.trim()
    };
    let mut cmd = vec![
        "ffmpeg".to_string(),
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-nostdin".to_string(),
    ];
    cmd.extend(build_audio_input_args(&backend, &dev, cfg.audio_sample_rate));
    cmd.extend([
        "-af".to_string(),
        build_audio_filter(cfg.audio_gain),
        "-c:a".to_string(),
        "libmp3lame".to_string(),
        "-b:a".to_string(),
        bitrate.to_string(),
        "-f".to_string(),
        "mp3".to_string(),
        "pipe:1".to_string(),
    ]);
    Ok(cmd)
}

/// Resolve effective camera backend (`"v4l2"` or `"rpicam"`).
pub fn resolve_camera_backend(configured: &str, device: &str) -> String {
    let mode = configured.trim().to_lowercase();
    if mode == "v4l2" || mode == "rpicam" {
        return mode;
    }
    let (still, vid) = find_rpicam_bins();
    if still.is_some() && vid.is_some() && !Path::new(device).exists() {
        return "rpicam".to_string();
    }
    "v4l2".to_string()
}

fn spawn_stderr_drain(stderr: Option<ChildStderr>) -> (Arc<Mutex<VecDeque<String>>>, Option<JoinHandle<()>>) {
    let sink = Arc::new(Mutex::new(VecDeque::with_capacity(50)));
    let Some(stream) = stderr else {
        return (sink, None);
    };
    let sink_clone = Arc::clone(&sink);
    let handle = thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim_end().to_string();
            if !trimmed.is_empty() {
                let mut guard = sink_clone.lock().expect("stderr sink poisoned");
                if guard.len() >= 50 {
                    guard.pop_front();
                }
                guard.push_back(trimmed);
            }
        }
    });
    (sink, Some(handle))
}

fn poll_fd_readable(fd: i32, timeout_ms: i32) -> std::io::Result<bool> {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    if rc < 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::Interrupted {
            return Ok(false);
        }
        return Err(err);
    }
    Ok(rc > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0)
}

fn send_signal(pid: u32, sig: i32) {
    unsafe {
        libc::kill(pid as libc::pid_t, sig);
    }
}

fn wait_child_until(child: &mut Child, timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    return false;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return true,
        }
    }
}

fn stop_process_gracefully(
    child: &mut Child,
    mut stdout: Option<ChildStdout>,
    send_q: bool,
) {
    if let Ok(Some(_)) = child.try_wait() {
        return;
    }
    if send_q {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(b"q\n");
            let _ = stdin.flush();
        }
    } else {
        drop(child.stdin.take());
    }

    let deadline = Instant::now() + Duration::from_secs(10);
    if let Some(ref mut out) = stdout {
        let fd = out.as_raw_fd();
        let mut scratch = [0u8; 65536];
        while Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            match poll_fd_readable(fd, 250) {
                Ok(true) => match out.read(&mut scratch) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                },
                Ok(false) => {}
                Err(_) => break,
            }
        }
    }

    if let Ok(Some(_)) = child.try_wait() {
        return;
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if !remaining.is_zero() && wait_child_until(child, remaining.max(Duration::from_millis(500))) {
        return;
    }

    let pid = child.id();
    for (sig, wait_s) in [(libc::SIGINT, 5u64), (libc::SIGTERM, 5u64)] {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        send_signal(pid, sig);
        if wait_child_until(child, Duration::from_secs(wait_s)) {
            return;
        }
    }

    if let Ok(None) = child.try_wait() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[derive(Debug, Clone)]
pub struct WebcamController {
    pub config: Config,
}

impl WebcamController {
    pub fn new(config: Config) -> Self {
        Self { config }
    }

    pub fn backend(&self) -> String {
        resolve_camera_backend(&self.config.backend, &self.config.device)
    }

    fn rpicam_common_args(&self) -> Vec<String> {
        let cfg = &self.config;
        let mut args = vec![
            "--nopreview".to_string(),
            "--camera".to_string(),
            cfg.rpicam_camera_index.to_string(),
            "--width".to_string(),
            cfg.width.to_string(),
            "--height".to_string(),
            cfg.height.to_string(),
        ];
        if !cfg.rpicam_autofocus_mode.is_empty() && cfg.rpicam_autofocus_mode != "none" {
            args.push("--autofocus-mode".to_string());
            args.push(cfg.rpicam_autofocus_mode.clone());
        }
        if !cfg.rpicam_awb.is_empty() {
            args.push("--awb".to_string());
            args.push(cfg.rpicam_awb.clone());
        }
        if cfg.rpicam_hdr {
            args.push("--hdr".to_string());
            args.push("auto".to_string());
        }
        if matches!(cfg.rpicam_rotation, 90 | 180 | 270) {
            args.push("--rotation".to_string());
            args.push(cfg.rpicam_rotation.to_string());
        }
        if cfg.rpicam_hflip {
            args.push("--hflip".to_string());
        }
        if cfg.rpicam_vflip {
            args.push("--vflip".to_string());
        }
        if cfg.brightness.abs() > 1e-3 {
            args.push("--brightness".to_string());
            args.push(format!("{:.2}", cfg.brightness));
        }
        if (cfg.contrast - 1.0).abs() > 1e-3 {
            args.push("--contrast".to_string());
            args.push(format!("{:.2}", cfg.contrast));
        }
        if (cfg.saturation - 1.0).abs() > 1e-3 {
            args.push("--saturation".to_string());
            args.push(format!("{:.2}", cfg.saturation));
        }
        if (cfg.sharpness - 1.0).abs() > 1e-3 {
            args.push("--sharpness".to_string());
            args.push(format!("{:.2}", cfg.sharpness));
        }
        if cfg.ev.abs() > 1e-3 {
            args.push("--ev".to_string());
            args.push(format!("{:.2}", cfg.ev));
        }
        if !cfg.denoise.is_empty() && cfg.denoise != "auto" {
            args.push("--denoise".to_string());
            args.push(cfg.denoise.clone());
        }
        args
    }

    pub fn build_rpicam_snapshot_cmd(&self, still_bin: &str) -> Vec<String> {
        let warmup_ms = (self.config.warmup_frames * 50).max(250);
        let mut cmd = vec![still_bin.to_string()];
        cmd.extend(self.rpicam_common_args());
        cmd.extend([
            "--encoding".to_string(),
            "jpg".to_string(),
            "--quality".to_string(),
            "85".to_string(),
            "--timeout".to_string(),
            warmup_ms.to_string(),
            "-o".to_string(),
            "-".to_string(),
        ]);
        cmd
    }

    pub fn build_rpicam_vid_cmd(&self, vid_bin: &str) -> Vec<String> {
        let mut cmd = vec![vid_bin.to_string()];
        cmd.extend(self.rpicam_common_args());
        cmd.extend([
            "--framerate".to_string(),
            self.config.framerate.to_string(),
            "--codec".to_string(),
            "mjpeg".to_string(),
            "--timeout".to_string(),
            "0".to_string(),
            "-o".to_string(),
            "-".to_string(),
        ]);
        cmd
    }

    pub fn build_snapshot_cmd(&self) -> Vec<String> {
        if self.backend() == "rpicam" {
            let (still_bin, _) = find_rpicam_bins();
            return self.build_rpicam_snapshot_cmd(still_bin.as_deref().unwrap_or("rpicam-still"));
        }
        let cfg = &self.config;
        let mut cmd = vec![
            "ffmpeg".to_string(),
            "-hide_banner".to_string(),
            "-loglevel".to_string(),
            "error".to_string(),
            "-nostdin".to_string(),
            "-f".to_string(),
            "v4l2".to_string(),
            "-input_format".to_string(),
            cfg.input_format.clone(),
            "-video_size".to_string(),
            format!("{}x{}", cfg.width, cfg.height),
            "-framerate".to_string(),
            cfg.framerate.to_string(),
            "-i".to_string(),
            cfg.device.clone(),
        ];
        let mut vf_parts = Vec::new();
        if cfg.warmup_frames > 0 {
            vf_parts.push(format!("select=gte(n\\,{})", cfg.warmup_frames));
        }
        vf_parts.extend(build_v4l2_transform_filters(cfg));
        if !vf_parts.is_empty() {
            cmd.push("-vf".to_string());
            cmd.push(vf_parts.join(","));
        }
        cmd.extend([
            "-frames:v".to_string(),
            "1".to_string(),
            "-f".to_string(),
            "image2pipe".to_string(),
            "-vcodec".to_string(),
            "mjpeg".to_string(),
            "-q:v".to_string(),
            "5".to_string(),
            "pipe:1".to_string(),
        ]);
        cmd
    }

    pub fn capture_snapshot(&self, timeout_secs: f64) -> Result<Vec<u8>, CameraError> {
        let cmd_vec = if self.backend() == "rpicam" {
            let (still_bin, _) = find_rpicam_bins();
            let bin = still_bin.ok_or_else(|| {
                CameraError::Other("rpicam backend selected, but rpicam-still/libcamera-still not found".to_string())
            })?;
            self.build_rpicam_snapshot_cmd(&bin)
        } else {
            self.build_snapshot_cmd()
        };

        let mut cmd = Command::new(&cmd_vec[0]);
        cmd.args(&cmd_vec[1..]);
        let output = run_command_with_timeout(&mut cmd, Duration::from_secs_f64(timeout_secs.max(1.0)))?;
        let stderr_text = String::from_utf8_lossy(&output.stderr).trim().to_string();

        if stderr_text.contains("Device or resource busy")
            || stderr_text.to_lowercase().contains("failed to acquire camera")
        {
            return Err(CameraError::Busy(stderr_text));
        }
        if !output.status.success() {
            return Err(CameraError::Other(format!(
                "{} snapshot failed (rc={:?}): {}",
                cmd_vec[0],
                output.status.code(),
                stderr_text
            )));
        }
        let data = output.stdout;
        if data.len() < 4 || !data.starts_with(b"\xff\xd8") {
            return Err(CameraError::Other(format!(
                "{} snapshot returned invalid JPEG ({} bytes): {}",
                cmd_vec[0],
                data.len(),
                stderr_text
            )));
        }
        Ok(data)
    }

    pub fn build_record_cmd(&self, output_path: &Path, from_pipe: bool) -> Vec<String> {
        let cfg = &self.config;
        let xforms = if from_pipe {
            Vec::new()
        } else {
            build_v4l2_transform_filters(cfg)
        };
        let filter_graph = if !xforms.is_empty() {
            format!(
                "[0:v]{}[src];[src]split=2[rec][mon];[mon]fps={},scale={}:{},format=gray[outmon]",
                xforms.join(","),
                cfg.record_check_fps,
                cfg.analysis_width,
                cfg.analysis_height
            )
        } else {
            format!(
                "[0:v]split=2[rec][mon];[mon]fps={},scale={}:{},format=gray[outmon]",
                cfg.record_check_fps,
                cfg.analysis_width,
                cfg.analysis_height
            )
        };

        let input_args = if from_pipe {
            vec![
                "-thread_queue_size".to_string(),
                "1024".to_string(),
                "-f".to_string(),
                "mjpeg".to_string(),
                "-framerate".to_string(),
                cfg.framerate.to_string(),
                "-i".to_string(),
                "pipe:0".to_string(),
            ]
        } else {
            vec![
                "-f".to_string(),
                "v4l2".to_string(),
                "-thread_queue_size".to_string(),
                "1024".to_string(),
                "-input_format".to_string(),
                cfg.input_format.clone(),
                "-video_size".to_string(),
                format!("{}x{}", cfg.width, cfg.height),
                "-framerate".to_string(),
                cfg.framerate.to_string(),
                "-i".to_string(),
                cfg.device.clone(),
            ]
        };

        let audio_src = resolve_audio_source(cfg);
        let audio_input_args = audio_src
            .as_ref()
            .map(|(b, d)| build_audio_input_args(b, d, cfg.audio_sample_rate))
            .unwrap_or_default();
        let audio_out_args = if audio_src.is_some() {
            vec![
                "-map".to_string(),
                "1:a".to_string(),
                "-af".to_string(),
                build_audio_filter(cfg.audio_gain),
                "-c:a".to_string(),
                "aac".to_string(),
                "-b:a".to_string(),
                cfg.audio_bitrate.clone(),
            ]
        } else {
            Vec::new()
        };

        let mut cmd = vec![
            "ffmpeg".to_string(),
            "-hide_banner".to_string(),
            "-loglevel".to_string(),
            "warning".to_string(),
            "-y".to_string(),
        ];
        cmd.extend(input_args);
        cmd.extend(audio_input_args);
        cmd.extend([
            "-filter_complex".to_string(),
            filter_graph,
            "-map".to_string(),
            "[rec]".to_string(),
            "-c:v".to_string(),
            "libx264".to_string(),
            "-preset".to_string(),
            cfg.video_preset.clone(),
            "-crf".to_string(),
            cfg.video_crf.to_string(),
            "-maxrate".to_string(),
            cfg.video_maxrate.clone(),
            "-bufsize".to_string(),
            "3000k".to_string(),
            "-pix_fmt".to_string(),
            "yuv420p".to_string(),
        ]);
        cmd.extend(audio_out_args);
        cmd.extend([
            "-movflags".to_string(),
            "+faststart".to_string(),
            output_path.to_string_lossy().into_owned(),
            "-map".to_string(),
            "[outmon]".to_string(),
            "-f".to_string(),
            "rawvideo".to_string(),
            "pipe:1".to_string(),
        ]);
        cmd
    }

    pub fn record_until_still<F>(
        &self,
        output_path: &Path,
        stop_flag: &AtomicBool,
        mut on_frame: Option<F>,
    ) -> Result<RecordingResult, CameraError>
    where
        F: FnMut(&MotionResult),
    {
        let cfg = &self.config;
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| CameraError::Other(format!("Failed creating recording dir: {e}")))?;
        }
        let use_rpicam = self.backend() == "rpicam";

        let mut rpicam_proc: Option<Child> = None;
        let mut rpicam_stderr_sink = Arc::new(Mutex::new(VecDeque::new()));
        let mut rpicam_err_thread: Option<JoinHandle<()>> = None;

        if use_rpicam {
            let (_, vid_bin) = find_rpicam_bins();
            let vid = vid_bin.ok_or_else(|| {
                CameraError::Other("rpicam backend selected, but rpicam-vid/libcamera-vid not found".to_string())
            })?;
            let rpicam_cmd = self.build_rpicam_vid_cmd(&vid);
            let mut child = Command::new(&rpicam_cmd[0])
                .args(&rpicam_cmd[1..])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| CameraError::Other(format!("{vid} binary failed to spawn: {e}")))?;
            let (sink, handle) = spawn_stderr_drain(child.stderr.take());
            rpicam_stderr_sink = sink;
            rpicam_err_thread = handle;
            rpicam_proc = Some(child);
        }

        let cmd_vec = self.build_record_cmd(output_path, use_rpicam);
        let mut ff_cmd = Command::new(&cmd_vec[0]);
        ff_cmd.args(&cmd_vec[1..]).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(ref mut rp) = rpicam_proc {
            if let Some(rp_out) = rp.stdout.take() {
                ff_cmd.stdin(Stdio::from(rp_out));
            } else {
                ff_cmd.stdin(Stdio::null());
            }
        } else {
            ff_cmd.stdin(Stdio::piped());
        }

        let mut proc = match ff_cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                if let Some(ref mut rp) = rpicam_proc {
                    stop_process_gracefully(rp, None, false);
                }
                return Err(CameraError::Other(format!("ffmpeg binary failed to spawn: {e}")));
            }
        };

        let (stderr_sink, stderr_thread) = spawn_stderr_drain(proc.stderr.take());
        let mut stdout = proc
            .stdout
            .take()
            .ok_or_else(|| CameraError::Other("ffmpeg stdout pipe missing".to_string()))?;
        let stdout_fd = stdout.as_raw_fd();

        let frame_size = (cfg.analysis_width as usize) * (cfg.analysis_height as usize);
        let mut buf: Vec<u8> = Vec::with_capacity(frame_size * 2);
        let mut scratch = vec![0u8; frame_size.max(65536)];
        let start_time = Instant::now();
        let mut last_motion_time = start_time;
        let mut prev_frame: Option<GrayFrame> = None;
        let mut last_frame: Option<GrayFrame> = None;
        let mut motion_frames = 0usize;
        let mut analysis_frames = 0usize;
        let stop_reason: String;

        loop {
            let now = Instant::now();
            let elapsed = now.duration_since(start_time).as_secs_f64();

            if stop_flag.load(Ordering::Relaxed) {
                stop_reason = "shutdown".to_string();
                break;
            }
            if cfg.max_record_seconds > 0.0 && elapsed >= cfg.max_record_seconds {
                stop_reason = "max_duration".to_string();
                break;
            }
            if elapsed >= cfg.min_record_seconds
                && now.duration_since(last_motion_time).as_secs_f64() >= cfg.no_motion_timeout
            {
                stop_reason = "stillness".to_string();
                break;
            }
            if let Ok(Some(st)) = proc.try_wait() {
                stop_reason = format!("ffmpeg_exit_{:?}", st.code());
                break;
            }

            match poll_fd_readable(stdout_fd, 500) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => {
                    stop_reason = "pipe_closed".to_string();
                    break;
                }
            }

            let n = match stdout.read(&mut scratch) {
                Ok(0) => {
                    stop_reason = "eof".to_string();
                    break;
                }
                Ok(n) => n,
                Err(_) => {
                    stop_reason = "pipe_closed".to_string();
                    break;
                }
            };
            buf.extend_from_slice(&scratch[..n]);

            while buf.len() >= frame_size {
                let raw_frame: Vec<u8> = buf.drain(..frame_size).collect();
                analysis_frames += 1;

                if let Ok(curr_frame) = prepare_frame_from_raw_gray(
                    &raw_frame,
                    cfg.analysis_width,
                    cfg.analysis_height,
                    cfg.blur_radius as f32,
                ) {
                    last_frame = Some(curr_frame.clone());
                    if let Some(ref prev) = prev_frame {
                        if let Ok(res) = compare_frames(
                            prev,
                            &curr_frame,
                            cfg.record_pixel_threshold,
                            cfg.record_motion_area_threshold,
                            cfg.brightness_jump_threshold,
                            &cfg.masks,
                        ) {
                            if res.triggered {
                                last_motion_time = Instant::now();
                                motion_frames += 1;
                            }
                            if let Some(ref mut cb) = on_frame {
                                cb(&res);
                            }
                        }
                    }
                    prev_frame = Some(curr_frame);
                }
            }
        }

        if use_rpicam {
            if let Some(ref mut rp) = rpicam_proc {
                stop_process_gracefully(rp, None, false);
            }
            stop_process_gracefully(&mut proc, Some(stdout), false);
        } else {
            stop_process_gracefully(&mut proc, Some(stdout), true);
        }

        if let Some(h) = stderr_thread {
            let _ = h.join();
        }
        if let Some(h) = rpicam_err_thread {
            let _ = h.join();
        }

        let duration_s = start_time.elapsed().as_secs_f64();
        let mut combined_err = Vec::new();
        combined_err.extend(rpicam_stderr_sink.lock().unwrap().iter().cloned());
        combined_err.extend(stderr_sink.lock().unwrap().iter().cloned());
        let stderr_joined = combined_err.join("\n");

        if stderr_joined.contains("Device or resource busy") {
            return Err(CameraError::Busy(format!(
                "Camera device {} is busy: {}",
                cfg.device, stderr_joined
            )));
        }

        let meta = fs::metadata(output_path);
        let file_size = match meta {
            Ok(m) if m.is_file() && m.len() > 0 => m.len(),
            _ => {
                return Err(CameraError::Other(format!(
                    "Recording produced no output at {} (rc={:?}, stop_reason={}): {}",
                    output_path.display(),
                    proc.try_wait().ok().flatten().and_then(|s| s.code()),
                    stop_reason,
                    stderr_joined
                )));
            }
        };

        tracing::info!(
            "Recorded {} ({:.1}s, {} bytes, stop_reason={}, motion_frames={}, analysis_frames={})",
            output_path.file_name().and_then(|s| s.to_str()).unwrap_or(""),
            duration_s,
            file_size,
            stop_reason,
            motion_frames,
            analysis_frames
        );

        Ok(RecordingResult {
            path: output_path.to_path_buf(),
            duration_s,
            file_size,
            stop_reason,
            motion_frames,
            analysis_frames,
            last_analysis_frame: last_frame,
        })
    }
}

/// Losslessly concatenate MPEG-TS ring-buffer segments into a faststart MP4.
pub fn extract_segments_to_mp4(
    segments: &[PathBuf],
    output_path: &Path,
    timeout_secs: f64,
) -> Result<PathBuf, CameraError> {
    let existing: Vec<PathBuf> = segments
        .iter()
        .filter(|p| p.is_file() && fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false))
        .map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
        .collect();
    if existing.is_empty() {
        return Err(CameraError::Other(
            "No valid ring-buffer segments available to extract".to_string(),
        ));
    }

    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| CameraError::Other(format!("Failed creating output dir: {e}")))?;
    }

    let mut tf = tempfile::Builder::new()
        .prefix("gander-concat-")
        .suffix(".txt")
        .tempfile()
        .map_err(|e| CameraError::Other(format!("Failed creating concat list file: {e}")))?;

    for seg in &existing {
        let escaped = seg.to_string_lossy().replace('\'', "'\\''");
        writeln!(tf, "file '{escaped}'")
            .map_err(|e| CameraError::Other(format!("Failed writing concat list: {e}")))?;
    }
    tf.flush()
        .map_err(|e| CameraError::Other(format!("Failed flushing concat list: {e}")))?;

    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "concat",
        "-safe",
        "0",
        "-i",
    ])
    .arg(tf.path())
    .args(["-c", "copy", "-movflags", "+faststart"])
    .arg(output_path);

    let out = run_command_with_timeout(&mut cmd, Duration::from_secs_f64(timeout_secs.max(5.0)))?;
    let valid = output_path.is_file()
        && fs::metadata(output_path)
            .map(|m| m.len() > 0)
            .unwrap_or(false);
    if !out.status.success() || !valid {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(CameraError::Other(format!(
            "Failed to assemble ring-buffer MP4: {err}"
        )));
    }
    Ok(output_path.to_path_buf())
}

pub struct ContinuousRingRecorder {
    pub config: Config,
    pub ring_dir: PathBuf,
    pub preview_path: PathBuf,
    pinned: Arc<Mutex<HashSet<PathBuf>>>,
}

impl ContinuousRingRecorder {
    pub fn new(config: Config) -> Self {
        let ring_dir = config.data_dir.join("ring");
        let preview_path = ring_dir.join("live_preview.jpg");
        Self {
            config,
            ring_dir,
            preview_path,
            pinned: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn backend(&self) -> String {
        resolve_camera_backend(&self.config.backend, &self.config.device)
    }

    fn clear_old_segments(&self) {
        let _ = fs::create_dir_all(&self.ring_dir);
        let _ = fs::set_permissions(&self.ring_dir, fs::Permissions::from_mode(0o700));
        for seg in self.list_all_segments() {
            let _ = fs::remove_file(seg);
        }
    }

    fn list_all_segments(&self) -> Vec<PathBuf> {
        let mut segs = Vec::new();
        if let Ok(entries) = fs::read_dir(&self.ring_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let s = name.to_string_lossy();
                if s.starts_with("seg_") && s.ends_with(".ts") {
                    segs.push(entry.path());
                }
            }
        }
        segs.sort();
        segs
    }

    fn completed_segments(&self) -> Vec<PathBuf> {
        let mut segs = self.list_all_segments();
        if segs.len() <= 1 {
            return Vec::new();
        }
        segs.pop();
        segs
    }

    fn prune_segments(&self) {
        let cfg = &self.config;
        let keep = ((cfg.pre_buffer_seconds / cfg.segment_seconds.max(1.0)).ceil() as usize + 2).max(3);
        let completed = self.completed_segments();
        if completed.len() <= keep {
            return;
        }
        let to_remove = &completed[..completed.len() - keep];
        let pinned = self.pinned.lock().expect("pinned mutex poisoned").clone();
        for seg in to_remove {
            if !pinned.contains(seg) {
                let _ = fs::remove_file(seg);
            }
        }
    }

    pub fn build_ring_cmd(&self, from_pipe: bool) -> Vec<String> {
        let cfg = &self.config;
        let gop = (cfg.framerate * 2).max(10);
        let xforms = if from_pipe {
            Vec::new()
        } else {
            build_v4l2_transform_filters(cfg)
        };
        let filter_graph = if !xforms.is_empty() {
            format!(
                "[0:v]{}[src];[src]split=3[rec][mon][prev];[mon]fps={},scale={}:{},format=gray[outmon];[prev]fps=2[outprev]",
                xforms.join(","),
                cfg.continuous_check_fps,
                cfg.analysis_width,
                cfg.analysis_height
            )
        } else {
            format!(
                "[0:v]split=3[rec][mon][prev];[mon]fps={},scale={}:{},format=gray[outmon];[prev]fps=2[outprev]",
                cfg.continuous_check_fps,
                cfg.analysis_width,
                cfg.analysis_height
            )
        };

        let input_args = if from_pipe {
            vec![
                "-thread_queue_size".to_string(),
                "1024".to_string(),
                "-f".to_string(),
                "mjpeg".to_string(),
                "-framerate".to_string(),
                cfg.framerate.to_string(),
                "-i".to_string(),
                "pipe:0".to_string(),
            ]
        } else {
            vec![
                "-f".to_string(),
                "v4l2".to_string(),
                "-thread_queue_size".to_string(),
                "1024".to_string(),
                "-input_format".to_string(),
                cfg.input_format.clone(),
                "-video_size".to_string(),
                format!("{}x{}", cfg.width, cfg.height),
                "-framerate".to_string(),
                cfg.framerate.to_string(),
                "-i".to_string(),
                cfg.device.clone(),
            ]
        };

        let audio_src = resolve_audio_source(cfg);
        let audio_input_args = audio_src
            .as_ref()
            .map(|(b, d)| build_audio_input_args(b, d, cfg.audio_sample_rate))
            .unwrap_or_default();
        let audio_out_args = if audio_src.is_some() {
            vec![
                "-map".to_string(),
                "1:a".to_string(),
                "-af".to_string(),
                build_audio_filter(cfg.audio_gain),
                "-c:a".to_string(),
                "aac".to_string(),
                "-b:a".to_string(),
                cfg.audio_bitrate.clone(),
            ]
        } else {
            Vec::new()
        };

        let seg_pattern = self.ring_dir.join("seg_%06d.ts").to_string_lossy().into_owned();
        let mut cmd = vec![
            "ffmpeg".to_string(),
            "-hide_banner".to_string(),
            "-loglevel".to_string(),
            "warning".to_string(),
            "-y".to_string(),
        ];
        cmd.extend(input_args);
        cmd.extend(audio_input_args);
        cmd.extend([
            "-filter_complex".to_string(),
            filter_graph,
            "-map".to_string(),
            "[rec]".to_string(),
            "-c:v".to_string(),
            "libx264".to_string(),
            "-preset".to_string(),
            cfg.video_preset.clone(),
            "-crf".to_string(),
            cfg.video_crf.to_string(),
            "-maxrate".to_string(),
            cfg.video_maxrate.clone(),
            "-bufsize".to_string(),
            "3000k".to_string(),
            "-pix_fmt".to_string(),
            "yuv420p".to_string(),
            "-g".to_string(),
            gop.to_string(),
            "-keyint_min".to_string(),
            gop.to_string(),
            "-sc_threshold".to_string(),
            "0".to_string(),
        ]);
        cmd.extend(audio_out_args);
        cmd.extend([
            "-f".to_string(),
            "segment".to_string(),
            "-segment_format".to_string(),
            "mpegts".to_string(),
            "-segment_time".to_string(),
            cfg.segment_seconds.to_string(),
            "-reset_timestamps".to_string(),
            "1".to_string(),
            seg_pattern,
            "-map".to_string(),
            "[outprev]".to_string(),
            "-f".to_string(),
            "image2".to_string(),
            "-update".to_string(),
            "1".to_string(),
            "-atomic_writing".to_string(),
            "1".to_string(),
            "-q:v".to_string(),
            "6".to_string(),
            self.preview_path.to_string_lossy().into_owned(),
            "-map".to_string(),
            "[outmon]".to_string(),
            "-f".to_string(),
            "rawvideo".to_string(),
            "pipe:1".to_string(),
        ]);
        cmd
    }

    pub fn buffer_seconds_ready(&self) -> f64 {
        (self.completed_segments().len() as f64) * self.config.segment_seconds
    }

    pub fn get_latest_jpeg(&self) -> Option<Vec<u8>> {
        if !self.preview_path.is_file() {
            return None;
        }
        let data = fs::read(&self.preview_path).ok()?;
        if data.len() > 4 && data.starts_with(b"\xff\xd8") {
            Some(data)
        } else {
            None
        }
    }

    pub fn save_last_seconds(
        &self,
        seconds: f64,
        output_path: &Path,
    ) -> Result<RecordingResult, CameraError> {
        let cfg = &self.config;
        let need = ((seconds / cfg.segment_seconds.max(1.0)).ceil() as usize).max(1);
        let chosen: Vec<PathBuf> = {
            let mut guard = self.pinned.lock().expect("pinned mutex poisoned");
            let completed = self.completed_segments();
            let list = if completed.is_empty() {
                self.list_all_segments()
            } else {
                completed
            };
            let start = list.len().saturating_sub(need);
            let slice = list[start..].to_vec();
            for s in &slice {
                guard.insert(s.clone());
            }
            slice
        };

        let res = extract_segments_to_mp4(&chosen, output_path, 60.0);
        {
            let mut guard = self.pinned.lock().expect("pinned mutex poisoned");
            for s in &chosen {
                guard.remove(s);
            }
        }
        res?;
        let size = fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);
        let dur = (chosen.len() as f64) * cfg.segment_seconds;
        Ok(RecordingResult {
            path: output_path.to_path_buf(),
            duration_s: dur,
            file_size: size,
            stop_reason: "buffer_save".to_string(),
            motion_frames: 0,
            analysis_frames: 0,
            last_analysis_frame: None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run_loop<FArmed, FFrame, FClip, FStart>(
        &self,
        stop_flag: &AtomicBool,
        is_armed_fn: FArmed,
        mut on_frame_fn: FFrame,
        on_clip_fn: FClip,
        mut on_motion_start_fn: Option<FStart>,
    ) -> Result<(), CameraError>
    where
        FArmed: Fn() -> bool,
        FFrame: FnMut(&MotionResult, Option<Vec<u8>>),
        FClip: Fn(RecordingResult, String) + Send + Sync + 'static,
        FStart: FnMut(&MotionResult),
    {
        let cfg = &self.config;
        self.clear_old_segments();
        let use_rpicam = self.backend() == "rpicam";
        let on_clip_arc = Arc::new(on_clip_fn);

        let mut rpicam_proc: Option<Child> = None;
        let mut rpicam_stderr_sink = Arc::new(Mutex::new(VecDeque::new()));
        let mut rpicam_err_thread: Option<JoinHandle<()>> = None;

        if use_rpicam {
            let (_, vid_bin) = find_rpicam_bins();
            let vid = vid_bin.ok_or_else(|| {
                CameraError::Other("rpicam backend selected, but rpicam-vid/libcamera-vid not found".to_string())
            })?;
            let cam_ctrl = WebcamController::new(cfg.clone());
            let rpicam_cmd = cam_ctrl.build_rpicam_vid_cmd(&vid);
            let mut child = Command::new(&rpicam_cmd[0])
                .args(&rpicam_cmd[1..])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| CameraError::Other(format!("{vid} failed to spawn: {e}")))?;
            let (sink, handle) = spawn_stderr_drain(child.stderr.take());
            rpicam_stderr_sink = sink;
            rpicam_err_thread = handle;
            rpicam_proc = Some(child);
        }

        let cmd_vec = self.build_ring_cmd(use_rpicam);
        let mut ff_cmd = Command::new(&cmd_vec[0]);
        ff_cmd.args(&cmd_vec[1..]).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(ref mut rp) = rpicam_proc {
            if let Some(rp_out) = rp.stdout.take() {
                ff_cmd.stdin(Stdio::from(rp_out));
            } else {
                ff_cmd.stdin(Stdio::null());
            }
        } else {
            ff_cmd.stdin(Stdio::piped());
        }

        let mut proc = match ff_cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                if let Some(ref mut rp) = rpicam_proc {
                    stop_process_gracefully(rp, None, false);
                }
                return Err(CameraError::Other(format!("ffmpeg ring failed to spawn: {e}")));
            }
        };

        let (stderr_sink, stderr_thread) = spawn_stderr_drain(proc.stderr.take());
        let mut stdout = proc
            .stdout
            .take()
            .ok_or_else(|| CameraError::Other("ffmpeg ring stdout missing".to_string()))?;
        let stdout_fd = stdout.as_raw_fd();

        let frame_size = (cfg.analysis_width as usize) * (cfg.analysis_height as usize);
        let mut buf: Vec<u8> = Vec::with_capacity(frame_size * 2);
        let mut scratch = vec![0u8; frame_size.max(65536)];
        let mut prev_frame: Option<GrayFrame> = None;

        let mut active_event = false;
        let mut event_start_ts = Instant::now();
        let mut last_motion_ts = Instant::now();
        let mut event_reason = "motion".to_string();
        let mut pinned_segs: Vec<PathBuf> = Vec::new();
        let mut motion_frames = 0usize;
        let mut last_prune = Instant::now();

        let flush_event = |stop_reason: &str,
                           active_event: &mut bool,
                           pinned_segs: &mut Vec<PathBuf>,
                           motion_frames: &mut usize,
                           event_reason: &str| {
            if pinned_segs.is_empty() {
                *active_event = false;
                return;
            }
            let mut segs_copy = pinned_segs.clone();
            if let Some(first) = segs_copy.first().cloned() {
                for s in self.completed_segments() {
                    if s >= first && !segs_copy.contains(&s) {
                        segs_copy.push(s);
                    }
                }
            }
            segs_copy.sort();

            let out_name = format!("motion_{}.mp4", Local::now().format("%Y%m%d_%H%M%S"));
            let out_path = cfg.recordings_dir.join(out_name);
            let m_frames = *motion_frames;
            let reason_tag = event_reason.to_string();
            let stop_r = stop_reason.to_string();
            let seg_secs = cfg.segment_seconds;
            *active_event = false;
            pinned_segs.clear();
            *motion_frames = 0;

            let pinned_arc = Arc::clone(&self.pinned);
            let on_clip = Arc::clone(&on_clip_arc);
            thread::Builder::new()
                .name("ring-assemble".to_string())
                .spawn(move || {
                    match extract_segments_to_mp4(&segs_copy, &out_path, 60.0) {
                        Ok(_) => {
                            let size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
                            let rec = RecordingResult {
                                path: out_path,
                                duration_s: (segs_copy.len() as f64) * seg_secs,
                                file_size: size,
                                stop_reason: stop_r,
                                motion_frames: m_frames,
                                analysis_frames: 0,
                                last_analysis_frame: None,
                            };
                            on_clip(rec, reason_tag);
                        }
                        Err(e) => {
                            tracing::error!("Ring buffer clip assembly failed: {}", e);
                        }
                    }
                    let mut guard = pinned_arc.lock().expect("pinned mutex poisoned");
                    for s in &segs_copy {
                        guard.remove(s);
                    }
                })
                .ok();
        };

        let mut loop_err: Option<CameraError> = None;
        while !stop_flag.load(Ordering::Relaxed) {
            if let Ok(Some(st)) = proc.try_wait() {
                let mut combined = Vec::new();
                combined.extend(rpicam_stderr_sink.lock().unwrap().iter().cloned());
                combined.extend(stderr_sink.lock().unwrap().iter().cloned());
                loop_err = Some(CameraError::Other(format!(
                    "Continuous ring ffmpeg exited (rc={:?}): {}",
                    st.code(),
                    combined.join("\n")
                )));
                break;
            }

            let readable = match poll_fd_readable(stdout_fd, 500) {
                Ok(r) => r,
                Err(_) => break,
            };

            let now = Instant::now();
            if now.duration_since(last_prune).as_secs_f64() >= cfg.segment_seconds.max(2.0) {
                self.prune_segments();
                last_prune = now;
            }

            if active_event {
                if let Some(first) = pinned_segs.first().cloned() {
                    let mut guard = self.pinned.lock().expect("pinned mutex poisoned");
                    for s in self.completed_segments() {
                        if s >= first && !pinned_segs.contains(&s) {
                            pinned_segs.push(s.clone());
                            guard.insert(s);
                        }
                    }
                }
                if now.duration_since(last_motion_ts).as_secs_f64() >= cfg.no_motion_timeout {
                    flush_event(
                        "stillness",
                        &mut active_event,
                        &mut pinned_segs,
                        &mut motion_frames,
                        &event_reason,
                    );
                } else if now.duration_since(event_start_ts).as_secs_f64()
                    >= cfg.sliding_window_chunk_seconds
                {
                    flush_event(
                        "sliding_window",
                        &mut active_event,
                        &mut pinned_segs,
                        &mut motion_frames,
                        &event_reason,
                    );
                }
            }

            if !readable {
                continue;
            }

            let n = match stdout.read(&mut scratch) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            buf.extend_from_slice(&scratch[..n]);

            while buf.len() >= frame_size {
                let raw: Vec<u8> = buf.drain(..frame_size).collect();
                if let Ok(curr) = prepare_frame_from_raw_gray(
                    &raw,
                    cfg.analysis_width,
                    cfg.analysis_height,
                    cfg.blur_radius as f32,
                ) {
                    if let Some(ref prev) = prev_frame {
                        if let Ok(res) = compare_frames(
                            prev,
                            &curr,
                            cfg.pixel_threshold,
                            cfg.motion_area_threshold,
                            cfg.brightness_jump_threshold,
                            &cfg.masks,
                        ) {
                            on_frame_fn(&res, self.get_latest_jpeg());
                            if res.triggered && is_armed_fn() {
                                let now_m = Instant::now();
                                last_motion_ts = now_m;
                                motion_frames += 1;
                                if !active_event {
                                    active_event = true;
                                    event_start_ts = now_m;
                                    event_reason = res.reason.clone();
                                    let need = ((cfg.pre_buffer_seconds
                                        / cfg.segment_seconds.max(1.0))
                                    .ceil() as usize)
                                        .max(1);
                                    let completed = self.completed_segments();
                                    let start = completed.len().saturating_sub(need);
                                    pinned_segs = completed[start..].to_vec();
                                    {
                                        let mut guard =
                                            self.pinned.lock().expect("pinned mutex poisoned");
                                        for s in &pinned_segs {
                                            guard.insert(s.clone());
                                        }
                                    }
                                    if let Some(ref mut cb) = on_motion_start_fn {
                                        cb(&res);
                                    }
                                }
                            }
                        }
                    }
                    prev_frame = Some(curr);
                }
            }
        }

        if active_event {
            flush_event(
                "shutdown",
                &mut active_event,
                &mut pinned_segs,
                &mut motion_frames,
                &event_reason,
            );
        }

        if use_rpicam {
            if let Some(ref mut rp) = rpicam_proc {
                stop_process_gracefully(rp, None, false);
            }
            stop_process_gracefully(&mut proc, Some(stdout), false);
        } else {
            stop_process_gracefully(&mut proc, Some(stdout), true);
        }

        if let Some(h) = stderr_thread {
            let _ = h.join();
        }
        if let Some(h) = rpicam_err_thread {
            let _ = h.join();
        }

        if let Some(err) = loop_err {
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_v4l2_transform_filters() {
        let mut cfg = Config::default();
        assert!(build_v4l2_transform_filters(&cfg).is_empty());

        cfg.rpicam_rotation = 180;
        cfg.rpicam_hflip = true;
        cfg.brightness = 0.25;
        let flts = build_v4l2_transform_filters(&cfg);
        assert_eq!(flts, vec![
            "hflip".to_string(),
            "vflip".to_string(),
            "hflip".to_string(),
            "eq=brightness=0.250:contrast=1.000:saturation=1.000".to_string(),
        ]);
    }

    #[test]
    fn test_audio_filter_and_args() {
        assert_eq!(build_audio_filter(1.0), "aresample=async=1:first_pts=0");
        assert_eq!(
            build_audio_filter(1.5),
            "aresample=async=1:first_pts=0,volume=1.50"
        );
        let args = build_audio_input_args("alsa", "plughw:0,0", 48000);
        assert_eq!(
            args,
            vec!["-f", "alsa", "-thread_queue_size", "1024", "-ac", "1", "-ar", "48000", "-i", "plughw:0,0"]
        );
    }

    #[test]
    fn test_resolve_audio_source_prefixes() {
        let mut cfg = Config {
            audio_enabled: false,
            ..Default::default()
        };
        assert!(resolve_audio_source(&cfg).is_none());

        cfg.audio_enabled = true;
        cfg.audio_device = "pulse:my_mic".to_string();
        assert_eq!(
            resolve_audio_source(&cfg),
            Some(("pulse".to_string(), "my_mic".to_string()))
        );

        cfg.audio_device = "alsa:plughw:1,0".to_string();
        assert_eq!(
            resolve_audio_source(&cfg),
            Some(("alsa".to_string(), "plughw:1,0".to_string()))
        );
    }

    #[test]
    fn test_parse_arecord_line() {
        let line = "card 1: USB [USB Audio], device 0: USB Audio [USB Audio]";
        let parsed = parse_arecord_line(line).unwrap();
        assert_eq!(parsed.0, "1");
        assert_eq!(parsed.1, "USB [USB Audio]");
        assert_eq!(parsed.2, "0");
        assert_eq!(parsed.3, "USB Audio [USB Audio]");
    }

    #[test]
    fn test_snapshot_and_record_cmd_shapes() {
        let cfg = Config {
            backend: "v4l2".to_string(),
            audio_enabled: false,
            ..Default::default()
        };
        let ctrl = WebcamController::new(cfg);

        let snap = ctrl.build_snapshot_cmd();
        assert_eq!(snap[0], "ffmpeg");
        assert!(snap.contains(&"mjpeg".to_string()));
        assert!(snap.contains(&"pipe:1".to_string()));

        let rec = ctrl.build_record_cmd(Path::new("/tmp/out.mp4"), false);
        assert!(rec.contains(&"libx264".to_string()));
        assert!(rec.contains(&"+faststart".to_string()));
        assert!(rec.contains(&"rawvideo".to_string()));

        let rpi_snap = ctrl.build_rpicam_snapshot_cmd("rpicam-still");
        assert_eq!(rpi_snap[0], "rpicam-still");
        assert!(rpi_snap.contains(&"--encoding".to_string()));
    }

    #[test]
    fn test_ring_cmd_and_buffer_ready() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = Config {
            data_dir: tmp.path().to_path_buf(),
            audio_enabled: false,
            segment_seconds: 5.0,
            ..Default::default()
        };

        let ring = ContinuousRingRecorder::new(cfg);
        let cmd = ring.build_ring_cmd(false);
        assert!(cmd.contains(&"mpegts".to_string()));
        assert!(cmd.contains(&"-atomic_writing".to_string()));
        assert!(cmd.contains(&"rawvideo".to_string()));

        fs::create_dir_all(&ring.ring_dir).unwrap();
        fs::write(ring.ring_dir.join("seg_000001.ts"), b"a").unwrap();
        fs::write(ring.ring_dir.join("seg_000002.ts"), b"b").unwrap();
        fs::write(ring.ring_dir.join("seg_000003.ts"), b"c").unwrap();
        // 3 segments -> 2 completed (newest excluded) -> 10.0s
        assert!((ring.buffer_seconds_ready() - 10.0).abs() < 1e-6);
    }
}
