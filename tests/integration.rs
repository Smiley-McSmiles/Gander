use std::fs;

use gander::config::{
    hash_password, load_config, save_config, verify_password, Config, DEFAULT_PBKDF2_ITERATIONS,
};
use gander::service::TrailCamService;
use gander::webui::WebUI;
use serde_json::{json, Value};
use tempfile::TempDir;

#[test]
fn config_toml_roundtrip_and_python_pbkdf2_hash() {
    let dir = TempDir::new().expect("tempdir");
    let cfg_path = dir.path().join("config.toml");

    // Genuine Python hashlib.pbkdf2_hmac('sha256', b'gander-py-pw', bytes.fromhex('00112233445566778899aabbccddeeff'), 200000)
    let py_hash = "pbkdf2_sha256$200000$00112233445566778899aabbccddeeff$f988ccf7c9ba220140db2dfe5be7689f8e84a331bd90cb3da9b741f24a7709fd";
    assert!(verify_password(py_hash, "gander-py-pw"));
    assert!(!verify_password(py_hash, "wrong-pw"));

    let rust_hash = hash_password("rust-pw", DEFAULT_PBKDF2_ITERATIONS);
    assert!(rust_hash.starts_with("pbkdf2_sha256$200000$"));
    assert!(verify_password(&rust_hash, "rust-pw"));

    let raw_toml = format!(
        r#"
[node]
mode = "host"
camera_id = "front-porch"
camera_name = "Front Porch"
cluster_token = "cluster-secret-123"

[camera]
backend = "v4l2"
device = "/dev/video0"
width = 1280
height = 720
framerate = 15

[motion]
pixel_threshold = 14.0
motion_area_threshold = 0.04

[[motion.masks]]
id = "m1"
label = "Porch"
x = 0.1
y = 0.2
w = 0.5
h = 0.6

[recording]
capture_mode = "poll"
max_record_seconds = 90.0

[storage]
recordings_dir = "recordings"
stills_dir = "stills"
data_dir = "data"
max_local_recordings = 250

[ward]
manage_daemon = false
recipient_jid = "alerts@example.org"
sender_jid = "cam@example.org"

[qr]
enabled = true
scan_interval = 2.0

[[qr.rules]]
id = "qr1"
name = "Arm System"
key = "cmd"
value = "arm"
action_type = "arm"
cooldown_seconds = 5.0
enabled = true

[schedule]
enabled = true
grid = ["111111111111111111111111", "111111111111111111111111", "111111111111111111111111", "111111111111111111111111", "111111111111111111111111", "111111111111111111111111", "111111111111111111111111"]

[webui]
enabled = true
host = "127.0.0.1"
port = 8420
local_no_auth = false
password_hash = "{py_hash}"
tile_cameras = ["front-porch", "sat-1"]
"#
    );
    fs::write(&cfg_path, raw_toml).expect("write config.toml");

    let cfg = load_config(Some(&cfg_path), Some(dir.path()), None).expect("load_config");
    assert_eq!(cfg.mode, "host");
    assert_eq!(cfg.camera_id, "front-porch");
    assert_eq!(cfg.camera_name, "Front Porch");
    assert_eq!(cfg.cluster_token, "cluster-secret-123");
    assert_eq!(cfg.webui_tile_cameras, vec!["front-porch", "sat-1"]);
    assert_eq!(cfg.width, 1280);
    assert_eq!(cfg.height, 720);
    assert_eq!(cfg.masks.len(), 1);
    assert_eq!(cfg.masks[0].label, "Porch");
    assert_eq!(cfg.qr_rules.len(), 1);
    assert_eq!(cfg.qr_rules[0].action_type, "arm");
    assert_eq!(cfg.webui_password_hash, py_hash);
    assert!(!cfg.webui_local_no_auth);

    let saved_path = save_config(&cfg, &cfg_path).expect("save_config");
    assert_eq!(saved_path, cfg_path);

    let reloaded = load_config(Some(&cfg_path), Some(dir.path()), None).expect("reload config");
    assert_eq!(reloaded.camera_id, cfg.camera_id);
    assert_eq!(reloaded.cluster_token, cfg.cluster_token);
    assert_eq!(reloaded.masks.len(), 1);
    assert_eq!(reloaded.qr_rules.len(), 1);
    assert_eq!(reloaded.webui_password_hash, py_hash);
    assert!(verify_password(&reloaded.webui_password_hash, "gander-py-pw"));
}

#[tokio::test]
async fn end_to_end_service_and_webui_http() {
    let dir = TempDir::new().expect("tempdir");
    let cfg_path = dir.path().join("config.toml");

    let cfg = Config {
        camera_id: "host-cam".to_string(),
        camera_name: "Host Cam".to_string(),
        recordings_dir: dir.path().join("recordings"),
        stills_dir: dir.path().join("stills"),
        data_dir: dir.path().join("data"),
        manage_ward_daemon: false,
        webui_enabled: true,
        webui_host: "127.0.0.1".to_string(),
        webui_port: 0,
        webui_local_no_auth: false,
        webui_password_hash: hash_password("testpass123", 1000),
        cluster_token: "tok-cluster-xyz".to_string(),
        ..Default::default()
    };
    save_config(&cfg, &cfg_path).expect("save initial config");

    let service = TrailCamService::new(cfg, true, Some(cfg_path.clone()), Some(true))
        .expect("TrailCamService::new");
    let ui = WebUI::new(service.clone());
    assert!(ui.start(), "WebUI failed to start: {:?}", ui.last_error());

    let (host, port) = ui.bound().expect("ui.bound");
    let base = format!("http://{host}:{port}");
    let client = reqwest::Client::new();

    // 1. /api/ping + security headers
    let ping = client
        .get(format!("{base}/api/ping"))
        .send()
        .await
        .expect("GET /api/ping");
    assert_eq!(ping.status(), 200);
    assert_eq!(
        ping.headers().get("server").and_then(|v| v.to_str().ok()),
        Some("Gander/0.2.0")
    );
    assert_eq!(
        ping.headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        ping.headers()
            .get("x-frame-options")
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    let ping_json: Value = ping.json().await.expect("ping json");
    assert_eq!(ping_json["ok"], true);
    assert_eq!(ping_json["result"]["version"], "0.2.0");

    // 2. Index HTML
    let index = client
        .get(format!("{base}/"))
        .send()
        .await
        .expect("GET /");
    assert_eq!(index.status(), 200);
    let index_body = index.text().await.expect("index text");
    assert!(index_body.contains("<title>Gander</title>"));

    // 3. Auth rejection & login
    let unauth = client
        .post(format!("{base}/api/rpc"))
        .json(&json!({ "method": "status.get", "params": {} }))
        .send()
        .await
        .expect("unauth rpc");
    assert_eq!(unauth.status(), 401);

    let bad_login = client
        .post(format!("{base}/api/login"))
        .json(&json!({ "password": "wrong" }))
        .send()
        .await
        .expect("bad login");
    assert_eq!(bad_login.status(), 401);

    let login = client
        .post(format!("{base}/api/login"))
        .json(&json!({ "password": "testpass123" }))
        .send()
        .await
        .expect("login");
    assert_eq!(login.status(), 200);
    let login_json: Value = login.json().await.expect("login json");
    assert_eq!(login_json["ok"], true);
    let token = login_json["result"]["token"]
        .as_str()
        .expect("token string")
        .to_string();

    let rpc = |method: &str, params: Value| {
        let client = &client;
        let base = &base;
        let token = &token;
        let method = method.to_string();
        async move {
            let resp = client
                .post(format!("{base}/api/rpc"))
                .bearer_auth(token)
                .json(&json!({ "method": method, "params": params }))
                .send()
                .await
                .expect("rpc request");
            assert_eq!(resp.status(), 200);
            let v: Value = resp.json().await.expect("rpc json");
            assert_eq!(v["ok"], true, "RPC {method} failed: {v}");
            v["result"].clone()
        }
    };

    // 4. Core RPCs: status.get, cameras.list, config.get, config.update
    let status = rpc("status.get", json!({})).await;
    assert_eq!(status["version"], "0.2.0");
    assert_eq!(status["camera"]["camera_id"], "host-cam");

    let cams = rpc("cameras.list", json!({})).await;
    assert!(cams["cameras"].is_array());
    assert!(!cams["cameras"].as_array().unwrap().is_empty());

    let cfg_get = rpc("config.get", json!({})).await;
    assert_eq!(cfg_get["node"]["camera_id"], "host-cam");
    assert!(cfg_get["webui"]["password_hash"].is_null());
    assert_eq!(cfg_get["webui"]["password_set"], true);

    let updated = rpc(
        "config.update",
        json!({ "recording": { "max_record_seconds": 75.0 } }),
    )
    .await;
    assert_eq!(updated["recording"]["max_record_seconds"], 75.0);

    // 5. QR rule CRUD + test
    let saved_qr = rpc(
        "qr.save_rule",
        json!({
            "id": "rule-test",
            "name": "Log Test",
            "key": "cmd",
            "value": "ping",
            "action_type": "command",
            "command": "true",
            "enabled": true
        }),
    )
    .await;
    assert_eq!(saved_qr["rule"]["id"], "rule-test");

    let qr_list = rpc("qr.list", json!({})).await;
    assert_eq!(qr_list["rules"].as_array().unwrap().len(), 1);

    let qr_test = rpc(
        "qr.test_rule",
        json!({ "id": "rule-test", "sample_raw": "cmd=ping" }),
    )
    .await;
    assert_eq!(qr_test["ok"], true);
    assert_eq!(qr_test["rule_id"], "rule-test");

    let qr_del = rpc("qr.delete_rule", json!({ "id": "rule-test" })).await;
    assert_eq!(qr_del["ok"], true);

    // 6. Satellite register -> heartbeat -> config -> motion -> upload
    let reg = client
        .post(format!("{base}/api/nodes/register"))
        .bearer_auth("tok-cluster-xyz")
        .json(&json!({
            "camera_id": "sat-1",
            "name": "Driveway",
            "version": "0.2.0",
            "capabilities": { "backend": "v4l2" }
        }))
        .send()
        .await
        .expect("register satellite");
    assert_eq!(reg.status(), 200);
    let reg_json: Value = reg.json().await.expect("register json");
    assert_eq!(reg_json["ok"], true);

    let hb = client
        .post(format!("{base}/api/nodes/heartbeat"))
        .bearer_auth("tok-cluster-xyz")
        .json(&json!({
            "camera_id": "sat-1",
            "armed": true,
            "camera_enabled": true,
            "status": { "fps": 15.0 }
        }))
        .send()
        .await
        .expect("heartbeat");
    assert_eq!(hb.status(), 200);

    let node_cfg = client
        .get(format!("{base}/api/nodes/sat-1/config"))
        .bearer_auth("tok-cluster-xyz")
        .send()
        .await
        .expect("node config");
    assert_eq!(node_cfg.status(), 200);
    let node_cfg_json: Value = node_cfg.json().await.expect("node cfg json");
    assert!(node_cfg_json["config_version"].is_string());

    let motion = client
        .post(format!("{base}/api/nodes/sat-1/motion"))
        .bearer_auth("tok-cluster-xyz")
        .json(&json!({ "reason": "motion", "changed_ratio": 0.08 }))
        .send()
        .await
        .expect("node motion");
    assert_eq!(motion.status(), 200);

    let payload: Vec<u8> = (0..1024).map(|i| (i % 251) as u8).collect();
    let upload = client
        .post(format!("{base}/api/nodes/sat-1/upload"))
        .bearer_auth("tok-cluster-xyz")
        .header("x-camera-name", "Driveway")
        .header("x-media-kind", "video")
        .header("x-filename", "sat_clip.mp4")
        .header("x-duration", "4.5")
        .body(payload.clone())
        .send()
        .await
        .expect("upload");
    assert_eq!(upload.status(), 200);
    let upload_json: Value = upload.json().await.expect("upload json");
    assert_eq!(upload_json["ok"], true);
    let media_id = upload_json["media"]["id"].as_i64().expect("media.id");

    // 7. media.list + Range 206 serving + media.delete
    let media_list = rpc("media.list", json!({ "camera_id": "sat-1" })).await;
    assert_eq!(media_list["items"].as_array().unwrap().len(), 1);

    let range_resp = client
        .get(format!("{base}/api/media/{media_id}"))
        .bearer_auth(&token)
        .header("Range", "bytes=100-199")
        .send()
        .await
        .expect("range 206");
    assert_eq!(range_resp.status(), 206);
    assert_eq!(
        range_resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 100-199/1024")
    );
    let slice = range_resp.bytes().await.expect("range bytes");
    assert_eq!(slice.as_ref(), &payload[100..200]);

    let del = rpc("media.delete", json!({ "id": media_id })).await;
    assert_eq!(del["ok"], true);

    // 8. Logout invalidates token
    let logout = client
        .post(format!("{base}/api/logout"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("logout");
    assert_eq!(logout.status(), 200);

    let after_logout = client
        .post(format!("{base}/api/rpc"))
        .bearer_auth(&token)
        .json(&json!({ "method": "status.get", "params": {} }))
        .send()
        .await
        .expect("after logout");
    assert_eq!(after_logout.status(), 401);

    ui.stop();
    service.shutdown();
}
