use crate::config::QRRule;
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::env;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static MISSING_BACKEND_WARNED: OnceLock<()> = OnceLock::new();

#[derive(Debug, Clone, PartialEq)]
pub struct QRMatch {
    pub rule: QRRule,
    pub raw_text: String,
    pub matched_key: String,
    pub matched_value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QRExecutionResult {
    pub rule_id: String,
    pub rule_name: String,
    pub action_type: String,
    pub raw_text: String,
    pub ok: bool,
    pub returncode: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_s: f64,
}

pub type BuiltinHandler<'a> = &'a dyn Fn(&str, &QRMatch) -> (bool, String);

fn find_in_path(bin: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn qr_backend_available() -> &'static str {
    if find_in_path("zbarimg").is_some() {
        "zbarimg"
    } else {
        "none"
    }
}

fn wait_child_with_timeout(
    mut child: Child,
    timeout: Duration,
) -> std::io::Result<Option<(i32, String, String)>> {
    let start = Instant::now();
    loop {
        match child.try_wait()? {
            Some(status) => {
                let mut stdout = String::new();
                let mut stderr = String::new();
                if let Some(mut out) = child.stdout.take() {
                    let _ = out.read_to_string(&mut stdout);
                }
                if let Some(mut err) = child.stderr.take() {
                    let _ = err.read_to_string(&mut stderr);
                }
                return Ok(Some((status.code().unwrap_or(-1), stdout, stderr)));
            }
            None => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

pub fn scan_qr_codes(jpeg_bytes: &[u8], timeout_secs: f64) -> Vec<String> {
    if jpeg_bytes.is_empty() {
        return Vec::new();
    }
    let Some(zbar_bin) = find_in_path("zbarimg") else {
        MISSING_BACKEND_WARNED.get_or_init(|| {
            tracing::warn!("No QR decoder found (install `zbar` / `zbarimg`)");
        });
        return Vec::new();
    };

    let Ok(mut tf) = tempfile::Builder::new()
        .prefix("gander-qr-")
        .suffix(".jpg")
        .tempfile()
    else {
        return Vec::new();
    };
    if tf.write_all(jpeg_bytes).is_err() || tf.flush().is_err() {
        return Vec::new();
    }

    let child = match Command::new(zbar_bin)
        .args([
            "--quiet",
            "--raw",
            "--nodbus",
            "-Sdisable",
            "-Sqrcode.enable",
        ])
        .arg(tf.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("zbarimg failed to spawn: {}", e);
            return Vec::new();
        }
    };

    let timeout = Duration::from_secs_f64(timeout_secs.max(0.5));
    match wait_child_with_timeout(child, timeout) {
        Ok(Some((code, stdout, stderr))) => {
            // zbarimg exits 0 when codes found, 4 when no barcode found
            if code != 0 && code != 4 {
                tracing::debug!("zbarimg rc={} stderr={}", code, stderr.trim());
                return Vec::new();
            }
            if code == 4 || stdout.is_empty() {
                return Vec::new();
            }
            stdout
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        }
        Ok(None) => {
            tracing::warn!("zbarimg timed out after {:.1}s", timeout_secs);
            Vec::new()
        }
        Err(e) => {
            tracing::warn!("zbarimg wait failed: {}", e);
            Vec::new()
        }
    }
}

fn json_val_to_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}

pub fn parse_qr_kv(raw: &str) -> HashMap<String, String> {
    let text = raw.trim();
    if text.is_empty() {
        return HashMap::new();
    }

    if text.starts_with('{') && text.ends_with('}') {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text) {
            return map
                .into_iter()
                .map(|(k, v)| (k.trim().to_string(), json_val_to_str(&v)))
                .collect();
        }
    }

    let mut pairs = HashMap::new();
    for tok in text.split([';', '\n', '&']) {
        let tok = tok.trim();
        if tok.is_empty() {
            continue;
        }
        if let Some((k, v)) = tok.split_once('=') {
            let k = k.trim();
            if !k.is_empty() {
                pairs.insert(k.to_string(), v.trim().to_string());
            }
        } else if let Some((k, v)) = tok.split_once(':') {
            let lower = tok.to_ascii_lowercase();
            if !lower.starts_with("http://") && !lower.starts_with("https://") {
                let k = k.trim();
                if !k.is_empty() {
                    pairs.insert(k.to_string(), v.trim().to_string());
                }
            }
        }
    }
    pairs
}

pub fn match_qr_rule(raw: &str, rule: &QRRule) -> Option<QRMatch> {
    if !rule.enabled {
        return None;
    }
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }

    let want_key = rule.key.trim();
    let want_val = rule.value.trim();

    if want_key.is_empty() {
        if want_val.is_empty() {
            return None;
        }
        if text == want_val {
            return Some(QRMatch {
                rule: rule.clone(),
                raw_text: text.to_string(),
                matched_key: String::new(),
                matched_value: text.to_string(),
            });
        }
        return None;
    }

    let kv = parse_qr_kv(text);
    if let Some(actual) = kv.get(want_key) {
        if want_val.is_empty() || actual == want_val {
            return Some(QRMatch {
                rule: rule.clone(),
                raw_text: text.to_string(),
                matched_key: want_key.to_string(),
                matched_value: actual.clone(),
            });
        }
    }
    None
}

fn truncate_2000(s: &str) -> String {
    s.chars().take(2000).collect()
}

pub struct QRTriggerEngine {
    last_fired: Mutex<HashMap<String, Instant>>,
}

impl Default for QRTriggerEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl QRTriggerEngine {
    pub fn new() -> Self {
        Self {
            last_fired: Mutex::new(HashMap::new()),
        }
    }

    fn can_fire(&self, rule: &QRRule, now: Instant) -> bool {
        let mut map = self.last_fired.lock().expect("qr mutex poisoned");
        if let Some(&last) = map.get(&rule.id) {
            if now.duration_since(last).as_secs_f64() < rule.cooldown_seconds {
                return false;
            }
        }
        map.insert(rule.id.clone(), now);
        true
    }

    pub fn execute_match(
        &self,
        m: &QRMatch,
        camera_id: &str,
        builtin_handler: Option<BuiltinHandler<'_>>,
    ) -> QRExecutionResult {
        let rule = &m.rule;
        let start = Instant::now();

        if rule.action_type == "command" {
            if rule.command.trim().is_empty() {
                return QRExecutionResult {
                    rule_id: rule.id.clone(),
                    rule_name: rule.name.clone(),
                    action_type: rule.action_type.clone(),
                    raw_text: m.raw_text.clone(),
                    ok: false,
                    returncode: -1,
                    stdout: String::new(),
                    stderr: "Empty command configured for QR rule".to_string(),
                    duration_s: 0.0,
                };
            }

            let ts = Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
            let child = Command::new("/bin/bash")
                .args(["-lc", &rule.command])
                .env("GANDER_QR_RAW", &m.raw_text)
                .env("GANDER_QR_KEY", &m.matched_key)
                .env("GANDER_QR_VALUE", &m.matched_value)
                .env("GANDER_CAMERA_ID", camera_id)
                .env("GANDER_RULE_NAME", &rule.name)
                .env("GANDER_TIMESTAMP", &ts)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();

            let timeout = Duration::from_secs_f64(rule.timeout_seconds.max(1.0));
            return match child {
                Ok(c) => match wait_child_with_timeout(c, timeout) {
                    Ok(Some((code, stdout, stderr))) => QRExecutionResult {
                        rule_id: rule.id.clone(),
                        rule_name: rule.name.clone(),
                        action_type: rule.action_type.clone(),
                        raw_text: m.raw_text.clone(),
                        ok: code == 0,
                        returncode: code,
                        stdout: truncate_2000(&stdout),
                        stderr: truncate_2000(&stderr),
                        duration_s: (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
                    },
                    Ok(None) => QRExecutionResult {
                        rule_id: rule.id.clone(),
                        rule_name: rule.name.clone(),
                        action_type: rule.action_type.clone(),
                        raw_text: m.raw_text.clone(),
                        ok: false,
                        returncode: -1,
                        stdout: String::new(),
                        stderr: format!("Command timed out after {}s", rule.timeout_seconds),
                        duration_s: (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
                    },
                    Err(e) => QRExecutionResult {
                        rule_id: rule.id.clone(),
                        rule_name: rule.name.clone(),
                        action_type: rule.action_type.clone(),
                        raw_text: m.raw_text.clone(),
                        ok: false,
                        returncode: -1,
                        stdout: String::new(),
                        stderr: e.to_string(),
                        duration_s: (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
                    },
                },
                Err(e) => QRExecutionResult {
                    rule_id: rule.id.clone(),
                    rule_name: rule.name.clone(),
                    action_type: rule.action_type.clone(),
                    raw_text: m.raw_text.clone(),
                    ok: false,
                    returncode: -1,
                    stdout: String::new(),
                    stderr: e.to_string(),
                    duration_s: (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
                },
            };
        }

        let Some(handler) = builtin_handler else {
            return QRExecutionResult {
                rule_id: rule.id.clone(),
                rule_name: rule.name.clone(),
                action_type: rule.action_type.clone(),
                raw_text: m.raw_text.clone(),
                ok: false,
                returncode: -1,
                stdout: String::new(),
                stderr: format!(
                    "No handler registered for built-in action '{}'",
                    rule.action_type
                ),
                duration_s: (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
            };
        };

        let (ok, msg) = handler(&rule.action_type, m);
        QRExecutionResult {
            rule_id: rule.id.clone(),
            rule_name: rule.name.clone(),
            action_type: rule.action_type.clone(),
            raw_text: m.raw_text.clone(),
            ok,
            returncode: if ok { 0 } else { 1 },
            stdout: if ok { msg.clone() } else { String::new() },
            stderr: if ok { String::new() } else { msg },
            duration_s: (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
        }
    }

    pub fn process_frame(
        &self,
        jpeg_bytes: &[u8],
        rules: &[QRRule],
        camera_id: &str,
        builtin_handler: Option<BuiltinHandler<'_>>,
    ) -> Vec<QRExecutionResult> {
        let enabled_rules: Vec<&QRRule> = rules.iter().filter(|r| r.enabled).collect();
        if enabled_rules.is_empty() {
            return Vec::new();
        }
        let codes = scan_qr_codes(jpeg_bytes, 5.0);
        if codes.is_empty() {
            return Vec::new();
        }

        let now = Instant::now();
        let mut results = Vec::new();
        for code in &codes {
            for rule in &enabled_rules {
                let Some(m) = match_qr_rule(code, rule) else {
                    continue;
                };
                if !self.can_fire(rule, now) {
                    tracing::debug!("QR rule '{}' matched but is in cooldown", rule.name);
                    continue;
                }
                tracing::info!(
                    "QR rule '{}' triggered (action={})",
                    rule.name,
                    rule.action_type
                );
                results.push(self.execute_match(&m, camera_id, builtin_handler));
            }
        }
        results
    }

    pub fn test_rule(
        &self,
        rule: &QRRule,
        camera_id: &str,
        builtin_handler: Option<BuiltinHandler<'_>>,
        sample_raw: Option<&str>,
    ) -> QRExecutionResult {
        let raw_text = match sample_raw {
            Some(s) => s.to_string(),
            None => {
                if !rule.key.trim().is_empty() {
                    let val = if rule.value.trim().is_empty() {
                        "test"
                    } else {
                        rule.value.trim()
                    };
                    format!("{}={}", rule.key.trim(), val)
                } else if rule.value.trim().is_empty() {
                    "test".to_string()
                } else {
                    rule.value.trim().to_string()
                }
            }
        };

        let m = QRMatch {
            rule: rule.clone(),
            raw_text: raw_text.clone(),
            matched_key: rule.key.trim().to_string(),
            matched_value: if rule.value.trim().is_empty() {
                raw_text
            } else {
                rule.value.trim().to_string()
            },
        };
        self.execute_match(&m, camera_id, builtin_handler)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_qr_kv_formats() {
        let j = parse_qr_kv(r#"{"action": "disarm", "zone": 2}"#);
        assert_eq!(j.get("action").map(String::as_str), Some("disarm"));
        assert_eq!(j.get("zone").map(String::as_str), Some("2"));

        let kv = parse_qr_kv("action=arm;user:alice&note=ok");
        assert_eq!(kv.get("action").map(String::as_str), Some("arm"));
        assert_eq!(kv.get("user").map(String::as_str), Some("alice"));
        assert_eq!(kv.get("note").map(String::as_str), Some("ok"));

        let url = parse_qr_kv("https://example.com/path");
        assert!(url.is_empty());
    }

    #[test]
    fn test_match_qr_rule() {
        let rule = QRRule {
            id: "r1".to_string(),
            name: "Disarm".to_string(),
            enabled: true,
            key: "action".to_string(),
            value: "disarm".to_string(),
            ..QRRule::default()
        };
        let m = match_qr_rule("action=disarm", &rule).unwrap();
        assert_eq!(m.matched_key, "action");
        assert_eq!(m.matched_value, "disarm");
        assert!(match_qr_rule("action=arm", &rule).is_none());

        let exact_rule = QRRule {
            id: "r2".to_string(),
            name: "Exact".to_string(),
            enabled: true,
            key: String::new(),
            value: "OPEN_GATE".to_string(),
            ..QRRule::default()
        };
        assert!(match_qr_rule("OPEN_GATE", &exact_rule).is_some());
        assert!(match_qr_rule("CLOSE_GATE", &exact_rule).is_none());
    }

    #[test]
    fn test_execute_command_and_builtin_and_cooldown() {
        let engine = QRTriggerEngine::new();
        let cmd_rule = QRRule {
            id: "cmd1".to_string(),
            name: "EchoEnv".to_string(),
            enabled: true,
            key: "k".to_string(),
            value: "v".to_string(),
            action_type: "command".to_string(),
            command: "echo \"$GANDER_CAMERA_ID:$GANDER_QR_KEY=$GANDER_QR_VALUE\"".to_string(),
            cooldown_seconds: 60.0,
            timeout_seconds: 5.0,
            notify_xmpp: false,
        };
        let res = engine.test_rule(&cmd_rule, "porch-cam", None, None);
        assert!(res.ok);
        assert_eq!(res.returncode, 0);
        assert_eq!(res.stdout.trim(), "porch-cam:k=v");

        let builtin_rule = QRRule {
            id: "b1".to_string(),
            name: "Disarm".to_string(),
            enabled: true,
            action_type: "disarm".to_string(),
            cooldown_seconds: 60.0,
            ..QRRule::default()
        };
        let handler = |action: &str, _m: &QRMatch| -> (bool, String) {
            (action == "disarm", format!("handled:{action}"))
        };
        let bres = engine.test_rule(&builtin_rule, "porch-cam", Some(&handler), None);
        assert!(bres.ok);
        assert_eq!(bres.stdout, "handled:disarm");

        // Cooldown check
        let now = Instant::now();
        assert!(engine.can_fire(&cmd_rule, now));
        assert!(!engine.can_fire(&cmd_rule, now + Duration::from_secs(10)));
        assert!(engine.can_fire(&cmd_rule, now + Duration::from_secs(61)));
    }
}
