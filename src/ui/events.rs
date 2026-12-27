use super::*;

pub(super) fn pump_events(state: AppState) {
    let rx = state.sidecar.events.clone();
    glib::spawn_future_local(async move {
        while let Ok((generation, ev)) = rx.recv().await {
            if !state.sidecar.is_current_generation(generation) {
                continue;
            }
            handle_event(&state, ev);
            // Drain a short burst so one flood cannot stall forever on await.
            for _ in 0..64 {
                match rx.try_recv() {
                    Ok((generation, ev)) => {
                        if state.sidecar.is_current_generation(generation) {
                            handle_event(&state, ev);
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    });
}

pub(super) fn handle_event(state: &AppState, ev: ProtocolEvent) {
    match ev {
        ProtocolEvent::Ready { has_auth } => {
            let restarting = *state.restarting.borrow();
            if restarting {
                *state.restarting.borrow_mut() = false;
            }
            if has_auth && !restarting {
                // Sidecar is already restoring; keep shell visible (no QR flash).
                show_shell_restoring(state);
            } else if restarting || !has_auth {
                let recovering = state.login.phase.get() == login::LoginPhase::Recovering;
                let previous_hint = state.login.hint.text();
                login::show_method_stage(&state.login);
                if recovering {
                    state.login.hint.set_text(&previous_hint);
                    state.login.retry_btn.set_visible(true);
                }
                state.stack.set_visible_child_name("login");
                if !recovering
                    && state.login.method.get() == login::LoginMethod::Qr
                    && let Ok(id) = state.sidecar.login_qr()
                {
                    login::set_phase(&state.login, login::LoginPhase::Busy);
                    state.pending.borrow_mut().insert(id, Pending::Login);
                }
            }
        }
        ProtocolEvent::Session {
            mid,
            display_name,
            status_message,
            picture_path,
            avatar_path,
            picture_url,
        } => {
            *state.recovery_attempts.borrow_mut() = 0;
            let result = serde_json::json!({
                "mid": mid,
                "displayName": display_name,
                "statusMessage": status_message,
                "picturePath": picture_path,
                "avatarPath": avatar_path,
                "pictureUrl": picture_url,
            });
            on_logged_in(state, &result);
        }
        ProtocolEvent::SessionReconnecting {
            attempt,
            retry_in_ms,
            error,
        } => {
            restore_attachment_requests(state);
            locations::fail_pending_locations(state);
            message_share::fail_pending_shares(state);
            notes::fail_pending_notes(state);
            *state.session_ready.borrow_mut() = false;
            hide_upload_progress(state);
            tracing::warn!(attempt, retry_in_ms, %error, "session restore retrying");
            if saved_auth_exists(&state.data_dir) {
                state.stack.set_visible_child_name("shell");
            }
            state.side_spinner.set_spinning(true);
            state.side_spinner.set_visible(true);
            state.status.set_text(&crate::i18n::tf(
                "session_reconnecting",
                &[("attempt", &attempt.to_string())],
            ));
            if attempt == 2 {
                let notice = libadwaita::Toast::new(&crate::i18n::t("session_reconnect_notice"));
                notice.set_button_label(Some(&crate::i18n::t("retry")));
                notice.set_action_name(Some("app.retry-protocol"));
                state.toast_overlay.add_toast(notice);
            }
            sync_discord_rpc(state);
        }
        ProtocolEvent::SessionFailed { error, reason } => {
            restore_attachment_requests(state);
            locations::fail_pending_locations(state);
            message_share::fail_pending_shares(state);
            notes::fail_pending_notes(state);
            state.pending.borrow_mut().clear();
            *state.session_ready.borrow_mut() = false;
            hide_upload_progress(state);
            if should_preserve_shell_on_session_failure(reason, saved_auth_exists(&state.data_dir))
            {
                tracing::warn!(%error, "session restore paused; keeping saved auth");
                state.stack.set_visible_child_name("shell");
                state.side_spinner.set_spinning(false);
                state.side_spinner.set_visible(false);
                let offline_msg = crate::i18n::t("session_offline");
                state.status.set_text(&offline_msg);
                let notice = libadwaita::Toast::new(&offline_msg);
                notice.set_button_label(Some(&crate::i18n::t("retry")));
                notice.set_action_name(Some("app.retry-protocol"));
                notice.set_timeout(0);
                state.toast_overlay.add_toast(notice);
                sync_discord_rpc(state);
            } else {
                let msg = if error.contains("relogin_android_required") {
                    crate::i18n::t("relogin_android_required")
                } else if error.contains("NOT_AUTHORIZED_DEVICE")
                    || error.contains("NOT_AUTHORIZED_SESSION")
                    || error.contains("NOT_AVAILABLE_SESSION")
                    || error.contains("NOT_AUTHENTICATED")
                    || error.contains("V3_TOKEN_CLIENT_LOGGED_OUT")
                    || error.contains("LOGGED_OUT")
                {
                    crate::i18n::t("logged_out_hint")
                } else {
                    error.clone()
                };
                show_login(state, &msg);
                state.login.retry_btn.set_visible(true);
                *state.discord_session_start.borrow_mut() = None;
                sync_discord_rpc(state);
                toast(state, &msg);
            }
        }
        ProtocolEvent::Qr { url } => {
            if state.login.method.get() != login::LoginMethod::Qr {
                return;
            }
            show_login(state, &crate::i18n::t("login_qr_hint"));
            login::show_qr_stage(&state.login);
            login::set_phase(&state.login, login::LoginPhase::Busy);
            if let Err(e) = login::set_qr(&state.login.qr_picture, &url) {
                state.login.hint.set_text(&format!("QR URL: {url}\n({e})"));
            }
        }
        ProtocolEvent::Pin { pin } => {
            show_login(state, &crate::i18n::t("login_pin_waiting"));
            login::show_pin_stage(&state.login, &pin);
        }
        ProtocolEvent::Listening => {
            state.status.set_text(&crate::i18n::t("live"));
            sync_discord_rpc(state);
        }
        ProtocolEvent::CallIncoming {
            call_id,
            from,
            kind,
        } => {
            tracing::info!(%call_id, %from, %kind, "incoming call");
            if !calls_experimental_enabled(state) {
                // Locked: ignore ringing UI (still experimental).
                let _ = state.sidecar.call_decline();
                return;
            }
            let name = peer_display_name(state, &from);
            *state.pending_call_peer.borrow_mut() = None;
            *state.pending_call_kind.borrow_mut() = "AUDIO".into();
            *state.incoming_call_from.borrow_mut() = Some(from.clone());
            *state.incoming_call_kind.borrow_mut() = kind.clone();
            let incoming_msg = crate::i18n::tf(
                if kind == "VIDEO" {
                    "call_video_incoming"
                } else {
                    "call_incoming"
                },
                &[("name", &name)],
            );
            ensure_call_window(state, &name, &kind, CallMode::Incoming(&incoming_msg));
            notify_call_incoming(state, &name, &kind);
        }
        ProtocolEvent::CallCanceled {
            call_id,
            from,
            reason,
        } => {
            tracing::info!(%call_id, %from, %reason, "call canceled");
            let name = peer_display_name(state, &from);
            toast(state, &crate::i18n::tf("call_canceled", &[("name", &name)]));
            let was_incoming = state.incoming_call_from.borrow().as_deref() == Some(from.as_str());
            let was_active = state.active_call_peer.borrow().as_deref() == Some(from.as_str());
            if was_incoming {
                *state.incoming_call_from.borrow_mut() = None;
                *state.incoming_call_kind.borrow_mut() = "AUDIO".into();
            }
            if was_incoming || was_active {
                close_active_call_ui(state);
            }
        }
        ProtocolEvent::CallState {
            call_id,
            peer,
            kind,
            state: call_state,
            error,
        } => {
            tracing::debug!(%call_id, %peer, %kind, state = %call_state, ?error, "call state changed");
            handle_call_state(state, &peer, &kind, &call_state, error.as_deref());
        }
        ProtocolEvent::CallVideoFrame {
            side,
            jpeg_b64,
            cleared,
        } => {
            handle_call_video_frame(state, &side, jpeg_b64.as_deref(), cleared);
        }
        ProtocolEvent::Message(msg) => {
            let peer = msg.chat_mid().to_owned();
            let mut preview = if msg.content_type.eq_ignore_ascii_case("CHATEVENT") {
                preview_body_ui(&msg)
            } else {
                format!(
                    "{}: {}",
                    if msg.mine {
                        crate::i18n::t("you")
                    } else {
                        crate::i18n::t("they")
                    },
                    preview_body_ui(&msg)
                )
            };
            preview = localize_preview(&preview);

            // New friend / first message: create the sidebar row immediately.
            ensure_chat_visible(
                state,
                &ChatInfo {
                    mid: peer.clone(),
                    name: peer_display_name(state, &peer),
                    kind: if peer.starts_with(['c', 'r']) {
                        "group".into()
                    } else {
                        "dm".into()
                    },
                    avatar_path: None,
                    last_activity: msg.created_time,
                    unread: 0,
                    preview: preview.clone(),
                    muted: false,
                },
            );

            if let Some(label) = state.chat_previews.borrow().get(&peer) {
                label.set_text(&preview);
            }
            if let Some(chat) = state.chats.borrow_mut().iter_mut().find(|c| c.mid == peer) {
                chat.preview = preview.clone();
                if msg.created_time > chat.last_activity {
                    chat.last_activity = msg.created_time;
                }
            }
            promote_chat_to_top(state, &peer);

            let current = state.current_chat.borrow().clone();
            let viewing = current.as_deref() == Some(peer.as_str());
            let window_focused = state.window.is_active();
            if viewing {
                if state.msg_stack.visible_child_name().as_deref() != Some("list") {
                    set_msg_state(state, "list", None);
                }
                // Capture before append — layout growth can briefly look "scrolled up".
                let was_stuck = *state.stick_bottom.borrow();
                // "New" marker only when the user is scrolled up (LINE-like).
                if !msg.mine && !was_stuck {
                    ensure_new_message_separator(state);
                }
                append_message(state, &msg, true);
                if msg.mine {
                    if was_stuck {
                        pin_messages_to_latest(state);
                    }
                    mark_chat_read(state, &peer);
                    clear_unread_badge(state, &peer);
                } else if was_stuck {
                    pin_messages_to_latest(state);
                    // Only suppress alerts when this chat is open AND focused.
                    if window_focused {
                        mark_chat_read(state, &peer);
                        clear_unread_badge(state, &peer);
                    } else {
                        bump_unread(state, &peer);
                        notify_incoming(state, &msg, &peer);
                    }
                } else {
                    let n = state.pending_new_below.borrow().saturating_add(1);
                    *state.pending_new_below.borrow_mut() = n;
                    update_jump_banner(state);
                    bump_unread(state, &peer);
                    notify_incoming(state, &msg, &peer);
                }
            } else if msg.mine {
                clear_unread_badge(state, &peer);
            } else {
                bump_unread(state, &peer);
                notify_incoming(state, &msg, &peer);
            }
        }
        ProtocolEvent::ChatUpsert { chat } => {
            let mut chat = chat;
            if !chat.preview.is_empty() {
                chat.preview = localize_preview(&chat.preview);
            }
            upsert_chat_row(state, chat);
        }
        ProtocolEvent::ReactionChanged => {
            if let Some(chat_mid) = state.current_chat.borrow().clone()
                && let Ok(id) = state.sidecar.refresh_messages(&chat_mid, 40)
            {
                state
                    .pending
                    .borrow_mut()
                    .insert(id, Pending::RefreshReactions { chat_mid });
            }
        }
        ProtocolEvent::ReadReceipt {
            chat_mid,
            message_id,
        } => {
            apply_peer_read(state, &chat_mid, &message_id);
        }
        ProtocolEvent::ChatRead {
            chat_mid,
            message_id,
        } => {
            if !chat_mid.is_empty() {
                if is_real_message_id(&message_id) {
                    let mut marked = state.last_marked_read.borrow_mut();
                    let entry = marked.entry(chat_mid.clone()).or_default();
                    if entry.is_empty() || msg_id_le(entry, &message_id) {
                        *entry = message_id;
                    }
                }
                clear_unread_badge(state, &chat_mid);
            }
        }
        ProtocolEvent::Chats { chats, cached } => {
            apply_chats(state, chats, cached);
        }
        ProtocolEvent::Messages { chat_mid, messages } => {
            if state.current_chat.borrow().as_deref() == Some(chat_mid.as_str()) {
                if !*state.stick_bottom.borrow() && state.message_scroll.opacity() != 0.0 {
                    apply_messages_preserving_scroll(state, messages);
                } else {
                    apply_messages(state, messages);
                }
            }
        }
        ProtocolEvent::AvatarReady { mid, avatar_path } => {
            state.sender_avatars.borrow_mut().ready(&mid, &avatar_path);
            if state.self_mid.borrow().as_deref() == Some(mid.as_str()) {
                *state.self_avatar_path.borrow_mut() = Some(avatar_path.clone());
                if std::path::Path::new(&avatar_path).exists() {
                    attach_texture_async(state.profile_avatar.clone(), avatar_path.clone(), 64);
                }
                sync_discord_rpc(state);
            }
            if let Some(img) = state.chat_avatars.borrow().get(&mid).cloned()
                && std::path::Path::new(&avatar_path).exists()
            {
                attach_texture_async(img, avatar_path.clone(), 72);
            }
            if let Some(ui) = state.friends_ui.borrow().as_ref() {
                if let Some(img) = ui.avatars.borrow().get(&mid).cloned()
                    && std::path::Path::new(&avatar_path).exists()
                {
                    attach_texture_async(img, avatar_path.clone(), 80);
                }
                if let Some(f) = ui.friends.borrow_mut().iter_mut().find(|c| c.mid == mid) {
                    f.avatar_path = Some(avatar_path.clone());
                }
            }
            if let Some(chat) = state.chats.borrow_mut().iter_mut().find(|c| c.mid == mid) {
                chat.avatar_path = Some(avatar_path);
            }
        }
        ProtocolEvent::FriendsUpdated { friends } => {
            if let Some(ui) = state.friends_ui.borrow().as_ref() {
                friends::apply_friends(ui, friends);
            }
        }
        ProtocolEvent::ChatPreview {
            mid,
            preview,
            last_activity,
        } => {
            let preview = localize_preview(&preview);
            if let Some(label) = state.chat_previews.borrow().get(&mid) {
                label.set_text(&preview);
            }
            if let Some(chat) = state.chats.borrow_mut().iter_mut().find(|c| c.mid == mid) {
                chat.preview = preview;
                if last_activity > chat.last_activity {
                    chat.last_activity = last_activity;
                }
            }
        }
        ProtocolEvent::ChatMute { mid, muted } => {
            if let Some(chat) = state.chats.borrow_mut().iter_mut().find(|c| c.mid == mid) {
                chat.muted = muted;
            }
            if state.current_chat.borrow().as_deref() == Some(mid.as_str()) {
                update_mute_btn(state, effective_chat_mute(state, &mid));
            }
            refresh_chat_row_status(state, &mid);
            toast(
                state,
                &if effective_chat_mute(state, &mid) {
                    crate::i18n::t("chat_muted")
                } else {
                    crate::i18n::t("chat_unmuted")
                },
            );
        }
        ProtocolEvent::MediaReady {
            chat_mid,
            message_id,
            image_path,
            audio_path,
            file_path,
        } => {
            // Always remember hydrated paths so list rebuilds / late bubbles can attach.
            if !image_path.is_empty() && std::path::Path::new(&image_path).exists() {
                state
                    .media_ready_paths
                    .borrow_mut()
                    .insert(message_id.clone(), image_path.clone());
                refresh_notification_media(state, &message_id, &image_path);
            }

            if state.current_chat.borrow().as_deref() != Some(chat_mid.as_str()) {
                return;
            }
            if let Some(meta) = state.media_msgs.borrow_mut().get_mut(&message_id) {
                if !image_path.is_empty() {
                    meta.image_path = Some(image_path.clone());
                }
                if let Some(ap) = audio_path.as_ref() {
                    meta.audio_path = Some(ap.clone());
                }
                if let Some(fp) = file_path.as_ref() {
                    meta.file_path = Some(fp.clone());
                }
            }
            let original = state.media_msgs.borrow().get(&message_id).cloned();
            if let Some(original) = original {
                super::replies::update_reply_thumbnail(state, &original);
            }
            if let Some(path) = audio_path {
                if std::path::Path::new(&path).exists() {
                    attach_audio_to_slot(state, &message_id, &path);
                }
                return;
            }
            if image_path.is_empty() || !std::path::Path::new(&image_path).exists() {
                mark_media_failed(state, &message_id);
                return;
            }
            state
                .media_queue
                .borrow_mut()
                .push_back((message_id, image_path));
            pump_media_queue(state);
        }
        ProtocolEvent::MediaFailed {
            chat_mid,
            message_id,
        } => {
            if state.current_chat.borrow().as_deref() != Some(chat_mid.as_str()) {
                return;
            }
            // A later/parallel hydrate may already have the bytes on disk.
            if let Some(path) = state.media_ready_paths.borrow().get(&message_id).cloned()
                && std::path::Path::new(&path).exists()
            {
                state.media_queue.borrow_mut().push_back((message_id, path));
                pump_media_queue(state);
                return;
            }
            mark_media_failed(state, &message_id);
        }
        ProtocolEvent::FlexImageReady { url, path } => {
            if url.is_empty() || path.is_empty() || !std::path::Path::new(&path).exists() {
                return;
            }
            {
                let mut paths = state.flex_image_paths.borrow_mut();
                if paths.len() >= 1024 && !paths.contains_key(&url) {
                    paths.clear();
                }
                paths.insert(url.clone(), path.clone());
            }
            let slots = state.flex_image_slots.borrow_mut().remove(&url);
            for (weak, max_px) in slots.unwrap_or_default() {
                if let Some(picture) = weak.upgrade() {
                    attach_texture_async(picture, path.clone(), max_px);
                }
            }
        }
        ProtocolEvent::Progress {
            scope,
            chat_mid,
            state: prog,
            error,
        } => {
            match scope.as_str() {
                "chats" => match prog.as_str() {
                    "loading" => {
                        state.side_spinner.set_spinning(true);
                        state.side_spinner.set_visible(true);
                        if state.chats.borrow().is_empty() {
                            set_side_state(state, "loading", None);
                        }
                        state.status.set_text(&crate::i18n::t("refreshing_chats"));
                    }
                    "ready" => {
                        state.side_spinner.set_spinning(false);
                        state.side_spinner.set_visible(false);
                        if !state.chats.borrow().is_empty() {
                            set_side_state(state, "list", None);
                        }
                    }
                    "empty" => {
                        state.side_spinner.set_spinning(false);
                        state.side_spinner.set_visible(false);
                        set_side_state(state, "empty", Some(&crate::i18n::t("no_chats")));
                        state.status.set_text(&crate::i18n::t("status_no_chats"));
                    }
                    "error" => {
                        state.side_spinner.set_spinning(false);
                        state.side_spinner.set_visible(false);
                        let msg = error.unwrap_or_else(|| "Failed to load chats".into());
                        set_side_state(state, "empty", Some(&msg));
                        toast(state, &msg);
                    }
                    _ => {}
                },
                "messages" => {
                    let current = state.current_chat.borrow().clone();
                    if chat_mid.as_deref() != current.as_deref() {
                        return;
                    }
                    match prog.as_str() {
                        "loading" if !state.history.borrow().rendering => {
                            if state.message_list.first_child().is_none() {
                                set_msg_state(state, "loading", None);
                            } else {
                                state.chat_subtitle.set_text(&crate::i18n::t("refreshing"));
                            }
                        }
                        "ready" if state.message_list.first_child().is_some() => {
                            set_msg_state(state, "list", None);
                        }
                        // Don't clobber a thread that already has rows (e.g. optimistic send).
                        "empty" if state.message_list.first_child().is_none() => {
                            set_msg_state(state, "empty", Some(&crate::i18n::t("no_messages")));
                            state.chat_subtitle.set_text(&crate::i18n::t("empty"));
                        }
                        "error" => {
                            let msg = error.unwrap_or_else(|| "Failed to load messages".into());
                            set_msg_state(state, "empty", Some(&msg));
                            toast(state, &msg);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        ProtocolEvent::UploadProgress {
            chat_mid,
            progress,
            label,
            done,
        } => {
            if state.current_chat.borrow().as_deref() != Some(chat_mid.as_str()) {
                return;
            }
            if done {
                if progress >= 1.0 {
                    state.upload_bar.set_fraction(1.0);
                    let text = if label.is_empty() {
                        crate::i18n::t("media_upload_sent")
                    } else {
                        label
                    };
                    state.upload_label.set_text(&text);
                    let s = state.clone();
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(450),
                        move || {
                            hide_upload_progress(&s);
                        },
                    );
                } else {
                    hide_upload_progress(state);
                }
                return;
            }
            show_upload_progress(state, progress, &label);
        }
        ProtocolEvent::Response {
            id,
            ok,
            result,
            error,
        } => {
            settle_attachment(state, id, ok);
            let pending = state.pending.borrow_mut().remove(&id);
            if pending.is_none() {
                return;
            }
            if !ok {
                if matches!(pending, Some(Pending::RefreshReactions { .. })) {
                    return;
                }
                match pending.as_ref() {
                    Some(Pending::AlbumPage(ui)) => {
                        albums::page_failed(
                            state,
                            ui,
                            error.as_deref().unwrap_or("Album unavailable"),
                        );
                        return;
                    }
                    Some(Pending::AlbumPhoto {
                        ui,
                        photo,
                        picture,
                        button,
                    }) => {
                        albums::photo_failed(
                            state,
                            ui,
                            photo,
                            picture,
                            button,
                            error.as_deref().unwrap_or("Photo unavailable"),
                        );
                        return;
                    }
                    Some(Pending::ChatMediaDownload { viewer, message_id }) => {
                        chat_media_viewer::finish_chat_media_download(
                            state,
                            id,
                            viewer,
                            message_id,
                            Err(error.unwrap_or_else(|| crate::i18n::t("media_download_failed"))),
                        );
                        return;
                    }
                    Some(Pending::NoteList {
                        session,
                        chat_mid,
                        request_gen,
                        append,
                    }) => {
                        notes::list_failed(
                            session,
                            chat_mid,
                            *request_gen,
                            *append,
                            error.as_deref().unwrap_or("request failed"),
                        );
                        return;
                    }
                    Some(Pending::NoteGet {
                        session,
                        chat_mid,
                        note_id,
                        request_gen,
                    }) => {
                        notes::detail_failed(
                            session,
                            chat_mid,
                            note_id,
                            *request_gen,
                            error.as_deref().unwrap_or("request failed"),
                        );
                        return;
                    }
                    Some(Pending::NoteCreate {
                        session,
                        chat_mid,
                        write_gen,
                    }) => {
                        notes::editor_write_failed(
                            session,
                            chat_mid,
                            *write_gen,
                            error.as_deref().unwrap_or("request failed"),
                        );
                        return;
                    }
                    Some(Pending::NoteUpdate {
                        session,
                        chat_mid,
                        write_gen,
                        ..
                    }) => {
                        notes::editor_write_failed(
                            session,
                            chat_mid,
                            *write_gen,
                            error.as_deref().unwrap_or("request failed"),
                        );
                        return;
                    }
                    Some(Pending::NoteDelete {
                        session,
                        chat_mid,
                        note_id,
                        write_gen,
                    }) => {
                        notes::delete_failed(
                            session,
                            chat_mid,
                            note_id,
                            *write_gen,
                            error.as_deref().unwrap_or("request failed"),
                        );
                        return;
                    }
                    Some(Pending::NoteComments {
                        session,
                        chat_mid,
                        note_id,
                        request_gen,
                        append,
                    }) => {
                        notes::comments_failed(
                            session,
                            chat_mid,
                            note_id,
                            *request_gen,
                            *append,
                            error.as_deref().unwrap_or("request failed"),
                        );
                        return;
                    }
                    Some(Pending::NoteCommentCreate {
                        session,
                        chat_mid,
                        note_id,
                        write_gen,
                    }) => {
                        notes::comment_create_failed(
                            session,
                            chat_mid,
                            note_id,
                            *write_gen,
                            error.as_deref().unwrap_or("request failed"),
                        );
                        return;
                    }
                    _ => {}
                }
                if matches!(pending, Some(Pending::Login)) && *state.restarting.borrow() {
                    return;
                }
                if matches!(pending, Some(Pending::Login)) {
                    show_login(
                        state,
                        &crate::i18n::t(error.as_deref().unwrap_or("email_login_failed")),
                    );
                    state.login.retry_btn.set_visible(true);
                    *state.restarting.borrow_mut() = true;
                    login::set_phase(&state.login, login::LoginPhase::Recovering);
                    invalidate_attachment_session(state);
                    if state.sidecar.restart().is_err() {
                        *state.restarting.borrow_mut() = false;
                        login::set_phase(&state.login, login::LoginPhase::Idle);
                    }
                    return;
                }
                if matches!(pending, Some(Pending::ListChats)) {
                    set_side_state(
                        state,
                        "empty",
                        Some(error.as_deref().unwrap_or("Failed to load chats")),
                    );
                }
                if let Some(Pending::FetchOlder { chat_mid }) = pending.as_ref() {
                    history::failed(state, id, chat_mid);
                }
                if matches!(pending, Some(Pending::FetchMessages { .. })) {
                    set_msg_state(
                        state,
                        "empty",
                        Some(error.as_deref().unwrap_or("Failed to load messages")),
                    );
                }
                if matches!(pending, Some(Pending::ListFriends))
                    && let Some(ui) = state.friends_ui.borrow().as_ref()
                {
                    ui.stack.set_visible_child_name("empty");
                    ui.empty.set_text(
                        error
                            .as_deref()
                            .unwrap_or(&crate::i18n::t("friends_load_failed")),
                    );
                }
                if let Some(Pending::Send {
                    placeholder_id,
                    chat_mid,
                    retry,
                }) = pending.as_ref()
                {
                    if state.current_chat.borrow().as_deref() == Some(chat_mid.as_str())
                        && composer_text(&state.composer).is_empty()
                        && state.reply_target.borrow().is_none()
                        && let Some((text, reply)) = retry
                    {
                        set_composer_text(&state.composer, text);
                        set_reply(state, reply.clone());
                    }
                    hide_upload_progress(state);
                    remove_pending_placeholder(state, placeholder_id);
                }
                if let Some(Pending::LocationSend { ui, .. }) = pending.as_ref() {
                    ui.failed(error.as_deref().unwrap_or("request failed"));
                }
                if let Some(Pending::SharePrepareMedia { batch_id, .. }) = pending.as_ref() {
                    message_share::on_media_prepare_failed(state, *batch_id, error.as_deref());
                    return;
                }
                if matches!(pending, Some(Pending::RenameFriend { .. })) {
                    toast(
                        state,
                        &crate::i18n::tf(
                            "friend_rename_failed",
                            &[("error", error.as_deref().unwrap_or("request failed"))],
                        ),
                    );
                    return;
                }
                if let Some(Pending::ShareSend { batch_id, .. }) = pending.as_ref() {
                    message_share::on_item_send_failed(state, *batch_id, error.as_deref());
                    return;
                }
                let err = error.as_deref().unwrap_or("request failed");
                if err.contains("sticker_not_owned") || err.contains("USER_NOT_STICKER_OWNER") {
                    toast(state, &crate::i18n::t("sticker_not_owned"));
                } else {
                    toast(state, err);
                }
                return;
            }
            match pending {
                Some(Pending::AlbumPage(ui)) => albums::page_ready(state, &ui, result),
                Some(Pending::AlbumPhoto {
                    ui,
                    photo,
                    picture,
                    button,
                }) => albums::photo_ready(state, &ui, &photo, &picture, &button, &result),
                Some(Pending::Login) => on_logged_in(state, &result),
                Some(Pending::ListChats) => {
                    let chats: Vec<ChatInfo> = result
                        .get("chats")
                        .cloned()
                        .and_then(|v| serde_json::from_value(v).ok())
                        .unwrap_or_default();
                    let cached = result
                        .get("cached")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    apply_chats(state, chats, cached);
                }
                Some(Pending::ListFriends) => {
                    let friends: Vec<ChatInfo> = result
                        .get("friends")
                        .cloned()
                        .and_then(|v| serde_json::from_value(v).ok())
                        .unwrap_or_default();
                    if let Some(ui) = state.friends_ui.borrow().as_ref() {
                        friends::apply_friends(ui, friends);
                    }
                }
                Some(Pending::RenameFriend { mid, name }) => {
                    let resolved = result
                        .get("name")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(if name.is_empty() { &mid } else { &name });
                    if let Some(ui) = state.friends_ui.borrow().as_ref() {
                        friends::update_friend_name(ui, &mid, resolved);
                    }
                    let existing_pos = {
                        let mut chats = state.chats.borrow_mut();
                        if let Some(pos) = chats.iter().position(|c| c.mid == mid) {
                            chats[pos].name = resolved.to_string();
                            Some(pos)
                        } else {
                            None
                        }
                    };
                    if let Some(pos) = existing_pos
                        && let Some(row) = state.chat_list.row_at_index(pos as i32)
                    {
                        update_chat_row_name(&row, resolved);
                    }
                    if state.current_chat.borrow().as_deref() == Some(mid.as_str()) {
                        state.chat_title.set_text(resolved);
                    }
                    toast(
                        state,
                        &crate::i18n::tf("friend_renamed", &[("name", resolved)]),
                    );
                }
                Some(Pending::FetchMessages { chat_mid })
                    if state.current_chat.borrow().as_deref() == Some(chat_mid.as_str()) =>
                {
                    let messages: Vec<MessageInfo> = result
                        .get("messages")
                        .cloned()
                        .and_then(|v| serde_json::from_value(v).ok())
                        .unwrap_or_default();
                    for message in &messages {
                        history::observe(state, message);
                    }
                    if !state.history.borrow().rendering {
                        history::update_status(state);
                    }
                    if !same_message_list(state, &chat_mid, &messages) {
                        if !*state.stick_bottom.borrow() && state.message_scroll.opacity() != 0.0 {
                            apply_messages_preserving_scroll(state, messages);
                        } else {
                            apply_messages(state, messages);
                        }
                    } else {
                        hydrate_flex_images_from_messages(state, &messages);
                        mark_chat_read(state, &chat_mid);
                        clear_unread_badge(state, &chat_mid);
                        *state.opening_unread.borrow_mut() = None;
                    }
                }
                Some(Pending::FetchOlder { chat_mid }) => {
                    history::received(state, id, &chat_mid, &result);
                }
                Some(Pending::RefreshReactions { chat_mid }) => {
                    if state.current_chat.borrow().as_deref() == Some(chat_mid.as_str()) {
                        let messages: Vec<MessageInfo> = result
                            .get("messages")
                            .cloned()
                            .and_then(|v| serde_json::from_value(v).ok())
                            .unwrap_or_default();
                        if !same_message_list(state, &chat_mid, &messages) {
                            apply_messages_preserving_scroll(state, messages);
                        } else {
                            hydrate_flex_images_from_messages(state, &messages);
                        }
                    }
                }
                Some(Pending::React { chat_mid }) => {
                    if state.current_chat.borrow().as_deref() == Some(chat_mid.as_str())
                        && let Ok(id) = state.sidecar.refresh_messages(&chat_mid, 40)
                    {
                        state
                            .pending
                            .borrow_mut()
                            .insert(id, Pending::RefreshReactions { chat_mid });
                    }
                }
                Some(Pending::Send {
                    placeholder_id,
                    chat_mid,
                    ..
                }) => {
                    remove_pending_placeholder(state, &placeholder_id);
                    if state.current_chat.borrow().as_deref() != Some(chat_mid.as_str()) {
                        return;
                    }
                    if let Ok(msg) = serde_json::from_value::<MessageInfo>(
                        result.get("message").cloned().unwrap_or_default(),
                    ) {
                        if state.msg_stack.visible_child_name().as_deref() != Some("list") {
                            set_msg_state(state, "list", None);
                        }
                        append_message(state, &msg, true);
                        pin_messages_to_latest(state);
                        mark_chat_read(state, &chat_mid);
                        clear_unread_badge(state, &chat_mid);
                    }
                }
                Some(Pending::LocationSend { chat_mid, ui }) => {
                    if let Ok(msg) = serde_json::from_value::<MessageInfo>(
                        result.get("message").cloned().unwrap_or_default(),
                    ) {
                        ui.succeeded();
                        if state.current_chat.borrow().as_deref() == Some(chat_mid.as_str()) {
                            set_msg_state(state, "list", None);
                            append_message(state, &msg, true);
                            pin_messages_to_latest(state);
                            mark_chat_read(state, &chat_mid);
                            clear_unread_badge(state, &chat_mid);
                        }
                    } else {
                        ui.failed(&crate::i18n::t("location_unavailable"));
                    }
                }
                Some(Pending::ListStickers) => {
                    fill_sticker_popover(state, &result);
                }
                Some(Pending::ShareFile { chat_mid }) => {
                    file_actions::complete_shared_file(state, &chat_mid, &result);
                }
                Some(Pending::SharePrepareMedia {
                    batch_id,
                    message_id,
                    o_type,
                    suggest_name,
                    duration_ms,
                }) => {
                    message_share::on_media_prepared(
                        state,
                        batch_id,
                        &message_id,
                        o_type,
                        &suggest_name,
                        duration_ms,
                        &result,
                    );
                }
                Some(Pending::ShareSend { batch_id, chat_mid }) => {
                    message_share::on_item_sent(state, batch_id, &chat_mid, &result);
                }
                Some(Pending::NoteList {
                    session,
                    chat_mid,
                    request_gen,
                    append,
                }) => {
                    notes::list_ready(state, &session, &chat_mid, request_gen, append, result);
                }
                Some(Pending::NoteGet {
                    session,
                    chat_mid,
                    note_id,
                    request_gen,
                }) => {
                    notes::detail_ready(&session, &chat_mid, &note_id, request_gen, result);
                }
                Some(Pending::NoteCreate {
                    session,
                    chat_mid,
                    write_gen,
                }) => {
                    notes::create_ready(state, &session, &chat_mid, write_gen, result);
                }
                Some(Pending::NoteUpdate {
                    session,
                    chat_mid,
                    note_id,
                    write_gen,
                }) => {
                    notes::update_ready(state, &session, &chat_mid, &note_id, write_gen, result);
                }
                Some(Pending::NoteDelete {
                    session,
                    chat_mid,
                    note_id,
                    write_gen,
                }) => {
                    notes::delete_ready(state, &session, &chat_mid, &note_id, write_gen);
                }
                Some(Pending::NoteComments {
                    session,
                    chat_mid,
                    note_id,
                    request_gen,
                    append,
                }) => {
                    notes::comments_ready(
                        &session,
                        &chat_mid,
                        &note_id,
                        request_gen,
                        append,
                        result,
                    );
                }
                Some(Pending::NoteCommentCreate {
                    session,
                    chat_mid,
                    note_id,
                    write_gen,
                }) => {
                    notes::comment_create_ready(
                        state, &session, &chat_mid, &note_id, write_gen, result,
                    );
                }
                Some(Pending::DownloadMedia {
                    action,
                    content_type,
                    suggest_name,
                    message_id,
                    ..
                }) => {
                    if let Some(path) = result.get("path").and_then(|v| v.as_str()) {
                        let downloaded_name = result
                            .get("fileName")
                            .and_then(|v| v.as_str())
                            .and_then(meaningful_file_name);
                        let name = downloaded_name.unwrap_or(&suggest_name).to_string();
                        let updated = {
                            let mut messages = state.media_msgs.borrow_mut();
                            if let Some(meta) = messages.get_mut(&message_id) {
                                meta.file_path = Some(path.to_string());
                                if let Some(name) = downloaded_name {
                                    meta.file_name = Some(name.to_string());
                                }
                                meta.file_size = result
                                    .get("bytes")
                                    .and_then(|v| v.as_u64())
                                    .or(meta.file_size);
                                if content_type.eq_ignore_ascii_case("image") {
                                    meta.image_path = Some(path.to_string());
                                } else if content_type.eq_ignore_ascii_case("audio") {
                                    meta.audio_path = Some(path.to_string());
                                }
                                Some(meta.clone())
                            } else {
                                None
                            }
                        };
                        if let Some(meta) =
                            updated.filter(|m| m.content_type.eq_ignore_ascii_case("FILE"))
                        {
                            let bubble = state.media_slots.borrow().get(&message_id).cloned();
                            if let Some(bubble) = bubble {
                                while let Some(child) = bubble.first_child() {
                                    bubble.remove(&child);
                                }
                                append_file_card(state, &bubble, &meta);
                            }
                        }
                        finish_downloaded_media_action(
                            state,
                            &action,
                            path,
                            &name,
                            &content_type,
                            Some(&message_id),
                        );
                    } else {
                        toast(state, &crate::i18n::t("media_download_failed"));
                    }
                }
                Some(Pending::ChatMediaDownload { viewer, message_id }) => {
                    let result = match result
                        .get("path")
                        .and_then(|v| v.as_str())
                        .filter(|p| std::path::Path::new(p).is_file())
                    {
                        Some(path) => Ok(path.to_string()),
                        None => Err(crate::i18n::t("media_download_failed")),
                    };
                    chat_media_viewer::finish_chat_media_download(
                        state,
                        id,
                        &viewer,
                        &message_id,
                        result,
                    );
                }
                Some(Pending::FetchMessages { .. }) | None => {}
            }
        }
        ProtocolEvent::Error(e) => toast(state, &e),
        ProtocolEvent::Exited(code) => {
            *state.session_ready.borrow_mut() = false;
            restore_attachment_requests(state);
            locations::fail_pending_locations(state);
            message_share::fail_pending_shares(state);
            chat_media_viewer::fail_pending_chat_media(state, &crate::i18n::t("protocol_offline"));
            state.pending.borrow_mut().clear();
            if !*state.restarting.borrow() {
                tracing::warn!(code, "protocol engine exited unexpectedly");
                schedule_sidecar_recovery(state);
            }
        }
    }
}

const MAX_SIDECAR_RECOVERY_ATTEMPTS: u8 = 3;

fn hydrate_flex_images_from_messages(state: &AppState, messages: &[MessageInfo]) {
    for message in messages {
        let Some(flex) = message.flex.as_ref() else {
            continue;
        };
        for (url, path) in &flex.images {
            if url.is_empty() || path.is_empty() || !std::path::Path::new(path).exists() {
                continue;
            }
            {
                let mut paths = state.flex_image_paths.borrow_mut();
                if paths.len() >= 1024 && !paths.contains_key(url) {
                    paths.clear();
                }
                paths.insert(url.clone(), path.clone());
            }
            let slots = state.flex_image_slots.borrow_mut().remove(url);
            for (weak, max_px) in slots.unwrap_or_default() {
                if let Some(picture) = weak.upgrade() {
                    attach_texture_async(picture, path.clone(), max_px);
                }
            }
        }
    }
}

pub(super) fn schedule_sidecar_recovery(state: &AppState) {
    let attempt = {
        let mut attempts = state.recovery_attempts.borrow_mut();
        if *attempts >= MAX_SIDECAR_RECOVERY_ATTEMPTS {
            let notice = libadwaita::Toast::new(&crate::i18n::t("protocol_recovery_failed"));
            notice.set_button_label(Some(&crate::i18n::t("retry")));
            notice.set_action_name(Some("app.retry-protocol"));
            notice.set_timeout(0);
            state.toast_overlay.add_toast(notice);
            state.status.set_text(&crate::i18n::t("protocol_offline"));
            return;
        }
        *attempts += 1;
        *attempts
    };
    let delay = 1_u64 << (attempt - 1);
    state.status.set_text(&crate::i18n::tf(
        "protocol_reconnecting",
        &[("attempt", &attempt.to_string())],
    ));
    let s = state.clone();
    glib::timeout_add_local_once(std::time::Duration::from_secs(delay), move || {
        recover_sidecar(&s);
    });
}

pub(super) fn recover_sidecar(state: &AppState) {
    history::interrupted(state);
    locations::fail_pending_locations(state);
    message_share::fail_pending_shares(state);
    restore_attachment_requests(state);
    chat_media_viewer::fail_pending_chat_media(state, &crate::i18n::t("protocol_offline"));
    match state.sidecar.recover() {
        Ok(()) => {
            state
                .status
                .set_text(&crate::i18n::t("protocol_restarting"));
        }
        Err(error) => {
            tracing::error!(%error, "protocol recovery failed");
            schedule_sidecar_recovery(state);
        }
    }
}

pub(super) fn on_logged_in(state: &AppState, result: &serde_json::Value) {
    state.login.password.set_text("");
    login::set_phase(&state.login, login::LoginPhase::Idle);
    match serde_json::from_value::<Profile>(result.clone()) {
        Ok(profile) => {
            *state.session_ready.borrow_mut() = true;
            apply_self_profile(
                state,
                &profile.mid,
                &profile.display_name,
                profile.avatar_path.as_deref(),
                profile
                    .picture_url
                    .as_deref()
                    .or(profile.picture_path.as_deref()),
            );
            state.profile_label.set_tooltip_text(
                (!profile.status_message.is_empty()).then_some(profile.status_message.as_str()),
            );
            state.stack.set_visible_child_name("shell");
            // Soft transitions only after we're past the cold boot.
            if state.config.borrow().animations {
                state
                    .stack
                    .set_transition_type(gtk::StackTransitionType::Crossfade);
                state.stack.set_transition_duration(180);
            } else {
                state
                    .stack
                    .set_transition_type(gtk::StackTransitionType::None);
                state.stack.set_transition_duration(0);
            }
            state.status.set_text(&crate::i18n::t("loading_chats"));
            set_side_state(state, "loading", None);
            set_msg_state(state, "idle", None);
            if let Ok(id) = state.sidecar.list_chats() {
                state.pending.borrow_mut().insert(id, Pending::ListChats);
            }
            // If chats were already painted from a warm cache event, open last chat now.
            maybe_restore_last_chat(state);
            sync_discord_rpc(state);
        }
        Err(e) => toast(
            state,
            &crate::i18n::tf("bad_profile", &[("error", &e.to_string())]),
        ),
    }
}

pub(super) fn saved_auth_exists(data_dir: &std::path::Path) -> bool {
    let path = data_dir.join("auth-token.txt");
    match std::fs::read_to_string(&path) {
        Ok(s) => !s.trim().is_empty(),
        Err(_) => false,
    }
}

pub(super) fn show_shell_restoring(state: &AppState) {
    state.stack.set_visible_child_name("shell");
    state.status.set_text(&crate::i18n::t("restoring"));
    state.side_spinner.set_spinning(true);
    state.side_spinner.set_visible(true);
    if state.chats.borrow().is_empty() {
        set_side_state(state, "loading", None);
    }
}

pub(super) fn should_preserve_shell_on_session_failure(
    reason: crate::protocol::SessionFailureReason,
    has_saved_auth: bool,
) -> bool {
    reason == crate::protocol::SessionFailureReason::Recoverable && has_saved_auth
}

pub(super) fn show_login(state: &AppState, hint: &str) {
    message_share::exit_selection_mode(state);
    clear_reply(state);
    state.stack.set_visible_child_name("login");
    login::show_method_stage(&state.login);
    state.login.hint.set_text(hint);
    sync_discord_rpc(state);
}

#[cfg(test)]
mod tests {
    use super::should_preserve_shell_on_session_failure;
    use crate::protocol::SessionFailureReason;

    #[test]
    fn shell_is_preserved_only_when_recoverable_and_saved_auth_exists() {
        assert!(should_preserve_shell_on_session_failure(
            SessionFailureReason::Recoverable,
            true
        ));
        assert!(!should_preserve_shell_on_session_failure(
            SessionFailureReason::Recoverable,
            false
        ));
        assert!(!should_preserve_shell_on_session_failure(
            SessionFailureReason::Revoked,
            true
        ));
        assert!(!should_preserve_shell_on_session_failure(
            SessionFailureReason::Revoked,
            false
        ));
    }
}
