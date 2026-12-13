//! Desktop notifications (avatar + image preview, click opens chat).

use crate::tray::TrayAction;
use notify_rust::{Hint, Notification, Timeout};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

/// Stable FreeDesktop replaces-id for a LINE message id.
pub fn notification_id(message_id: &str) -> u32 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    message_id.hash(&mut h);
    (h.finish() as u32).max(1)
}

/// Show (or replace) a chat message notification.
///
/// - `avatar_path`: small icon (sender / chat avatar)
/// - `image_path`: large image-path hint (photo / sticker / video thumb)
/// - Clicking the body sends [`TrayAction::OpenChat`].
pub struct ChatNotification<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub avatar_path: Option<&'a str>,
    pub image_path: Option<&'a str>,
    pub chat_mid: &'a str,
    pub message_id: &'a str,
    pub suppress_sound: bool,
}

struct OwnedChatNotification {
    title: String,
    body: String,
    avatar_path: Option<String>,
    image_path: Option<String>,
    chat_mid: String,
    message_id: String,
    suppress_sound: bool,
}

const MAX_ACTION_WAITERS: usize = 8;
static ACTION_WAITERS: AtomicUsize = AtomicUsize::new(0);

struct WaiterGuard;
impl Drop for WaiterGuard {
    fn drop(&mut self) {
        ACTION_WAITERS.fetch_sub(1, Ordering::AcqRel);
    }
}

fn notify_worker()
-> &'static mpsc::Sender<(OwnedChatNotification, async_channel::Sender<TrayAction>)> {
    static TX: OnceLock<mpsc::Sender<(OwnedChatNotification, async_channel::Sender<TrayAction>)>> =
        OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) =
            mpsc::channel::<(OwnedChatNotification, async_channel::Sender<TrayAction>)>();
        let _ = std::thread::Builder::new()
            .name("line-gtk-notify".into())
            .spawn(move || {
                while let Ok((req, action_tx)) = rx.recv() {
                    if let Err(error) = dispatch_notification(&req, action_tx) {
                        tracing::warn!(%error, "desktop notification dispatch failed");
                    }
                }
            });
        tx
    })
}

fn dispatch_notification(
    request: &OwnedChatNotification,
    tx: async_channel::Sender<TrayAction>,
) -> Result<(), String> {
    let avatar = request
        .avatar_path
        .as_deref()
        .filter(|p| !p.is_empty() && Path::new(p).exists());
    let image = request
        .image_path
        .as_deref()
        .filter(|p| !p.is_empty() && Path::new(p).exists());

    let mut n = Notification::new();
    n.summary(&request.title)
        .body(&request.body)
        .appname("LINE GTK")
        .id(notification_id(&request.message_id))
        .timeout(Timeout::Milliseconds(12_000))
        .hint(Hint::DesktopEntry("dev.linegtk.LineGtk".into()))
        .hint(Hint::Category("im.received".into()))
        .hint(Hint::Transient(false))
        .action("default", "Open");

    if request.suppress_sound {
        n.hint(Hint::SuppressSound(true));
    }

    if let Some(path) = avatar {
        n.icon(path);
    } else {
        n.icon("line-gtk");
    }

    if let Some(path) = image {
        n.image_path(path);
    }

    let handle = n.show().map_err(|e| e.to_string())?;
    let prev = ACTION_WAITERS.fetch_add(1, Ordering::AcqRel);
    if prev < MAX_ACTION_WAITERS {
        let mid = request.chat_mid.clone();
        if std::thread::Builder::new()
            .name("line-gtk-notify-action".into())
            .spawn(move || {
                let _guard = WaiterGuard;
                handle.wait_for_action(|action| {
                    if action == "default" {
                        let _ = tx.send_blocking(TrayAction::OpenChat { mid });
                    }
                });
            })
            .is_err()
        {
            ACTION_WAITERS.fetch_sub(1, Ordering::AcqRel);
        }
    } else {
        ACTION_WAITERS.fetch_sub(1, Ordering::AcqRel);
    }
    Ok(())
}

pub fn show_chat_notification(
    request: &ChatNotification<'_>,
    tx: async_channel::Sender<TrayAction>,
) -> Result<(), String> {
    let owned = OwnedChatNotification {
        title: request.title.to_string(),
        body: request.body.to_string(),
        avatar_path: request.avatar_path.map(str::to_string),
        image_path: request.image_path.map(str::to_string),
        chat_mid: request.chat_mid.to_string(),
        message_id: request.message_id.to_string(),
        suppress_sound: request.suppress_sound,
    };
    notify_worker().send((owned, tx)).map_err(|e| e.to_string())
}
