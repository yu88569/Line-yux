use super::*;

pub(super) fn message_list_fingerprint(messages: &[MessageInfo]) -> (usize, String, String) {
    let first = messages.first().map(|m| m.id.clone()).unwrap_or_default();
    let mut last = messages.last().map(|m| m.id.clone()).unwrap_or_default();
    for message in messages {
        if let Some(flex) = &message.flex {
            last.push_str(&format!(
                "|flex:{}:{}",
                message.id,
                serde_json::to_string(flex).unwrap_or_default()
            ));
        }
        for reaction in &message.reactions {
            last.push_str(&format!(
                "|reaction:{}:{}:{}",
                message.id, reaction.from, reaction.kind
            ));
        }
        if let Some(location) = &message.location {
            last.push_str(&format!(
                "|loc:{}:{}:{}:{}:{}",
                message.id, location.latitude, location.longitude, location.title, location.address
            ));
        }
        if let Some(event) = &message.chat_event {
            last.push_str(&format!(
                "|evt:{}:{}:{}:{}:{}:{}:{}",
                message.id,
                event.kind,
                event.actor_mid,
                event.actor_name,
                event.target_names.join(","),
                event.old_name,
                event.new_name
            ));
        }
        if let Some(reply) = &message.reply {
            last.push_str(&format!(
                "|reply:{}:{}:{}:{}",
                message.id, reply.id, reply.sender, reply.preview
            ));
        }
        if let Some(album) = &message.album {
            last.push_str(&format!(
                "|{}:{}:{}:{}",
                message.id, album.chat_mid, album.album_id, album.title
            ));
        }
    }
    (messages.len(), first, last)
}

pub(super) fn same_message_list(
    state: &AppState,
    chat_mid: &str,
    messages: &[MessageInfo],
) -> bool {
    let (len, first, last) = message_list_fingerprint(messages);
    matches!(
        state.msg_list_fp.borrow().as_ref(),
        Some((mid, l, f, la)) if mid == chat_mid && *l == len && f == &first && la == &last
    )
}

pub(super) fn apply_messages(state: &AppState, messages: Vec<MessageInfo>) {
    apply_messages_inner(state, messages, false);
}

pub(super) fn apply_messages_preserving_scroll(state: &AppState, messages: Vec<MessageInfo>) {
    apply_messages_inner(state, messages, true);
}

fn apply_messages_inner(state: &AppState, messages: Vec<MessageInfo>, preserve_scroll: bool) {
    let opening_chat = state.msg_stack.visible_child_name().as_deref() == Some("loading")
        || state.message_scroll.opacity() == 0.0;
    history::ensure_chat(state);
    let mut messages = history::merge_current(state, messages);
    history::release_anchor(state);
    let generation = {
        let mut h = state.history.borrow_mut();
        h.generation += 1;
        h.rendering = true;
        h.generation
    };
    let saved_position = if preserve_scroll && !*state.stick_bottom.borrow() {
        Some(state.message_scroll.vadjustment().value())
    } else {
        None
    };
    if saved_position.is_some() {
        *state.scroll_pin_gen.borrow_mut() += 1;
        *state.scroll_pinning.borrow_mut() = true;
    }
    clear_messages(state);
    state.media_queue.borrow_mut().clear();
    *state.stick_bottom.borrow_mut() = saved_position.is_none();
    messages.sort_by_key(|m| m.created_time);
    let unread = if opening_chat {
        state.opening_unread.borrow().unwrap_or(0)
    } else {
        0
    };
    let unread_id = if unread > 0 {
        messages
            .iter()
            .rev()
            .filter(|m| !m.mine)
            .nth((unread as usize).saturating_sub(1))
            .or_else(|| messages.iter().find(|m| !m.mine))
            .map(|m| m.id.clone())
    } else {
        None
    };
    let fingerprint = message_list_fingerprint(&messages);
    let originals: HashMap<_, _> = messages
        .iter()
        .map(|m| (m.id.clone(), (reply_sender(state, m), preview_body_ui(m))))
        .collect();
    for msg in &mut messages {
        if let Some(reply) = &mut msg.reply
            && let Some((sender, preview)) = originals.get(&reply.id)
        {
            if reply.sender.is_empty() {
                reply.sender = sender.clone();
            }
            if reply.preview.is_empty() {
                reply.preview = preview.chars().take(160).collect();
            }
        }
    }
    {
        let mut chat_media = state.chat_media.borrow_mut();
        let mut seen = HashSet::new();
        for msg in &messages {
            if is_chat_media(msg) && seen.insert(msg.id.clone()) {
                chat_media.push(msg.clone());
            }
            if !msg.id.is_empty() && message_tracks_media(msg) {
                state
                    .media_msgs
                    .borrow_mut()
                    .insert(msg.id.clone(), msg.clone());
            }
        }
    }
    if let Some(mid) = state.current_chat.borrow().clone() {
        let (len, first, last) = fingerprint;
        *state.msg_list_fp.borrow_mut() = Some((mid, len, first, last));
    } else {
        *state.msg_list_fp.borrow_mut() = None;
    }
    if messages.is_empty() {
        *state.opening_unread.borrow_mut() = None;
        state.history.borrow_mut().rendering = false;
        *state.scroll_pinning.borrow_mut() = false;
        set_msg_state(state, "empty", Some(&crate::i18n::t("no_messages")));
        if let Some(mid) = state.current_chat.borrow().clone() {
            clear_unread_badge(state, &mid);
        }
        state.chat_subtitle.set_text(&crate::i18n::t("empty"));
        return;
    }

    // Append in idle chunks so image-heavy threads don't freeze the window.
    let total = messages.len();
    if opening_chat || !preserve_scroll {
        // A fresh page can replace the cache after the first render has settled.
        state.message_scroll.set_opacity(0.0);
    }
    set_msg_state(state, "list", None);
    state.chat_subtitle.set_text(&crate::i18n::tf(
        "messages_count",
        &[("n", &total.to_string())],
    ));

    let mut last_incoming = None;
    let mut last_message = None;
    for m in &messages {
        if !m.mine {
            record_latest_message_id(&mut last_incoming, &m.id);
        }
        record_latest_message_id(&mut last_message, &m.id);
    }
    if let Some(id) = last_incoming {
        record_latest_message_id(&mut state.last_incoming_id.borrow_mut(), &id);
    }
    if let Some(id) = last_message {
        record_latest_message_id(&mut state.last_message_id.borrow_mut(), &id);
    }

    let chat_mid = state.current_chat.borrow().clone();
    let state_c = state.clone();
    let batch = Rc::new(RefCell::new(VecDeque::from(messages)));
    glib::idle_add_local(move || {
        if state_c.history.borrow().generation != generation
            || *state_c.current_chat.borrow() != chat_mid
        {
            return glib::ControlFlow::Break;
        }
        let mut left = batch.borrow_mut();
        let take = left.len().min(14);
        if take == 0 {
            history::update_status(&state_c);
            if let Some(position) = saved_position {
                let restore = state_c.clone();
                let expected_chat = chat_mid.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
                    if *restore.current_chat.borrow() == expected_chat
                        && restore.history.borrow().generation == generation
                    {
                        restore.message_scroll.vadjustment().set_value(position);
                        *restore.stick_bottom.borrow_mut() = false;
                        *restore.scroll_pinning.borrow_mut() = false;
                        restore.history.borrow_mut().rendering = false;
                        restore.message_scroll.set_opacity(1.0);
                    }
                });
            } else if unread_id.is_some() {
                *state_c.scroll_pin_gen.borrow_mut() += 1;
                *state_c.scroll_pinning.borrow_mut() = true;
                *state_c.stick_bottom.borrow_mut() = false;
                let restore = state_c.clone();
                let expected_chat = chat_mid.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(80), move || {
                    if *restore.current_chat.borrow() == expected_chat
                        && restore.history.borrow().generation == generation
                    {
                        if let Some(row) = restore.new_sep_row.borrow().as_ref() {
                            restore.message_list.reveal(&row.clone().upcast());
                        }
                        let finish = restore.clone();
                        glib::timeout_add_local_once(
                            std::time::Duration::from_millis(60),
                            move || {
                                if *finish.current_chat.borrow() == expected_chat
                                    && finish.history.borrow().generation == generation
                                {
                                    *finish.opening_unread.borrow_mut() = None;
                                    *finish.scroll_pinning.borrow_mut() = false;
                                    let at_bottom =
                                        is_near_bottom(&finish.message_scroll.vadjustment());
                                    *finish.stick_bottom.borrow_mut() = at_bottom;
                                    finish.history.borrow_mut().rendering = false;
                                    finish.message_scroll.set_opacity(1.0);
                                }
                            },
                        );
                    }
                });
            } else {
                state_c.history.borrow_mut().rendering = false;
                if *state_c.stick_bottom.borrow() {
                    pin_messages_to_latest(&state_c);
                }
            }
            if let Some(mid) = chat_mid.as_deref() {
                mark_chat_read(&state_c, mid);
                clear_unread_badge(&state_c, mid);
            }
            if saved_position.is_none() && unread_id.is_none() {
                *state_c.opening_unread.borrow_mut() = None;
            }
            return glib::ControlFlow::Break;
        }
        let mut chunk = Vec::with_capacity(take);
        for _ in 0..take {
            if let Some(m) = left.pop_front() {
                chunk.push(m);
            }
        }
        drop(left);
        state_c.message_list.append_with(|| {
            for msg in &chunk {
                if unread_id.as_deref() == Some(msg.id.as_str()) {
                    ensure_new_message_separator(&state_c);
                }
                append_message(&state_c, msg, false);
            }
        });
        // Stay on the latest message while rows are still being inserted.
        scroll_messages_to_end(&state_c);
        glib::ControlFlow::Continue
    });
}

pub(super) fn append_message(state: &AppState, msg: &MessageInfo, live: bool) {
    history::observe(state, msg);
    if !msg.id.is_empty() && !state.seen_msg_ids.borrow_mut().insert(msg.id.clone()) {
        return;
    }
    if is_chat_media(msg) && !state.history.borrow().rendering {
        let mut chat_media = state.chat_media.borrow_mut();
        if !chat_media.iter().any(|m| m.id == msg.id) {
            chat_media.push(msg.clone());
            chat_media.sort_by(|a, b| {
                a.created_time
                    .cmp(&b.created_time)
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
    }

    // Prefer a path that already finished hydrating (race with list rebuild).
    let ready_path = {
        let missing = msg
            .image_path
            .as_deref()
            .map(|p| !std::path::Path::new(p).exists())
            .unwrap_or(true);
        if missing {
            state
                .media_ready_paths
                .borrow()
                .get(&msg.id)
                .filter(|p| std::path::Path::new(p).exists())
                .cloned()
        } else {
            None
        }
    };
    let msg_owned;
    let msg = if let Some(path) = ready_path {
        msg_owned = MessageInfo {
            image_path: Some(path),
            ..msg.clone()
        };
        &msg_owned
    } else {
        msg
    };

    let list = &state.message_list;

    // Date separator like mobile LINE (Today / Yesterday / Fri, Jul 24).
    if msg.created_time > 0 {
        let day = day_key(msg.created_time);
        let need_sep = state.last_msg_day.borrow().as_deref() != Some(day.as_str());
        if need_sep {
            *state.last_msg_day.borrow_mut() = Some(day);
            let sep_row = gtk::ListBoxRow::builder()
                .selectable(false)
                .activatable(false)
                .css_classes(["line-day-sep-row"])
                .build();
            let sep = gtk::Label::builder()
                .label(format_day_separator(msg.created_time))
                .halign(gtk::Align::Center)
                .css_classes(["line-day-sep"])
                .build();
            sep_row.set_child(Some(&sep));
            list.append(&sep_row);
        }
    }

    let row = gtk::ListBoxRow::new();
    row.add_css_class("line-history-message");
    row.set_widget_name(&msg.id);

    if msg.content_type.eq_ignore_ascii_case("CHATEVENT") {
        row.set_selectable(false);
        row.set_activatable(false);
        row.add_css_class("line-chat-event-row");
        let label = gtk::Label::builder()
            .label(format_chat_event(msg))
            .halign(gtk::Align::Center)
            .justify(gtk::Justification::Center)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(52)
            .css_classes(["line-chat-event"])
            .build();
        if msg.created_time > 0 {
            label.set_tooltip_text(Some(&format_msg_time(msg.created_time)));
        }
        row.set_child(Some(&label));
        record_latest_message_id(&mut state.last_message_id.borrow_mut(), &msg.id);
        if !msg.id.is_empty() && msg.created_time > 0 {
            state
                .msg_created
                .borrow_mut()
                .insert(msg.id.clone(), msg.created_time);
        }
        if live && state.config.borrow().animations {
            row.add_css_class("line-msg-enter");
            let row_c = row.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(240), move || {
                row_c.remove_css_class("line-msg-enter");
            });
        }
        list.append(&row);
        return;
    }

    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .hexpand(true)
        .valign(gtk::Align::End)
        .build();
    super::message_share::attach_row_selection(state, &row, &outer, msg);

    super::replies::update_reply_thumbnail(state, msg);
    let is_sticker = msg.content_type.eq_ignore_ascii_case("sticker");
    let is_image = msg.content_type.eq_ignore_ascii_case("image");
    let is_flex = msg.content_type.eq_ignore_ascii_case("flex") || msg.flex.is_some();
    let is_pending = msg.id.starts_with("pending-");
    let bubble = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .halign(if msg.mine {
            gtk::Align::End
        } else {
            gtk::Align::Start
        })
        .css_classes(if is_sticker {
            vec!["line-bubble", "line-bubble-sticker"]
        } else if is_image {
            vec!["line-bubble", "line-bubble-media"]
        } else if is_flex {
            vec!["line-bubble", "line-bubble-in"]
        } else {
            vec![
                "line-bubble",
                if msg.mine {
                    "line-bubble-out"
                } else {
                    "line-bubble-in"
                },
            ]
        })
        .build();
    if is_pending {
        bubble.add_css_class("line-bubble-pending");
        outer.add_css_class("line-msg-pending");
    }

    if let Some(target) = reply_target(state, msg) {
        state
            .reply_context
            .borrow_mut()
            .insert(msg.id.clone(), target);
    }
    attach_reply_menu(state, &bubble, msg);
    append_reply_quote(state, &bubble, msg);

    let has_image = msg
        .image_path
        .as_deref()
        .map(|p| std::path::Path::new(p).exists())
        .unwrap_or(false);
    let waiting_visual = (msg.content_type.eq_ignore_ascii_case("image")
        || msg.content_type.eq_ignore_ascii_case("sticker")
        || msg.content_type.eq_ignore_ascii_case("video"))
        && !has_image;
    let is_audio = msg.content_type.eq_ignore_ascii_case("audio");
    let is_file = msg.content_type.eq_ignore_ascii_case("file");
    let is_video = msg.content_type.eq_ignore_ascii_case("video");
    let has_audio = msg
        .audio_path
        .as_deref()
        .map(|p| std::path::Path::new(p).exists())
        .unwrap_or(false);

    if msg.content_type.eq_ignore_ascii_case("LOCATION") {
        locations::append_location_card(&bubble, msg.location.as_deref());
    } else if let Some(album) = msg.album.as_ref() {
        albums::append_album_card(state, &bubble, album);
    } else if let Some(flex) = msg.flex.as_ref() {
        append_flex_card(state, &bubble, msg, flex);
    } else if is_audio {
        append_voice_card(state, &bubble, msg, has_audio);
    } else if is_file {
        append_file_card(state, &bubble, msg);
    } else {
        let show_text = !msg.text.is_empty()
            && msg.text != "[Image]"
            && msg.text != "[Video]"
            && msg.text != "[Sticker]"
            && !is_sticker;

        if show_text {
            let label = gtk::Label::builder()
                .label(&msg.text)
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .selectable(true)
                .max_width_chars(42)
                .css_classes(["line-bubble-text"])
                .build();
            bubble.append(&label);
            append_link_chips(state, &bubble, &msg.text);
        } else if !has_image && !waiting_visual {
            let fallback = if msg.content_type.is_empty() {
                "(message)".to_string()
            } else {
                format!("({})", msg.content_type.to_lowercase())
            };
            let label = gtk::Label::builder()
                .label(&fallback)
                .xalign(0.0)
                .css_classes(["dim-label"])
                .build();
            bubble.append(&label);
        }
    }

    if has_image {
        if let Some(path) = msg.image_path.as_deref() {
            let pic = make_media_picture_placeholder(is_sticker);
            let animate = is_sticker && state.config.borrow().animations;
            attach_texture_async_anim(
                pic.clone(),
                path.to_string(),
                if is_sticker { 128 } else { 320 },
                animate,
            );
            if !is_sticker && (is_image || is_video) {
                if is_video {
                    let overlay = wrap_video_thumb(state, &pic, msg);
                    bubble.append(&overlay);
                } else {
                    wire_media_open_click(state, &pic, msg, "image");
                    pic.set_tooltip_text(Some(&crate::i18n::t("media_open_image")));
                    bubble.append(&pic);
                }
            } else {
                bubble.append(&pic);
            }
        }
    } else if waiting_visual {
        if is_video {
            append_video_placeholder(state, &bubble, msg, false);
        } else {
            let placeholder = gtk::Label::builder()
                .label(if is_sticker {
                    crate::i18n::t("loading_sticker")
                } else {
                    crate::i18n::t("loading_image")
                })
                .xalign(0.0)
                .css_classes(["dim-label", "line-media-placeholder"])
                .build();
            bubble.append(&placeholder);
        }
    }

    if is_image && !is_sticker {
        bubble.append(&file_actions::build_media_actions(state, msg));
    }

    if !msg.id.is_empty() && message_tracks_media(msg) {
        state
            .media_slots
            .borrow_mut()
            .insert(msg.id.clone(), bubble.clone());
        state
            .media_msgs
            .borrow_mut()
            .insert(msg.id.clone(), msg.clone());
    }

    if !msg.mine {
        record_latest_message_id(&mut state.last_incoming_id.borrow_mut(), &msg.id);
    }
    record_latest_message_id(&mut state.last_message_id.borrow_mut(), &msg.id);
    if !msg.id.is_empty() && msg.created_time > 0 {
        state
            .msg_created
            .borrow_mut()
            .insert(msg.id.clone(), msg.created_time);
    }

    if !msg.reactions.is_empty() {
        let mut counts = [0usize; 8];
        for reaction in &msg.reactions {
            if let Some(count) = counts.get_mut(reaction.kind as usize) {
                *count += 1;
            }
        }
        let summary = [
            (2, "👍"),
            (3, "❤️"),
            (4, "😆"),
            (5, "😮"),
            (6, "😢"),
            (7, "😲"),
        ]
        .into_iter()
        .filter(|(kind, _)| counts[*kind] > 0)
        .map(|(kind, icon)| format!("{} {}", icon, counts[kind]))
        .collect::<Vec<_>>()
        .join("  ");
        if !summary.is_empty() {
            bubble.append(
                &gtk::Label::builder()
                    .label(summary)
                    .xalign(0.0)
                    .css_classes(["dim-label"])
                    .build(),
            );
        }
    }

    let time_txt = format_msg_time(msg.created_time);

    if msg.mine {
        let col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .halign(gtk::Align::End)
            .hexpand(true)
            .build();
        col.append(&bubble);

        let read = state
            .current_chat
            .borrow()
            .as_ref()
            .and_then(|mid| state.read_upto.borrow().get(mid).cloned())
            .map(|upto| msg_id_le(&msg.id, &upto))
            .unwrap_or(false);
        let status = gtk::Label::builder()
            .label(format_outgoing_status(read, msg.created_time))
            .halign(gtk::Align::End)
            .tooltip_text(if read {
                crate::i18n::t("status_read")
            } else {
                crate::i18n::t("status_sent")
            })
            .css_classes(if read {
                vec!["line-msg-status", "line-msg-status-read"]
            } else {
                vec!["line-msg-status"]
            })
            .build();
        if !msg.id.is_empty() {
            state
                .receipt_slots
                .borrow_mut()
                .insert(msg.id.clone(), status.clone());
        }
        col.append(&status);
        outer.append(&gtk::Box::builder().hexpand(true).build());
        outer.append(&col);
    } else {
        // Incoming: bubble + time on the right (mobile style).
        let time = gtk::Label::builder()
            .label(&time_txt)
            .valign(gtk::Align::End)
            .css_classes(["line-msg-time"])
            .build();
        outer.append(&super::sender_avatars::sender_avatar(state, &msg.from));
        outer.append(&bubble);
        outer.append(&time);
        outer.append(&gtk::Box::builder().hexpand(true).build());
    }

    row.set_child(Some(&outer));
    if is_pending {
        row.add_css_class("line-msg-pending-row");
        state
            .pending_rows
            .borrow_mut()
            .insert(msg.id.clone(), row.clone());
    }
    if live && state.config.borrow().animations {
        row.add_css_class("line-msg-enter");
        if msg.mine {
            row.add_css_class("line-msg-out");
        }
        let row_c = row.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(260), move || {
            row_c.remove_css_class("line-msg-enter");
            row_c.remove_css_class("line-msg-out");
        });
    }
    list.append(&row);
}

pub(super) fn format_outgoing_status(read: bool, created_ms: i64) -> String {
    let t = format_msg_time(created_ms);
    if read {
        // Mobile LINE style: "Read 4:34 PM" (+ ✓✓ cue)
        if t.is_empty() {
            format!("✓✓ {}", crate::i18n::t("status_read"))
        } else {
            format!("✓✓ {} {}", crate::i18n::t("status_read"), t)
        }
    } else if t.is_empty() {
        "✓".into()
    } else {
        format!("✓ {t}")
    }
}

pub(super) fn day_key(ts_ms: i64) -> String {
    let secs = if ts_ms > 1_000_000_000_000 {
        ts_ms / 1000
    } else {
        ts_ms
    };
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
}

pub(super) fn format_day_separator(ts_ms: i64) -> String {
    let secs = if ts_ms > 1_000_000_000_000 {
        ts_ms / 1000
    } else {
        ts_ms
    };
    let Some(dt) = chrono::DateTime::from_timestamp(secs, 0) else {
        return String::new();
    };
    let local = dt.with_timezone(&chrono::Local);
    let today = chrono::Local::now().date_naive();
    let day = local.date_naive();
    if day == today {
        crate::i18n::t("day_today")
    } else if day == today - chrono::Duration::days(1) {
        crate::i18n::t("day_yesterday")
    } else {
        local.format("%a, %b %-d").to_string()
    }
}

pub(super) fn format_msg_time(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return String::new();
    }
    let secs = if ts_ms > 1_000_000_000_000 {
        ts_ms / 1000
    } else {
        ts_ms
    };
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|d| {
            d.with_timezone(&chrono::FixedOffset::east_opt(7 * 3600).unwrap())
                .format("%H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

pub(super) fn append_voice_card(
    state: &AppState,
    bubble: &gtk::Box,
    msg: &MessageInfo,
    has_audio: bool,
) {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(10)
        .css_classes(["line-voice-card"])
        .build();
    let play = gtk::Button::builder()
        .icon_name(if has_audio {
            "media-playback-start-symbolic"
        } else {
            "content-loading-symbolic"
        })
        .sensitive(has_audio)
        .css_classes(["circular", "line-voice-play"])
        .tooltip_text(crate::i18n::t("play_voice"))
        .build();

    let peaks = Rc::new(RefCell::new(placeholder_peaks(36)));
    let progress = Rc::new(RefCell::new(0.0_f32));
    let mine = msg.mine;
    let wave = gtk::DrawingArea::builder()
        .hexpand(true)
        .content_width(160)
        .content_height(32)
        .css_classes(["line-voice-wave"])
        .build();
    {
        let peaks_draw = peaks.clone();
        let progress_draw = progress.clone();
        wave.set_draw_func(move |area, cr, width, height| {
            draw_waveform(
                area,
                cr,
                width as f64,
                height as f64,
                &peaks_draw.borrow(),
                mine,
                Some(*progress_draw.borrow()),
            );
        });
    }

    let known_duration = msg.duration_ms.filter(|v| *v > 0).map(|v| v as u64);
    let duration_ms_cell = Rc::new(std::cell::Cell::new(known_duration.unwrap_or(0)));
    let dur_txt = if let Some(ms) = known_duration {
        format_voice_duration(ms)
    } else if has_audio {
        "--:--".into()
    } else {
        crate::i18n::t("loading_voice")
    };
    let total_label_cell = Rc::new(RefCell::new(dur_txt.clone()));
    let dur = gtk::Label::builder()
        .label(&dur_txt)
        .css_classes(["line-voice-dur"])
        .build();

    if has_audio && let Some(path) = msg.audio_path.clone() {
        let s = state.clone();
        let play_btn = play.clone();
        let wave_btn = wave.clone();
        let dur_btn = dur.clone();
        let progress_btn = progress.clone();
        let msg_id = msg.id.clone();
        let duration_cell = duration_ms_cell.clone();
        let total_label = total_label_cell.clone();
        play.connect_clicked(move |_| {
            let label = total_label.borrow().clone();
            toggle_voice_playback(VoicePlaybackRequest {
                state: &s,
                msg_id: &msg_id,
                path: &path,
                play_btn: &play_btn,
                wave: &wave_btn,
                duration_label: &dur_btn,
                progress: progress_btn.clone(),
                duration_ms: duration_cell.get(),
                total_label: &label,
            });
        });
    }

    let dl = gtk::Button::builder()
        .icon_name("folder-download-symbolic")
        .css_classes(["flat", "circular"])
        .tooltip_text(crate::i18n::t("media_download"))
        .build();
    {
        let s = state.clone();
        let msg = msg.clone();
        dl.connect_clicked(move |_| {
            request_media_download(&s, &msg, "save_dialog");
        });
    }

    row.append(&play);
    row.append(&wave);
    row.append(&dur);
    row.append(&dl);
    bubble.append(&row);

    if has_audio && let Some(path) = msg.audio_path.clone() {
        let needs_duration = known_duration.is_none();
        let wave2 = wave.downgrade();
        let dur2 = dur.downgrade();
        let peaks2 = peaks.clone();
        let duration_cell = duration_ms_cell.clone();
        let total_label = total_label_cell.clone();
        let (tx, rx) = async_channel::bounded::<(Vec<f32>, Option<u64>)>(1);
        std::thread::spawn(move || {
            let p = std::path::Path::new(&path);
            let extracted = extract_audio_peaks(p, 36).unwrap_or_else(|| placeholder_peaks(36));
            let probed = if needs_duration {
                ffprobe_duration_ms(p)
            } else {
                None
            };
            let _ = tx.send_blocking((extracted, probed));
        });
        glib::spawn_future_local(async move {
            if let Ok((extracted, probed)) = rx.recv().await {
                *peaks2.borrow_mut() = extracted;
                if let Some(wave) = wave2.upgrade() {
                    wave.queue_draw();
                }
                if let Some(ms) = probed.filter(|v| *v > 0) {
                    let formatted = format_voice_duration(ms);
                    duration_cell.set(ms);
                    *total_label.borrow_mut() = formatted.clone();
                    if let Some(dur) = dur2.upgrade() {
                        dur.set_text(&formatted);
                    }
                }
            }
        });
    }
}

pub(super) struct VoicePlaybackRequest<'a> {
    state: &'a AppState,
    msg_id: &'a str,
    path: &'a str,
    play_btn: &'a gtk::Button,
    wave: &'a gtk::DrawingArea,
    duration_label: &'a gtk::Label,
    progress: Rc<RefCell<f32>>,
    duration_ms: u64,
    total_label: &'a str,
}

pub(super) fn toggle_voice_playback(request: VoicePlaybackRequest<'_>) {
    let VoicePlaybackRequest {
        state,
        msg_id,
        path,
        play_btn,
        wave,
        duration_label,
        progress,
        duration_ms,
        total_label,
    } = request;
    // Second press on the same bubble stops playback.
    // Drop the borrow before stop_voice_playback (it needs borrow_mut).
    let same_bubble = state
        .voice_playback
        .borrow()
        .as_ref()
        .is_some_and(|cur| cur.msg_id == msg_id);
    if same_bubble {
        stop_voice_playback(state);
        return;
    }
    stop_voice_playback(state);

    let child = match spawn_audio_player(path, &state.config.borrow().audio_output, 1.0) {
        Ok(c) => c,
        Err(e) => {
            toast(
                state,
                &crate::i18n::tf("voice_play_failed", &[("error", &e)]),
            );
            return;
        }
    };

    play_btn.set_icon_name("media-playback-stop-symbolic");
    play_btn.set_tooltip_text(Some(&crate::i18n::t("stop_voice")));
    play_btn.add_css_class("playing");
    wave.add_css_class("playing");
    *progress.borrow_mut() = 0.0;
    wave.queue_draw();

    let playback = VoicePlayback {
        child,
        msg_id: msg_id.to_string(),
        play_btn: play_btn.clone(),
        wave: wave.clone(),
        dur: duration_label.clone(),
        duration_ms: duration_ms.max(500),
        started: std::time::Instant::now(),
        progress: progress.clone(),
        total_label: total_label.to_string(),
        tick: None,
    };
    *state.voice_playback.borrow_mut() = Some(playback);

    let s = state.clone();
    let last_dur_text = RefCell::new(String::new());
    let tick = glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        let mut slot = s.voice_playback.borrow_mut();
        let Some(pb) = slot.as_mut() else {
            return glib::ControlFlow::Break;
        };
        // Finished?
        match pb.child.try_wait() {
            Ok(Some(_)) => {
                drop(slot);
                stop_voice_playback(&s);
                return glib::ControlFlow::Break;
            }
            Err(_) => {
                drop(slot);
                stop_voice_playback(&s);
                return glib::ControlFlow::Break;
            }
            Ok(None) => {}
        }
        let elapsed = pb.started.elapsed().as_millis() as u64;
        let frac = (elapsed as f32 / pb.duration_ms as f32).clamp(0.0, 1.0);
        *pb.progress.borrow_mut() = frac;
        if pb.wave.is_mapped() {
            pb.wave.queue_draw();
        }
        let remain = pb.duration_ms.saturating_sub(elapsed);
        let formatted = format_voice_duration(remain.max(1));
        if *last_dur_text.borrow() != formatted {
            pb.dur.set_text(&formatted);
            *last_dur_text.borrow_mut() = formatted;
        }
        glib::ControlFlow::Continue
    });
    if let Some(pb) = state.voice_playback.borrow_mut().as_mut() {
        pb.tick = Some(tick);
    }
}

pub(super) fn stop_voice_playback(state: &AppState) {
    let Some(mut pb) = state.voice_playback.borrow_mut().take() else {
        return;
    };
    if let Some(tick) = pb.tick.take() {
        tick.remove();
    }
    let _ = pb.child.kill();
    let mut child = pb.child;
    let _ = std::thread::Builder::new()
        .name("line-voice-reap".into())
        .spawn(move || {
            let _ = child.wait();
        });
    *pb.progress.borrow_mut() = 0.0;
    pb.play_btn.set_icon_name("media-playback-start-symbolic");
    pb.play_btn
        .set_tooltip_text(Some(&crate::i18n::t("play_voice")));
    pb.play_btn.remove_css_class("playing");
    pb.wave.remove_css_class("playing");
    pb.wave.queue_draw();
    pb.dur.set_text(&pb.total_label);
}

pub(super) fn build_file_card(msg: &MessageInfo) -> (gtk::Button, &'static str) {
    let file = FilePresentation::from_message(msg);
    let row = gtk::Button::builder()
        .css_classes(["flat", "line-file-card"])
        .tooltip_text(&file.name)
        .halign(gtk::Align::Fill)
        .build();
    let inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(10)
        .build();
    let icon = gtk::Image::from_icon_name(file.icon);
    icon.set_pixel_size(22);
    let label = gtk::Label::builder()
        .label(&file.name)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(28)
        .hexpand(true)
        .css_classes(["line-bubble-text"])
        .build();
    let chevron = gtk::Image::from_icon_name("go-next-symbolic");
    inner.append(&icon);
    let labels = gtk::Box::new(gtk::Orientation::Vertical, 3);
    let detail = gtk::Label::builder()
        .label(&file.detail)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    labels.append(&label);
    labels.append(&detail);
    inner.append(&labels);
    inner.append(&chevron);
    row.set_child(Some(&inner));
    (row, file.action)
}

pub(super) fn append_file_card(state: &AppState, bubble: &gtk::Box, msg: &MessageInfo) {
    let (row, action) = build_file_card(msg);
    let s = state.clone();
    let opened_msg = msg.clone();
    row.connect_clicked(move |_| {
        request_media_download(&s, &opened_msg, action);
    });
    bubble.append(&row);
    bubble.append(&file_actions::build_media_actions(state, msg));
}

pub(super) fn format_voice_duration(ms: u64) -> String {
    let secs = ((ms + 500) / 1000).max(1);
    let m = secs / 60;
    let s = secs % 60;
    format!("{m}:{s:02}")
}

pub(super) fn placeholder_peaks(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let t = i as f32 / n as f32;
            0.18 + 0.12 * ((t * std::f32::consts::PI * 4.0).sin()).abs()
        })
        .collect()
}

pub(super) fn draw_waveform(
    area: &gtk::DrawingArea,
    cr: &gtk::cairo::Context,
    width: f64,
    height: f64,
    peaks: &[f32],
    mine: bool,
    progress: Option<f32>,
) {
    if width <= 1.0 || height <= 1.0 || peaks.is_empty() {
        return;
    }
    // Named theme colors still require StyleContext::lookup_color (GTK < 4.10 path).
    #[allow(deprecated)]
    let accent = area
        .style_context()
        .lookup_color("accent_bg_color")
        .or_else(|| area.style_context().lookup_color("accent_color"));
    let muted = area.color();
    let (base_r, base_g, base_b) = if mine {
        match accent {
            Some(c) => (
                f64::from(c.red()),
                f64::from(c.green()),
                f64::from(c.blue()),
            ),
            None => (
                f64::from(muted.red()),
                f64::from(muted.green()),
                f64::from(muted.blue()),
            ),
        }
    } else {
        (
            f64::from(muted.red()),
            f64::from(muted.green()),
            f64::from(muted.blue()),
        )
    };
    let n = peaks.len() as f64;
    let gap = 2.0_f64.min((width / n) * 0.35).max(1.0);
    // Spread bars across the full width (do not cap bar width).
    let bar_w = ((width - gap * (n - 1.0)) / n).max(1.0);
    let mid = height * 0.5;
    let max_h = (height * 0.42).max(3.0);
    let prog = progress.unwrap_or(-1.0);
    for (i, p) in peaks.iter().enumerate() {
        let amp = (*p).clamp(0.08, 1.0) as f64;
        let h = max_h * amp;
        let x = i as f64 * (bar_w + gap);
        let t = (i as f32 + 0.5) / peaks.len() as f32;
        let played = prog >= 0.0 && t <= prog;
        let alpha = if played {
            1.0
        } else if prog >= 0.0 {
            0.35
        } else if mine {
            0.95
        } else {
            0.75
        };
        cr.set_source_rgba(base_r, base_g, base_b, alpha);
        cr.rectangle(x, mid - h, bar_w, h * 2.0);
        let _ = cr.fill();
    }
}

/// How many live spectrum bars fit the record-wave width (~3px bar + gap).
pub(super) fn spectrum_bar_count(width: f64) -> usize {
    let slot = 5.0_f64;
    ((width / slot).round() as usize).clamp(32, 160)
}

pub(super) fn extract_audio_peaks(path: &std::path::Path, bars: usize) -> Option<Vec<f32>> {
    if bars == 0 || !path.exists() {
        return None;
    }
    let out = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-i",
            path.to_str()?,
            "-ac",
            "1",
            "-ar",
            "8000",
            "-f",
            "s16le",
            "-",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.len() < 4 {
        return None;
    }
    let pcm = out.stdout;
    let n = pcm.len() / 2;
    if n == 0 {
        return None;
    }
    let mut peaks = vec![0.0f32; bars];
    for i in 0..n {
        let s = i16::from_le_bytes([pcm[i * 2], pcm[i * 2 + 1]]) as f32 / 32768.0;
        let bi = (i * bars) / n;
        if bi < bars {
            peaks[bi] = peaks[bi].max(s.abs());
        }
    }
    let max = peaks.iter().cloned().fold(0.05f32, f32::max);
    Some(
        peaks
            .into_iter()
            .map(|p| (p / max).clamp(0.08, 1.0))
            .collect(),
    )
}

pub(super) fn wav_tail_level(path: &std::path::Path) -> f32 {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return 0.08;
    };
    let Ok(meta) = file.metadata() else {
        return 0.08;
    };
    let len = meta.len() as usize;
    if len < 44 + 512 {
        return 0.08;
    }
    let bytes = (1024 * 2).min(len.saturating_sub(44));
    let start = (len - bytes) as u64;
    if file.seek(SeekFrom::Start(start)).is_err() {
        return 0.08;
    }
    let mut buf = vec![0u8; bytes];
    if file.read_exact(&mut buf).is_err() {
        return 0.08;
    }
    let samples = buf.len() / 2;
    if samples == 0 {
        return 0.08;
    }
    let mut sum = 0.0f64;
    for i in 0..samples {
        let s = i16::from_le_bytes([buf[i * 2], buf[i * 2 + 1]]) as f64 / 32768.0;
        sum += s * s;
    }
    let rms = (sum / samples as f64).sqrt() as f32;
    (rms * 4.5).clamp(0.08, 1.0)
}

pub(super) fn wire_record_wave(state: &AppState) {
    let levels = state.recording_levels.clone();
    state
        .record_wave
        .set_draw_func(move |area, cr, width, height| {
            draw_waveform(
                area,
                cr,
                width as f64,
                height as f64,
                &levels.borrow(),
                true,
                None,
            );
        });

    // Custom DrawingAreas do not auto-repaint when the color scheme flips.
    let root = state.window.clone().upcast::<gtk::Widget>();
    let record_wave = state.record_wave.clone();
    libadwaita::StyleManager::default().connect_dark_notify(move |_| {
        record_wave.queue_draw();
        queue_draw_voice_waves(&root);
    });
}

pub(super) fn queue_draw_voice_waves(widget: &gtk::Widget) {
    if let Ok(area) = widget.clone().downcast::<gtk::DrawingArea>()
        && (area.has_css_class("line-voice-wave") || area.has_css_class("line-record-wave"))
    {
        area.queue_draw();
    }
    let mut child = widget.first_child();
    while let Some(w) = child {
        queue_draw_voice_waves(&w);
        child = w.next_sibling();
    }
}

pub(super) fn attach_audio_to_slot(state: &AppState, message_id: &str, path: &str) {
    let Some(bubble) = state.media_slots.borrow().get(message_id).cloned() else {
        return;
    };
    let mut child = bubble.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if !widget.is::<gtk::Popover>() && !widget.has_css_class("line-reply-quote") {
            bubble.remove(&widget);
        }
    }
    let duration_ms = state
        .media_msgs
        .borrow()
        .get(message_id)
        .and_then(|m| m.duration_ms);
    let msg = MessageInfo {
        reactions: Vec::new(),
        id: message_id.to_string(),
        text: "Voice message".into(),
        from: String::new(),
        to: String::new(),
        mine: true,
        created_time: 0,
        content_type: "AUDIO".into(),
        image_path: None,
        audio_path: Some(path.to_string()),
        file_name: None,
        file_size: None,
        file_path: Some(path.to_string()),
        duration_ms,
        flex: None,
        history_cursor: None,
        album: None,
        reply: None,
        location: None,
        chat_event: None,
    };
    append_voice_card(state, &bubble, &msg, true);
}

pub(super) fn play_audio_file(path: &str, output_sink: &str) -> Result<(), String> {
    spawn_audio_player(path, output_sink, 1.0).map(|mut child| {
        // Detach: notifications / one-shot viewers don't track the process.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    })
}

pub(super) fn spawn_audio_player(
    path: &str,
    output_sink: &str,
    gain: f64,
) -> Result<std::process::Child, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() < 256 {
        return Err("file too small / corrupt".into());
    }
    let sink = if output_sink.is_empty() || output_sink == "default" {
        None
    } else {
        Some(output_sink.to_string())
    };
    let gain = gain.clamp(0.0, 2.5);
    let mpv_vol = (gain * 100.0).round().clamp(0.0, 250.0);

    let mut mpv = std::process::Command::new("mpv");
    mpv.args(["--no-video", "--really-quiet"]);
    mpv.arg(format!("--volume={mpv_vol}"));
    if let Some(ref s) = sink {
        mpv.arg(format!("--audio-device=pulse/{s}"));
    }
    mpv.arg(path);
    mpv.stdout(std::process::Stdio::null());
    mpv.stderr(std::process::Stdio::null());
    if let Ok(child) = mpv.spawn() {
        return Ok(child);
    }

    let mut ff = std::process::Command::new("ffplay");
    ff.args(["-nodisp", "-autoexit", "-loglevel", "quiet"]);
    if gain != 1.0 {
        ff.args(["-af", &format!("volume={gain}")]);
    }
    if let Some(ref s) = sink {
        ff.args(["-audiodevice", s]);
    }
    ff.arg(path);
    ff.stdout(std::process::Stdio::null());
    ff.stderr(std::process::Stdio::null());
    if let Ok(child) = ff.spawn() {
        return Ok(child);
    }

    if (gain - 1.0).abs() < 0.01 {
        let mut paplay = std::process::Command::new("paplay");
        if let Some(ref s) = sink {
            paplay.args(["--device", s]);
        }
        paplay.arg(path);
        paplay.stdout(std::process::Stdio::null());
        paplay.stderr(std::process::Stdio::null());
        if let Ok(child) = paplay.spawn() {
            return Ok(child);
        }
    }

    Err("no audio player (mpv/ffplay)".into())
}

pub(super) fn filter_chats(state: &AppState, query: &str) -> usize {
    let q = query.trim().to_lowercase();
    let chats = state.chats.borrow();
    let config = state.config.borrow();
    let mut visible_count = 0usize;
    let mut idx = 0;
    while let Some(row) = state.chat_list.row_at_index(idx) {
        let visible = chats
            .get(idx as usize)
            .is_some_and(|chat| chat_matches(&config, chat, &q));
        row.set_visible(visible);
        if visible {
            visible_count += 1;
        }
        idx += 1;
    }
    visible_count
}

pub(super) fn append_flex_card(
    state: &AppState,
    bubble: &gtk::Box,
    msg: &MessageInfo,
    flex: &crate::protocol::FlexInfo,
) {
    if let Some(contents) = &flex.contents {
        {
            let mut paths = state.flex_image_paths.borrow_mut();
            for (url, path) in &flex.images {
                if !url.is_empty() && !path.is_empty() && std::path::Path::new(path).exists() {
                    if paths.len() >= 1024 && !paths.contains_key(url) {
                        paths.clear();
                    }
                    paths.insert(url.clone(), path.clone());
                }
            }
        }
        let state_action = state.clone();
        let msg_id = msg.id.clone();
        let chat = state.current_chat.borrow().clone().unwrap_or_default();
        let state_img = state.clone();
        let flex_images = flex.images.clone();
        let on_image: super::flex::ImageAttach = std::rc::Rc::new(move |url, picture, max_px| {
            let existing = flex_images
                .get(url)
                .filter(|p| !p.is_empty() && std::path::Path::new(p).exists())
                .cloned()
                .or_else(|| {
                    state_img
                        .flex_image_paths
                        .borrow()
                        .get(url)
                        .filter(|p| !p.is_empty() && std::path::Path::new(p).exists())
                        .cloned()
                });
            if let Some(path) = existing {
                attach_texture_async(picture, path, max_px);
            } else {
                let mut slots = state_img.flex_image_slots.borrow_mut();
                let list = slots.entry(url.to_string()).or_default();
                list.retain(|(w, _)| w.upgrade().is_some());
                list.push((picture.downgrade(), max_px));
            }
        });
        if let Some(card) = super::flex::render(
            contents,
            std::rc::Rc::new(move |action| {
                handle_flex_action(&state_action, &chat, &msg_id, &action);
            }),
            on_image,
        ) {
            bubble.add_css_class("line-bubble-flex");
            bubble.append(&card);
            return;
        }
    }
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .css_classes(["line-flex-card"])
        .build();

    let title = if flex.alt_text.is_empty() {
        msg.text.clone()
    } else {
        flex.alt_text.clone()
    };
    if !title.is_empty() {
        card.append(
            &gtk::Label::builder()
                .label(&title)
                .xalign(0.0)
                .wrap(true)
                .max_width_chars(40)
                .css_classes(["line-flex-title"])
                .build(),
        );
    }
    for t in flex.texts.iter() {
        if *t == title {
            continue;
        }
        card.append(
            &gtk::Label::builder()
                .label(t)
                .xalign(0.0)
                .wrap(true)
                .max_width_chars(40)
                .css_classes(["dim-label"])
                .build(),
        );
    }

    for action in flex.actions.iter().take(12) {
        let btn = gtk::Button::builder()
            .label(&action.label)
            .hexpand(true)
            .css_classes(["line-flex-action"])
            .build();
        let state = state.clone();
        let action = action.clone();
        let msg_id = msg.id.clone();
        let chat = state.current_chat.borrow().clone().unwrap_or_default();
        btn.connect_clicked(move |_| {
            handle_flex_action(&state, &chat, &msg_id, &action);
        });
        card.append(&btn);
    }

    bubble.append(&card);
}

pub(super) fn handle_flex_action(
    state: &AppState,
    chat_mid: &str,
    message_id: &str,
    action: &FlexAction,
) {
    let kind = action.kind.to_ascii_lowercase();
    if (kind == "uri" || kind == "url")
        && let Some(uri) = action.uri.as_deref()
    {
        open_uri(uri);
        return;
    }
    if kind == "message" {
        let text = action.data.clone().unwrap_or_else(|| action.label.clone());
        if let Err(e) = state.sidecar.send_message(chat_mid, &text) {
            toast(
                state,
                &crate::i18n::tf("send_failed", &[("error", &e.to_string())]),
            );
        }
        return;
    }
    // postback / default
    let data = action.data.clone().unwrap_or_else(|| action.label.clone());
    match state
        .sidecar
        .send_postback(chat_mid, message_id, &data, action.uri.as_deref())
    {
        Ok(_) => toast(
            state,
            &crate::i18n::tf("action_sent", &[("label", &action.label)]),
        ),
        Err(e) => toast(
            state,
            &crate::i18n::tf("action_failed", &[("error", &e.to_string())]),
        ),
    }
}

pub(super) fn append_link_chips(_state: &AppState, bubble: &gtk::Box, text: &str) {
    for url in extract_urls(text).into_iter().take(4) {
        if youtube_id(&url).is_some() {
            let box_ = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .css_classes(["line-flex-card"])
                .build();
            box_.append(
                &gtk::Label::builder()
                    .label(crate::i18n::t("youtube_video"))
                    .xalign(0.0)
                    .css_classes(["line-flex-title"])
                    .build(),
            );
            let btn = gtk::LinkButton::builder()
                .label(crate::i18n::t("open_play_browser"))
                .uri(&url)
                .css_classes(["line-link-chip"])
                .build();
            box_.append(&btn);
            bubble.append(&box_);
            continue;
        }
        let btn = gtk::LinkButton::builder()
            .label(if url.len() > 48 {
                format!("{}…", &url[..45])
            } else {
                url.clone()
            })
            .uri(&url)
            .css_classes(["line-link-chip"])
            .build();
        bubble.append(&btn);
    }
}

pub(super) fn clear_messages(state: &AppState) {
    if state.current_chat.borrow().as_deref() != Some(state.history.borrow().chat_mid.as_str()) {
        history::reset(state, state.current_chat.borrow().as_deref().unwrap_or(""));
    }
    state.history.borrow_mut().status = None;
    state.reply_context.borrow_mut().clear();
    state.reply_thumbnails.borrow_mut().clear();
    stop_voice_playback(state);
    state.message_list.clear();
    state.sender_avatars.borrow_mut().clear_rows();
    state.media_slots.borrow_mut().clear();
    state.media_msgs.borrow_mut().clear();
    state.flex_image_slots.borrow_mut().clear();
    state.share_row_checks.borrow_mut().clear();
    state.chat_media.borrow_mut().clear();
    state.receipt_slots.borrow_mut().clear();
    state.msg_created.borrow_mut().clear();
    state.pending_rows.borrow_mut().clear();
    *state.last_msg_day.borrow_mut() = None;
    state.seen_msg_ids.borrow_mut().clear();
    *state.last_incoming_id.borrow_mut() = None;
    *state.last_message_id.borrow_mut() = None;
    state.media_queue.borrow_mut().clear();
    *state.media_pumping.borrow_mut() = false;
    *state.media_in_flight.borrow_mut() = 0;
    *state.new_sep_row.borrow_mut() = None;
    *state.pending_new_below.borrow_mut() = 0;
    state.jump_banner.set_reveal_child(false);
    // Keep media_ready_paths across rebuilds so late slots can still attach.
}

pub(super) fn message_tracks_media(msg: &MessageInfo) -> bool {
    let ct = msg.content_type.to_ascii_uppercase();
    matches!(
        ct.as_str(),
        "IMAGE" | "VIDEO" | "AUDIO" | "FILE" | "STICKER"
    ) || msg.image_path.is_some()
        || msg.audio_path.is_some()
        || msg.file_path.is_some()
        || msg.flex.is_some()
}

pub(super) fn set_side_state(state: &AppState, name: &str, empty_text: Option<&str>) {
    if let Some(text) = empty_text {
        state.side_empty.set_text(text);
    }
    if name == "loading" {
        state.side_spinner.set_spinning(true);
        state.side_spinner.set_visible(true);
    }
    state.side_stack.set_visible_child_name(name);
}

pub(super) fn set_msg_state(state: &AppState, name: &str, empty_text: Option<&str>) {
    if let Some(text) = empty_text {
        state.msg_empty.set_text(text);
    }
    if name != "list" {
        *state.scroll_pin_gen.borrow_mut() += 1;
        *state.scroll_pinning.borrow_mut() = false;
        state.message_scroll.set_opacity(1.0);
    }
    state.msg_stack.set_visible_child_name(name);
}

pub(super) fn format_chat_event(msg: &MessageInfo) -> String {
    if let Some(event) = msg.chat_event.as_deref() {
        let actor = event.actor_name.trim();
        let targets = event
            .target_names
            .iter()
            .map(|n| n.trim())
            .filter(|n| !n.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let new_name = event.new_name.trim();
        return match event.kind.as_str() {
            "member_joined" => {
                if actor.is_empty() {
                    crate::i18n::t("chat_event_joined_unknown")
                } else {
                    crate::i18n::tf("chat_event_joined", &[("name", actor)])
                }
            }
            "member_left" => {
                if actor.is_empty() {
                    crate::i18n::t("chat_event_left_unknown")
                } else {
                    crate::i18n::tf("chat_event_left", &[("name", actor)])
                }
            }
            "member_invited" => match (!actor.is_empty(), !targets.is_empty()) {
                (true, true) => crate::i18n::tf(
                    "chat_event_invited",
                    &[("actor", actor), ("targets", &targets)],
                ),
                (true, false) => {
                    crate::i18n::tf("chat_event_invited_members", &[("actor", actor)])
                }
                (false, true) => {
                    crate::i18n::tf("chat_event_invited_unknown", &[("targets", &targets)])
                }
                (false, false) => crate::i18n::t("chat_event_invited_generic"),
            },
            "announcement" => {
                if actor.is_empty() {
                    crate::i18n::t("chat_event_announcement_unknown")
                } else {
                    crate::i18n::tf("chat_event_announcement", &[("name", actor)])
                }
            }
            "album_renamed" => match (!actor.is_empty(), !new_name.is_empty()) {
                (true, true) => crate::i18n::tf(
                    "chat_event_album_renamed",
                    &[("name", actor), ("new", new_name)],
                ),
                (false, true) => {
                    crate::i18n::tf("chat_event_album_renamed_unknown", &[("new", new_name)])
                }
                _ => crate::i18n::t("chat_event_album_renamed_generic"),
            },
            _ => crate::i18n::t("chat_event_generic"),
        };
    }
    let text = msg.text.trim();
    if !text.is_empty() && text != "[CHATEVENT]" {
        text.to_string()
    } else {
        crate::i18n::t("chat_event_generic")
    }
}

pub(super) fn preview_body_ui(msg: &MessageInfo) -> String {
    let ct = msg.content_type.to_ascii_uppercase();
    match ct.as_str() {
        "CHATEVENT" => format_chat_event(msg),
        "IMAGE" => crate::i18n::t("preview_photo"),
        "VIDEO" => crate::i18n::t("preview_video"),
        "STICKER" => crate::i18n::t("preview_sticker"),
        "AUDIO" => crate::i18n::t("voice_message"),
        "FILE" => crate::i18n::t("preview_file"),
        "LOCATION" => crate::i18n::t("location"),
        "FLEX" => {
            let t = msg.text.trim();
            if t.is_empty() {
                crate::i18n::t("preview_flex")
            } else {
                t.to_string()
            }
        }
        _ => {
            let t = msg.text.trim();
            if t.is_empty() {
                if ct.is_empty() {
                    crate::i18n::t("preview_message")
                } else {
                    ct.to_ascii_lowercase()
                }
            } else if t.chars().count() > 64 {
                format!("{}…", t.chars().take(63).collect::<String>())
            } else {
                t.to_string()
            }
        }
    }
}

/// Rewrite cached English (or mismatched) preview prefixes into the active UI language.
pub(super) fn localize_preview(preview: &str) -> String {
    let mut s = preview.to_string();
    let pairs = [
        ("You: ", "you"),
        ("They: ", "they"),
        ("คุณ: ", "you"),
        ("เขา: ", "they"),
    ];
    for (prefix, key) in pairs {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = format!("{}: {}", crate::i18n::t(key), rest);
            break;
        }
    }
    // Localized media placeholders that may appear after the who-prefix.
    let replacements = [
        ("Photo", "preview_photo"),
        ("Video", "preview_video"),
        ("Sticker", "preview_sticker"),
        ("Voice message", "voice_message"),
        ("File", "preview_file"),
        ("Flex message", "preview_flex"),
        ("Message", "preview_message"),
        ("Tap to open", "tap_open"),
        ("Loading last message…", "loading_last"),
        ("Loading last message...", "loading_last"),
        ("No recent messages", "no_recent"),
        ("รูปภาพ", "preview_photo"),
        ("วิดีโอ", "preview_video"),
        ("สติกเกอร์", "preview_sticker"),
        ("ข้อความเสียง", "voice_message"),
        ("ไฟล์", "preview_file"),
        ("ข้อความ Flex", "preview_flex"),
        ("ข้อความ", "preview_message"),
        ("แตะเพื่อเปิด", "tap_open"),
        ("กำลังโหลดข้อความล่าสุด…", "loading_last"),
        ("ไม่มีข้อความล่าสุด", "no_recent"),
    ];
    if let Some((who, body)) = s.split_once(": ") {
        if body.eq_ignore_ascii_case("[CHATEVENT]") || body.eq_ignore_ascii_case("chatevent") {
            return crate::i18n::t("chat_event_generic");
        }
        let mut body = body.to_string();
        for (from, key) in replacements {
            if body == from {
                body = crate::i18n::t(key);
                break;
            }
        }
        return format!("{who}: {body}");
    }
    if s.eq_ignore_ascii_case("[CHATEVENT]") || s.eq_ignore_ascii_case("chatevent") {
        return crate::i18n::t("chat_event_generic");
    }
    for (from, key) in replacements {
        if s == from {
            return crate::i18n::t(key);
        }
    }
    s
}

pub(super) fn snap_adj_to_bottom(adj: &gtk::Adjustment) {
    let target = (adj.upper() - adj.page_size()).max(0.0);
    if (adj.value() - target).abs() > 0.5 {
        adj.set_value(target);
    }
}

pub(super) fn scroll_last_row_into_view(state: &AppState) {
    state.message_list.scroll_to_end();
    snap_adj_to_bottom(&state.message_scroll.vadjustment());
}

pub(super) fn scroll_messages_to_end(state: &AppState) {
    if !*state.stick_bottom.borrow() {
        state.message_scroll.set_opacity(1.0);
        return;
    }
    // Supersede any previous pin chain — overlapping clears were leaving stick=false
    // and stopping one message short of the latest.
    let pin_gen = {
        let mut g = state.scroll_pin_gen.borrow_mut();
        *g = g.saturating_add(1);
        *g
    };
    *state.scroll_pinning.borrow_mut() = true;
    state.message_list.queue_allocate();

    let state_c = state.clone();
    let chat_mid = state.current_chat.borrow().clone();
    let history_generation = state.history.borrow().generation;
    let settled_frames = std::cell::Cell::new(0u32);
    let last_upper = std::cell::Cell::new(-1.0_f64);
    let step = Rc::new(RefCell::new(None::<Rc<dyn Fn(u32)>>));
    let step_fn = {
        let step = step.clone();
        let state_c = state_c.clone();
        Rc::new(move |attempt: u32| {
            if *state_c.scroll_pin_gen.borrow() != pin_gen
                || *state_c.current_chat.borrow() != chat_mid
                || state_c.history.borrow().generation != history_generation
            {
                *step.borrow_mut() = None;
                return;
            }
            if !*state_c.stick_bottom.borrow() {
                *state_c.scroll_pinning.borrow_mut() = false;
                state_c.message_scroll.set_opacity(1.0);
                *step.borrow_mut() = None;
                return;
            }
            *state_c.scroll_pinning.borrow_mut() = true;
            scroll_last_row_into_view(&state_c);
            snap_adj_to_bottom(&state_c.message_scroll.vadjustment());

            let adj = state_c.message_scroll.vadjustment();
            let upper = adj.upper();
            let target = (upper - adj.page_size()).max(0.0);
            let at_bottom = adj.value() + 1.0 >= target;
            let rendering = state_c.history.borrow().rendering;
            if !rendering && at_bottom && upper > 0.0 && (upper - last_upper.get()).abs() <= 0.5 {
                settled_frames.set(settled_frames.get().saturating_add(1));
            } else {
                settled_frames.set(0);
                last_upper.set(upper);
            }

            if attempt >= 30 || (settled_frames.get() >= 3 && attempt >= 3) {
                *state_c.scroll_pinning.borrow_mut() = false;
                if *state_c.stick_bottom.borrow() {
                    *state_c.scroll_pinning.borrow_mut() = true;
                    scroll_last_row_into_view(&state_c);
                    snap_adj_to_bottom(&adj);
                    *state_c.scroll_pinning.borrow_mut() = false;
                }
                if !rendering {
                    state_c.message_scroll.set_opacity(1.0);
                }
                *step.borrow_mut() = None;
                return;
            }
            let step_next = step.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(16), move || {
                let func = step_next.borrow().clone();
                if let Some(f) = func {
                    f(attempt + 1);
                }
            });
        }) as Rc<dyn Fn(u32)>
    };
    *step.borrow_mut() = Some(step_fn.clone());
    step_fn(0);
}

pub(super) fn pin_messages_to_latest(state: &AppState) {
    *state.stick_bottom.borrow_mut() = true;
    scroll_messages_to_end(state);
}

pub(super) fn state_chat_open(state: &AppState) -> bool {
    state.current_chat.borrow().is_some()
        && state.msg_stack.visible_child_name().as_deref() == Some("list")
}

pub(super) fn ensure_new_message_separator(state: &AppState) {
    if state.new_sep_row.borrow().is_some() {
        return;
    }
    let sep_row = gtk::ListBoxRow::builder()
        .selectable(false)
        .activatable(false)
        .css_classes(["line-new-sep-row"])
        .build();
    let row_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .css_classes(["line-new-sep"])
        .build();
    let line = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .css_classes(["line-new-sep-line"])
        .build();
    line.set_height_request(1);
    let badge = gtk::Label::builder()
        .label(crate::i18n::t("new_messages_badge"))
        .css_classes(["line-new-sep-badge"])
        .valign(gtk::Align::Center)
        .build();
    row_box.append(&line);
    row_box.append(&badge);
    sep_row.set_child(Some(&row_box));
    state.message_list.append(&sep_row);
    *state.new_sep_row.borrow_mut() = Some(sep_row);
}

pub(super) fn dismiss_new_marker(state: &AppState) {
    if let Some(row) = state.new_sep_row.borrow_mut().take() {
        state.message_list.remove(&row);
    }
    *state.pending_new_below.borrow_mut() = 0;
    update_jump_banner(state);
}

pub(super) fn update_jump_banner(state: &AppState) {
    let n = *state.pending_new_below.borrow();
    let show = n > 0 && !*state.stick_bottom.borrow();
    if show {
        let label = if n == 1 {
            crate::i18n::t("jump_new_one")
        } else {
            crate::i18n::tf("jump_new_n", &[("n", &n.to_string())])
        };
        state.jump_banner_label.set_text(&label);
    }
    state.jump_banner.set_reveal_child(show);
}

pub(super) fn jump_to_latest(state: &AppState) {
    *state.pending_new_below.borrow_mut() = 0;
    update_jump_banner(state);
    pin_messages_to_latest(state);
    if let Some(mid) = state.current_chat.borrow().clone() {
        mark_chat_read(state, &mid);
        clear_unread_badge(state, &mid);
    }
}

#[cfg(test)]
mod album_refresh_tests {
    use super::*;
    #[test]
    fn refreshed_album_metadata_changes_the_message_list_fingerprint() {
        let old: MessageInfo =
            serde_json::from_value(serde_json::json!({"id":"42","contentType":"POSTNOTIFICATION"}))
                .unwrap();
        let new: MessageInfo = serde_json::from_value(serde_json::json!({"id":"42","contentType":"POSTNOTIFICATION","album":{"chatMid":"c11111111111111111111111111111111","albumId":"5333564955743123169","title":"Test album"}})).unwrap();
        assert_ne!(
            message_list_fingerprint(&[old]),
            message_list_fingerprint(&[new])
        );
    }
}

#[cfg(test)]
mod location_refresh_tests {
    use super::*;
    #[test]
    fn refreshed_location_metadata_changes_message_list_fingerprint() {
        let old: MessageInfo =
            serde_json::from_value(serde_json::json!({"id":"1","contentType":"LOCATION"})).unwrap();
        let mut new = old.clone();
        new.location = Some(Box::new(crate::protocol::LocationInfo {
            latitude: 0.0,
            longitude: -120.0,
            title: "Place".into(),
            address: "Address".into(),
        }));
        assert_ne!(
            message_list_fingerprint(&[old]),
            message_list_fingerprint(&[new.clone()])
        );
        let first = message_list_fingerprint(&[new.clone()]);
        new.id = "2".into();
        assert_ne!(first, message_list_fingerprint(&[new]));
    }
}

#[cfg(test)]
mod reaction_tests {
    use super::*;
    #[test]
    fn reaction_changes_refresh_the_message_list() {
        let old: MessageInfo = serde_json::from_value(serde_json::json!({"id":"42"})).unwrap();
        let new: MessageInfo = serde_json::from_value(
            serde_json::json!({"id":"42", "reactions":[{"from":"u1", "type":"LOVE"}]}),
        )
        .unwrap();
        assert_eq!(new.reactions[0].kind, 3);
        assert_ne!(
            message_list_fingerprint(&[old]),
            message_list_fingerprint(&[new])
        );
    }
}

#[cfg(test)]
mod flex_refresh_tests {
    use super::*;
    #[test]
    fn refreshed_flex_tree_updates_existing_cached_message() {
        let old: MessageInfo = serde_json::from_value(serde_json::json!({"id":"42", "contentType":"FLEX", "flex":{"altText":"Schedule","texts":["Schedule"]}})).unwrap();
        let mut new = old.clone();
        new.flex.as_mut().unwrap().contents = Some(
            serde_json::json!({"type":"bubble","body":{"type":"box","contents":[{"type":"text","text":"Schedule"}]}}),
        );
        assert_ne!(
            message_list_fingerprint(&[old]),
            message_list_fingerprint(&[new])
        );
    }
}

#[cfg(test)]
mod thai_time_tests {
    #[test]
    fn displays_bangkok_time_in_24_hour_format() {
        assert_eq!(super::format_msg_time(1_704_067_200), "07:00");
        assert_eq!(super::format_msg_time(1_704_110_400_000), "19:00");
    }
}

#[cfg(test)]
mod chat_event_tests {
    use super::*;

    #[test]
    fn formats_chat_events_and_localizes_stale_previews() {
        let joined: MessageInfo = serde_json::from_value(serde_json::json!({
            "id": "1",
            "contentType": "CHATEVENT",
            "chatEvent": {
                "kind": "member_joined",
                "locKey": "C_MJ",
                "actorMid": "u11111111111111111111111111111111",
                "actorName": "Alice"
            }
        }))
        .unwrap();
        assert_eq!(
            format_chat_event(&joined),
            crate::i18n::tf("chat_event_joined", &[("name", "Alice")])
        );
        assert_eq!(preview_body_ui(&joined), format_chat_event(&joined));

        let left_unknown: MessageInfo = serde_json::from_value(serde_json::json!({
            "id": "2",
            "contentType": "CHATEVENT",
            "chatEvent": {
                "kind": "member_left",
                "locKey": "C_ML",
                "actorMid": "u22222222222222222222222222222222",
                "actorName": ""
            }
        }))
        .unwrap();
        assert_eq!(
            format_chat_event(&left_unknown),
            crate::i18n::t("chat_event_left_unknown")
        );

        let invited: MessageInfo = serde_json::from_value(serde_json::json!({
            "id": "3",
            "contentType": "CHATEVENT",
            "chatEvent": {
                "kind": "member_invited",
                "locKey": "C_GI",
                "actorMid": "u11111111111111111111111111111111",
                "actorName": "Alice",
                "targetMids": ["u22222222222222222222222222222222"],
                "targetNames": ["Bob"]
            }
        }))
        .unwrap();
        assert_eq!(
            format_chat_event(&invited),
            crate::i18n::tf(
                "chat_event_invited",
                &[("actor", "Alice"), ("targets", "Bob")]
            )
        );

        let stale: MessageInfo = serde_json::from_value(serde_json::json!({
            "id": "1",
            "contentType": "CHATEVENT",
            "text": "[CHATEVENT]"
        }))
        .unwrap();
        let generic = crate::i18n::t("chat_event_generic");
        assert_eq!(format_chat_event(&stale), generic);
        assert_eq!(localize_preview("They: [CHATEVENT]"), generic);
        assert_eq!(localize_preview("เขา: [CHATEVENT]"), generic);
        assert_ne!(
            message_list_fingerprint(&[stale]),
            message_list_fingerprint(&[joined])
        );
    }
}
