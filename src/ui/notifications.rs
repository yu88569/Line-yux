use super::{AppState, PendingNotif, notifications_allowed, preview_body_ui};
use crate::desktop_notify::ChatNotification;
use crate::protocol::MessageInfo;
use gtk::gio;
use gtk::prelude::*;
use std::path::{Path, PathBuf};

pub(super) fn notify_incoming(state: &AppState, msg: &MessageInfo, peer_mid: &str) {
    if !notifications_allowed(state) {
        return;
    }
    if super::effective_chat_mute(state, peer_mid) {
        return;
    }
    let (name, avatar_path) = state
        .chats
        .borrow()
        .iter()
        .find(|c| c.mid == peer_mid)
        .map(|c| (c.name.clone(), c.avatar_path.clone()))
        .unwrap_or_else(|| (peer_mid.to_string(), None));
    let body = preview_body_ui(msg);
    let image_path = msg
        .image_path
        .as_deref()
        .filter(|p| !p.is_empty() && Path::new(p).exists())
        .map(str::to_string);

    if !msg.id.is_empty() {
        let mut pending = state.notif_pending.borrow_mut();
        if pending.len() > 64 {
            pending.clear();
        }
        pending.insert(
            msg.id.clone(),
            PendingNotif {
                chat_mid: peer_mid.to_string(),
                title: name.clone(),
                body: body.clone(),
                avatar_path: avatar_path.clone(),
            },
        );
    }

    send_desktop_notification(
        state,
        ChatNotification {
            title: &name,
            body: &body,
            avatar_path: avatar_path.as_deref(),
            image_path: image_path.as_deref(),
            chat_mid: peer_mid,
            message_id: &msg.id,
            suppress_sound: false,
        },
    );

    if state.config.borrow().notification_sound {
        play_notification_sound(state);
    }
}

pub(super) fn refresh_notification_media(state: &AppState, message_id: &str, image_path: &str) {
    if !notifications_allowed(state) {
        return;
    }
    let Some(meta) = state.notif_pending.borrow().get(message_id).cloned() else {
        return;
    };
    if super::effective_chat_mute(state, &meta.chat_mid) {
        return;
    }
    let viewing = state.current_chat.borrow().as_deref() == Some(meta.chat_mid.as_str());
    if viewing && state.window.is_active() {
        state.notif_pending.borrow_mut().remove(message_id);
        return;
    }

    send_desktop_notification(
        state,
        ChatNotification {
            title: &meta.title,
            body: &meta.body,
            avatar_path: meta.avatar_path.as_deref(),
            image_path: Some(image_path),
            chat_mid: &meta.chat_mid,
            message_id,
            suppress_sound: true,
        },
    );
}

fn send_desktop_notification(state: &AppState, request: ChatNotification<'_>) {
    match crate::desktop_notify::show_chat_notification(&request, state.tray_tx.clone()) {
        Ok(()) => {}
        Err(error) => {
            tracing::warn!(%error, "notify-rust failed; falling back to gio::Notification");
            let notification = gio::Notification::new(request.title);
            notification.set_body(Some(request.body));
            notification.set_priority(gio::NotificationPriority::Normal);
            notification.set_default_action_and_target_value(
                "app.open-chat",
                Some(&request.chat_mid.to_variant()),
            );
            if let Some(path) = request.avatar_path.filter(|p| Path::new(p).exists()) {
                notification.set_icon(&gio::FileIcon::new(&gio::File::for_path(path)));
            } else if let Some(path) = request.image_path.filter(|p| Path::new(p).exists()) {
                notification.set_icon(&gio::FileIcon::new(&gio::File::for_path(path)));
            } else {
                notification.set_icon(&gio::ThemedIcon::new("line-gtk"));
            }
            let id = if request.message_id.is_empty() {
                format!("line-gtk-{}", request.chat_mid)
            } else {
                format!("line-gtk-{}", request.message_id)
            };
            state.app.send_notification(Some(&id), &notification);
        }
    }
}

enum ResolvedSound {
    Canberra {
        flag: &'static str,
        event: &'static str,
    },
    Paplay(PathBuf),
    PwPlay(PathBuf),
}

fn command_in_path(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| dir.join(name).is_file())
}

fn resolved_notification_sound() -> &'static Option<ResolvedSound> {
    static RESOLVED: std::sync::OnceLock<Option<ResolvedSound>> = std::sync::OnceLock::new();
    RESOLVED.get_or_init(|| {
        if command_in_path("canberra-gtk-play") {
            return Some(ResolvedSound::Canberra {
                flag: "-i",
                event: "message-new-instant",
            });
        }
        let sound_file = ["message-new-instant", "message", "bell"]
            .into_iter()
            .find_map(find_xdg_theme_sound)?;
        if command_in_path("paplay") {
            return Some(ResolvedSound::Paplay(sound_file));
        }
        if command_in_path("pw-play") {
            return Some(ResolvedSound::PwPlay(sound_file));
        }
        None
    })
}

fn sound_worker() -> &'static std::sync::mpsc::Sender<f64> {
    static TX: std::sync::OnceLock<std::sync::mpsc::Sender<f64>> = std::sync::OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<f64>();
        let _ = std::thread::Builder::new()
            .name("line-gtk-sound".into())
            .spawn(move || {
                while let Ok(mut volume) = rx.recv() {
                    while let Ok(next) = rx.try_recv() {
                        volume = next;
                    }
                    let Some(resolved) = resolved_notification_sound().as_ref() else {
                        continue;
                    };
                    match resolved {
                        ResolvedSound::Canberra { flag, event } => {
                            let ok = std::process::Command::new("canberra-gtk-play")
                                .args([*flag, *event])
                                .stdout(std::process::Stdio::null())
                                .stderr(std::process::Stdio::null())
                                .status()
                                .is_ok_and(|s| s.success());
                            if !ok {
                                let _ = std::process::Command::new("canberra-gtk-play")
                                    .args(["--id", "bell"])
                                    .stdout(std::process::Stdio::null())
                                    .stderr(std::process::Stdio::null())
                                    .status();
                            }
                        }
                        ResolvedSound::Paplay(path) => {
                            let paplay_volume =
                                ((volume * 65536.0).round() as i32).clamp(0, 130_000);
                            let _ = std::process::Command::new("paplay")
                                .args(["--volume", &paplay_volume.to_string()])
                                .arg(path)
                                .stdout(std::process::Stdio::null())
                                .stderr(std::process::Stdio::null())
                                .status();
                        }
                        ResolvedSound::PwPlay(path) => {
                            let _ = std::process::Command::new("pw-play")
                                .arg(path)
                                .stdout(std::process::Stdio::null())
                                .stderr(std::process::Stdio::null())
                                .status();
                        }
                    }
                }
            });
        tx
    })
}

fn play_notification_sound(state: &AppState) {
    let volume = state
        .config
        .borrow()
        .notification_sound_volume
        .clamp(0.0, 2.0);
    let _ = sound_worker().send(volume);
}

fn xdg_data_dirs() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(data_home) = std::env::var("XDG_DATA_HOME") {
        if !data_home.is_empty() {
            paths.push(PathBuf::from(data_home));
        }
    } else if let Some(home) = dirs::home_dir() {
        paths.push(home.join(".local/share"));
    }
    if let Ok(data_dirs) = std::env::var("XDG_DATA_DIRS") {
        paths.extend(
            data_dirs
                .split(':')
                .filter(|path| !path.is_empty())
                .map(PathBuf::from),
        );
    }
    if paths.is_empty() {
        paths.push(PathBuf::from("/usr/local/share"));
        paths.push(PathBuf::from("/usr/share"));
    }
    paths
}

fn find_xdg_theme_sound(event: &str) -> Option<PathBuf> {
    const THEMES: &[&str] = &[
        "freedesktop",
        "gnome",
        "oxygen",
        "Yaru",
        "deepin",
        "ubuntu",
        "elementary",
    ];
    const EXTENSIONS: &[&str] = &["oga", "ogg", "wav", "flac", "mp3"];
    for root in xdg_data_dirs() {
        let sounds = root.join("sounds");
        for theme in THEMES {
            for extension in EXTENSIONS {
                for subdirectory in ["stereo", ""] {
                    let path = if subdirectory.is_empty() {
                        sounds.join(theme).join(format!("{event}.{extension}"))
                    } else {
                        sounds
                            .join(theme)
                            .join(subdirectory)
                            .join(format!("{event}.{extension}"))
                    };
                    if path.is_file() {
                        return Some(path);
                    }
                }
            }
        }
    }
    None
}
