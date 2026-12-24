use crate::camera::{ContinuousRingRecorder, RecordingResult, WebcamController};
use crate::config::{
    hash_password, load_config, save_config, Config, DEFAULT_PBKDF2_ITERATIONS,
};
use crate::motion::{compare_frames, prepare_frame_from_jpeg, MotionResult};
use crate::qr::{match_qr_rule, qr_backend_available, scan_qr_codes, QRTriggerEngine};
use crate::service::TrailCamService;
use crate::ward::{WardManager, WardRpcClient};
use crate::webui::WebUI;
use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};
use std::env;
use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Clone, Args)]
pub struct CommonArgs {
    #[arg(long, value_name = "PATH", help = "Path to config.toml")]
    pub config: Option<PathBuf>,

    #[arg(long, value_name = "PROFILE", help = "Ward profile name")]
    pub ward_profile: Option<String>,

    #[arg(long, value_name = "PATH", help = "Explicit Ward Unix socket path")]
    pub ward_socket: Option<String>,

    #[arg(
        long,
        help = "Attach to an already-running Ward socket instead of spawning ward --headless"
    )]
    pub no_manage_ward: bool,

    #[arg(short, long, help = "Enable debug logging")]
    pub verbose: bool,
}

#[derive(Debug, Parser)]
#[command(
    name = "gander",
    version = crate::VERSION,
    about = "Autonomous trail-cam security camera with rpicam, sliding-window buffer, host/satellite clustering, QR triggers, Ward delivery, and Libadwaita Web UI"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    #[command(about = "Run the trail-cam service & Web UI (default)")]
    Run {
        #[command(flatten)]
        common: CommonArgs,

        #[arg(long, help = "Do not start Ward or send videos")]
        dry_run: bool,

        #[arg(long, value_parser = ["host", "dumb"], help = "Node mode: host or dumb satellite")]
        mode: Option<String>,

        #[arg(long, value_parser = ["auto", "v4l2", "rpicam"], help = "Camera backend")]
        backend: Option<String>,

        #[arg(long, value_parser = ["poll", "continuous"], help = "Capture mode")]
        capture_mode: Option<String>,

        #[arg(long, help = "Seconds between snapshots")]
        poll_interval: Option<f64>,

        #[arg(long, help = "Seconds of stillness before stopping recording")]
        no_motion_timeout: Option<f64>,

        #[arg(long, help = "Maximum recording duration in seconds")]
        max_record_seconds: Option<f64>,

        #[arg(long, help = "Fraction of changed pixels required to trigger (0..1)")]
        motion_threshold: Option<f64>,

        #[arg(long, help = "V4L2 video device (e.g. /dev/video0)")]
        device: Option<String>,

        #[arg(long, help = "Web UI listening port (default: 8420)")]
        webui_port: Option<u16>,

        #[arg(long, help = "Disable the embedded Web UI server")]
        no_webui: bool,
    },

    #[command(about = "Bootstrap Ward profile from the configured secret file (ward.secret) and verify XMPP/Matrix connection")]
    Setup {
        #[command(flatten)]
        common: CommonArgs,
    },

    #[command(about = "Query running Ward daemon status")]
    Status {
        #[command(flatten)]
        common: CommonArgs,
    },

    #[command(
        name = "webui-password",
        about = "Set or clear the Web UI password in config.toml"
    )]
    WebuiPassword {
        #[command(flatten)]
        common: CommonArgs,

        #[arg(long, help = "Clear the Web UI password")]
        clear: bool,
    },

    #[command(
        name = "test-camera",
        about = "Capture 2 snapshots and record a short test MP4 clip"
    )]
    TestCamera {
        #[command(flatten)]
        common: CommonArgs,

        #[arg(long, value_parser = ["auto", "v4l2", "rpicam"], help = "Camera backend")]
        backend: Option<String>,

        #[arg(long, help = "V4L2 video device")]
        device: Option<String>,

        #[arg(
            long,
            default_value_t = 3.0,
            help = "Test recording duration in seconds (default: 3.0)"
        )]
        duration: f64,

        #[arg(long, help = "Output MP4 path (default: recordings/test_camera.mp4)")]
        output: Option<PathBuf>,

        #[arg(long, help = "Test continuous ring buffer capture & extraction")]
        continuous: bool,
    },

    #[command(
        name = "test-qr",
        about = "Scan an image for QR codes and evaluate configured rules"
    )]
    TestQr {
        #[command(flatten)]
        common: CommonArgs,

        #[arg(help = "Path to image file to scan")]
        image: PathBuf,

        #[arg(long, help = "Actually execute matched QR rules")]
        execute: bool,
    },

    #[command(name = "test-send", about = "Send a file to recipient_jid via Ward")]
    TestSend {
        #[command(flatten)]
        common: CommonArgs,

        #[arg(help = "Path to file to send")]
        path: PathBuf,

        #[arg(long, default_value = "Gander test clip", help = "Message caption")]
        caption: String,
    },
}

impl Command {
    fn common(&self) -> &CommonArgs {
        match self {
            Command::Run { common, .. }
            | Command::Setup { common }
            | Command::Status { common }
            | Command::WebuiPassword { common, .. }
            | Command::TestCamera { common, .. }
            | Command::TestQr { common, .. }
            | Command::TestSend { common, .. } => common,
        }
    }
}

pub fn init_tracing(verbose: bool) {
    let default_level = if verbose { "debug" } else { "info" };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();
}

pub fn normalize_args(args: Vec<String>) -> Vec<String> {
    if args.is_empty() {
        return vec!["gander".to_string(), "run".to_string()];
    }
    let known = [
        "run",
        "setup",
        "status",
        "webui-password",
        "test-camera",
        "test-qr",
        "test-send",
        "help",
    ];
    let mut out = Vec::with_capacity(args.len() + 1);
    out.push(args[0].clone());
    if args.len() == 1 {
        out.push("run".to_string());
        return out;
    }
    let first = args[1].as_str();
    if !known.contains(&first) && !matches!(first, "-h" | "--help" | "-V" | "--version") {
        out.push("run".to_string());
    }
    out.extend_from_slice(&args[1..]);
    out
}

fn expand_tilde(p: &std::path::Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    p.to_path_buf()
}

pub fn resolve_config_path(common: &CommonArgs) -> PathBuf {
    if let Some(ref p) = common.config {
        let exp = expand_tilde(p);
        return exp.canonicalize().unwrap_or(exp);
    }
    if let Ok(env_cfg) = env::var("GANDER_CONFIG") {
        let trimmed = env_cfg.trim();
        if !trimmed.is_empty() {
            let exp = expand_tilde(&PathBuf::from(trimmed));
            return exp.canonicalize().unwrap_or(exp);
        }
    }
    env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("config.toml")
}

fn load_from_command(cmd: &Command) -> anyhow::Result<Config> {
    let common = cmd.common();
    let mut overrides = serde_json::Map::new();

    if let Some(ref p) = common.ward_profile {
        overrides.insert("ward_profile".to_string(), json!(p));
    }
    if let Some(ref s) = common.ward_socket {
        overrides.insert("ward_socket".to_string(), json!(s));
    }
    if common.no_manage_ward {
        overrides.insert("manage_ward_daemon".to_string(), json!(false));
    }

    match cmd {
        Command::Run {
            mode,
            backend,
            capture_mode,
            poll_interval,
            no_motion_timeout,
            max_record_seconds,
            motion_threshold,
            device,
            webui_port,
            ..
        } => {
            if let Some(v) = mode {
                overrides.insert("mode".to_string(), json!(v));
            }
            if let Some(v) = backend {
                overrides.insert("backend".to_string(), json!(v));
            }
            if let Some(v) = capture_mode {
                overrides.insert("capture_mode".to_string(), json!(v));
            }
            if let Some(v) = poll_interval {
                overrides.insert("poll_interval".to_string(), json!(v));
            }
            if let Some(v) = no_motion_timeout {
                overrides.insert("no_motion_timeout".to_string(), json!(v));
            }
            if let Some(v) = max_record_seconds {
                overrides.insert("max_record_seconds".to_string(), json!(v));
            }
            if let Some(v) = motion_threshold {
                overrides.insert("motion_area_threshold".to_string(), json!(v));
            }
            if let Some(v) = device {
                overrides.insert("device".to_string(), json!(v));
            }
            if let Some(v) = webui_port {
                overrides.insert("webui_port".to_string(), json!(v));
            }
        }
        Command::TestCamera {
            backend, device, ..
        } => {
            if let Some(v) = backend {
                overrides.insert("backend".to_string(), json!(v));
            }
            if let Some(v) = device {
                overrides.insert("device".to_string(), json!(v));
            }
        }
        _ => {}
    }

    let ov_val = if overrides.is_empty() {
        None
    } else {
        Some(Value::Object(overrides))
    };

    if let Some(ref explicit) = common.config {
        let exp = expand_tilde(explicit);
        return load_config(Some(&exp), None, ov_val.as_ref());
    }

    if let Ok(env_cfg) = env::var("GANDER_CONFIG") {
        let trimmed = env_cfg.trim();
        if !trimmed.is_empty() {
            let exp = expand_tilde(&PathBuf::from(trimmed));
            if exp.is_file() {
                return load_config(Some(&exp), None, ov_val.as_ref());
            }
            return load_config(None, exp.parent(), ov_val.as_ref());
        }
    }

    load_config(None, None, ov_val.as_ref())
}

fn cmd_run(cmd: &Command, cfg: Config) -> i32 {
    let Command::Run {
        common,
        dry_run,
        no_webui,
        ..
    } = cmd
    else {
        return 1;
    };

    let cfg_path = resolve_config_path(common);
    let enable_webui = if *no_webui { Some(false) } else { None };
    let svc = match TrailCamService::new(cfg, *dry_run, Some(cfg_path), enable_webui) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Error: {e}");
            return 1;
        }
    };

    TrailCamService::install_signal_handlers();
    if let Err(e) = svc.start_background() {
        eprintln!("Error: {e}");
        svc.shutdown();
        return 1;
    }

    let ui_opt = if svc.want_webui() {
        let ui = WebUI::new(Arc::clone(&svc));
        if ui.start() {
            Some(ui)
        } else {
            None
        }
    } else {
        None
    };

    svc.wait_for_shutdown();
    if let Some(ui) = ui_opt {
        ui.stop();
    }
    svc.shutdown();
    0
}

fn cmd_setup(cfg: Config) -> i32 {
    let ward = WardManager::new(cfg);
    let res = (|| -> anyhow::Result<Value> {
        ward.ensure_configured()?;
        Ok(ward.ensure_running(None)?)
    })();
    ward.stop();
    match res {
        Ok(st) => {
            println!("{}", serde_json::to_string_pretty(&st).unwrap_or_default());
            0
        }
        Err(e) => {
            eprintln!("Setup failed: {e}");
            1
        }
    }
}

fn cmd_status(cfg: Config) -> i32 {
    let ward = WardManager::new(cfg);
    let client = WardRpcClient::new(ward.socket_path());
    match client.status(Duration::from_secs(5)) {
        Ok(st) => {
            println!("{}", serde_json::to_string_pretty(&st).unwrap_or_default());
            0
        }
        Err(e) => {
            eprintln!("Status failed: {e}");
            1
        }
    }
}

fn cmd_webui_password(common: &CommonArgs, clear: bool, mut cfg: Config) -> i32 {
    let cfg_path = resolve_config_path(common);
    if clear {
        cfg.webui_password_hash.clear();
        if let Err(e) = save_config(&cfg, &cfg_path) {
            eprintln!("Failed to save config: {e}");
            return 1;
        }
        println!("Cleared Web UI password in {}", cfg_path.display());
        return 0;
    }

    let pw = if io::stdin().is_terminal() {
        let p1 = match rpassword::prompt_password("New Web UI password: ") {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Failed reading password: {e}");
                return 1;
            }
        };
        let p2 = match rpassword::prompt_password("Confirm password: ") {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Failed reading password: {e}");
                return 1;
            }
        };
        if p1 != p2 {
            eprintln!("Passwords do not match");
            return 1;
        }
        p1
    } else {
        let mut buf = String::new();
        if let Err(e) = io::stdin().read_to_string(&mut buf) {
            eprintln!("Failed reading stdin: {e}");
            return 1;
        }
        buf.trim().to_string()
    };

    if pw.is_empty() {
        eprintln!("Password cannot be empty (use --clear to remove)");
        return 1;
    }

    cfg.webui_password_hash = hash_password(&pw, DEFAULT_PBKDF2_ITERATIONS);
    if let Err(e) = save_config(&cfg, &cfg_path) {
        eprintln!("Failed to save config: {e}");
        return 1;
    }
    println!("Saved Web UI password hash to {}", cfg_path.display());
    0
}

fn cmd_test_camera(
    duration: f64,
    output: Option<PathBuf>,
    continuous: bool,
    cfg: Config,
) -> i32 {
    let duration = duration.max(1.0);
    let out_path = output.unwrap_or_else(|| cfg.recordings_dir.join("test_camera.mp4"));

    if continuous {
        let mut ring_cfg = cfg.clone();
        ring_cfg.segment_seconds = duration.min(2.0);
        ring_cfg.pre_buffer_seconds = duration.max(4.0);
        let ring = ContinuousRingRecorder::new(ring_cfg);
        let stop_ev = Arc::new(AtomicBool::new(false));
        let frames_seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        println!(
            "Testing continuous ring buffer ({}) for {:.1}s...",
            ring.backend(),
            duration + 2.5
        );
        let stop_clone = Arc::clone(&stop_ev);
        thread::spawn(move || {
            thread::sleep(Duration::from_secs_f64(duration + 2.5));
            stop_clone.store(true, Ordering::Relaxed);
        });

        let frames_clone = Arc::clone(&frames_seen);
        let loop_res = ring.run_loop(
            &stop_ev,
            || false,
            move |_res: &MotionResult, _jpg: Option<Vec<u8>>| {
                frames_clone.fetch_add(1, Ordering::Relaxed);
            },
            |_res: RecordingResult, _reason: String| {},
            None::<fn(&MotionResult)>,
        );
        if let Err(e) = loop_res {
            eprintln!("Continuous camera test failed: {e}");
            return 1;
        }
        match ring.save_last_seconds(duration, &out_path) {
            Ok(res) => {
                println!(
                    "Continuous buffer OK: path={}, duration={:.2}s, size={} bytes, analysis_frames={}",
                    res.path.display(),
                    res.duration_s,
                    res.file_size,
                    frames_seen.load(Ordering::Relaxed)
                );
                return 0;
            }
            Err(e) => {
                eprintln!("Continuous camera test failed: {e}");
                return 1;
            }
        }
    }

    let cam = WebcamController::new(cfg.clone());
    println!("Capturing snapshot 1 ({})...", cam.backend());
    let snap1 = match cam.capture_snapshot(15.0) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Camera test failed: {e}");
            return 1;
        }
    };
    let f1 = match prepare_frame_from_jpeg(&snap1, cfg.analysis_width, cfg.analysis_height, cfg.blur_radius as f32) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Camera test failed: {e}");
            return 1;
        }
    };
    thread::sleep(Duration::from_secs(1));
    println!("Capturing snapshot 2 ({})...", cam.backend());
    let snap2 = match cam.capture_snapshot(15.0) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Camera test failed: {e}");
            return 1;
        }
    };
    let f2 = match prepare_frame_from_jpeg(&snap2, cfg.analysis_width, cfg.analysis_height, cfg.blur_radius as f32) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Camera test failed: {e}");
            return 1;
        }
    };
    let diff = match compare_frames(
        &f1,
        &f2,
        cfg.pixel_threshold,
        cfg.motion_area_threshold,
        cfg.brightness_jump_threshold,
        &cfg.masks,
    ) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Camera test failed: {e}");
            return 1;
        }
    };
    println!(
        "Snapshots OK: changed={:.4}, mean_diff={:.2}, brightness_delta={:.2}, triggered={} ({})",
        diff.changed_ratio, diff.mean_diff, diff.brightness_delta, diff.triggered, diff.reason
    );

    let mut rec_cfg = cfg;
    rec_cfg.min_record_seconds = duration;
    rec_cfg.max_record_seconds = duration;
    rec_cfg.no_motion_timeout = duration + 5.0;
    let rec_cam = WebcamController::new(rec_cfg);
    println!("Recording {:.1}s test clip to {}...", duration, out_path.display());
    let stop_ev = AtomicBool::new(false);
    match rec_cam.record_until_still(&out_path, &stop_ev, None::<fn(&MotionResult)>) {
        Ok(res) => {
            println!(
                "Recording OK: path={}, duration={:.2}s, size={} bytes, stop_reason={}, analysis_frames={}, motion_frames={}",
                res.path.display(),
                res.duration_s,
                res.file_size,
                res.stop_reason,
                res.analysis_frames,
                res.motion_frames
            );
            0
        }
        Err(e) => {
            eprintln!("Camera test failed: {e}");
            1
        }
    }
}

fn cmd_test_qr(image: PathBuf, execute: bool, cfg: Config) -> i32 {
    let img_path = expand_tilde(&image);
    if !img_path.is_file() {
        eprintln!("Image not found: {}", img_path.display());
        return 1;
    }
    let backend = qr_backend_available();
    let Ok(data) = std::fs::read(&img_path) else {
        eprintln!("Failed reading image: {}", img_path.display());
        return 1;
    };
    let codes = scan_qr_codes(&data, 5.0);
    println!("QR backend: {}", backend);
    println!("Decoded codes ({}): {:?}", codes.len(), codes);
    let engine = QRTriggerEngine::new();
    let cam_id = cfg.effective_camera_id();
    for code in &codes {
        for rule in &cfg.qr_rules {
            if let Some(m) = match_qr_rule(code, rule) {
                println!(
                    "MATCH rule '{}' ({}): key={:?} value={:?}",
                    rule.name, rule.action_type, m.matched_key, m.matched_value
                );
                if execute {
                    let res = engine.execute_match(&m, &cam_id, None);
                    println!("EXEC: {}", serde_json::to_string_pretty(&res).unwrap_or_default());
                }
            }
        }
    }
    0
}

fn cmd_test_send(path: PathBuf, caption: String, cfg: Config) -> i32 {
    let file_path = expand_tilde(&path);
    if !file_path.is_file() {
        eprintln!("File not found: {}", file_path.display());
        return 1;
    }
    let ward = WardManager::new(cfg);
    let res = ward.send_video(&file_path, &caption, None);
    ward.stop();
    match res {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            0
        }
        Err(e) => {
            eprintln!("Send failed: {e}");
            1
        }
    }
}

pub fn run_from_args(raw_args: Vec<String>) -> i32 {
    let normalized = normalize_args(raw_args);
    let cli = match Cli::try_parse_from(normalized) {
        Ok(c) => c,
        Err(e) => {
            let code = if e.use_stderr() { 2 } else { 0 };
            let _ = e.print();
            return code;
        }
    };

    init_tracing(cli.command.common().verbose);

    let cfg = match load_from_command(&cli.command) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Error: {e}");
            return 1;
        }
    };

    match cli.command {
        Command::Setup { .. } => cmd_setup(cfg),
        Command::Status { .. } => cmd_status(cfg),
        Command::WebuiPassword { common, clear } => cmd_webui_password(&common, clear, cfg),
        Command::TestCamera {
            duration,
            output,
            continuous,
            ..
        } => cmd_test_camera(duration, output, continuous, cfg),
        Command::TestQr { image, execute, .. } => cmd_test_qr(image, execute, cfg),
        Command::TestSend { path, caption, .. } => cmd_test_send(path, caption, cfg),
        cmd @ Command::Run { .. } => cmd_run(&cmd, cfg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_args_defaults_to_run() {
        assert_eq!(
            normalize_args(vec!["gander".into()]),
            vec!["gander", "run"]
        );
        assert_eq!(
            normalize_args(vec!["gander".into(), "--mode".into(), "dumb".into()]),
            vec!["gander", "run", "--mode", "dumb"]
        );
        assert_eq!(
            normalize_args(vec!["gander".into(), "status".into()]),
            vec!["gander", "status"]
        );
        assert_eq!(
            normalize_args(vec!["gander".into(), "--help".into()]),
            vec!["gander", "--help"]
        );
    }

    #[test]
    fn test_cli_parses_all_subcommands() {
        let c1 = Cli::try_parse_from(normalize_args(vec![
            "gander".into(),
            "--dry-run".into(),
            "--webui-port".into(),
            "9000".into(),
        ]))
        .unwrap();
        assert!(matches!(
            c1.command,
            Command::Run {
                dry_run: true,
                webui_port: Some(9000),
                ..
            }
        ));

        let c2 = Cli::try_parse_from(["gander", "webui-password", "--clear"]).unwrap();
        assert!(matches!(
            c2.command,
            Command::WebuiPassword { clear: true, .. }
        ));

        let c3 = Cli::try_parse_from(["gander", "test-qr", "img.jpg", "--execute"]).unwrap();
        assert!(matches!(c3.command, Command::TestQr { execute: true, .. }));
    }
}
