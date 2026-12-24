use crate::config::Config;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum WardError {
    #[error("{0}")]
    Config(String),
    #[error("Ward RPC error {code}: {message}")]
    Rpc { code: i64, message: String },
    #[error("{0}")]
    Other(String),
}

impl WardError {
    pub fn is_config(&self) -> bool {
        matches!(self, WardError::Config(_))
    }
}

fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/root"))
}

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        home_dir().join(rest)
    } else if trimmed == "~" {
        home_dir()
    } else {
        PathBuf::from(trimmed)
    }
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

/// Locate the `ward` executable.
pub fn resolve_ward_binary(configured: &str) -> Result<String, WardError> {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        let p = expand_tilde(trimmed);
        if p.is_file() {
            return Ok(p.to_string_lossy().into_owned());
        }
        if let Some(found) = find_in_path(trimmed) {
            return Ok(found);
        }
        return Err(WardError::Config(format!(
            "Configured ward binary not found: {configured}"
        )));
    }

    if let Some(found) = find_in_path("ward") {
        return Ok(found);
    }

    let candidates = [
        home_dir().join(".local").join("bin").join("ward"),
        PathBuf::from("/usr/local/bin/ward"),
        PathBuf::from("/usr/bin/ward"),
    ];
    for c in candidates {
        if c.is_file() {
            return Ok(c.to_string_lossy().into_owned());
        }
    }

    Err(WardError::Config(
        "Could not find `ward` binary in PATH, ~/.local/bin, or /usr/local/bin".to_string(),
    ))
}

/// Parse comma- or semicolon-separated recipient JIDs / Matrix IDs.
pub fn parse_recipients(recipient_jid: &str) -> Vec<String> {
    let mut items = Vec::new();
    for raw in recipient_jid.replace(';', ",").split(',') {
        let jid = raw.trim();
        if !jid.is_empty() && !items.iter().any(|x| x == jid) {
            items.push(jid.to_string());
        }
    }
    items
}

/// Return Ward's isolated profile directory for `profile`.
pub fn default_profile_dir(profile: &str) -> PathBuf {
    home_dir()
        .join(".local")
        .join("share")
        .join("ward-profiles")
        .join(profile)
}

/// Return Ward's Unix socket path for an isolated profile.
pub fn default_socket_path(profile: &str) -> PathBuf {
    default_profile_dir(profile).join("state").join("ward.sock")
}

/// Check read-only if `profile_dir` already has `jid` and stored password file.
pub fn profile_has_account(profile_dir: &Path, jid: &str) -> bool {
    let db_path = profile_dir.join("data").join("ward.db");
    let pw_json = profile_dir.join("data").join("passwords.json");
    let pw_enc = profile_dir.join("data").join("passwords.enc");
    if !db_path.is_file() || (!pw_json.is_file() && !pw_enc.is_file()) {
        return false;
    }

    let Ok(conn) = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return false;
    };
    let res: rusqlite::Result<Option<i64>> = conn
        .query_row(
            "SELECT 1 FROM accounts WHERE lower(jid) = lower(?1) AND enabled = 1 LIMIT 1",
            params![jid.trim()],
            |r| r.get(0),
        )
        .optional();
    matches!(res, Ok(Some(_)))
}

static RPC_ID_COUNTER: AtomicU32 = AtomicU32::new(1);

#[derive(Debug, Clone)]
pub struct WardRpcClient {
    pub socket_path: PathBuf,
}

impl WardRpcClient {
    pub fn new(socket_path: PathBuf) -> Self {
        Self { socket_path }
    }

    pub fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, WardError> {
        let req_id = RPC_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        let payload = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": method,
            "params": params,
        }))
        .map_err(|e| WardError::Other(format!("JSON encode error: {e}")))?
            + "\n";

        let mut stream = UnixStream::connect(&self.socket_path).map_err(|e| {
            WardError::Other(format!(
                "Cannot connect to Ward socket {}: {e}",
                self.socket_path.display()
            ))
        })?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));

        stream.write_all(payload.as_bytes()).map_err(|e| {
            WardError::Other(format!("Ward RPC '{method}' write error: {e}"))
        })?;
        stream.flush().map_err(|e| {
            WardError::Other(format!("Ward RPC '{method}' flush error: {e}"))
        })?;

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).map_err(|e| {
            if e.kind() == std::io::ErrorKind::TimedOut
                || e.kind() == std::io::ErrorKind::WouldBlock
            {
                WardError::Other(format!(
                    "Ward RPC '{method}' timed out after {:.1}s",
                    timeout.as_secs_f64()
                ))
            } else {
                WardError::Other(format!("Ward RPC '{method}' socket error: {e}"))
            }
        })?;

        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Err(WardError::Other(format!(
                "Ward RPC '{method}' closed connection without response"
            )));
        }

        let resp: Value = serde_json::from_str(trimmed).map_err(|_| {
            let preview: String = trimmed.chars().take(200).collect();
            WardError::Other(format!(
                "Ward RPC '{method}' returned invalid JSON: {preview}"
            ))
        })?;

        if let Some(err) = resp.get("error").filter(|v| !v.is_null()) {
            let code = err.get("code").and_then(|v| v.as_i64()).unwrap_or(-32000);
            let message = err
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown Ward RPC error")
                .to_string();
            return Err(WardError::Rpc { code, message });
        }

        let result = resp.get("result").cloned().unwrap_or(Value::Null);
        if result.is_object() {
            Ok(result)
        } else {
            Ok(json!({ "result": result }))
        }
    }

    pub fn status(&self, timeout: Duration) -> Result<Value, WardError> {
        self.call("status", json!({}), timeout)
    }

    pub fn is_account_online(&self, jid: &str, status_data: Option<&Value>) -> bool {
        let owned;
        let data = match status_data {
            Some(v) => v,
            None => match self.status(Duration::from_secs(10)) {
                Ok(v) => {
                    owned = v;
                    &owned
                }
                Err(_) => return false,
            },
        };
        let target = jid.trim().to_lowercase();
        if let Some(accounts) = data.get("accounts").and_then(|v| v.as_array()) {
            for acc in accounts {
                let acc_jid = acc
                    .get("jid")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_lowercase();
                if acc_jid == target {
                    return acc.get("online").and_then(|v| v.as_bool()).unwrap_or(false);
                }
            }
        }
        false
    }

    pub fn send_file(
        &self,
        jid: &str,
        path: &Path,
        caption: &str,
        timeout: Duration,
    ) -> Result<Value, WardError> {
        let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.call(
            "send_file",
            json!({
                "jid": jid,
                "path": abs.to_string_lossy(),
                "caption": caption,
            }),
            timeout,
        )
    }

    pub fn send_message(
        &self,
        jid: &str,
        body: &str,
        timeout: Duration,
    ) -> Result<Value, WardError> {
        self.call(
            "send_message",
            json!({
                "jid": jid,
                "body": body,
            }),
            timeout,
        )
    }
}

fn spawn_stderr_drain(
    stderr: Option<ChildStderr>,
    sink: Arc<Mutex<VecDeque<String>>>,
) -> Option<JoinHandle<()>> {
    let stream = stderr?;
    Some(thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim_end().to_string();
            if !trimmed.is_empty() {
                tracing::debug!("[ward] {}", trimmed);
                let mut guard = sink.lock().expect("ward stderr mutex poisoned");
                if guard.len() >= 50 {
                    guard.pop_front();
                }
                guard.push_back(trimmed);
            }
        }
    }))
}

fn run_ward_setup_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
) -> Result<(Option<i32>, String), WardError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| WardError::Config(format!("Failed to spawn ward --setup-agent: {e}")))?;

    let out_pipe = child.stdout.take();
    let err_pipe = child.stderr.take();
    let out_h = thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut r) = out_pipe {
            let _ = r.read_to_string(&mut s);
        }
        s
    });
    let err_h = thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut r) = err_pipe {
            let _ = r.read_to_string(&mut s);
        }
        s
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(WardError::Config("ward --setup-agent timed out".to_string()));
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(WardError::Config(format!(
                    "Failed waiting on ward --setup-agent: {e}"
                )));
            }
        }
    };

    let stdout = out_h.join().unwrap_or_default();
    let stderr = err_h.join().unwrap_or_default();
    let combined = format!("{stdout}\n{stderr}").trim().to_string();
    Ok((status.code(), combined))
}

struct WardDaemonState {
    proc: Option<Child>,
    stderr_lines: Arc<Mutex<VecDeque<String>>>,
    stderr_thread: Option<JoinHandle<()>>,
    cached_status: Option<Value>,
    cached_status_at: Option<Instant>,
}

pub struct WardManager {
    config: Mutex<Config>,
    state: Mutex<WardDaemonState>,
    start_lock: Mutex<()>,
}

impl WardManager {
    pub fn new(config: Config) -> Self {
        Self {
            config: Mutex::new(config),
            state: Mutex::new(WardDaemonState {
                proc: None,
                stderr_lines: Arc::new(Mutex::new(VecDeque::with_capacity(50))),
                stderr_thread: None,
                cached_status: None,
                cached_status_at: None,
            }),
            start_lock: Mutex::new(()),
        }
    }

    pub fn update_config(&self, new_config: Config) {
        *self.config.lock().expect("ward config mutex poisoned") = new_config;
    }

    fn cfg_snapshot(&self) -> Config {
        self.config.lock().expect("ward config mutex poisoned").clone()
    }

    pub fn profile_dir(&self) -> PathBuf {
        let cfg = self.cfg_snapshot();
        default_profile_dir(&cfg.ward_profile)
    }

    pub fn socket_path(&self) -> PathBuf {
        let cfg = self.cfg_snapshot();
        if !cfg.ward_socket.trim().is_empty() {
            expand_tilde(&cfg.ward_socket)
        } else {
            default_socket_path(&cfg.ward_profile)
        }
    }

    pub fn client(&self) -> WardRpcClient {
        WardRpcClient::new(self.socket_path())
    }

    pub fn get_cached_status(&self, max_age_secs: f64) -> Value {
        {
            let st = self.state.lock().expect("ward state mutex poisoned");
            if let (Some(ref cached), Some(at)) = (&st.cached_status, st.cached_status_at) {
                if at.elapsed().as_secs_f64() < max_age_secs {
                    return cached.clone();
                }
            }
        }
        let sock = self.socket_path();
        if !sock.exists() {
            return json!({"online": false, "accounts": [], "error": "Ward socket not running"});
        }
        match self.client().status(Duration::from_secs(2)) {
            Ok(val) => {
                let mut st = self.state.lock().expect("ward state mutex poisoned");
                st.cached_status = Some(val.clone());
                st.cached_status_at = Some(Instant::now());
                val
            }
            Err(e) => json!({"online": false, "accounts": [], "error": e.to_string()}),
        }
    }

    pub fn ensure_configured(&self) -> Result<(), WardError> {
        let cfg = self.cfg_snapshot();
        if cfg.sender_jid.trim().is_empty() {
            return Err(WardError::Config(
                "No Ward sender account configured. Set [ward] sender_jid in config.toml or in the Web UI under Preferences → Ward.".to_string(),
            ));
        }
        let prof_dir = default_profile_dir(&cfg.ward_profile);
        if profile_has_account(&prof_dir, &cfg.sender_jid) {
            return Ok(());
        }

        let secret_path = &cfg.secret_file;
        if !secret_path.is_file() {
            return Err(WardError::Config(format!(
                "Secret file not found at {}. Please place the password for {} in {} and run `chmod 600 {}`.",
                secret_path.display(),
                cfg.sender_jid,
                secret_path.display(),
                secret_path.display()
            )));
        }

        let secret_text = fs::read_to_string(secret_path)
            .map_err(|e| WardError::Config(format!("Failed reading {}: {e}", secret_path.display())))?;
        if secret_text.trim().is_empty() {
            return Err(WardError::Config(format!(
                "Secret file {} is empty. Please put the password for {} inside it.",
                secret_path.display(),
                cfg.sender_jid
            )));
        }

        if let Ok(meta) = fs::metadata(secret_path) {
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                tracing::warn!(
                    "Secret file {} has permissive permissions ({:03o}); recommend `chmod 600 {}`",
                    secret_path.display(),
                    mode,
                    secret_path.display()
                );
            }
        }

        let recipients = parse_recipients(&cfg.recipient_jid);
        let primary_owner = recipients
            .first()
            .cloned()
            .unwrap_or_else(|| cfg.sender_jid.clone());
        let ward_bin = resolve_ward_binary(&cfg.ward_bin)?;

        tracing::info!(
            "Bootstrapping Ward profile '{}' for {}",
            cfg.ward_profile,
            cfg.sender_jid
        );
        let mut cmd = Command::new(&ward_bin);
        cmd.args([
            "--profile",
            &cfg.ward_profile,
            "--setup-agent",
            "--jid",
            &cfg.sender_jid,
            "--password-file",
        ])
        .arg(secret_path)
        .args(["--owner", &primary_owner, "--harness", "agy"]);

        let (code, combined) = run_ward_setup_with_timeout(&mut cmd, Duration::from_secs(30))?;
        if code != Some(0) && !combined.contains("is already added") {
            return Err(WardError::Config(format!(
                "ward --setup-agent failed (rc={code:?}): {combined}"
            )));
        }
        Ok(())
    }

    pub fn update_account_password(
        &self,
        new_password: &str,
        sender_jid: Option<&str>,
    ) -> Result<Value, WardError> {
        let pw = new_password.trim();
        if pw.is_empty() {
            return Err(WardError::Config("Password must not be empty".to_string()));
        }

        let (secret_path, prof_dir, cur_jid) = {
            let mut cfg = self.config.lock().expect("ward config mutex poisoned");
            if let Some(j) = sender_jid {
                cfg.sender_jid = j.trim().to_string();
            }
            (
                cfg.secret_file.clone(),
                default_profile_dir(&cfg.ward_profile),
                cfg.sender_jid.clone(),
            )
        };

        if let Some(parent) = secret_path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                WardError::Other(format!("Failed creating secret dir: {e}"))
            })?;
        }
        let tmp_name = format!(
            "{}.tmp",
            secret_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("secret")
        );
        let tmp = secret_path.with_file_name(tmp_name);
        {
            let mut fh = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&tmp)
                .map_err(|e| WardError::Other(format!("Failed writing secret temp file: {e}")))?;
            writeln!(fh, "{pw}")
                .and_then(|_| fh.flush())
                .and_then(|_| fh.sync_all())
                .map_err(|e| WardError::Other(format!("Failed syncing secret file: {e}")))?;
        }
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
            .map_err(|e| WardError::Other(format!("Failed chmod 0600 on secret file: {e}")))?;
        fs::rename(&tmp, &secret_path)
            .map_err(|e| WardError::Other(format!("Failed renaming secret file: {e}")))?;

        let was_running = {
            let mut st = self.state.lock().expect("ward state mutex poisoned");
            st.proc
                .as_mut()
                .and_then(|c| c.try_wait().ok())
                .map(|opt| opt.is_none())
                .unwrap_or(false)
        };
        if was_running {
            self.stop();
        }

        let pw_json = prof_dir.join("data").join("passwords.json");
        if profile_has_account(&prof_dir, &cur_jid) && pw_json.is_file() {
            match fs::read_to_string(&pw_json) {
                Ok(raw) => {
                    let parsed: Value =
                        serde_json::from_str(if raw.trim().is_empty() { "{}" } else { &raw })
                            .unwrap_or_else(|_| json!({}));
                    if let Value::Object(mut map) = parsed {
                        map.insert(format!("{cur_jid}:password"), json!(pw));
                        map.insert(cur_jid.clone(), json!(pw));
                        if let Ok(serialized) = serde_json::to_string_pretty(&Value::Object(map)) {
                            let _ = fs::write(&pw_json, serialized);
                            let _ = fs::set_permissions(
                                &pw_json,
                                fs::Permissions::from_mode(0o600),
                            );
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!("Could not update passwords.json directly: {}", e);
                }
            }
        } else {
            self.ensure_configured()?;
        }

        {
            let mut st = self.state.lock().expect("ward state mutex poisoned");
            st.cached_status_at = None;
        }
        self.ensure_running(None)
    }

    fn socket_alive(&self) -> bool {
        let sock = self.socket_path();
        if !sock.exists() {
            return false;
        }
        self.client().status(Duration::from_secs(3)).is_ok()
    }

    pub fn ensure_running(&self, timeout_secs: Option<f64>) -> Result<Value, WardError> {
        let cfg = self.cfg_snapshot();
        let wait_timeout = timeout_secs.unwrap_or(cfg.ward_startup_timeout);

        {
            let _guard = self.start_lock.lock().expect("ward start lock poisoned");
            if !self.socket_alive() {
                if !cfg.manage_ward_daemon {
                    return Err(WardError::Other(format!(
                        "Ward socket {} is not responding and manage_ward_daemon is disabled",
                        self.socket_path().display()
                    )));
                }
                self.ensure_configured()?;
                let ward_bin = resolve_ward_binary(&cfg.ward_bin)?;
                tracing::info!(
                    "Starting headless Ward daemon for profile '{}'",
                    cfg.ward_profile
                );
                let mut child = Command::new(&ward_bin)
                    .args(["--profile", &cfg.ward_profile, "--headless"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| WardError::Other(format!("Failed to spawn ward: {e}")))?;

                let mut st = self.state.lock().expect("ward state mutex poisoned");
                st.stderr_lines.lock().unwrap().clear();
                let sink = Arc::clone(&st.stderr_lines);
                st.stderr_thread = spawn_stderr_drain(child.stderr.take(), sink);
                st.proc = Some(child);
            }
        }

        let deadline = Instant::now() + Duration::from_secs_f64(wait_timeout.max(1.0));
        let mut last_err: Option<WardError> = None;
        while Instant::now() < deadline {
            {
                let mut st = self.state.lock().expect("ward state mutex poisoned");
                if let Some(ref mut proc) = st.proc {
                    if let Ok(Some(exit_st)) = proc.try_wait() {
                        let tail: Vec<String> =
                            st.stderr_lines.lock().unwrap().iter().cloned().collect();
                        return Err(WardError::Other(format!(
                            "Ward headless daemon exited early (rc={:?}): {}",
                            exit_st.code(),
                            tail.join("\n")
                        )));
                    }
                }
            }

            match self.client().status(Duration::from_secs(5)) {
                Ok(val) => {
                    let online = self.client().is_account_online(&cfg.sender_jid, Some(&val));
                    let mut st = self.state.lock().expect("ward state mutex poisoned");
                    st.cached_status = Some(val.clone());
                    st.cached_status_at = Some(Instant::now());
                    if online {
                        tracing::info!("Ward account {} is online", cfg.sender_jid);
                        return Ok(val);
                    }
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
            thread::sleep(Duration::from_millis(500));
        }

        let tail: Vec<String> = {
            let st = self.state.lock().expect("ward state mutex poisoned");
            let lines = st.stderr_lines.lock().unwrap().iter().cloned().collect();
            lines
        };
        Err(WardError::Other(format!(
            "Timed out after {:.0}s waiting for {} to come online (last_err={:?}): {}",
            wait_timeout,
            cfg.sender_jid,
            last_err.map(|e| e.to_string()),
            tail.join("\n")
        )))
    }

    pub fn send_text(
        &self,
        body: &str,
        recipients: Option<&[String]>,
    ) -> Result<Vec<Value>, WardError> {
        let cfg = self.cfg_snapshot();
        let targets = match recipients {
            Some(r) => r.to_vec(),
            None => parse_recipients(&cfg.recipient_jid),
        };
        if targets.is_empty() {
            return Err(WardError::Config("No recipient JID configured".to_string()));
        }
        self.ensure_running(None)?;
        let client = self.client();
        let mut results = Vec::new();
        for jid in targets {
            let res = client.send_message(&jid, body, Duration::from_secs(30))?;
            results.push(json!({ "jid": jid, "result": res }));
        }
        Ok(results)
    }

    pub fn send_video(
        &self,
        path: &Path,
        caption: &str,
        recipients: Option<&[String]>,
    ) -> Result<Value, WardError> {
        let cfg = self.cfg_snapshot();
        let targets = match recipients {
            Some(r) => r.to_vec(),
            None => parse_recipients(&cfg.recipient_jid),
        };
        if targets.is_empty() {
            return Err(WardError::Config("No recipient JID configured".to_string()));
        }

        let attempts = cfg.send_retries.max(1);
        let backoffs = [5.0f64, 15.0, 30.0];
        let mut last_err: Option<WardError> = None;
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file");

        for attempt in 1..=attempts {
            match (|| -> Result<Value, WardError> {
                self.ensure_running(None)?;
                let client = self.client();
                let mut per_recipient = Vec::new();
                for jid in &targets {
                    let res = client.send_file(
                        jid,
                        path,
                        caption,
                        Duration::from_secs_f64(cfg.ward_upload_timeout.max(10.0)),
                    )?;
                    per_recipient.push(json!({ "jid": jid, "result": res }));
                    tracing::info!(
                        "Sent {} to {} via Ward (attempt {}/{})",
                        fname,
                        jid,
                        attempt,
                        attempts
                    );
                }
                if per_recipient.len() == 1 {
                    Ok(per_recipient[0]["result"].clone())
                } else {
                    Ok(json!({ "sent_to": per_recipient }))
                }
            })() {
                Ok(val) => return Ok(val),
                Err(e) if e.is_config() => return Err(e),
                Err(e) => {
                    tracing::warn!(
                        "Ward send_file failed for {} (attempt {}/{}): {}",
                        fname,
                        attempt,
                        attempts,
                        e
                    );
                    last_err = Some(e);
                    if attempt < attempts {
                        let delay = backoffs[(attempt as usize - 1).min(backoffs.len() - 1)];
                        thread::sleep(Duration::from_secs_f64(delay));
                    }
                }
            }
        }

        Err(WardError::Other(format!(
            "Failed to send {fname} after {attempts} attempts: {}",
            last_err.map(|e| e.to_string()).unwrap_or_default()
        )))
    }

    pub fn send_snapshot(&self, path: &Path, caption: &str) -> Result<Value, WardError> {
        self.send_video(path, caption, None)
    }

    pub fn stop(&self) {
        let mut proc_opt = {
            let mut st = self.state.lock().expect("ward state mutex poisoned");
            st.proc.take()
        };
        let Some(ref mut proc) = proc_opt else {
            return;
        };
        if let Ok(Some(_)) = proc.try_wait() {
            return;
        }
        let pid = proc.id();
        tracing::info!("Stopping managed Ward headless daemon (pid={})", pid);
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = proc.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        tracing::warn!("Ward daemon did not exit on SIGTERM; sending SIGKILL");
        let _ = proc.kill();
        let _ = proc.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_recipients() {
        assert_eq!(
            parse_recipients("a@example.org, b@example.org; a@example.org , "),
            vec!["a@example.org".to_string(), "b@example.org".to_string()]
        );
        assert!(parse_recipients("  ").is_empty());
    }

    #[test]
    fn test_default_paths() {
        let pdir = default_profile_dir("gander");
        assert!(pdir.ends_with("ward-profiles/gander"));
        let sock = default_socket_path("gander");
        assert!(sock.ends_with("ward-profiles/gander/state/ward.sock"));
    }

    #[test]
    fn test_profile_has_account_sqlite() {
        let tmp = tempfile::tempdir().unwrap();
        let pdir = tmp.path().join("prof");
        let data_dir = pdir.join("data");
        fs::create_dir_all(&data_dir).unwrap();

        assert!(!profile_has_account(&pdir, "bot@example.org"));

        let db_path = data_dir.join("ward.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "CREATE TABLE accounts (jid TEXT PRIMARY KEY, enabled INTEGER)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (jid, enabled) VALUES ('Bot@Example.org', 1)",
            [],
        )
        .unwrap();
        drop(conn);

        // Missing password file
        assert!(!profile_has_account(&pdir, "bot@example.org"));

        fs::write(data_dir.join("passwords.json"), "{}").unwrap();
        assert!(profile_has_account(&pdir, "bot@example.org"));
        assert!(!profile_has_account(&pdir, "other@example.org"));
    }

    #[test]
    fn test_ward_rpc_client_unix_socket() {
        use std::os::unix::net::UnixListener;

        let tmp = tempfile::tempdir().unwrap();
        let sock_path = tmp.path().join("ward.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();

        let server = thread::spawn(move || {
            if let Ok((mut conn, _)) = listener.accept() {
                let mut reader = BufReader::new(conn.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let req: Value = serde_json::from_str(&line).unwrap();
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": req["id"],
                    "result": {
                        "online": true,
                        "accounts": [{ "jid": "cam@example.org", "online": true }]
                    }
                });
                writeln!(conn, "{}", resp).unwrap();
            }
        });

        let client = WardRpcClient::new(sock_path);
        let st = client.status(Duration::from_secs(2)).unwrap();
        assert!(client.is_account_online("cam@example.org", Some(&st)));
        assert!(!client.is_account_online("nobody@example.org", Some(&st)));
        server.join().unwrap();
    }
}
