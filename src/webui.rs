use crate::camera::{build_live_audio_cmd, resolve_audio_source};
use crate::config::{config_to_dict, verify_password, QRRule};
use crate::service::TrailCamService;
use crate::VERSION;
use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_server::tls_rustls::RustlsConfig;
use axum_server::Handle;
use bytes::Bytes;
use futures_util::StreamExt;
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};
use tokio_util::io::ReaderStream;

const MAX_JSON_BODY: usize = 16 * 1024 * 1024;
const MAX_UPLOAD_BODY: usize = 512 * 1024 * 1024;
const TOKEN_TTL_SECS: f64 = 30.0 * 24.0 * 3600.0;
const CSP_HEADER: &str = "default-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; style-src 'self' 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'";

const ASSET_INDEX_HTML: &[u8] = include_bytes!("../webui/static/index.html");
const ASSET_MANIFEST: &[u8] = include_bytes!("../webui/static/manifest.webmanifest");
const ASSET_ICON_SVG: &[u8] = include_bytes!("../webui/static/icon.svg");
const ASSET_FAVICON_ICO: &[u8] = include_bytes!("../webui/static/favicon.ico");
const ASSET_APP_CSS: &[u8] = include_bytes!("../webui/static/app.css");
const ASSET_APP_JS: &[u8] = include_bytes!("../webui/static/app.js");

fn embedded_asset(rel: &str) -> Option<(&'static [u8], &'static str)> {
    match rel {
        "index.html" => Some((ASSET_INDEX_HTML, "text/html; charset=utf-8")),
        "manifest.webmanifest" => Some((ASSET_MANIFEST, "application/manifest+json")),
        "icon.svg" => Some((ASSET_ICON_SVG, "image/svg+xml; charset=utf-8")),
        "favicon.ico" => Some((ASSET_FAVICON_ICO, "image/x-icon")),
        "app.css" => Some((ASSET_APP_CSS, "text/css; charset=utf-8")),
        "app.js" => Some((ASSET_APP_JS, "application/javascript; charset=utf-8")),
        _ => None,
    }
}

fn mime_for_path(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

fn now_unix() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn ct_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    ab.len() == bb.len() && ab.ct_eq(bb).into()
}

fn is_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                v4.is_loopback()
            } else {
                v6.is_loopback()
            }
        }
    }
}

fn host_is_local(headers: &HeaderMap) -> bool {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim();
    let host_only = if host.starts_with('[') {
        match host.find(']') {
            Some(idx) => &host[..=idx],
            None => host,
        }
    } else if host.matches(':').count() == 1 {
        host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host)
    } else {
        host
    };
    matches!(
        host_only.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "::1" | "[::1]"
    )
}

fn extract_origin_netloc(origin: &str) -> Option<&str> {
    let rest = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))?;
    let netloc = rest.split('/').next().unwrap_or("");
    if netloc.is_empty() {
        None
    } else {
        Some(netloc)
    }
}

fn json_resp(status: StatusCode, val: Value) -> Response {
    let mut resp = (status, Json(val)).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    resp
}

pub struct WebUI {
    pub service: Arc<TrailCamService>,
    tokens: Mutex<HashMap<String, f64>>,
    attempts: Mutex<HashMap<String, Vec<f64>>>,
    state: Mutex<WebUIRuntime>,
}

#[derive(Default)]
struct WebUIRuntime {
    bound: Option<(String, u16)>,
    error: Option<String>,
    handle: Option<Handle>,
    thread: Option<JoinHandle<()>>,
}

impl WebUI {
    pub fn new(service: Arc<TrailCamService>) -> Arc<Self> {
        let ui = Arc::new(Self {
            service,
            tokens: Mutex::new(HashMap::new()),
            attempts: Mutex::new(HashMap::new()),
            state: Mutex::new(WebUIRuntime::default()),
        });
        let weak = Arc::downgrade(&ui);
        ui.service.set_on_webui_password_changed(move || {
            if let Some(strong) = weak.upgrade() {
                strong.clear_tokens();
            }
        });
        ui
    }

    pub fn bound(&self) -> Option<(String, u16)> {
        self.state.lock().expect("webui state poisoned").bound.clone()
    }

    pub fn last_error(&self) -> Option<String> {
        self.state.lock().expect("webui state poisoned").error.clone()
    }

    // ------------------------------------------------------------------ Auth Tokens
    pub fn new_token(&self) -> String {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine;
        let mut raw = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut raw);
        let tok = URL_SAFE_NO_PAD.encode(raw);
        let mut map = self.tokens.lock().expect("tokens mutex poisoned");
        map.insert(tok.clone(), now_unix() + TOKEN_TTL_SECS);
        tok
    }

    pub fn check_token(&self, token: &str) -> bool {
        if token.is_empty() {
            return false;
        }
        let now = now_unix();
        let mut map = self.tokens.lock().expect("tokens mutex poisoned");
        map.retain(|_, exp| *exp >= now);
        map.keys().any(|k| ct_eq(token, k))
    }

    pub fn revoke(&self, token: &str) {
        if !token.is_empty() {
            self.tokens
                .lock()
                .expect("tokens mutex poisoned")
                .remove(token);
        }
    }

    pub fn clear_tokens(&self) {
        self.tokens.lock().expect("tokens mutex poisoned").clear();
    }

    pub fn throttled(&self, ip: &str) -> bool {
        let now = now_unix();
        let mut map = self.attempts.lock().expect("attempts mutex poisoned");
        let list = map.entry(ip.to_string()).or_default();
        list.retain(|&ts| now - ts < 60.0);
        list.len() >= 10
    }

    pub fn failed(&self, ip: &str) {
        let mut map = self.attempts.lock().expect("attempts mutex poisoned");
        map.entry(ip.to_string()).or_default().push(now_unix());
    }

    fn local_bypass(&self, addr: SocketAddr, headers: &HeaderMap) -> bool {
        self.service.config_snapshot().webui_local_no_auth
            && is_loopback_ip(addr.ip())
            && host_is_local(headers)
    }

    fn extract_token(&self, headers: &HeaderMap, query_token: Option<&str>) -> String {
        if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
            if let Some(rest) = auth.strip_prefix("Bearer ") {
                return rest.trim().to_string();
            }
        }
        if let Some(qt) = query_token {
            let trimmed = qt.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        String::new()
    }

    fn authorized(&self, addr: SocketAddr, headers: &HeaderMap, query_token: Option<&str>) -> bool {
        if self.local_bypass(addr, headers) {
            return true;
        }
        let tok = self.extract_token(headers, query_token);
        self.check_token(&tok)
    }

    fn cluster_authorized(&self, headers: &HeaderMap) -> bool {
        let cfg = self.service.config_snapshot();
        let expected = cfg.cluster_token.trim();
        if expected.is_empty() {
            return false;
        }
        let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        let Some(provided) = auth.strip_prefix("Bearer ") else {
            return false;
        };
        ct_eq(provided.trim(), expected)
    }

    // ------------------------------------------------------------------ RPC Dispatch
    pub fn dispatch(&self, method: &str, params: &Value) -> anyhow::Result<Value> {
        let svc = &self.service;
        let get_str = |k: &str| -> String {
            params
                .get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };

        match method {
            "status.get" => Ok(svc.get_full_status()),
            "cameras.list" => Ok(json!({ "cameras": svc.list_cameras() })),
            "cameras.arm" => {
                let cid = get_str("camera_id");
                let armed = params.get("armed").and_then(|v| v.as_bool()).unwrap_or(true);
                svc.dispatch_camera_action(&cid, if armed { "arm" } else { "disarm" }, None)
            }
            "cameras.enable" => {
                let cid = get_str("camera_id");
                let enabled = params.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                svc.dispatch_camera_action(&cid, if enabled { "enable" } else { "disable" }, None)
            }
            "cameras.snapshot" => {
                let cid = get_str("camera_id");
                let save_still = params
                    .get("save_still")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                svc.dispatch_camera_action(
                    &cid,
                    "snapshot",
                    Some(&json!({ "save_still": save_still })),
                )
            }
            "cameras.record" => {
                let cid = get_str("camera_id");
                let dur = params.get("duration_s").cloned().unwrap_or(Value::Null);
                svc.dispatch_camera_action(&cid, "record", Some(&json!({ "duration_s": dur })))
            }
            "cameras.save_buffer" => {
                let cid = get_str("camera_id");
                let secs = params.get("seconds").cloned().unwrap_or(Value::Null);
                let send = params
                    .get("send_via_ward")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                svc.dispatch_camera_action(
                    &cid,
                    "save_buffer",
                    Some(&json!({ "seconds": secs, "send_via_ward": send })),
                )
            }
            "cameras.action" => {
                let cid = get_str("camera_id");
                let action = get_str("action");
                let p = params.get("params");
                svc.dispatch_camera_action(&cid, &action, p)
            }
            "cameras.get_config" => {
                let cid = get_str("camera_id");
                svc.get_camera_config(&cid)
            }
            "cameras.save_config" => {
                let cid = get_str("camera_id");
                let patch = params
                    .get("config")
                    .filter(|v| v.is_object())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                svc.save_camera_config(&cid, &patch)
            }
            "cameras.toggle_tile" => {
                let cid = get_str("camera_id");
                let enabled = params.get("enabled").and_then(|v| v.as_bool());
                Ok(json!({ "tile_cameras": svc.toggle_tile_camera(&cid, enabled) }))
            }
            "cameras.set_tiles" => {
                let cids: Vec<String> = params
                    .get("camera_ids")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(json!({ "tile_cameras": svc.set_tile_cameras(&cids) }))
            }
            "cluster.setup_info" => Ok(svc.get_cluster_setup_info()),
            "cameras.remove_node" => {
                let cid = get_str("camera_id");
                Ok(json!({ "ok": svc.remove_node(&cid) }))
            }
            "cameras.update_node_config" => {
                let cid = get_str("camera_id");
                let overrides = params
                    .get("config_overrides")
                    .filter(|v| v.is_object())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                svc.update_satellite_config(&cid, &overrides)
            }
            "config.get" => {
                let cfg = svc.config_snapshot();
                Ok(config_to_dict(&cfg, true))
            }
            "config.update" => svc.apply_config(params, true),
            "config.set_ward_password" => {
                let pw = get_str("password");
                let jid = get_str("sender_jid");
                let jid_opt = if jid.trim().is_empty() {
                    None
                } else {
                    Some(jid.trim())
                };
                svc.set_ward_password(&pw, jid_opt)
            }
            "config.set_webui_password" => {
                let pw = get_str("password");
                svc.set_webui_password(&pw)
            }
            "config.regenerate_cluster_token" => svc.regenerate_cluster_token(),
            "media.list" => {
                let cid = params
                    .get("camera_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let kind = params
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let limit = params
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(100) as usize;
                let offset = params
                    .get("offset")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let items = svc.store.list_media(cid, kind, limit, offset)?;
                Ok(json!({ "items": items }))
            }
            "media.delete" => {
                let id = params
                    .get("id")
                    .and_then(|v| v.as_i64())
                    .ok_or_else(|| anyhow::anyhow!("missing media id"))?;
                Ok(json!({ "ok": svc.store.delete_media(id, true)? }))
            }
            "media.send_ward" => {
                let id = params
                    .get("id")
                    .and_then(|v| v.as_i64())
                    .ok_or_else(|| anyhow::anyhow!("missing media id"))?;
                svc.send_media_via_ward(id)
            }
            "media.prune" => {
                let cfg = svc.config_snapshot();
                let removed = if cfg.max_local_recordings == 0
                    && cfg.max_storage_mb == 0
                    && cfg.retention_days == 0
                {
                    0
                } else {
                    svc.store.prune_media(
                        cfg.max_local_recordings,
                        cfg.max_storage_mb,
                        cfg.retention_days,
                    )?
                };
                Ok(json!({ "removed": removed }))
            }
            "qr.list" => {
                let cfg = svc.config_snapshot();
                let rules: Vec<Value> = cfg.qr_rules.iter().map(|r| r.to_value()).collect();
                Ok(json!({ "rules": rules }))
            }
            "qr.save_rule" => {
                let new_rule = QRRule::from_value(params);
                let cfg = svc.config_snapshot();
                let mut rules: Vec<QRRule> = cfg
                    .qr_rules
                    .into_iter()
                    .filter(|r| r.id != new_rule.id)
                    .collect();
                rules.push(new_rule.clone());
                let rule_vals: Vec<Value> = rules.iter().map(|r| r.to_value()).collect();
                svc.apply_config(&json!({ "qr": { "rules": rule_vals } }), true)?;
                Ok(json!({ "rule": new_rule.to_value() }))
            }
            "qr.delete_rule" => {
                let rid = get_str("id");
                let cfg = svc.config_snapshot();
                let rules: Vec<Value> = cfg
                    .qr_rules
                    .into_iter()
                    .filter(|r| r.id != rid)
                    .map(|r| r.to_value())
                    .collect();
                svc.apply_config(&json!({ "qr": { "rules": rules } }), true)?;
                Ok(json!({ "ok": true }))
            }
            "qr.test_rule" => {
                let rid = get_str("id");
                let sample = params.get("sample_raw").and_then(|v| v.as_str());
                svc.test_qr_rule(&rid, sample)
            }
            "ward.status" => Ok(svc.ward.get_cached_status(0.0)),
            "ward.test_message" => {
                let body = get_str("body");
                svc.send_test_message(&body)
            }
            "ward.reconnect" => svc.reconnect_ward(),
            "events.list" => {
                let cid = params
                    .get("camera_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let cat = params
                    .get("category")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty());
                let limit = params
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(120) as usize;
                let events = svc.store.list_events(cid, cat, limit)?;
                Ok(json!({ "events": events }))
            }
            _ => anyhow::bail!("Unknown RPC method: {method}"),
        }
    }

    // ------------------------------------------------------------------ Lifecycle
    pub fn start(self: &Arc<Self>) -> bool {
        let cfg = self.service.config_snapshot();
        let host = if cfg.webui_host.trim().is_empty() {
            "0.0.0.0".to_string()
        } else {
            cfg.webui_host.clone()
        };
        let port = cfg.webui_port;

        {
            let mut st = self.state.lock().expect("webui state poisoned");
            st.error = None;
        }

        let bind_addr = format!("{host}:{port}");
        let listener = match TcpListener::bind(&bind_addr) {
            Ok(l) => l,
            Err(e) => {
                let msg = format!("cannot start Web UI on {host}:{port}: {e}");
                tracing::error!("{}", msg);
                self.state.lock().expect("webui state poisoned").error = Some(msg);
                return false;
            }
        };
        let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);

        let use_tls = cfg.webui_https && !cfg.webui_cert_file.trim().is_empty();
        let cert_file = cfg.webui_cert_file.clone();
        let key_file = if cfg.webui_key_file.trim().is_empty() {
            cfg.webui_cert_file.clone()
        } else {
            cfg.webui_key_file.clone()
        };

        let rt = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("gander-webui-rt")
            .build()
        {
            Ok(r) => r,
            Err(e) => {
                let msg = format!("cannot create Web UI tokio runtime: {e}");
                tracing::error!("{}", msg);
                self.state.lock().expect("webui state poisoned").error = Some(msg);
                return false;
            }
        };

        let tls_cfg = if use_tls {
            match rt.block_on(RustlsConfig::from_pem_file(&cert_file, &key_file)) {
                Ok(c) => Some(c),
                Err(e) => {
                    let msg = format!("cannot load TLS cert/key for Web UI: {e}");
                    tracing::error!("{}", msg);
                    self.state.lock().expect("webui state poisoned").error = Some(msg);
                    return false;
                }
            }
        } else {
            None
        };

        let handle = Handle::new();
        let handle_clone = handle.clone();
        let ui = Arc::clone(self);
        let router = build_router(Arc::clone(&ui));

        let join = thread::Builder::new()
            .name("webui".to_string())
            .spawn(move || {
                rt.block_on(async move {
                    let make_svc = router.into_make_service_with_connect_info::<SocketAddr>();
                    let res = match tls_cfg {
                        Some(tls) => {
                            axum_server::from_tcp_rustls(listener, tls)
                                .handle(handle_clone)
                                .serve(make_svc)
                                .await
                        }
                        None => {
                            axum_server::from_tcp(listener)
                                .handle(handle_clone)
                                .serve(make_svc)
                                .await
                        }
                    };
                    if let Err(e) = res {
                        tracing::error!("Web UI server error: {}", e);
                    }
                });
            })
            .expect("failed spawning webui thread");

        {
            let mut st = self.state.lock().expect("webui state poisoned");
            st.bound = Some((host.clone(), actual_port));
            st.handle = Some(handle);
            st.thread = Some(join);
        }

        let scheme = if use_tls { "https" } else { "http" };
        tracing::info!("Web UI listening at {}://{}:{}/", scheme, host, actual_port);
        true
    }

    pub fn stop(&self) {
        let (handle, thread) = {
            let mut st = self.state.lock().expect("webui state poisoned");
            st.bound = None;
            (st.handle.take(), st.thread.take())
        };
        if let Some(h) = handle {
            h.graceful_shutdown(Some(Duration::from_secs(2)));
        }
        if let Some(t) = thread {
            let _ = t.join();
        }
    }
}

pub fn build_router(ui: Arc<WebUI>) -> Router {
    let upload_route = Router::new()
        .route("/api/nodes/:id/upload", post(post_node_upload))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BODY));

    let json_routes = Router::new()
        .route("/api/nodes/register", post(post_node_register))
        .route("/api/nodes/heartbeat", post(post_node_heartbeat))
        .route("/api/nodes/:id/motion", post(post_node_motion))
        .route("/api/login", post(post_login))
        .route("/api/logout", post(post_logout))
        .route("/api/rpc", post(post_rpc))
        .layer(DefaultBodyLimit::max(MAX_JSON_BODY));

    Router::new()
        .route("/api/ping", get(get_ping))
        .route("/", get(get_index))
        .route("/index.html", get(get_index))
        .route("/manifest.webmanifest", get(get_manifest))
        .route("/favicon.ico", get(get_favicon))
        .route("/static/*path", get(get_static))
        .route("/api/nodes/:id/config", get(get_node_config))
        .route("/api/media/:id", get(get_media))
        .route("/api/cameras/:id/snapshot", get(get_snapshot))
        .route("/api/cameras/:id/stream", get(get_stream))
        .route("/api/cameras/:id/audio", get(get_audio))
        .merge(upload_route)
        .merge(json_routes)
        .fallback(fallback_404)
        .layer(middleware::from_fn(security_headers_middleware))
        .with_state(ui)
}

async fn security_headers_middleware(req: Request<Body>, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    let server_val = format!("Gander/{VERSION}");
    if let Ok(v) = HeaderValue::from_str(&server_val) {
        headers.insert(header::SERVER, v);
    }
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(CSP_HEADER),
    );
    resp
}

async fn fallback_404() -> Response {
    json_resp(StatusCode::NOT_FOUND, json!({ "ok": false, "error": "not found" }))
}

#[derive(Deserialize)]
struct AuthQuery {
    token: Option<String>,
    download: Option<String>,
}

async fn get_ping(
    State(ui): State<Arc<WebUI>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let cfg = ui.service.config_snapshot();
    json_resp(
        StatusCode::OK,
        json!({
            "ok": true,
            "result": {
                "version": VERSION,
                "mode": cfg.mode,
                "camera_name": cfg.effective_camera_name(),
                "auth_required": !ui.local_bypass(addr, &headers),
                "password_set": !cfg.webui_password_hash.is_empty(),
            }
        }),
    )
}

async fn get_index(headers: HeaderMap) -> Response {
    serve_static_asset("index.html", None, &headers)
}

async fn get_manifest(headers: HeaderMap) -> Response {
    serve_static_asset("manifest.webmanifest", Some("application/manifest+json"), &headers)
}

async fn get_favicon(headers: HeaderMap) -> Response {
    serve_static_asset("favicon.ico", Some("image/x-icon"), &headers)
}

async fn get_static(AxumPath(path): AxumPath<String>, headers: HeaderMap) -> Response {
    serve_static_asset(&path, None, &headers)
}

fn sanitize_rel_path(rel: &str) -> Option<PathBuf> {
    let p = Path::new(rel.trim_start_matches('/'));
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        return None;
    }
    Some(clean)
}

fn compute_etag(bytes: &[u8], mtime_secs: u64) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let short = hex::encode(&digest[..8]);
    if mtime_secs > 0 {
        format!("\"{mtime_secs:x}-{:x}\"", bytes.len())
    } else {
        format!("\"{short}-{:x}\"", bytes.len())
    }
}

fn serve_static_asset(rel: &str, mime_override: Option<&str>, req_headers: &HeaderMap) -> Response {
    let Some(clean) = sanitize_rel_path(rel) else {
        return json_resp(StatusCode::NOT_FOUND, json!({ "ok": false, "error": "not found" }));
    };
    let clean_str = clean.to_string_lossy();

    let (data, mime, etag): (Vec<u8>, &'static str, String) =
        if let Some(dir) = std::env::var("GANDER_STATIC_DIR").ok().filter(|s| !s.trim().is_empty()) {
            let full = Path::new(dir.trim()).join(&clean);
            if !full.is_file() {
                return json_resp(
                    StatusCode::NOT_FOUND,
                    json!({ "ok": false, "error": "not found" }),
                );
            }
            let Ok(bytes) = std::fs::read(&full) else {
                return json_resp(
                    StatusCode::NOT_FOUND,
                    json!({ "ok": false, "error": "not found" }),
                );
            };
            let mtime = std::fs::metadata(&full)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let mime = mime_override
                .map(|_| mime_for_path(&clean_str))
                .unwrap_or_else(|| mime_for_path(&clean_str));
            let etag = compute_etag(&bytes, mtime);
            (bytes, mime, etag)
        } else {
            let Some((bytes, default_mime)) = embedded_asset(&clean_str) else {
                return json_resp(
                    StatusCode::NOT_FOUND,
                    json!({ "ok": false, "error": "not found" }),
                );
            };
            let mime = mime_override
                .map(|_| default_mime)
                .unwrap_or(default_mime);
            let etag = compute_etag(bytes, 0);
            (bytes.to_vec(), mime, etag)
        };

    if let Some(inm) = req_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    {
        if inm.trim() == etag || inm.trim() == "*" {
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::NOT_MODIFIED;
            if let Ok(v) = HeaderValue::from_str(&etag) {
                resp.headers_mut().insert(header::ETAG, v);
            }
            resp.headers_mut()
                .insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
            return resp;
        }
    }

    let mut resp = Response::new(Body::from(data));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(header::ETAG, v);
    }
    resp
}

async fn get_node_config(
    State(ui): State<Arc<WebUI>>,
    AxumPath(cid): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if !ui.cluster_authorized(&headers) {
        return json_resp(
            StatusCode::UNAUTHORIZED,
            json!({ "ok": false, "error": "invalid cluster token" }),
        );
    }
    json_resp(StatusCode::OK, ui.service.get_node_config(cid.trim_matches('/')))
}

async fn get_media(
    State(ui): State<Arc<WebUI>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    AxumPath(id_str): AxumPath<String>,
    Query(q): Query<AuthQuery>,
    headers: HeaderMap,
) -> Response {
    if !ui.authorized(addr, &headers, q.token.as_deref()) {
        return json_resp(
            StatusCode::UNAUTHORIZED,
            json!({ "ok": false, "error": "not signed in" }),
        );
    }
    let Ok(media_id) = id_str.trim_matches('/').parse::<i64>() else {
        return json_resp(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "invalid media id" }),
        );
    };
    let Ok(Some(item)) = ui.service.store.get_media(media_id) else {
        return json_resp(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "media not found" }),
        );
    };
    let file_path = PathBuf::from(&item.path);
    let Ok(meta) = tokio::fs::metadata(&file_path).await else {
        return json_resp(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "media file missing on disk" }),
        );
    };
    if !meta.is_file() {
        return json_resp(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "media file missing on disk" }),
        );
    }
    let size = meta.len();
    let mime = if item.kind == "video" {
        "video/mp4"
    } else {
        mime_for_path(&item.path)
    };

    let mut extra_headers = HeaderMap::new();
    extra_headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    extra_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    extra_headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    if q.download.is_some() {
        let fname = file_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("media.bin");
        if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{fname}\"")) {
            extra_headers.insert(header::CONTENT_DISPOSITION, v);
        }
    }

    if let Some(range_val) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        if let Some(rest) = range_val.strip_prefix("bytes=") {
            if size == 0 {
                return json_resp(
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    json!({ "ok": false, "error": "invalid range" }),
                );
            }
            let spec = rest.split(',').next().unwrap_or("").trim();
            let Some((start_s, end_s)) = spec.split_once('-') else {
                return json_resp(
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    json!({ "ok": false, "error": "invalid range" }),
                );
            };
            let (start, end) = if start_s.is_empty() {
                let Ok(suffix) = end_s.parse::<u64>() else {
                    return json_resp(
                        StatusCode::RANGE_NOT_SATISFIABLE,
                        json!({ "ok": false, "error": "invalid range" }),
                    );
                };
                let s = size.saturating_sub(suffix);
                (s, size - 1)
            } else {
                let Ok(s) = start_s.parse::<u64>() else {
                    return json_resp(
                        StatusCode::RANGE_NOT_SATISFIABLE,
                        json!({ "ok": false, "error": "invalid range" }),
                    );
                };
                let e = if end_s.is_empty() {
                    size - 1
                } else {
                    let Ok(parsed_e) = end_s.parse::<u64>() else {
                        return json_resp(
                            StatusCode::RANGE_NOT_SATISFIABLE,
                            json!({ "ok": false, "error": "invalid range" }),
                        );
                    };
                    parsed_e
                };
                (s, e)
            };

            let start = start.min(size - 1);
            let end = end.clamp(start, size - 1);
            let chunk_len = end - start + 1;

            let Ok(mut fh) = tokio::fs::File::open(&file_path).await else {
                return json_resp(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({ "ok": false, "error": "cannot open media file" }),
                );
            };
            if fh.seek(SeekFrom::Start(start)).await.is_err() {
                return json_resp(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({ "ok": false, "error": "cannot seek media file" }),
                );
            }
            let stream = ReaderStream::with_capacity(fh.take(chunk_len), 65536);
            let mut resp = Response::new(Body::from_stream(stream));
            *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
            *resp.headers_mut() = extra_headers;
            if let Ok(v) = HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")) {
                resp.headers_mut().insert(header::CONTENT_RANGE, v);
            }
            if let Ok(v) = HeaderValue::from_str(&chunk_len.to_string()) {
                resp.headers_mut().insert(header::CONTENT_LENGTH, v);
            }
            return resp;
        }
    }

    let Ok(fh) = tokio::fs::File::open(&file_path).await else {
        return json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "ok": false, "error": "cannot open media file" }),
        );
    };
    let stream = ReaderStream::with_capacity(fh, 65536);
    let mut resp = Response::new(Body::from_stream(stream));
    *resp.status_mut() = StatusCode::OK;
    *resp.headers_mut() = extra_headers;
    if let Ok(v) = HeaderValue::from_str(&size.to_string()) {
        resp.headers_mut().insert(header::CONTENT_LENGTH, v);
    }
    resp
}

async fn get_snapshot(
    State(ui): State<Arc<WebUI>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    AxumPath(cid): AxumPath<String>,
    Query(q): Query<AuthQuery>,
    headers: HeaderMap,
) -> Response {
    if !ui.authorized(addr, &headers, q.token.as_deref()) {
        return json_resp(
            StatusCode::UNAUTHORIZED,
            json!({ "ok": false, "error": "not signed in" }),
        );
    }
    let cid = cid.trim_matches('/');
    ui.service.mark_live_view_active(cid, 10.0);
    let Some(data) = ui.service.get_camera_snapshot(cid) else {
        return json_resp(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "no snapshot available yet" }),
        );
    };
    let mut resp = Response::new(Body::from(data));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn get_stream(
    State(ui): State<Arc<WebUI>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    AxumPath(cid): AxumPath<String>,
    Query(q): Query<AuthQuery>,
    headers: HeaderMap,
) -> Response {
    if !ui.authorized(addr, &headers, q.token.as_deref()) {
        return json_resp(
            StatusCode::UNAUTHORIZED,
            json!({ "ok": false, "error": "not signed in" }),
        );
    }
    let cid = cid.trim_matches('/').to_string();
    ui.service.mark_live_view_active(&cid, 10.0);

    let stream = futures_util::stream::unfold((ui, cid), |(ui, cid)| async move {
        loop {
            if ui.service.stop_event.load(Ordering::Relaxed) {
                return None;
            }
            ui.service.mark_live_view_active(&cid, 10.0);
            if let Some(frame) = ui.service.get_camera_snapshot(&cid) {
                let mut buf = Vec::with_capacity(96 + frame.len());
                buf.extend_from_slice(
                    format!(
                        "--frameboundary\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                        frame.len()
                    )
                    .as_bytes(),
                );
                buf.extend_from_slice(&frame);
                buf.extend_from_slice(b"\r\n");
                tokio::time::sleep(Duration::from_millis(500)).await;
                return Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), (ui, cid)));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });

    let mut resp = Response::new(Body::from_stream(stream));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("multipart/x-mixed-replace; boundary=frameboundary"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn get_audio(
    State(ui): State<Arc<WebUI>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    AxumPath(cid): AxumPath<String>,
    Query(q): Query<AuthQuery>,
    headers: HeaderMap,
) -> Response {
    if !(ui.authorized(addr, &headers, q.token.as_deref()) || ui.cluster_authorized(&headers)) {
        return json_resp(
            StatusCode::UNAUTHORIZED,
            json!({ "ok": false, "error": "not signed in" }),
        );
    }

    let cid = cid.trim_matches('/').to_string();
    let cfg = ui.service.config_snapshot();
    let local_id = cfg.effective_camera_id();

    if !cid.is_empty() && cid != "local" && cid != local_id {
        let Ok(Some(node)) = ui.service.store.get_node(&cid) else {
            return json_resp(
                StatusCode::NOT_FOUND,
                json!({ "ok": false, "error": "satellite audio unavailable" }),
            );
        };
        if node.ip_address.is_empty() {
            return json_resp(
                StatusCode::NOT_FOUND,
                json!({ "ok": false, "error": "satellite audio unavailable" }),
            );
        }
        let port = node
            .status
            .get("webui_port")
            .and_then(|v| v.as_u64())
            .unwrap_or(8420);
        let url = format!(
            "http://{}:{}/api/cameras/{}/audio",
            node.ip_address,
            port,
            urlencoding::encode(&cid)
        );
        let client = match reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                return json_resp(
                    StatusCode::BAD_GATEWAY,
                    json!({ "ok": false, "error": e.to_string() }),
                );
            }
        };
        let mut req = client.get(&url);
        if !cfg.cluster_token.is_empty() {
            req = req.header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", cfg.cluster_token),
            );
        }
        let Ok(upstream) = req.send().await else {
            return json_resp(
                StatusCode::BAD_GATEWAY,
                json!({ "ok": false, "error": "satellite audio unavailable" }),
            );
        };
        let stream = upstream
            .bytes_stream()
            .map(|r| r.map_err(std::io::Error::other));
        let mut resp = Response::new(Body::from_stream(stream));
        *resp.status_mut() = StatusCode::OK;
        resp.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"));
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return resp;
    }

    if !cfg.camera_enabled || resolve_audio_source(&cfg).is_none() {
        return json_resp(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "audio is disabled or no audio source detected" }),
        );
    }

    let cmd_args = match build_live_audio_cmd(&cfg) {
        Ok(c) => c,
        Err(e) => {
            return json_resp(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "ok": false, "error": e.to_string() }),
            );
        }
    };
    if cmd_args.is_empty() {
        return json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "ok": false, "error": "empty audio command" }),
        );
    }

    let mut cmd = tokio::process::Command::new(&cmd_args[0]);
    cmd.args(&cmd_args[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return json_resp(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "ok": false, "error": e.to_string() }),
            );
        }
    };
    let Some(stdout) = child.stdout.take() else {
        return json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "ok": false, "error": "missing ffmpeg stdout" }),
        );
    };

    let stream = futures_util::stream::unfold(
        (stdout, child, ui),
        |(mut stdout, mut child, ui)| async move {
            if ui.service.stop_event.load(Ordering::Relaxed)
                || !ui.service.config_snapshot().camera_enabled
            {
                let _ = child.kill().await;
                return None;
            }
            let mut buf = vec![0u8; 4096];
            match stdout.read(&mut buf).await {
                Ok(0) | Err(_) => {
                    let _ = child.kill().await;
                    None
                }
                Ok(n) => {
                    buf.truncate(n);
                    Some((
                        Ok::<Bytes, std::io::Error>(Bytes::from(buf)),
                        (stdout, child, ui),
                    ))
                }
            }
        },
    );

    let mut resp = Response::new(Body::from_stream(stream));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"));
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn check_csrf_origin(headers: &HeaderMap) -> Result<(), Response> {
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        if let Some(netloc) = extract_origin_netloc(origin) {
            let host = headers
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if netloc != host {
                return Err(json_resp(
                    StatusCode::FORBIDDEN,
                    json!({ "ok": false, "error": "cross-origin request refused" }),
                ));
            }
        }
    }
    Ok(())
}

async fn post_node_upload(
    State(ui): State<Arc<WebUI>>,
    AxumPath(cid): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !ui.cluster_authorized(&headers) {
        return json_resp(
            StatusCode::UNAUTHORIZED,
            json!({ "ok": false, "error": "invalid cluster token" }),
        );
    }
    if body.is_empty() || body.len() > MAX_UPLOAD_BODY {
        return json_resp(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "invalid upload length" }),
        );
    }
    let cid = cid.trim_matches('/');
    let hdr_str = |name: &str, default: &str| -> String {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
            .unwrap_or(default)
            .to_string()
    };
    let cam_name = hdr_str("x-camera-name", cid);
    let kind = hdr_str("x-media-kind", "video");
    let filename = hdr_str("x-filename", "clip.mp4");
    let caption = hdr_str("x-caption", "");
    let trigger_reason = hdr_str("x-trigger-reason", "motion");
    let duration_s = headers
        .get("x-duration")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);

    match ui.service.handle_node_upload(
        cid,
        &cam_name,
        &kind,
        &filename,
        &body,
        &caption,
        duration_s,
        &trigger_reason,
    ) {
        Ok(res) => json_resp(StatusCode::OK, res),
        Err(e) => json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "ok": false, "error": e.to_string() }),
        ),
    }
}

async fn post_node_register(
    State(ui): State<Arc<WebUI>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(resp) = check_csrf_origin(&headers) {
        return resp;
    }
    if !ui.cluster_authorized(&headers) {
        return json_resp(
            StatusCode::UNAUTHORIZED,
            json!({ "ok": false, "error": "invalid cluster token" }),
        );
    }
    match ui
        .service
        .handle_node_register(&body, &addr.ip().to_string())
    {
        Ok(res) => json_resp(StatusCode::OK, res),
        Err(e) => json_resp(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": e.to_string() }),
        ),
    }
}

async fn post_node_heartbeat(
    State(ui): State<Arc<WebUI>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(resp) = check_csrf_origin(&headers) {
        return resp;
    }
    if !ui.cluster_authorized(&headers) {
        return json_resp(
            StatusCode::UNAUTHORIZED,
            json!({ "ok": false, "error": "invalid cluster token" }),
        );
    }
    match ui
        .service
        .handle_node_heartbeat(&body, &addr.ip().to_string())
    {
        Ok(res) => json_resp(StatusCode::OK, res),
        Err(e) => json_resp(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": e.to_string() }),
        ),
    }
}

async fn post_node_motion(
    State(ui): State<Arc<WebUI>>,
    AxumPath(cid): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(resp) = check_csrf_origin(&headers) {
        return resp;
    }
    if !ui.cluster_authorized(&headers) {
        return json_resp(
            StatusCode::UNAUTHORIZED,
            json!({ "ok": false, "error": "invalid cluster token" }),
        );
    }
    let cid = cid.trim_matches('/');
    json_resp(StatusCode::OK, ui.service.handle_node_motion(cid, &body))
}

async fn post_login(
    State(ui): State<Arc<WebUI>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(resp) = check_csrf_origin(&headers) {
        return resp;
    }
    let ip = addr.ip().to_string();
    if ui.local_bypass(addr, &headers) {
        return json_resp(
            StatusCode::OK,
            json!({ "ok": true, "result": { "token": ui.new_token() } }),
        );
    }
    if ui.throttled(&ip) {
        return json_resp(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "ok": false, "error": "too many attempts, wait a minute" }),
        );
    }
    let stored = ui.service.config_snapshot().webui_password_hash;
    if stored.is_empty() {
        return json_resp(
            StatusCode::FORBIDDEN,
            json!({
                "ok": false,
                "error": "No Web UI password is set yet. Set one with `gander webui-password` or from localhost."
            }),
        );
    }
    let pw = body.get("password").and_then(|v| v.as_str()).unwrap_or("");
    if verify_password(&stored, pw) {
        return json_resp(
            StatusCode::OK,
            json!({ "ok": true, "result": { "token": ui.new_token() } }),
        );
    }
    ui.failed(&ip);
    tokio::time::sleep(Duration::from_millis(600)).await;
    json_resp(
        StatusCode::UNAUTHORIZED,
        json!({ "ok": false, "error": "wrong password" }),
    )
}

async fn post_logout(
    State(ui): State<Arc<WebUI>>,
    headers: HeaderMap,
    _body: Option<Json<Value>>,
) -> Response {
    if let Err(resp) = check_csrf_origin(&headers) {
        return resp;
    }
    let tok = ui.extract_token(&headers, None);
    ui.revoke(&tok);
    json_resp(StatusCode::OK, json!({ "ok": true, "result": true }))
}

async fn post_rpc(
    State(ui): State<Arc<WebUI>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    Json(body): Json<Value>,
) -> Response {
    let _ = method;
    if let Err(resp) = check_csrf_origin(&headers) {
        return resp;
    }
    if !ui.authorized(addr, &headers, None) {
        return json_resp(
            StatusCode::UNAUTHORIZED,
            json!({ "ok": false, "error": "not signed in" }),
        );
    }
    let rpc_method = body.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = body
        .get("params")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));

    let ui_clone = Arc::clone(&ui);
    let rpc_method_s = rpc_method.to_string();
    let res = tokio::task::spawn_blocking(move || ui_clone.dispatch(&rpc_method_s, &params)).await;
    match res {
        Ok(Ok(val)) => json_resp(StatusCode::OK, json!({ "ok": true, "result": val })),
        Ok(Err(e)) => {
            tracing::debug!("RPC {} failed: {}", rpc_method, e);
            json_resp(
                StatusCode::OK,
                json!({ "ok": false, "error": e.to_string() }),
            )
        }
        Err(e) => json_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "ok": false, "error": e.to_string() }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use tempfile::TempDir;

    fn test_service(tmp: &TempDir) -> Arc<TrailCamService> {
        let cfg = Config {
            data_dir: tmp.path().join("data"),
            recordings_dir: tmp.path().join("recordings"),
            stills_dir: tmp.path().join("stills"),
            mode: "host".to_string(),
            ..Default::default()
        };
        TrailCamService::new(cfg, true, Some(tmp.path().join("config.toml")), Some(false)).unwrap()
    }

    #[test]
    fn test_tokens_and_rate_limit() {
        let tmp = TempDir::new().unwrap();
        let svc = test_service(&tmp);
        let ui = WebUI::new(svc);

        let tok = ui.new_token();
        assert!(ui.check_token(&tok));
        assert!(!ui.check_token("invalid"));
        ui.revoke(&tok);
        assert!(!ui.check_token(&tok));

        for _ in 0..9 {
            ui.failed("1.2.3.4");
            assert!(!ui.throttled("1.2.3.4"));
        }
        ui.failed("1.2.3.4");
        assert!(ui.throttled("1.2.3.4"));
    }

    #[test]
    fn test_loopback_and_host_checks() {
        assert!(is_loopback_ip("127.0.0.1".parse().unwrap()));
        assert!(is_loopback_ip("::1".parse().unwrap()));
        assert!(is_loopback_ip("::ffff:127.0.0.1".parse().unwrap()));
        assert!(!is_loopback_ip("192.168.1.50".parse().unwrap()));

        let mut hdrs = HeaderMap::new();
        hdrs.insert(header::HOST, HeaderValue::from_static("localhost:8420"));
        assert!(host_is_local(&hdrs));
        hdrs.insert(header::HOST, HeaderValue::from_static("[::1]:8420"));
        assert!(host_is_local(&hdrs));
        hdrs.insert(header::HOST, HeaderValue::from_static("example.com:8420"));
        assert!(!host_is_local(&hdrs));
    }

    #[test]
    fn test_embedded_static_assets() {
        assert!(embedded_asset("index.html").is_some());
        assert!(embedded_asset("manifest.webmanifest").is_some());
        assert!(embedded_asset("icon.svg").is_some());
        assert!(embedded_asset("favicon.ico").is_some());
        assert!(embedded_asset("app.css").is_some());
        assert!(embedded_asset("app.js").is_some());
        assert!(embedded_asset("../etc/passwd").is_none());
        assert!(sanitize_rel_path("../etc/passwd").is_none());
        assert_eq!(
            sanitize_rel_path("/app.js"),
            Some(PathBuf::from("app.js"))
        );
    }
}
