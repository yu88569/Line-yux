use super::*;

pub(super) fn open_sticker_picker(state: &AppState) {
    if state.current_chat.borrow().is_none() {
        toast(state, &crate::i18n::t("select_chat_first"));
        return;
    }
    if !*state.session_ready.borrow() {
        toast(state, &crate::i18n::t("still_restoring"));
        return;
    }
    // Show a loading placeholder while the sidecar lists / caches thumbs.
    let loading = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(28)
        .margin_end(28)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    let spin = gtk::Spinner::builder().spinning(true).build();
    spin.set_size_request(28, 28);
    let label = gtk::Label::builder()
        .label(crate::i18n::t("loading_stickers"))
        .css_classes(["dim-label"])
        .build();
    loading.append(&spin);
    loading.append(&label);
    state.sticker_popover.set_child(Some(&loading));
    state.sticker_popover.popup();

    match state.sidecar.list_stickers() {
        Ok(id) => {
            state.pending.borrow_mut().insert(id, Pending::ListStickers);
        }
        Err(e) => {
            state.sticker_popover.popdown();
            toast(
                state,
                &crate::i18n::tf("sticker_send_failed", &[("error", &e.to_string())]),
            );
        }
    }
}

pub(super) fn fill_sticker_popover(state: &AppState, result: &serde_json::Value) {
    let packs = result
        .get("packs")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    if packs.is_empty() {
        let empty = gtk::Label::builder()
            .label(crate::i18n::t("stickers_empty"))
            .css_classes(["dim-label"])
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(20)
            .margin_end(20)
            .build();
        state.sticker_popover.set_child(Some(&empty));
        return;
    }

    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .css_classes(["line-sticker-chooser"])
        .build();

    let title = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["heading", "line-sticker-pack-title"])
        .margin_start(12)
        .margin_end(12)
        .margin_top(10)
        .margin_bottom(6)
        .build();

    let pages = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(120)
        .vexpand(true)
        .hexpand(true)
        .css_classes(["line-sticker-pages"])
        .build();

    let tab_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .css_classes(["line-sticker-tabs-scroll"])
        .build();
    let tabs = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .margin_start(8)
        .margin_end(8)
        .margin_top(6)
        .margin_bottom(8)
        .css_classes(["line-sticker-tabs"])
        .build();
    tab_scroll.set_child(Some(&tabs));

    let tab_buttons: Rc<RefCell<Vec<glib::WeakRef<gtk::ToggleButton>>>> =
        Rc::new(RefCell::new(Vec::new()));

    for (idx, pack) in packs.iter().enumerate() {
        let pack_id = pack
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let pack_name = pack
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Stickers")
            .to_string();
        let is_recent = pack
            .get("recent")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || pack_id == "__recent__";
        let display_name = if is_recent {
            crate::i18n::t("stickers_recent")
        } else {
            pack_name.clone()
        };

        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .css_classes(["line-sticker-scroll"])
            .build();
        let grid = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .max_children_per_line(5)
            .min_children_per_line(4)
            .row_spacing(4)
            .column_spacing(4)
            .homogeneous(true)
            .valign(gtk::Align::Start)
            .css_classes(["line-sticker-grid"])
            .build();

        let stickers = pack
            .get("stickers")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        // Lazy-decode: only the first pack loads immediately; others wait until selected.
        let pending_thumbs: Rc<RefCell<Vec<(gtk::Picture, String)>>> =
            Rc::new(RefCell::new(Vec::new()));
        let pack_loaded = Rc::new(RefCell::new(idx == 0));
        for item in stickers {
            let sticker_id = item
                .get("stickerId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let package_id = item
                .get("packageId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let version = item
                .get("version")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            if sticker_id.is_empty() || package_id.is_empty() {
                continue;
            }

            let btn = gtk::Button::builder()
                .css_classes(["flat", "line-sticker-cell"])
                .tooltip_text(&display_name)
                .build();
            let pic = gtk::Picture::builder()
                .content_fit(gtk::ContentFit::Contain)
                .can_shrink(true)
                .css_classes(["line-sticker-thumb"])
                .build();
            pic.set_size_request(64, 64);
            let path = item
                .get("imagePath")
                .and_then(|v| v.as_str())
                .filter(|p| !p.is_empty())
                .map(|s| s.to_string());
            if idx == 0
                && let Some(path) = path.clone()
            {
                attach_texture_async(pic.clone(), path, 96);
            }
            btn.set_child(Some(&pic));

            let s = state.clone();
            let pop = state.sticker_popover.clone();
            let image_path = path.clone();
            btn.connect_clicked(move |_| {
                pop.popdown();
                send_sticker_now(
                    &s,
                    &sticker_id,
                    &package_id,
                    version.as_deref(),
                    image_path.as_deref(),
                );
            });
            grid.append(&btn);
            if idx != 0
                && let Some(path) = path
            {
                pending_thumbs.borrow_mut().push((pic, path));
            }
        }
        scroll.set_child(Some(&grid));
        let page_name = format!("pack-{idx}");
        pages.add_named(&scroll, Some(&page_name));

        let tab = gtk::ToggleButton::builder()
            .css_classes(["flat", "circular", "line-sticker-tab"])
            .tooltip_text(&display_name)
            .build();
        if is_recent {
            tab.set_icon_name("document-open-recent-symbolic");
        } else {
            let pic = gtk::Picture::builder()
                .content_fit(gtk::ContentFit::Contain)
                .can_shrink(true)
                .css_classes(["line-sticker-tab-icon"])
                .build();
            pic.set_size_request(28, 28);
            if let Some(path) = pack.get("iconPath").and_then(|v| v.as_str())
                && !path.is_empty()
            {
                attach_texture_async(pic.clone(), path.to_string(), 48);
            }
            tab.set_child(Some(&pic));
        }
        if idx == 0 {
            tab.set_active(true);
            title.set_text(&display_name);
            pages.set_visible_child_name(&page_name);
        }

        let pages_c = pages.downgrade();
        let title_c = title.downgrade();
        let tabs_c = tab_buttons.clone();
        let page_name_c = page_name.clone();
        let display_name_c = display_name.clone();
        let pending_c = pending_thumbs.clone();
        let loaded_c = pack_loaded.clone();
        tab.connect_toggled(move |btn| {
            if !btn.is_active() {
                return;
            }
            for other in tabs_c.borrow().iter().filter_map(|w| w.upgrade()) {
                if &other != btn && other.is_active() {
                    other.set_active(false);
                }
            }
            if let Some(title) = title_c.upgrade() {
                title.set_text(&display_name_c);
            }
            if let Some(pages) = pages_c.upgrade() {
                pages.set_visible_child_name(&page_name_c);
            }
            // Decode this pack's thumbs only the first time it is opened.
            if !*loaded_c.borrow() {
                *loaded_c.borrow_mut() = true;
                for (pic, path) in pending_c.borrow_mut().drain(..) {
                    attach_texture_async(pic, path, 96);
                }
            }
        });

        tab_buttons.borrow_mut().push(tab.downgrade());
        tabs.append(&tab);
    }

    root.append(&title);
    root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    root.append(&pages);
    root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    root.append(&tab_scroll);
    state.sticker_popover.set_child(Some(&root));
}

pub(super) fn send_sticker_now(
    state: &AppState,
    sticker_id: &str,
    package_id: &str,
    version: Option<&str>,
    image_path: Option<&str>,
) {
    if block_reply_attachment(state) {
        return;
    }
    let Some(chat_mid) = state.current_chat.borrow().clone() else {
        toast(state, &crate::i18n::t("select_chat_first"));
        return;
    };
    match state
        .sidecar
        .send_sticker(&chat_mid, sticker_id, package_id, version)
    {
        Ok(id) => {
            begin_optimistic_send(
                state,
                id,
                &chat_mid,
                MessageInfo {
                    reactions: Vec::new(),
                    id: String::new(),
                    text: "[Sticker]".into(),
                    from: String::new(),
                    to: chat_mid.clone(),
                    mine: true,
                    created_time: now_ms(),
                    content_type: "STICKER".into(),
                    image_path: image_path.map(|p| p.to_string()),
                    audio_path: None,
                    file_name: None,
                    file_size: None,
                    file_path: None,
                    duration_ms: None,
                    flex: None,
                    history_cursor: None,
                    album: None,
                    reply: None,
                    location: None,
                    chat_event: None,
                },
            );
            dismiss_new_marker(state);
            pin_messages_to_latest(state);
        }
        Err(e) => toast(
            state,
            &crate::i18n::tf("sticker_send_failed", &[("error", &e.to_string())]),
        ),
    }
}

pub(super) fn pick_and_send_media(state: &AppState) {
    let Some(chat_mid) = state.current_chat.borrow().clone() else {
        toast(state, &crate::i18n::t("select_chat_first"));
        return;
    };

    let filter_all = gtk::FileFilter::new();
    filter_all.set_name(Some("Media & files"));
    filter_all.add_mime_type("image/*");
    filter_all.add_mime_type("video/*");
    filter_all.add_mime_type("audio/*");
    filter_all.add_pattern("*");

    let filter_img = gtk::FileFilter::new();
    filter_img.set_name(Some("Images"));
    filter_img.add_mime_type("image/*");

    let filter_vid = gtk::FileFilter::new();
    filter_vid.set_name(Some("Videos"));
    filter_vid.add_mime_type("video/*");

    let filter_aud = gtk::FileFilter::new();
    filter_aud.set_name(Some("Audio"));
    filter_aud.add_mime_type("audio/*");

    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter_all);
    filters.append(&filter_img);
    filters.append(&filter_vid);
    filters.append(&filter_aud);

    let dialog = gtk::FileDialog::builder()
        .title(crate::i18n::t("attach_file"))
        .modal(true)
        .filters(&filters)
        .default_filter(&filter_all)
        .build();

    let s = state.clone();
    let epoch = *state.attachment_epoch.borrow();
    dialog.open_multiple(
        Some(&state.window),
        None::<&gio::Cancellable>,
        move |result| {
            if *s.attachment_epoch.borrow() != epoch {
                return;
            }
            let Ok(files) = result else {
                return;
            };
            for index in 0..files.n_items() {
                let Some(file) = files.item(index).and_downcast::<gio::File>() else {
                    continue;
                };
                let Some(path) = file.path() else {
                    toast(
                        &s,
                        &crate::i18n::tf("media_send_failed", &[("error", "no path")]),
                    );
                    return;
                };
                stage_attachment(&s, &chat_mid, path);
            }
        },
    );
}

/// Ctrl+V attachment: files (URI list / FileList) or a clipboard image.
/// Returns true when paste was handled so text paste is suppressed.
pub(super) fn try_paste_clipboard_attachment(state: &AppState) -> bool {
    let Some(chat_mid) = state.current_chat.borrow().clone() else {
        return false;
    };

    let epoch = *state.attachment_epoch.borrow();
    let clipboard = state.composer.clipboard();
    let formats = clipboard.formats();
    let has_files = formats.contains_type(gdk::FileList::static_type())
        || formats.contain_mime_type("text/uri-list");
    let has_image = formats.contains_type(gdk::Texture::static_type())
        || formats.contain_mime_type("image/png")
        || formats.contain_mime_type("image/jpeg")
        || formats.contain_mime_type("image/bmp")
        || formats.contain_mime_type("image/tiff");

    if has_files {
        let s = state.clone();
        let chat_mid = chat_mid.clone();
        clipboard.read_value_async(
            gdk::FileList::static_type(),
            glib::Priority::DEFAULT,
            None::<&gio::Cancellable>,
            move |res| {
                if *s.attachment_epoch.borrow() != epoch {
                    return;
                }
                match res {
                    Ok(value) => {
                        if let Ok(list) = value.get::<gdk::FileList>() {
                            let mut any = false;
                            for file in list.files() {
                                if let Some(path) = file.path()
                                    && path.is_file()
                                {
                                    stage_attachment(&s, &chat_mid, path);
                                    any = true;
                                }
                            }
                            if !any {
                                paste_clipboard_uri_list(&s, &chat_mid, epoch);
                            }
                        } else {
                            paste_clipboard_uri_list(&s, &chat_mid, epoch);
                        }
                    }
                    Err(_) => paste_clipboard_uri_list(&s, &chat_mid, epoch),
                }
            },
        );
        return true;
    }

    if has_image {
        let s = state.clone();
        let chat_mid = chat_mid.clone();
        clipboard.read_texture_async(None::<&gio::Cancellable>, move |res| {
            if *s.attachment_epoch.borrow() != epoch {
                return;
            }
            match res {
                Ok(Some(tex)) => match save_clipboard_texture_png(&s, &tex) {
                    Ok(path) => {
                        stage_attachment(&s, &chat_mid, path);
                    }
                    Err(e) => toast(
                        &s,
                        &crate::i18n::tf("media_send_failed", &[("error", &e.to_string())]),
                    ),
                },
                _ => paste_clipboard_image_bytes(&s, &chat_mid, epoch),
            }
        });
        return true;
    }

    false
}

pub(super) fn paste_clipboard_uri_list(state: &AppState, chat_mid: &str, epoch: u64) {
    let clipboard = state.composer.clipboard();
    let chat_mid = chat_mid.to_string();
    let s = state.clone();
    clipboard.read_async(
        &["text/uri-list"],
        glib::Priority::DEFAULT,
        None::<&gio::Cancellable>,
        move |res| {
            if *s.attachment_epoch.borrow() != epoch {
                return;
            }
            let Ok((stream, _)) = res else {
                return;
            };
            use std::io::Read;
            let mut buf = String::new();
            let mut input = gio::InputStream::into_read(stream);
            if input.read_to_string(&mut buf).is_err() {
                return;
            }
            for line in buf.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let file = gio::File::for_uri(line);
                if let Some(path) = file.path()
                    && path.is_file()
                {
                    stage_attachment(&s, &chat_mid, path);
                }
            }
        },
    );
}

pub(super) fn paste_clipboard_image_bytes(state: &AppState, chat_mid: &str, epoch: u64) {
    let clipboard = state.composer.clipboard();
    let chat_mid = chat_mid.to_string();
    let s = state.clone();
    clipboard.read_async(
        &["image/png", "image/jpeg", "image/bmp", "image/tiff"],
        glib::Priority::DEFAULT,
        None::<&gio::Cancellable>,
        move |res| {
            if *s.attachment_epoch.borrow() != epoch {
                return;
            }
            let Ok((stream, mime)) = res else {
                return;
            };
            use std::io::Read;
            let mut bytes = Vec::new();
            let mut input = gio::InputStream::into_read(stream);
            if input.read_to_end(&mut bytes).is_err() || bytes.is_empty() {
                return;
            }
            let ext = if mime.as_str().contains("jpeg") {
                "jpg"
            } else if mime.as_str().contains("bmp") {
                "bmp"
            } else if mime.as_str().contains("tiff") {
                "tiff"
            } else {
                "png"
            };
            match write_clipboard_bytes(&s, &bytes, ext) {
                Ok(path) => {
                    stage_attachment(&s, &chat_mid, path);
                }
                Err(e) => toast(
                    &s,
                    &crate::i18n::tf("media_send_failed", &[("error", &e.to_string())]),
                ),
            }
        },
    );
}

pub(super) fn save_clipboard_texture_png(
    state: &AppState,
    tex: &gdk::Texture,
) -> anyhow::Result<PathBuf> {
    use gdk::prelude::TextureExt;
    let dir = state.data_dir.join("cache/media");
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(format!(
        "paste-{}.png",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    tex.save_to_png(&dest)?;
    Ok(dest)
}

pub(super) fn write_clipboard_bytes(
    state: &AppState,
    bytes: &[u8],
    ext: &str,
) -> anyhow::Result<PathBuf> {
    let dir = state.data_dir.join("cache/media");
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(format!(
        "paste-{}.{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
        ext
    ));
    std::fs::write(&dest, bytes)?;
    Ok(dest)
}

pub(super) fn start_voice_record(state: &AppState) {
    if block_reply_attachment(state) {
        return;
    }
    let Some(_chat_mid) = state.current_chat.borrow().clone() else {
        toast(state, &crate::i18n::t("select_chat_first"));
        return;
    };
    if !*state.session_ready.borrow() {
        toast(state, &crate::i18n::t("still_restoring"));
        return;
    }
    if state.recording.borrow().is_some() {
        return;
    }

    let wav = state.data_dir.join("cache/media/voice-out.wav");
    let _ = std::fs::create_dir_all(wav.parent().unwrap_or(std::path::Path::new(".")));
    let _ = std::fs::remove_file(&wav);
    let source = {
        let s = state.config.borrow().audio_input.clone();
        if s.is_empty() || s == "default" {
            "default".to_string()
        } else {
            s
        }
    };
    let child = std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-f",
            "pulse",
            "-i",
            &source,
            "-ac",
            "1",
            "-ar",
            "48000",
            "-t",
            "60",
            wav.to_str().unwrap_or("/tmp/voice-out.wav"),
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match child {
        Ok(c) => {
            *state.recording.borrow_mut() = Some(c);
            *state.recording_started.borrow_mut() = Some(std::time::Instant::now());
            let bars = spectrum_bar_count(state.record_wave.width().max(320) as f64);
            *state.recording_levels.borrow_mut() = vec![0.12; bars];
            state.record_timer.set_text("0:00");
            state.composer_stack.set_visible_child_name("record");
            state.record_wave.queue_draw();
            state.status.set_text(&crate::i18n::t("voice_recording"));
            start_record_tick(state);
        }
        Err(_) => {
            toast(state, &crate::i18n::t("voice_record_failed"));
        }
    }
}

pub(super) fn stop_record_tick(state: &AppState) {
    if let Some(id) = state.recording_tick.borrow_mut().take() {
        id.remove();
    }
}

pub(super) fn start_record_tick(state: &AppState) {
    stop_record_tick(state);
    let s = state.clone();
    let id = glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
        if s.recording.borrow().is_none() {
            *s.recording_tick.borrow_mut() = None;
            return glib::ControlFlow::Break;
        }
        let elapsed = s
            .recording_started
            .borrow()
            .map(|t| t.elapsed())
            .unwrap_or_default();
        let total = elapsed.as_secs().min(60);
        s.record_timer
            .set_text(&format!("{}:{:02}", total / 60, total % 60));

        let wav = s.data_dir.join("cache/media/voice-out.wav");
        let level = wav_tail_level(&wav);
        {
            let target = spectrum_bar_count(s.record_wave.width().max(1) as f64);
            let mut levels = s.recording_levels.borrow_mut();
            let len = levels.len();
            if len < target {
                levels.splice(0..0, std::iter::repeat_n(0.12, target - len));
            } else if len > target {
                levels.drain(0..(len - target));
            }
            if !levels.is_empty() {
                levels.remove(0);
                levels.push(level);
            }
        }
        s.record_wave.queue_draw();

        // Auto-stop & send at 60s like LINE.
        if elapsed.as_secs() >= 60 {
            finish_voice_record(&s, true);
            *s.recording_tick.borrow_mut() = None;
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
    *state.recording_tick.borrow_mut() = Some(id);
}

pub(super) fn stop_ffmpeg_recording(state: &AppState) -> Option<std::time::Instant> {
    let (started, child) = take_ffmpeg_recording(state);
    if let Some(mut c) = child {
        let _ = std::thread::Builder::new()
            .name("line-rec-reap".into())
            .spawn(move || {
                let _ = c.wait();
            });
    }
    started
}

fn take_ffmpeg_recording(
    state: &AppState,
) -> (Option<std::time::Instant>, Option<std::process::Child>) {
    stop_record_tick(state);
    let mut child = state.recording.borrow_mut().take();
    let started = state.recording_started.borrow_mut().take();
    if let Some(ref mut c) = child
        && let Some(mut stdin) = c.stdin.take()
    {
        use std::io::Write;
        let _ = writeln!(stdin, "q");
        let _ = stdin.flush();
    }
    state.composer_stack.set_visible_child_name("compose");
    (started, child)
}

/// `send == true` remuxes and uploads; `false` cancels and discards.
pub(super) fn finish_voice_record(state: &AppState, send: bool) {
    if send && block_reply_attachment(state) {
        return;
    }
    if state.recording.borrow().is_none() && state.recording_started.borrow().is_none() {
        state.composer_stack.set_visible_child_name("compose");
        return;
    }
    let Some(chat_mid) = state.current_chat.borrow().clone() else {
        let _ = stop_ffmpeg_recording(state);
        toast(state, &crate::i18n::t("select_chat_first"));
        return;
    };

    let (started, mut child) = take_ffmpeg_recording(state);
    let wav = state.data_dir.join("cache/media/voice-out.wav");
    let m4a = state.data_dir.join("cache/media/voice-out.m4a");

    if !send {
        let wav_rm = wav;
        let m4a_rm = m4a;
        let _ = std::thread::Builder::new()
            .name("line-rec-cancel".into())
            .spawn(move || {
                if let Some(ref mut c) = child {
                    let _ = c.wait();
                }
                let _ = std::fs::remove_file(&wav_rm);
                let _ = std::fs::remove_file(&m4a_rm);
            });
        state.status.set_text(&crate::i18n::t("voice_cancelled"));
        return;
    }

    let duration_ms = started
        .map(|t| t.elapsed().as_millis() as u64)
        .unwrap_or(2000)
        .max(500);
    state.status.set_text(&crate::i18n::t("voice_sending"));
    let state_c = state.clone();
    glib::spawn_future_local(async move {
        let wav_bg = wav;
        let m4a_bg = m4a.clone();
        let ok_file = gio::spawn_blocking(move || {
            if let Some(ref mut c) = child {
                let _ = c.wait();
            }
            let _ = std::fs::remove_file(&m4a_bg);
            let remux = std::process::Command::new("ffmpeg")
                .args([
                    "-y",
                    "-i",
                    wav_bg.to_str().unwrap_or(""),
                    "-c:a",
                    "aac",
                    "-b:a",
                    "64k",
                    m4a_bg.to_str().unwrap_or(""),
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            remux.map(|s| s.success()).unwrap_or(false)
                && m4a_bg.metadata().map(|m| m.len() >= 1024).unwrap_or(false)
        })
        .await
        .unwrap_or(false);

        if !ok_file {
            toast(&state_c, &crate::i18n::t("voice_record_failed"));
            return;
        }
        match state_c
            .sidecar
            .send_audio(&chat_mid, m4a.to_str().unwrap_or(""), Some(duration_ms))
        {
            Ok(id) => {
                let path_str = m4a.to_string_lossy().to_string();
                begin_optimistic_send(
                    &state_c,
                    id,
                    &chat_mid,
                    MessageInfo {
                        reactions: Vec::new(),
                        id: String::new(),
                        text: "Voice message".into(),
                        from: String::new(),
                        to: chat_mid.clone(),
                        mine: true,
                        created_time: now_ms(),
                        content_type: "AUDIO".into(),
                        image_path: None,
                        audio_path: Some(path_str.clone()),
                        file_name: None,
                        file_size: None,
                        file_path: Some(path_str),
                        duration_ms: Some(duration_ms as i64),
                        flex: None,
                        history_cursor: None,
                        album: None,
                        reply: None,
                        location: None,
                        chat_event: None,
                    },
                );
                show_upload_progress(&state_c, 0.02, &crate::i18n::t("media_uploading"));
                dismiss_new_marker(&state_c);
                pin_messages_to_latest(&state_c);
                state_c.status.set_text(&crate::i18n::t("voice_sending"));
            }
            Err(e) => toast(
                &state_c,
                &crate::i18n::tf("send_failed", &[("error", &e.to_string())]),
            ),
        }
    });
}
