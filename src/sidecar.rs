use crate::protocol::{ProtocolEvent, Request, Response, SessionFailureReason};
use anyhow::{Context, Result, anyhow};
use async_channel::{Receiver, Sender};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

fn request_timeout(method: &str) -> Duration {
    Duration::from_secs(if matches!(method, "login_qr" | "login_password") {
        180
    } else {
        30
    })
}

pub struct Sidecar {
    child: Arc<Mutex<Option<Child>>>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    next_id: AtomicU64,
    generation: Arc<AtomicU64>,
    pending_ids: Arc<Mutex<HashSet<u64>>>,
    timeout_tx: std::sync::mpsc::Sender<(u64, Instant, u64)>,
    event_tx: Sender<(u64, ProtocolEvent)>,
    pub events: Receiver<(u64, ProtocolEvent)>,
    repo_root: PathBuf,
    data_dir: PathBuf,
}

#[derive(Debug, Clone)]
pub struct SidecarStatus {
    pub runtime: &'static str,
    pub running: bool,
    pub pid: Option<u32>,
    pub pending_requests: usize,
}

impl Sidecar {
    #[cfg(test)]
    pub fn spawn(repo_root: &Path, data_dir: &Path) -> Result<Self> {
        crate::config::ensure_private_dir(data_dir)?;
        let cfg = crate::config::AppConfig::load(data_dir);
        Self::spawn_with_config(repo_root, data_dir, &cfg)
    }

    pub fn spawn_with_config(
        repo_root: &Path,
        data_dir: &Path,
        cfg: &crate::config::AppConfig,
    ) -> Result<Self> {
        let (tx, rx) = async_channel::bounded::<(u64, ProtocolEvent)>(1024);
        let pending_ids = Arc::new(Mutex::new(HashSet::new()));
        let (timeout_tx, timeout_rx) = std::sync::mpsc::channel();
        spawn_timeout_worker(timeout_rx, pending_ids.clone(), tx.clone());
        let sidecar = Self {
            child: Arc::new(Mutex::new(None)),
            stdin: Arc::new(Mutex::new(None)),
            next_id: AtomicU64::new(1),
            generation: Arc::new(AtomicU64::new(0)),
            pending_ids,
            timeout_tx,
            event_tx: tx,
            events: rx,
            repo_root: repo_root.to_path_buf(),
            data_dir: data_dir.to_path_buf(),
        };
        sidecar.start_process_with_config(Some(cfg))?;
        Ok(sidecar)
    }

    fn start_process(&self) -> Result<()> {
        self.start_process_with_config(None)
    }

    fn start_process_with_config(
        &self,
        initial_cfg: Option<&crate::config::AppConfig>,
    ) -> Result<()> {
        let script = self.repo_root.join("protocol/src/main.ts");
        let compiled = self.repo_root.join("protocol/line-gtk-protocol");
        if !compiled.is_file() && !script.exists() {
            return Err(anyhow!("protocol sidecar missing at {}", script.display()));
        }
        crate::config::ensure_private_dir(&self.data_dir)?;
        let owned_cfg;
        let cfg = match initial_cfg {
            Some(c) => c,
            None => {
                owned_cfg = crate::config::AppConfig::load(&self.data_dir);
                &owned_cfg
            }
        };
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;

        let (mut command, runtime) = if compiled.is_file() {
            (Command::new(&compiled), compiled)
        } else {
            let deno = find_deno()?;
            let mut command = Command::new(&deno);
            command
                .arg("run")
                .arg("--no-prompt")
                // Attachments may be selected from anywhere, but writes remain
                // confined to application data. Network endpoints are negotiated
                // dynamically by LINE and cannot be safely enumerated.
                .arg("--allow-read")
                .arg(format!("--allow-write={}", self.data_dir.display()))
                .arg("--allow-net")
                .arg("--allow-run=ffmpeg,ffprobe")
                .arg("--allow-sys")
                .arg("--allow-env=HOME,PATH,DENO_DIR,Q_DEBUG,NODE_DEBUG,NO_COLOR,LINE_GTK_DATA,LINE_GTK_LANG,LINE_GTK_CACHE_RETENTION,LINE_GTK_LEGY_HTTPS_ONLY,LINE_GTK_AUDIO_INPUT,LINE_GTK_AUDIO_OUTPUT,LINE_GTK_VIDEO_INPUT,LINE_DEVICE,LINE_VERSION,LINE_CALL_DEVNAME,LINE_CALL_DEVICE_INFO,LINE_CALL_OPUS_SIGNAL,LINE_CALL_DEBUG")
                .arg(&script);
            (command, deno)
        };

        let mut child = command
            .current_dir(self.repo_root.join("protocol"))
            .env("LINE_GTK_DATA", &self.data_dir)
            .env("LINE_GTK_LANG", cfg.language.clone())
            .env("LINE_GTK_CACHE_RETENTION", cfg.cache_retention.clone())
            .env("LINE_GTK_AUDIO_INPUT", {
                if cfg.audio_input.is_empty() {
                    "default"
                } else {
                    cfg.audio_input.as_str()
                }
            })
            .env("LINE_GTK_AUDIO_OUTPUT", {
                if cfg.audio_output.is_empty() {
                    "default"
                } else {
                    cfg.audio_output.as_str()
                }
            })
            .env("LINE_GTK_VIDEO_INPUT", &cfg.video_input)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    runtime.parent().unwrap_or(Path::new(".")).display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| {
                format!("failed to spawn protocol runtime at {}", runtime.display())
            })?;

        let stdout = child.stdout.take().context("sidecar stdout missing")?;
        let stdin = child.stdin.take().context("sidecar stdin missing")?;
        let stderr = child.stderr.take().context("sidecar stderr missing")?;
        let tx = self.event_tx.clone();
        let pending_ids = self.pending_ids.clone();
        let current_generation = self.generation.clone();

        thread::Builder::new()
            .name("line-sidecar-stdout".into())
            .spawn(move || {
                read_loop(
                    stdout,
                    tx.clone(),
                    pending_ids,
                    current_generation.clone(),
                    generation,
                );
                if current_generation.load(Ordering::SeqCst) == generation {
                    let _ = tx.send_blocking((generation, ProtocolEvent::Exited(-1)));
                }
            })
            .context("failed to start sidecar reader")?;

        thread::Builder::new()
            .name("line-sidecar-stderr".into())
            .spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(|line| line.ok()) {
                    tracing::warn!(target: "line_gtk::protocol", "{line}");
                }
            })
            .context("failed to start sidecar stderr reader")?;

        *self.child.lock().map_err(|_| anyhow!("child lock"))? = Some(child);
        *self.stdin.lock().map_err(|_| anyhow!("stdin lock"))? = Some(stdin);
        Ok(())
    }

    /// Kill the protocol process and start a fresh one (for Retry during PIN).
    pub fn restart(&self) -> Result<()> {
        self.stop_process();
        // Drop stale auth so Ready always goes through QR again.
        for name in ["auth-token.txt", "auth-device.txt"] {
            let _ = std::fs::remove_file(self.data_dir.join(name));
        }
        while self.events.try_recv().is_ok() {}
        self.start_process()
    }

    /// Restart after an unexpected crash while preserving the linked session.
    pub fn recover(&self) -> Result<()> {
        self.stop_process();
        self.start_process()
    }

    pub fn status(&self) -> SidecarStatus {
        let (running, pid) = self
            .child
            .lock()
            .ok()
            .and_then(|mut child| {
                child.as_mut().map(|process| {
                    let running = process.try_wait().ok().flatten().is_none();
                    (running, Some(process.id()))
                })
            })
            .unwrap_or((false, None));
        SidecarStatus {
            runtime: if self.repo_root.join("protocol/line-gtk-protocol").is_file() {
                "compiled"
            } else {
                "deno"
            },
            running,
            pid,
            pending_requests: self.pending_ids.lock().map(|ids| ids.len()).unwrap_or(0),
        }
    }

    fn stop_process(&self) {
        // Invalidate the reader before closing stdout so an intentional restart
        // is not reported as an unexpected crash.
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Ok(mut stdin) = self.stdin.lock() {
            *stdin = None;
        }
        if let Ok(mut pending) = self.pending_ids.lock() {
            pending.clear();
        }
    }

    pub fn request(&self, method: &str, params: Option<Value>) -> Result<u64> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let req = Request {
            id,
            method: method.to_string(),
            params,
        };
        let mut line = serde_json::to_string(&req)?;
        line.push('\n');
        let mut stdin_guard = self.stdin.lock().map_err(|_| anyhow!("stdin lock"))?;
        let stdin = stdin_guard
            .as_mut()
            .ok_or_else(|| anyhow!("sidecar stdin unavailable"))?;
        self.pending_ids
            .lock()
            .map_err(|_| anyhow!("pending request lock"))?
            .insert(id);
        if let Err(error) = stdin
            .write_all(line.as_bytes())
            .and_then(|()| stdin.flush())
        {
            if let Ok(mut pending) = self.pending_ids.lock() {
                pending.remove(&id);
            }
            return Err(error.into());
        }
        let _ = self.timeout_tx.send((
            id,
            Instant::now() + request_timeout(method),
            self.generation.load(Ordering::SeqCst),
        ));
        Ok(id)
    }

    pub fn is_current_generation(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    pub fn login_qr(&self) -> Result<u64> {
        self.request("login_qr", None)
    }

    pub fn login_password(&self, email: &str, password: &str) -> Result<u64> {
        self.request(
            "login_password",
            Some(json!({ "email": email, "password": password })),
        )
    }

    pub fn list_chats(&self) -> Result<u64> {
        self.request("list_chats", Some(json!({ "force": false })))
    }

    pub fn fetch_messages(&self, chat_mid: &str, limit: u32) -> Result<u64> {
        self.request(
            "fetch_messages",
            Some(json!({ "chatMid": chat_mid, "limit": limit, "force": false })),
        )
    }

    pub fn fetch_older_messages(
        &self,
        chat_mid: &str,
        before: &crate::protocol::HistoryCursor,
    ) -> Result<u64> {
        self.request(
            "fetch_older_messages",
            Some(json!({"chatMid":chat_mid,"before":before})),
        )
    }

    pub fn send_location(
        &self,
        chat_mid: &str,
        location: &crate::protocol::LocationInfo,
    ) -> Result<u64> {
        anyhow::ensure!(location.is_valid(), "invalid_location");
        self.request(
            "send_location",
            Some(serde_json::json!({"chatMid":chat_mid,"location":location})),
        )
    }

    pub fn react_message(&self, chat_mid: &str, message_id: &str, reaction: u8) -> Result<u64> {
        self.request(
            "react_message",
            Some(json!({"chatMid": chat_mid, "messageId": message_id, "reaction": reaction})),
        )
    }

    pub fn refresh_messages(&self, chat_mid: &str, limit: u32) -> Result<u64> {
        self.request(
            "fetch_messages",
            Some(json!({"chatMid": chat_mid, "limit": limit, "force": true, "background": true})),
        )
    }

    pub fn send_message(&self, chat_mid: &str, text: &str) -> Result<u64> {
        self.request(
            "send_message",
            Some(json!({ "chatMid": chat_mid, "text": text })),
        )
    }

    pub fn send_reply(
        &self,
        chat_mid: &str,
        text: &str,
        reply: Option<&crate::protocol::ReplyTarget>,
    ) -> Result<u64> {
        self.request(
            "send_message",
            Some(json!({ "chatMid": chat_mid, "text": text, "reply": reply })),
        )
    }

    pub fn send_audio(
        &self,
        chat_mid: &str,
        file_path: &str,
        duration_ms: Option<u64>,
    ) -> Result<u64> {
        let mut params = json!({ "chatMid": chat_mid, "filePath": file_path });
        if let Some(ms) = duration_ms {
            params["durationMs"] = json!(ms);
        }
        self.request("send_audio", Some(params))
    }

    pub fn send_media_named(
        &self,
        chat_mid: &str,
        file_path: &str,
        o_type: &str,
        duration_ms: Option<u64>,
        file_name: &str,
    ) -> Result<u64> {
        let mut params = json!({"chatMid": chat_mid, "filePath": file_path, "oType": o_type, "fileName": file_name});
        if let Some(ms) = duration_ms {
            params["durationMs"] = json!(ms);
        }
        self.request("send_media", Some(params))
    }

    pub fn download_media(&self, chat_mid: &str, message_id: &str) -> Result<u64> {
        self.request(
            "download_media",
            Some(json!({ "chatMid": chat_mid, "messageId": message_id })),
        )
    }

    pub fn share_file(&self, chat_mid: &str, file_path: &str, file_name: &str) -> Result<u64> {
        self.request(
            "send_media",
            Some(json!({
                "chatMid": chat_mid,
                "filePath": file_path,
                "fileName": file_name,
                "oType": "file",
            })),
        )
    }

    pub fn send_sticker(
        &self,
        chat_mid: &str,
        sticker_id: &str,
        package_id: &str,
        version: Option<&str>,
    ) -> Result<u64> {
        let mut params = json!({
            "chatMid": chat_mid,
            "stickerId": sticker_id,
            "packageId": package_id,
        });
        if let Some(v) = version.filter(|s| !s.is_empty()) {
            params["version"] = json!(v);
        }
        self.request("send_sticker", Some(params))
    }

    pub fn list_stickers(&self) -> Result<u64> {
        self.request("list_stickers", None)
    }

    pub fn mark_read(&self, chat_mid: &str, last_message_id: &str) -> Result<u64> {
        self.request(
            "mark_read",
            Some(json!({ "chatMid": chat_mid, "lastMessageId": last_message_id })),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn call_start(
        &self,
        mid: &str,
        call_type: &str,
        audio_input: &str,
        audio_output: &str,
        video_input: &str,
        mirror: bool,
        mic_gain: f64,
        spk_gain: f64,
    ) -> Result<u64> {
        self.request(
            "call_start",
            Some(json!({
                "mid": mid,
                "callType": call_type,
                "audioInput": if audio_input.is_empty() { "default" } else { audio_input },
                "audioOutput": if audio_output.is_empty() { "default" } else { audio_output },
                "videoInput": video_input,
                "mirror": mirror,
                "micGain": mic_gain,
                "spkGain": spk_gain,
            })),
        )
    }

    pub fn call_answer(
        &self,
        audio_input: &str,
        audio_output: &str,
        video_input: &str,
        mirror: bool,
        mic_gain: f64,
        spk_gain: f64,
    ) -> Result<u64> {
        self.request(
            "call_answer",
            Some(json!({
                "audioInput": if audio_input.is_empty() { "default" } else { audio_input },
                "audioOutput": if audio_output.is_empty() { "default" } else { audio_output },
                "videoInput": video_input,
                "mirror": mirror,
                "micGain": mic_gain,
                "spkGain": spk_gain,
            })),
        )
    }

    pub fn call_decline(&self) -> Result<u64> {
        self.request("call_decline", None)
    }

    pub fn call_end(&self) -> Result<u64> {
        self.request("call_end", None)
    }

    pub fn call_set_audio(
        &self,
        muted: bool,
        deafened: bool,
        mic_gain: Option<f64>,
        spk_gain: Option<f64>,
    ) -> Result<u64> {
        let mut body = json!({ "muted": muted, "deafened": deafened });
        if let Some(g) = mic_gain {
            body["micGain"] = json!(g);
        }
        if let Some(g) = spk_gain {
            body["spkGain"] = json!(g);
        }
        self.request("call_set_audio", Some(body))
    }

    pub fn call_set_video(&self, camera_enabled: bool, mirror: Option<bool>) -> Result<u64> {
        let mut body = json!({ "cameraEnabled": camera_enabled });
        if let Some(m) = mirror {
            body["mirror"] = json!(m);
        }
        self.request("call_set_video", Some(body))
    }

    pub fn send_postback(
        &self,
        chat_mid: &str,
        message_id: &str,
        data: &str,
        uri: Option<&str>,
    ) -> Result<u64> {
        self.request(
            "send_postback",
            Some(json!({
                "chatMid": chat_mid,
                "messageId": message_id,
                "data": data,
                "uri": uri,
            })),
        )
    }

    pub fn clear_cache(&self, kind: &str) -> Result<u64> {
        self.request("clear_cache", Some(json!({ "kind": kind })))
    }

    pub fn list_friends(&self) -> Result<u64> {
        self.request("list_friends", Some(json!({ "force": false })))
    }

    pub fn add_friend(&self, userid: &str) -> Result<u64> {
        self.request("add_friend", Some(json!({ "userid": userid })))
    }

    pub fn rename_friend(&self, mid: &str, name: &str) -> Result<u64> {
        self.request("rename_friend", Some(json!({ "mid": mid, "name": name })))
    }

    pub fn list_notes(&self, chat_mid: &str, cursor: Option<&str>) -> Result<u64> {
        let mut params = json!({ "chatMid": chat_mid });
        if let Some(c) = cursor.filter(|s| !s.is_empty()) {
            params["cursor"] = json!(c);
        }
        self.request("list_notes", Some(params))
    }

    pub fn get_note(&self, chat_mid: &str, note_id: &str) -> Result<u64> {
        self.request(
            "get_note",
            Some(json!({ "chatMid": chat_mid, "noteId": note_id })),
        )
    }

    pub fn create_note(&self, chat_mid: &str, text: &str) -> Result<u64> {
        self.request(
            "create_note",
            Some(json!({ "chatMid": chat_mid, "text": text })),
        )
    }

    pub fn update_note(&self, chat_mid: &str, note_id: &str, text: &str) -> Result<u64> {
        self.request(
            "update_note",
            Some(json!({ "chatMid": chat_mid, "noteId": note_id, "text": text })),
        )
    }

    pub fn delete_note(&self, chat_mid: &str, note_id: &str) -> Result<u64> {
        self.request(
            "delete_note",
            Some(json!({ "chatMid": chat_mid, "noteId": note_id })),
        )
    }

    pub fn list_note_comments(
        &self,
        chat_mid: &str,
        note_id: &str,
        cursor: Option<&str>,
    ) -> Result<u64> {
        let mut params = json!({ "chatMid": chat_mid, "noteId": note_id });
        if let Some(c) = cursor.filter(|s| !s.is_empty()) {
            params["cursor"] = json!(c);
        }
        self.request("list_note_comments", Some(params))
    }

    pub fn create_note_comment(&self, chat_mid: &str, note_id: &str, text: &str) -> Result<u64> {
        self.request(
            "create_note_comment",
            Some(json!({ "chatMid": chat_mid, "noteId": note_id, "text": text })),
        )
    }

    pub fn logout(&self) -> Result<u64> {
        self.request("logout", None)
    }
}

fn find_deno() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("DENO") {
        return Ok(PathBuf::from(p));
    }
    if let Some(home) = dirs::home_dir() {
        let candidate = home.join(".deno/bin/deno");
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    which("deno").ok_or_else(|| anyhow!("deno not found; install from https://deno.land"))
}

fn which(bin: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).find_map(|dir| {
            let p = dir.join(bin);
            p.exists().then_some(p)
        })
    })
}

fn parse_session_failure_reason(reason: Option<&str>, error: &str) -> SessionFailureReason {
    match reason {
        Some("revoked") => SessionFailureReason::Revoked,
        Some("recoverable" | "transient" | "unknown") => SessionFailureReason::Recoverable,
        _ => {
            if error.contains("relogin_android_required")
                || error.contains("NOT_AUTHORIZED_DEVICE")
                || error.contains("NOT_AUTHORIZED_SESSION")
                || error.contains("NOT_AVAILABLE_SESSION")
                || error.contains("NOT_AUTHENTICATED")
                || error.contains("V3_TOKEN_CLIENT_LOGGED_OUT")
                || error.contains("LOGGED_OUT")
            {
                SessionFailureReason::Revoked
            } else {
                SessionFailureReason::Recoverable
            }
        }
    }
}

fn read_loop<R: std::io::Read>(
    stdout: R,
    tx: Sender<(u64, ProtocolEvent)>,
    pending_ids: Arc<Mutex<HashSet<u64>>>,
    current_generation: Arc<AtomicU64>,
    generation: u64,
) {
    let mut reader = BufReader::with_capacity(64 * 1024, stdout);
    let mut raw_line = String::with_capacity(4096);
    loop {
        if current_generation.load(Ordering::SeqCst) != generation {
            break;
        }
        raw_line.clear();
        match reader.read_line(&mut raw_line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        // Ignore non-JSON logs (e.g. linejs `[login] ForSecure: ...`).
        if !line.starts_with('{') {
            eprintln!("[sidecar] {line}");
            continue;
        }
        match serde_json::from_str::<Response>(line) {
            Ok(mut resp) => {
                if let Some(event) = resp.event.as_deref() {
                    let ev = match event {
                        "ready" => ProtocolEvent::Ready {
                            has_auth: resp
                                .extra
                                .get("hasAuth")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false),
                        },
                        "session" => ProtocolEvent::Session {
                            mid: resp
                                .extra
                                .get("mid")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            display_name: resp
                                .extra
                                .get("displayName")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            status_message: resp
                                .extra
                                .get("statusMessage")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            picture_path: resp
                                .extra
                                .get("picturePath")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                            avatar_path: resp
                                .extra
                                .get("avatarPath")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                            picture_url: resp
                                .extra
                                .get("pictureUrl")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                        },
                        "session_reconnecting" => ProtocolEvent::SessionReconnecting {
                            attempt: resp
                                .extra
                                .get("attempt")
                                .and_then(|v| v.as_u64())
                                .and_then(|n| u32::try_from(n).ok())
                                .unwrap_or(1),
                            retry_in_ms: resp
                                .extra
                                .get("retryInMs")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0),
                            error: resp
                                .extra
                                .get("error")
                                .and_then(|v| v.as_str())
                                .unwrap_or("reconnecting")
                                .to_string(),
                        },
                        "session_failed" => {
                            let error = resp
                                .extra
                                .get("error")
                                .and_then(|v| v.as_str())
                                .unwrap_or("session restore failed")
                                .to_string();
                            let reason = parse_session_failure_reason(
                                resp.extra.get("reason").and_then(|v| v.as_str()),
                                &error,
                            );
                            ProtocolEvent::SessionFailed { error, reason }
                        }
                        "qr" => ProtocolEvent::Qr {
                            url: resp
                                .extra
                                .get("url")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                        },
                        "pin" => ProtocolEvent::Pin {
                            pin: resp
                                .extra
                                .get("pin")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                        },
                        "listening" => ProtocolEvent::Listening,
                        "message" => {
                            if let Some(msg) = resp.extra.get_mut("message").map(Value::take) {
                                match serde_json::from_value(msg) {
                                    Ok(m) => ProtocolEvent::Message(Box::new(m)),
                                    Err(e) => ProtocolEvent::Error(e.to_string()),
                                }
                            } else {
                                ProtocolEvent::Error("message event missing payload".into())
                            }
                        }
                        "chats" => {
                            let chats = resp
                                .extra
                                .get_mut("chats")
                                .map(Value::take)
                                .and_then(|v| serde_json::from_value(v).ok())
                                .unwrap_or_default();
                            let cached = resp
                                .extra
                                .get("cached")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            ProtocolEvent::Chats { chats, cached }
                        }
                        "reaction_changed" => ProtocolEvent::ReactionChanged,
                        "messages" => {
                            let chat_mid = resp
                                .extra
                                .get("chatMid")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string();
                            let messages = resp
                                .extra
                                .get_mut("messages")
                                .map(Value::take)
                                .and_then(|v| serde_json::from_value(v).ok())
                                .unwrap_or_default();
                            ProtocolEvent::Messages { chat_mid, messages }
                        }
                        "avatar_ready" => ProtocolEvent::AvatarReady {
                            mid: resp
                                .extra
                                .get("mid")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            avatar_path: resp
                                .extra
                                .get("avatarPath")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                        },
                        "friends_updated" => {
                            let friends = resp
                                .extra
                                .get_mut("friends")
                                .map(Value::take)
                                .and_then(|v| {
                                    serde_json::from_value::<Vec<crate::protocol::ChatInfo>>(v).ok()
                                })
                                .unwrap_or_default();
                            ProtocolEvent::FriendsUpdated { friends }
                        }
                        "chat_upsert" => {
                            let chat = resp.extra.get_mut("chat").map(Value::take).and_then(|v| {
                                serde_json::from_value::<crate::protocol::ChatInfo>(v).ok()
                            });
                            match chat {
                                Some(chat) => ProtocolEvent::ChatUpsert { chat },
                                None => continue,
                            }
                        }
                        "chat_preview" => ProtocolEvent::ChatPreview {
                            mid: resp
                                .extra
                                .get("mid")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            preview: resp
                                .extra
                                .get("preview")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            last_activity: resp
                                .extra
                                .get("lastActivity")
                                .and_then(|v| v.as_i64())
                                .unwrap_or(0),
                        },
                        "chat_mute" => ProtocolEvent::ChatMute {
                            mid: resp
                                .extra
                                .get("mid")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            muted: resp
                                .extra
                                .get("muted")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false),
                        },
                        "media_ready" => ProtocolEvent::MediaReady {
                            chat_mid: resp
                                .extra
                                .get("chatMid")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            message_id: resp
                                .extra
                                .get("messageId")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            image_path: resp
                                .extra
                                .get("imagePath")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            audio_path: resp
                                .extra
                                .get("audioPath")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                            file_path: resp
                                .extra
                                .get("filePath")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .map(|s| s.to_string()),
                        },
                        "media_failed" => ProtocolEvent::MediaFailed {
                            chat_mid: resp
                                .extra
                                .get("chatMid")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            message_id: resp
                                .extra
                                .get("messageId")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                        },
                        "flex_image_ready" => ProtocolEvent::FlexImageReady {
                            url: resp
                                .extra
                                .get("url")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            path: resp
                                .extra
                                .get("path")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                        },
                        "progress" => ProtocolEvent::Progress {
                            scope: resp
                                .extra
                                .get("scope")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            chat_mid: resp
                                .extra
                                .get("chatMid")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                            state: resp
                                .extra
                                .get("state")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            error: resp
                                .extra
                                .get("error")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                        },
                        "upload_progress" => ProtocolEvent::UploadProgress {
                            chat_mid: resp
                                .extra
                                .get("chatMid")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            progress: resp
                                .extra
                                .get("progress")
                                .and_then(|v| v.as_f64())
                                .unwrap_or(0.0),
                            label: resp
                                .extra
                                .get("label")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            done: resp
                                .extra
                                .get("done")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false),
                        },
                        "read_receipt" => ProtocolEvent::ReadReceipt {
                            chat_mid: resp
                                .extra
                                .get("chatMid")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            message_id: resp
                                .extra
                                .get("messageId")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                        },
                        "chat_read" => ProtocolEvent::ChatRead {
                            chat_mid: resp
                                .extra
                                .get("chatMid")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            message_id: resp
                                .extra
                                .get("messageId")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                        },
                        "call_incoming" => ProtocolEvent::CallIncoming {
                            call_id: resp
                                .extra
                                .get("callId")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            from: resp
                                .extra
                                .get("from")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            kind: resp
                                .extra
                                .get("kind")
                                .and_then(|v| v.as_str())
                                .unwrap_or("AUDIO")
                                .to_string(),
                        },
                        "call_canceled" => ProtocolEvent::CallCanceled {
                            call_id: resp
                                .extra
                                .get("callId")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            from: resp
                                .extra
                                .get("from")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            reason: resp
                                .extra
                                .get("reason")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                        },
                        "call_state" => ProtocolEvent::CallState {
                            call_id: resp
                                .extra
                                .get("callId")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            peer: resp
                                .extra
                                .get("peer")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            kind: resp
                                .extra
                                .get("kind")
                                .and_then(|v| v.as_str())
                                .unwrap_or("AUDIO")
                                .to_string(),
                            state: resp
                                .extra
                                .get("state")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            error: resp
                                .extra
                                .get("error")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                        },
                        "call_video_frame" => ProtocolEvent::CallVideoFrame {
                            side: resp
                                .extra
                                .get("side")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                            jpeg_b64: resp
                                .extra
                                .get("jpeg")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                            cleared: resp
                                .extra
                                .get("cleared")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false),
                        },
                        other => ProtocolEvent::Error(format!("unknown event: {other}")),
                    };
                    if tx.send_blocking((generation, ev)).is_err() {
                        break;
                    }
                } else if let Some(id) = resp.id {
                    if !pending_ids
                        .lock()
                        .map(|mut pending| pending.remove(&id))
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    let ev = ProtocolEvent::Response {
                        id,
                        ok: resp.ok.unwrap_or(false),
                        result: resp.result.unwrap_or(Value::Null),
                        error: resp.error,
                    };
                    if tx.send_blocking((generation, ev)).is_err() {
                        break;
                    }
                }
            }
            Err(e) => {
                eprintln!("[sidecar] bad json ({e}): {line}");
            }
        }
    }
}

fn spawn_timeout_worker(
    rx: std::sync::mpsc::Receiver<(u64, Instant, u64)>,
    pending_ids: Arc<Mutex<HashSet<u64>>>,
    event_tx: Sender<(u64, ProtocolEvent)>,
) {
    let _ = thread::Builder::new()
        .name("line-sidecar-timeouts".into())
        .spawn(move || {
            let mut deadlines = Vec::<(u64, Instant, u64)>::new();
            loop {
                if deadlines.is_empty() {
                    match rx.recv() {
                        Ok(item) => deadlines.push(item),
                        Err(_) => break,
                    }
                } else {
                    let earliest = deadlines.iter().map(|d| d.1).min().unwrap();
                    let wait = earliest.saturating_duration_since(Instant::now());
                    match rx.recv_timeout(wait) {
                        Ok(item) => deadlines.push(item),
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
                while let Ok(item) = rx.try_recv() {
                    deadlines.push(item);
                }
                let now = Instant::now();
                deadlines.retain(|(id, deadline, generation)| {
                    if now < *deadline {
                        return true;
                    }
                    let timed_out = pending_ids
                        .lock()
                        .map(|mut pending| pending.remove(id))
                        .unwrap_or(false);
                    if timed_out {
                        let _ = event_tx.send_blocking((
                            *generation,
                            ProtocolEvent::Response {
                                id: *id,
                                ok: false,
                                result: Value::Null,
                                error: Some("protocol request timed out".into()),
                            },
                        ));
                    }
                    false
                });
            }
        });
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        self.stop_process();
    }
}

#[cfg(test)]
mod login_tests {
    use super::*;

    #[test]
    fn auth_requests_allow_time_for_phone_confirmation() {
        assert_eq!(request_timeout("login_qr"), Duration::from_secs(180));
        assert_eq!(request_timeout("login_password"), Duration::from_secs(180));
        assert_eq!(request_timeout("list_chats"), Duration::from_secs(30));
    }

    #[test]
    fn reader_discards_cancelled_events_and_unregistered_responses() {
        let (tx, rx) = async_channel::bounded(10);
        let pending = Arc::new(Mutex::new(HashSet::from([1])));
        let generation = Arc::new(AtomicU64::new(2));
        read_loop(
            "{\"event\":\"pin\",\"pin\":\"1234\"}\n".as_bytes(),
            tx.clone(),
            pending.clone(),
            generation.clone(),
            1,
        );
        assert!(rx.try_recv().is_err());
        read_loop(
            "{\"id\":9,\"ok\":true}\n{\"id\":1,\"ok\":true}\n".as_bytes(),
            tx,
            pending.clone(),
            generation,
            2,
        );
        let (generation, event) = rx.try_recv().unwrap();
        assert_eq!(generation, 2);
        assert!(matches!(
            event,
            ProtocolEvent::Response {
                id: 1,
                ok: true,
                ..
            }
        ));
        assert!(rx.try_recv().is_err());
        assert!(pending.lock().unwrap().is_empty());
    }

    #[test]
    fn reader_parses_session_reconnecting_and_failure_reasons() {
        let (tx, rx) = async_channel::bounded(10);
        let pending = Arc::new(Mutex::new(HashSet::new()));
        let generation = Arc::new(AtomicU64::new(1));
        let input = concat!(
            "{\"event\":\"session_reconnecting\",\"attempt\":2,\"retryInMs\":5000,\"error\":\"TimeoutError\"}\n",
            "{\"event\":\"session_failed\",\"error\":\"unexpected\",\"reason\":\"recoverable\"}\n",
            "{\"event\":\"session_failed\",\"error\":\"NOT_AUTHORIZED_DEVICE\",\"reason\":\"revoked\"}\n",
            "{\"event\":\"session_failed\",\"error\":\"dns error\"}\n",
        );
        read_loop(input.as_bytes(), tx, pending, generation, 1);
        assert!(matches!(
            rx.try_recv().unwrap().1,
            ProtocolEvent::SessionReconnecting {
                attempt: 2,
                retry_in_ms: 5000,
                ..
            }
        ));
        assert!(matches!(
            rx.try_recv().unwrap().1,
            ProtocolEvent::SessionFailed {
                reason: SessionFailureReason::Recoverable,
                ..
            }
        ));
        assert!(matches!(
            rx.try_recv().unwrap().1,
            ProtocolEvent::SessionFailed {
                reason: SessionFailureReason::Revoked,
                ..
            }
        ));
        assert!(matches!(
            rx.try_recv().unwrap().1,
            ProtocolEvent::SessionFailed {
                reason: SessionFailureReason::Recoverable,
                ..
            }
        ));
    }

    #[test]
    fn reader_parses_chat_read_event() {
        let (tx, rx) = async_channel::bounded(4);
        let pending = Arc::new(Mutex::new(HashSet::new()));
        let generation = Arc::new(AtomicU64::new(1));
        let input = "{\"event\":\"chat_read\",\"chatMid\":\"u-peer\",\"messageId\":\"999888\"}\n";
        read_loop(input.as_bytes(), tx, pending, generation, 1);
        assert!(matches!(
            rx.try_recv().unwrap().1,
            ProtocolEvent::ChatRead {
                chat_mid,
                message_id,
            } if chat_mid == "u-peer" && message_id == "999888"
        ));
    }

    #[test]
    fn reader_parses_flex_image_ready_event() {
        let (tx, rx) = async_channel::bounded(4);
        let pending = Arc::new(Mutex::new(HashSet::new()));
        let generation = Arc::new(AtomicU64::new(1));
        let input = "{\"event\":\"flex_image_ready\",\"url\":\"https://example.com/a.png\",\"path\":\"/tmp/a.png\"}\n";
        read_loop(input.as_bytes(), tx, pending, generation, 1);
        assert!(matches!(
            rx.try_recv().unwrap().1,
            ProtocolEvent::FlexImageReady { url, path }
                if url == "https://example.com/a.png" && path == "/tmp/a.png"
        ));
    }
}
