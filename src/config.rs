use gtk::CssProvider;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatPreferences {
    pub hidden: bool,
    pub pinned: bool,
    /// None follows LINE; Some is an explicit preference in this app only.
    pub muted: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub chat_preferences: HashMap<String, ChatPreferences>,
    pub chat_categories: crate::chat_categories::ChatCategoriesConfig,
    pub theme: String,    // system | dark | light
    pub language: String, // en | th
    pub font_scale: f64,  // UI scale 0.60 .. 1.40 (1.0 = 100%)
    /// Any installed font family name, e.g. "Noto Sans Thai", "Inter", "Sarasa Gothic"
    pub font_family: String,
    /// UI motion: page crossfades, message enter, hover easing. Off = instant.
    pub animations: bool,
    /// Cache retention: smart | day | week | month | forever
    pub cache_retention: String,
    pub notifications: bool,
    /// Play the desktop/system notification sound with alerts.
    pub notification_sound: bool,
    /// Notification sound gain for file-based fallbacks (0.0 .. 2.0).
    pub notification_sound_volume: f64,
    pub auto_mark_read: bool,
    /// Last opened chat mid (restored on launch).
    pub last_chat_mid: String,
    /// PulseAudio / PipeWire source name, or empty / "default".
    pub audio_input: String,
    /// PulseAudio / PipeWire sink name, or empty / "default".
    pub audio_output: String,
    /// V4L2 camera device path (e.g. "/dev/video0"), or empty for auto.
    pub video_input: String,
    /// Mirror local camera preview horizontally (natural self-view).
    pub call_video_mirror: bool,
    /// Call microphone gain (0.0 .. 4.0), 1.0 = unity.
    pub call_mic_volume: f64,
    /// Call speaker gain (0.0 .. 4.0), 1.0 = unity.
    pub call_spk_volume: f64,
    /// Chat list sidebar width in px (remembered across launches).
    pub sidebar_width: i32,
    /// Unlock experimental voice calls (unstable; off by default).
    pub experimental_calls: bool,
    /// Keep a StatusNotifierItem tray icon while running.
    pub tray_enabled: bool,
    /// Close window button hides to tray instead of quitting (requires tray).
    pub close_to_tray: bool,
    /// Show Discord Rich Presence while the app is running.
    pub discord_rpc: bool,
    /// Discord Application (Client) ID. Empty uses the built-in LINE GTK app ID.
    pub discord_rpc_client_id: String,
    /// Include the open chat name in Discord presence (privacy trade-off).
    pub discord_rpc_show_chat: bool,
    /// Show your LINE profile photo as the Discord small image.
    pub discord_rpc_show_avatar: bool,
    /// Show your LINE display name in Discord presence (details / avatar tooltip).
    pub discord_rpc_show_name: bool,
    /// Unix epoch seconds until which desktop notifications are muted (0 = not muted).
    pub notifications_muted_until: i64,
    /// When true, always show a Save dialog. When false, save into the type folder.
    pub download_ask_every_time: bool,
    /// Destination folders (empty = system Downloads). Absolute paths preferred.
    pub download_dir_image: String,
    pub download_dir_video: String,
    pub download_dir_audio: String,
    pub download_dir_file: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            chat_preferences: HashMap::new(),
            chat_categories: crate::chat_categories::ChatCategoriesConfig::default(),
            theme: "system".into(),
            language: "th".into(),
            font_scale: 1.0,
            font_family: "Noto Sans Thai".into(),
            animations: true,
            cache_retention: "smart".into(),
            notifications: true,
            notification_sound: true,
            notification_sound_volume: 1.0,
            auto_mark_read: true,
            last_chat_mid: String::new(),
            audio_input: String::new(),
            audio_output: String::new(),
            video_input: String::new(),
            call_video_mirror: true,
            call_mic_volume: 1.0,
            call_spk_volume: 1.0,
            sidebar_width: 320,
            experimental_calls: false,
            tray_enabled: true,
            close_to_tray: true,
            discord_rpc: false,
            discord_rpc_client_id: String::new(),
            discord_rpc_show_chat: false,
            discord_rpc_show_avatar: false,
            discord_rpc_show_name: false,
            notifications_muted_until: 0,
            download_ask_every_time: false,
            download_dir_image: String::new(),
            download_dir_video: String::new(),
            download_dir_audio: String::new(),
            download_dir_file: String::new(),
        }
    }
}

impl AppConfig {
    pub fn chat_hidden(&self, mid: &str) -> bool {
        self.chat_preferences.get(mid).is_some_and(|p| p.hidden)
    }

    pub fn chat_pinned(&self, mid: &str) -> bool {
        self.chat_preferences.get(mid).is_some_and(|p| p.pinned)
    }

    pub fn chat_muted(&self, mid: &str, server_muted: bool) -> bool {
        self.chat_preferences
            .get(mid)
            .and_then(|p| p.muted)
            .unwrap_or(server_muted)
    }

    pub fn path(data_dir: &std::path::Path) -> PathBuf {
        data_dir.join("settings.json")
    }

    pub fn load(data_dir: &std::path::Path) -> Self {
        let path = Self::path(data_dir);
        let mut cfg = match fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_else(|error| {
                tracing::error!(?path, %error, "invalid settings; using defaults");
                Self::default()
            }),
            Err(_) => Self::default(),
        };
        cfg.normalize();
        cfg
    }

    pub fn save(&self, data_dir: &std::path::Path) {
        if let Err(error) = self.save_atomic(data_dir) {
            tracing::error!(?data_dir, %error, "failed to save settings");
        }
    }

    /// Coalesced background save so `fsync` never blocks the GTK main thread.
    pub fn save_async(&self, data_dir: &std::path::Path) {
        let worker = config_saver();
        let mut st = worker.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pending = Some((self.clone(), data_dir.to_path_buf()));
        st.seq = st.seq.wrapping_add(1);
        worker.cv.notify_all();
    }

    fn save_atomic(&self, data_dir: &Path) -> std::io::Result<()> {
        ensure_private_dir(data_dir)?;
        let mut normalized = self.clone();
        normalized.normalize();
        let contents = serde_json::to_vec_pretty(&normalized)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let path = Self::path(data_dir);
        let temporary = data_dir.join(".settings.json.tmp");
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(&contents)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&temporary, &path)?;
        Ok(())
    }

    fn normalize(&mut self) {
        if !matches!(self.theme.as_str(), "system" | "dark" | "light") {
            self.theme = "system".into();
        }
        if !matches!(self.language.as_str(), "en" | "th") {
            self.language = "en".into();
        }
        if !matches!(
            self.cache_retention.as_str(),
            "smart" | "day" | "week" | "month" | "forever"
        ) {
            self.cache_retention = "smart".into();
        }
        self.font_scale = finite_or(self.font_scale, 1.0).clamp(0.60, 1.40);
        self.notification_sound_volume =
            finite_or(self.notification_sound_volume, 1.0).clamp(0.0, 2.0);
        self.call_mic_volume = finite_or(self.call_mic_volume, 1.0).clamp(0.0, 4.0);
        self.call_spk_volume = finite_or(self.call_spk_volume, 1.0).clamp(0.0, 4.0);
        self.sidebar_width = self.sidebar_width.clamp(80, 520);
        self.notifications_muted_until = self.notifications_muted_until.max(0);
        self.chat_categories.normalize();
    }

    /// Discord Application ID from settings, env, or the built-in default.
    pub fn discord_app_id(&self) -> String {
        let custom = self.discord_rpc_client_id.trim();
        if !custom.is_empty() {
            return custom.to_string();
        }
        if let Ok(env_id) = std::env::var("LINE_GTK_DISCORD_APP_ID") {
            let env_id = env_id.trim();
            if !env_id.is_empty() {
                return env_id.to_string();
            }
        }
        crate::discord_rpc::DEFAULT_APP_ID.trim().to_string()
    }

    pub fn system_downloads_dir() -> PathBuf {
        dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn resolve_download_dir(configured: &str) -> PathBuf {
        let trimmed = configured.trim();
        if trimmed.is_empty() {
            return Self::system_downloads_dir();
        }
        let p = PathBuf::from(trimmed);
        if p.is_absolute() {
            p
        } else if let Some(home) = dirs::home_dir() {
            home.join(trimmed.trim_start_matches("~/").trim_start_matches('/'))
        } else {
            p
        }
    }

    /// Folder used for saving a downloaded media type (IMAGE/VIDEO/AUDIO/FILE…).
    pub fn download_dir_for(&self, content_type: &str) -> PathBuf {
        let configured = match content_type.to_ascii_uppercase().as_str() {
            "IMAGE" | "STICKER" => &self.download_dir_image,
            "VIDEO" => &self.download_dir_video,
            "AUDIO" => &self.download_dir_audio,
            _ => &self.download_dir_file,
        };
        Self::resolve_download_dir(configured)
    }

    pub fn set_download_dir_for(&mut self, content_type: &str, path: String) {
        match content_type.to_ascii_uppercase().as_str() {
            "IMAGE" | "STICKER" => self.download_dir_image = path,
            "VIDEO" => self.download_dir_video = path,
            "AUDIO" => self.download_dir_audio = path,
            _ => self.download_dir_file = path,
        }
    }

    pub fn download_dir_display(configured: &str) -> String {
        if configured.trim().is_empty() {
            Self::system_downloads_dir().display().to_string()
        } else {
            Self::resolve_download_dir(configured).display().to_string()
        }
    }
}

fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() { value } else { fallback }
}

pub fn flush_pending_saves() {
    let worker = config_saver();
    let pending = {
        let mut st = worker.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pending.take()
    };
    if let Some((cfg, dir)) = pending {
        cfg.save(&dir);
    }
}

struct ConfigSaveState {
    pending: Option<(AppConfig, PathBuf)>,
    seq: u64,
}

struct ConfigSaver {
    state: std::sync::Mutex<ConfigSaveState>,
    cv: std::sync::Condvar,
}

fn config_saver() -> &'static ConfigSaver {
    static SAVER: std::sync::OnceLock<ConfigSaver> = std::sync::OnceLock::new();
    SAVER.get_or_init(|| {
        let saver = ConfigSaver {
            state: std::sync::Mutex::new(ConfigSaveState {
                pending: None,
                seq: 0,
            }),
            cv: std::sync::Condvar::new(),
        };
        let _ = std::thread::Builder::new()
            .name("line-config-save".into())
            .spawn(move || {
                let worker = config_saver();
                let debounce = std::time::Duration::from_millis(120);
                loop {
                    let mut st = worker.state.lock().unwrap_or_else(|e| e.into_inner());
                    while st.pending.is_none() {
                        st = worker.cv.wait(st).unwrap_or_else(|e| e.into_inner());
                    }
                    let seen = st.seq;
                    let (mut st, _) = worker
                        .cv
                        .wait_timeout_while(st, debounce, |s| s.seq == seen)
                        .unwrap_or_else(|e| e.into_inner());
                    while st.seq != seen && st.pending.is_some() {
                        let next_seen = st.seq;
                        let (next_st, _) = worker
                            .cv
                            .wait_timeout_while(st, debounce, |s| s.seq == next_seen)
                            .unwrap_or_else(|e| e.into_inner());
                        st = next_st;
                        if st.seq == next_seen {
                            break;
                        }
                    }
                    let job = st.pending.take();
                    drop(st);
                    if let Some((cfg, dir)) = job {
                        cfg.save(&dir);
                    }
                }
            });
        saver
    })
}

pub fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_chat_preferences_round_trip_without_changing_server_mute() {
        let source = serde_json::json!({"chat_preferences": {
            "c-group": {"hidden": true, "pinned": true, "muted": false},
            "u-friend": {"muted": true}
        }});
        let cfg: AppConfig = serde_json::from_value(source).unwrap();
        let saved = serde_json::to_value(&cfg).unwrap();
        assert_eq!(saved["chat_preferences"]["c-group"]["hidden"], true);
        assert_eq!(saved["chat_preferences"]["c-group"]["pinned"], true);
        assert_eq!(saved["chat_preferences"]["c-group"]["muted"], false);
        assert_eq!(saved["chat_preferences"]["u-friend"]["muted"], true);
        let dir =
            std::env::temp_dir().join(format!("line-gtk-chat-prefs-test-{}", std::process::id()));
        cfg.save_atomic(&dir).unwrap();
        let restarted = AppConfig::load(&dir);
        assert!(restarted.chat_hidden("c-group"));
        assert!(restarted.chat_pinned("c-group"));
        assert!(!restarted.chat_muted("c-group", true));
        assert!(restarted.chat_muted("u-friend", false));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn local_mute_can_override_either_server_value_and_defaults_follow_server() {
        let mut cfg = AppConfig::default();
        assert!(!cfg.chat_muted("c-group", false));
        assert!(cfg.chat_muted("c-group", true));
        cfg.chat_preferences
            .entry("c-group".into())
            .or_default()
            .muted = Some(true);
        assert!(cfg.chat_muted("c-group", false));
        cfg.chat_preferences.get_mut("c-group").unwrap().muted = Some(false);
        assert!(!cfg.chat_muted("c-group", true));
        assert!(cfg.chat_muted("u-other", true));
    }

    #[test]
    fn hiding_and_restoring_preserves_pin_and_independent_mute() {
        let mut cfg = AppConfig::default();
        let prefs = cfg.chat_preferences.entry("u-friend".into()).or_default();
        prefs.hidden = true;
        prefs.pinned = true;
        prefs.muted = Some(false);
        let mut reloaded: AppConfig =
            serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(reloaded.chat_hidden("u-friend"));
        assert!(reloaded.chat_pinned("u-friend"));
        assert!(!reloaded.chat_muted("u-friend", true));
        reloaded
            .chat_preferences
            .get_mut("u-friend")
            .unwrap()
            .hidden = false;
        assert!(!reloaded.chat_hidden("u-friend"));
        assert!(reloaded.chat_pinned("u-friend"));
        assert!(!reloaded.chat_muted("u-friend", true));
        let old: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(!old.chat_hidden("u-friend"));
        assert!(!old.chat_pinned("u-friend"));
        assert!(old.chat_muted("u-friend", true));
    }

    #[test]
    fn normalize_rejects_invalid_values() {
        let mut cfg = AppConfig {
            theme: "purple".into(),
            language: "xx".into(),
            cache_retention: "century".into(),
            font_scale: f64::NAN,
            notification_sound_volume: 99.0,
            call_mic_volume: -2.0,
            sidebar_width: 9_999,
            notifications_muted_until: -1,
            ..AppConfig::default()
        };
        cfg.normalize();
        assert_eq!(cfg.theme, "system");
        assert_eq!(cfg.language, "en");
        assert_eq!(cfg.cache_retention, "smart");
        assert_eq!(cfg.font_scale, 1.0);
        assert_eq!(cfg.notification_sound_volume, 2.0);
        assert_eq!(cfg.call_mic_volume, 0.0);
        assert_eq!(cfg.sidebar_width, 520);
        assert_eq!(cfg.notifications_muted_until, 0);
    }

    #[test]
    fn save_is_atomic_and_private() {
        let dir = std::env::temp_dir().join(format!(
            "line-gtk-config-test-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("unnamed")
        ));
        let _ = fs::remove_dir_all(&dir);
        let cfg = AppConfig::default();
        cfg.save_atomic(&dir).expect("save settings");
        assert_eq!(AppConfig::load(&dir).language, cfg.language);
        assert!(!dir.join(".settings.json.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(AppConfig::path(&dir))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        fs::remove_dir_all(dir).expect("remove test directory");
    }

    #[test]
    fn default_file_download_folder_persists_and_resets_to_downloads() {
        let dir =
            std::env::temp_dir().join(format!("line-file-folder-test-{}", std::process::id()));
        let mut cfg = AppConfig::default();
        assert_eq!(
            cfg.download_dir_for("FILE"),
            AppConfig::system_downloads_dir()
        );
        let chosen = dir.join("custom files");
        cfg.set_download_dir_for("FILE", chosen.to_string_lossy().into_owned());
        cfg.save_atomic(&dir).unwrap();
        let mut restored = AppConfig::load(&dir);
        assert_eq!(restored.download_dir_for("FILE"), chosen);
        assert_eq!(
            restored.download_dir_for("IMAGE"),
            AppConfig::system_downloads_dir()
        );
        restored.set_download_dir_for("FILE", String::new());
        restored.save_atomic(&dir).unwrap();
        assert_eq!(
            AppConfig::load(&dir).download_dir_for("FILE"),
            AppConfig::system_downloads_dir()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chat_categories_default_from_legacy_json_and_round_trip() {
        let legacy: AppConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(
            legacy
                .chat_categories
                .categories
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            ["all", "friends", "groups", "official_accounts", "openchat"]
        );
        assert_eq!(legacy.chat_categories.active_category_id, "all");

        let mut cfg = AppConfig::default();
        let custom_id = cfg
            .chat_categories
            .create_custom("งาน", vec!["u-alice".into(), "c-team".into()])
            .unwrap();
        cfg.chat_categories
            .move_category(&custom_id, crate::chat_categories::MoveDirection::Up);
        cfg.chat_categories.set_visible("openchat", false).unwrap();
        assert!(cfg.chat_categories.set_active(&custom_id));

        let dir = std::env::temp_dir().join(format!(
            "line-gtk-categories-config-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        cfg.save_atomic(&dir).unwrap();
        let loaded = AppConfig::load(&dir);
        assert_eq!(loaded.chat_categories.active_category_id, custom_id);
        assert!(!loaded.chat_categories.find("openchat").unwrap().visible);
        let custom = loaded.chat_categories.find(&custom_id).unwrap();
        assert_eq!(custom.display_name(), "งาน");
        assert_eq!(
            custom.custom_mids(),
            Some(&["u-alice".to_string(), "c-team".to_string()][..])
        );
        fs::remove_dir_all(dir).unwrap();
    }
}

pub fn apply_theme(theme: &str) {
    let mgr = libadwaita::StyleManager::default();
    let scheme = match theme {
        "dark" => libadwaita::ColorScheme::ForceDark,
        "light" => libadwaita::ColorScheme::ForceLight,
        _ => libadwaita::ColorScheme::Default,
    };
    mgr.set_color_scheme(scheme);
}

pub fn apply_font(family: &str, scale: f64) {
    let scale = scale.clamp(0.60, 1.40);
    let family = family.trim();
    let size = 11.0 * scale;
    let css = if family.is_empty() {
        format!(".line-shell, .line-shell label, .line-shell entry {{ font-size: {size}pt; }}")
    } else {
        let escaped = family.replace('\\', "\\\\").replace('"', "\\\"");
        format!(
            ".line-shell, .line-shell label, .line-shell entry {{ font-family: \"{escaped}\", sans-serif; font-size: {size}pt; }}"
        )
    };
    FONT_PROVIDER.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let provider = CssProvider::new();
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 10,
                );
            }
            *slot = Some(provider);
        }
        let provider = slot.as_ref().expect("font provider");
        provider.load_from_string(&css);
    });
}

thread_local! {
    static FONT_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
    static MOTION_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
}

const MOTION_CSS: &str = r#"
@keyframes line-msg-in {
  from { opacity: 0; margin-bottom: -10px; }
  to   { opacity: 1; margin-bottom: 0; }
}
@keyframes line-chat-bump {
  0%   { background-color: alpha(@accent_bg_color, 0.0); }
  35%  { background-color: alpha(@accent_bg_color, 0.22); }
  100% { background-color: alpha(@accent_bg_color, 0.0); }
}
@keyframes line-badge-pop {
  0%   { opacity: 0.4; }
  100% { opacity: 1; }
}
@keyframes line-fade-in {
  from { opacity: 0; }
  to   { opacity: 1; }
}

.line-anim .line-msg-enter {
  animation: line-msg-in 220ms cubic-bezier(0.2, 0.8, 0.2, 1);
}
.line-anim .line-chat-bump {
  animation: line-chat-bump 320ms ease-out;
}
.line-anim .line-unread {
  animation: line-badge-pop 180ms ease-out;
}
.line-anim .line-chat-list row {
  transition: background-color 140ms ease;
}
.line-anim .line-friend-list row {
  transition: background-color 140ms ease;
}
.line-anim button.circular,
.line-anim button.pill,
.line-anim button.flat {
  transition: opacity 120ms ease, background-color 120ms ease;
}
.line-anim .line-composer-entry {
  transition: box-shadow 160ms ease, background-color 160ms ease;
}
.line-anim .line-jump-banner {
  transition: opacity 160ms ease;
}
.line-anim .line-bubble {
  transition: background-color 120ms ease;
}
.line-anim .line-day-sep {
  animation: line-fade-in 200ms ease-out;
}
"#;

/// Load or clear motion CSS (keyframes / transitions). Widget transitions are applied separately.
pub fn apply_animations(enabled: bool) {
    MOTION_PROVIDER.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let provider = CssProvider::new();
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 25,
                );
            }
            *slot = Some(provider);
        }
        let provider = slot.as_ref().expect("motion provider");
        if enabled {
            provider.load_from_string(MOTION_CSS);
        } else {
            provider.load_from_string("/* animations disabled */");
        }
    });
}
