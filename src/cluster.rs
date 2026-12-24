use crate::config::Config;
use base64::{engine::general_purpose::STANDARD as B64_STANDARD, Engine as _};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
#[error("{0}")]
pub struct ClusterError(pub String);

#[derive(Debug, Clone)]
struct SpoolItem {
    path: PathBuf,
    kind: String,
    caption: String,
    duration_s: f64,
    trigger_reason: String,
    attempts: u32,
}

struct SpoolerState {
    tx: Option<Sender<SpoolItem>>,
    thread: Option<JoinHandle<()>>,
}

pub struct SatelliteClient {
    config: Arc<Mutex<Config>>,
    http: reqwest::Client,
    rt: Arc<tokio::runtime::Runtime>,
    stop: Arc<AtomicBool>,
    spooler: Mutex<SpoolerState>,
}

impl SatelliteClient {
    pub fn new(config: Config) -> Self {
        let http = reqwest::Client::builder()
            .use_rustls_tls()
            .build()
            .expect("failed to build reqwest rustls client");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("failed to build tokio runtime for SatelliteClient");
        Self {
            config: Arc::new(Mutex::new(config)),
            http,
            rt: Arc::new(rt),
            stop: Arc::new(AtomicBool::new(false)),
            spooler: Mutex::new(SpoolerState {
                tx: None,
                thread: None,
            }),
        }
    }

    pub fn update_config(&self, config: Config) {
        *self.config.lock().expect("cluster config mutex poisoned") = config;
    }

    fn cfg_snapshot(&self) -> Config {
        self.config
            .lock()
            .expect("cluster config mutex poisoned")
            .clone()
    }

    pub fn host_url(&self) -> String {
        self.cfg_snapshot()
            .host_url
            .trim()
            .trim_end_matches('/')
            .to_string()
    }

    fn auth_headers(&self, cfg: &Config) -> HeaderMap {
        let mut headers = HeaderMap::new();
        let token = cfg.cluster_token.trim();
        if !token.is_empty() {
            if let Ok(val) = HeaderValue::from_str(&format!("Bearer {token}")) {
                headers.insert(AUTHORIZATION, val);
            }
        }
        headers
    }

    fn request_json(
        &self,
        method: reqwest::Method,
        path: &str,
        payload: Option<Value>,
        timeout_secs: f64,
    ) -> Result<Value, ClusterError> {
        let cfg = self.cfg_snapshot();
        let base = cfg.host_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err(ClusterError(
                "host_url is not configured for dumb/satellite mode".to_string(),
            ));
        }
        let url = format!("{base}{path}");
        let headers = self.auth_headers(&cfg);
        let client = self.http.clone();
        let timeout = Duration::from_secs_f64(timeout_secs.max(1.0));

        self.rt.block_on(async move {
            let mut req = client.request(method, &url).headers(headers).timeout(timeout);
            if let Some(body) = payload {
                req = req.json(&body);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| ClusterError(format!("Host request {path} failed: {e}")))?;
            let status = resp.status();
            let text = resp
                .text()
                .await
                .map_err(|e| ClusterError(format!("Host response {path} read failed: {e}")))?;
            if !status.is_success() {
                let preview: String = text.chars().take(300).collect();
                return Err(ClusterError(format!(
                    "Host HTTP {} on {path}: {preview}",
                    status.as_u16()
                )));
            }
            if text.trim().is_empty() {
                return Ok(json!({}));
            }
            serde_json::from_str(&text)
                .map_err(|e| ClusterError(format!("Host request {path} failed: {e}")))
        })
    }

    pub fn register(
        &self,
        capabilities: Value,
        reported_config: Option<Value>,
    ) -> Result<Value, ClusterError> {
        let cfg = self.cfg_snapshot();
        let payload = json!({
            "camera_id": cfg.effective_camera_id(),
            "name": cfg.effective_camera_name(),
            "mode": "dumb",
            "capabilities": capabilities,
            "reported_config": reported_config.unwrap_or_else(|| json!({})),
        });
        self.request_json(reqwest::Method::POST, "/api/nodes/register", Some(payload), 15.0)
    }

    pub fn heartbeat(
        &self,
        status: Value,
        latest_jpeg: Option<&[u8]>,
        reported_config: Option<Value>,
        capabilities: Option<Value>,
    ) -> Result<Value, ClusterError> {
        let cfg = self.cfg_snapshot();
        let mut payload = json!({
            "camera_id": cfg.effective_camera_id(),
            "name": cfg.effective_camera_name(),
            "status": status,
        });
        if let Some(obj) = payload.as_object_mut() {
            if let Some(rc) = reported_config {
                obj.insert("reported_config".to_string(), rc);
            }
            if let Some(caps) = capabilities {
                obj.insert("capabilities".to_string(), caps);
            }
            if let Some(jpeg) = latest_jpeg.filter(|b| !b.is_empty()) {
                obj.insert(
                    "snapshot_b64".to_string(),
                    Value::String(B64_STANDARD.encode(jpeg)),
                );
            }
        }
        self.request_json(
            reqwest::Method::POST,
            "/api/nodes/heartbeat",
            Some(payload),
            15.0,
        )
    }

    pub fn fetch_remote_config(&self) -> Result<Value, ClusterError> {
        let cfg = self.cfg_snapshot();
        let cid_raw = cfg.effective_camera_id();
        let cid = urlencoding::encode(&cid_raw);
        self.request_json(
            reqwest::Method::GET,
            &format!("/api/nodes/{cid}/config"),
            None,
            15.0,
        )
    }

    pub fn notify_motion(
        &self,
        reason: &str,
        changed_ratio: f64,
        mean_diff: f64,
    ) -> Result<Value, ClusterError> {
        let cfg = self.cfg_snapshot();
        let cid_raw = cfg.effective_camera_id();
        let cid = urlencoding::encode(&cid_raw);
        let payload = json!({
            "camera_id": cid_raw,
            "camera_name": cfg.effective_camera_name(),
            "reason": reason,
            "changed_ratio": (changed_ratio * 100000.0).round() / 100000.0,
            "mean_diff": (mean_diff * 1000.0).round() / 1000.0,
        });
        self.request_json(
            reqwest::Method::POST,
            &format!("/api/nodes/{cid}/motion"),
            Some(payload),
            10.0,
        )
    }

    pub fn upload_media(
        &self,
        path: &Path,
        kind: &str,
        caption: &str,
        duration_s: f64,
        trigger_reason: &str,
        timeout_secs: f64,
    ) -> Result<Value, ClusterError> {
        let cfg = self.cfg_snapshot();
        let base = cfg.host_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err(ClusterError(
                "host_url is not configured for dumb/satellite mode".to_string(),
            ));
        }
        if !path.is_file() {
            return Err(ClusterError(format!(
                "Media file missing: {}",
                path.display()
            )));
        }
        let data = fs::read(path)
            .map_err(|e| ClusterError(format!("Failed reading media file: {e}")))?;

        let cid_raw = cfg.effective_camera_id();
        let cid = urlencoding::encode(&cid_raw);
        let url = format!("{base}/api/nodes/{cid}/upload");

        let mut headers = self.auth_headers(&cfg);
        let ct = if kind == "video" {
            "video/mp4"
        } else {
            "image/jpeg"
        };
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(ct));

        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("upload.bin");
        let dur_str = format!("{duration_s:.2}");
        let cam_name = cfg.effective_camera_name();
        let custom_headers = [
            ("X-Camera-Id", cid_raw.as_str()),
            ("X-Camera-Name", cam_name.as_str()),
            ("X-Media-Kind", kind),
            ("X-Filename", fname),
            ("X-Caption", caption),
            ("X-Duration", dur_str.as_str()),
            ("X-Trigger-Reason", trigger_reason),
        ];
        for (k, v) in custom_headers {
            if let (Ok(hn), Ok(hv)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                headers.insert(hn, hv);
            }
        }

        let client = self.http.clone();
        let timeout = Duration::from_secs_f64(timeout_secs.max(5.0));
        self.rt.block_on(async move {
            let resp = client
                .post(&url)
                .headers(headers)
                .timeout(timeout)
                .body(data)
                .send()
                .await
                .map_err(|e| ClusterError(format!("Host upload failed: {e}")))?;
            let status = resp.status();
            let text = resp
                .text()
                .await
                .map_err(|e| ClusterError(format!("Host upload read failed: {e}")))?;
            if !status.is_success() {
                let preview: String = text.chars().take(300).collect();
                return Err(ClusterError(format!(
                    "Host upload HTTP {}: {preview}",
                    status.as_u16()
                )));
            }
            if text.trim().is_empty() {
                return Ok(json!({ "ok": true }));
            }
            serde_json::from_str(&text)
                .map_err(|e| ClusterError(format!("Host upload failed: {e}")))
        })
    }

    pub fn enqueue_media(
        self: &Arc<Self>,
        path: PathBuf,
        kind: String,
        caption: String,
        duration_s: f64,
        trigger_reason: String,
    ) {
        let item = SpoolItem {
            path,
            kind,
            caption,
            duration_s,
            trigger_reason,
            attempts: 0,
        };

        let mut guard = self.spooler.lock().expect("spooler mutex poisoned");
        let need_spawn = guard.thread.is_none() || guard.tx.is_none();
        if need_spawn {
            self.stop.store(false, Ordering::Relaxed);
            let (tx, rx) = mpsc::channel::<SpoolItem>();
            let self_arc = Arc::clone(self);
            let tx_clone = tx.clone();
            let handle = thread::Builder::new()
                .name("satellite-uploader".to_string())
                .spawn(move || {
                    Self::spool_worker(self_arc, rx, tx_clone);
                })
                .expect("failed spawning satellite-uploader");
            guard.tx = Some(tx);
            guard.thread = Some(handle);
        }
        if let Some(ref tx) = guard.tx {
            let _ = tx.send(item);
        }
    }

    fn spool_worker(
        client: Arc<Self>,
        rx: Receiver<SpoolItem>,
        requeue_tx: Sender<SpoolItem>,
    ) {
        while !client.stop.load(Ordering::Relaxed) {
            let mut item = match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(it) => it,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };

            let fname = item
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file")
                .to_string();
            match client.upload_media(
                &item.path,
                &item.kind,
                &item.caption,
                item.duration_s,
                &item.trigger_reason,
                120.0,
            ) {
                Ok(_) => {
                    tracing::info!("Uploaded {} to host {}", fname, client.host_url());
                }
                Err(e) => {
                    item.attempts += 1;
                    tracing::warn!(
                        "Satellite upload failed for {} (attempt {}): {}",
                        fname,
                        item.attempts,
                        e
                    );
                    if item.attempts < 5 && !client.stop.load(Ordering::Relaxed) {
                        let delay = (3.0 * item.attempts as f64).min(30.0);
                        thread::sleep(Duration::from_secs_f64(delay));
                        let _ = requeue_tx.send(item);
                    }
                }
            }
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let handle = {
            let mut guard = self.spooler.lock().expect("spooler mutex poisoned");
            guard.tx.take();
            guard.thread.take()
        };
        if let Some(h) = handle {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_host_url_trimming() {
        let cfg = Config {
            host_url: "  https://host.local:8420/  ".to_string(),
            ..Default::default()
        };
        let client = SatelliteClient::new(cfg);
        assert_eq!(client.host_url(), "https://host.local:8420");
    }

    #[test]
    fn test_missing_host_url_errors() {
        let cfg = Config::default();
        let client = SatelliteClient::new(cfg);
        let err = client.register(json!({}), None).unwrap_err();
        assert!(err.0.contains("host_url is not configured"));
    }

    #[test]
    fn test_local_http_register_and_heartbeat() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            for _ in 0..2 {
                if let Ok((mut sock, _)) = listener.accept() {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf);
                    let body = r#"{"ok":true,"live_view_active":false}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes());
                }
            }
        });

        let cfg = Config {
            host_url: format!("http://{addr}"),
            cluster_token: "tok123".to_string(),
            camera_id: "sat-01".to_string(),
            ..Default::default()
        };
        let client = SatelliteClient::new(cfg);

        let reg = client.register(json!({"backend": "v4l2"}), None).unwrap();
        assert_eq!(reg["ok"], true);

        let hb = client
            .heartbeat(json!({"state": "watching"}), Some(b"\xff\xd8\xff\xe0"), None, None)
            .unwrap();
        assert_eq!(hb["ok"], true);
        server.join().unwrap();
    }
}
