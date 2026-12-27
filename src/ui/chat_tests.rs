//! GTK interaction coverage uses an isolated application and a protocol process
//! that exits immediately: no real account, credentials, or network is involved.
use super::*;

fn drain() {
    while glib::MainContext::default().pending() {
        glib::MainContext::default().iteration(false);
    }
}

fn wait_for(condition: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !condition() && std::time::Instant::now() < deadline {
        drain();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(condition(), "GTK fixture reached its expected layout state");
}

fn descendants(widget: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut all = vec![widget.clone()];
    let mut child = widget.first_child();
    while let Some(w) = child {
        all.extend(descendants(&w));
        child = w.next_sibling();
    }
    all
}

fn chat(mid: &str, activity: i64) -> ChatInfo {
    serde_json::from_value(
        serde_json::json!({"mid":mid,"name":mid,"lastActivity":activity,"unread":7}),
    )
    .unwrap()
}

fn row(state: &AppState, mid: &str) -> gtk::ListBoxRow {
    let index = state
        .chats
        .borrow()
        .iter()
        .position(|c| c.mid == mid)
        .unwrap();
    state.chat_list.row_at_index(index as i32).unwrap()
}

fn activate_visible_item(state: &AppState, mid: &str, item: usize) {
    let target = row(state, mid);
    wait_for(|| target.is_mapped() && target.height() > 0);
    let point = target
        .compute_point(&state.chat_list, &gtk::graphene::Point::new(12.0, 12.0))
        .unwrap();
    let gesture = state
        .chat_list
        .observe_controllers()
        .iter::<glib::Object>()
        .filter_map(Result::ok)
        .find_map(|c| {
            c.downcast::<gtk::GestureClick>()
                .ok()
                .filter(|c| c.button() == 3)
        })
        .unwrap();
    gesture.emit_by_name::<()>(
        "pressed",
        &[&1i32, &(point.x() as f64), &(point.y() as f64)],
    );
    drain();
    let popover = descendants(state.chat_list.upcast_ref())
        .into_iter()
        .find_map(|w| {
            w.downcast::<gtk::PopoverMenu>()
                .ok()
                .filter(|p| p.is_visible())
        })
        .expect("right-click opens visible native menu");
    let buttons: Vec<_> = descendants(popover.upcast_ref())
        .into_iter()
        .filter(|w| w.type_().name() == "GtkModelButton")
        .collect();
    let expected_buttons = if mid.starts_with('u') { 5 } else { 4 };
    assert_eq!(buttons.len(), expected_buttons);
    assert!(buttons[item].is_mapped());
    assert!(buttons[item].is_sensitive());
    assert!(
        buttons[item].activate(),
        "activate the visible GTK menu item"
    );
    drain();
    assert!(!popover.is_visible());
    assert!(popover.parent().is_none());
}

fn wait_for_frame(state: &AppState) {
    let frame = Rc::new(std::cell::Cell::new(false));
    let ready = frame.clone();
    state.window.add_tick_callback(move |_, _| {
        ready.set(true);
        glib::ControlFlow::Break
    });
    wait_for(|| frame.get());
}

fn snapshot_fixture(state: &AppState, compact: bool) {
    wait_for_frame(state);
    let paintable = gtk::WidgetPaintable::new(Some(&state.sidebar));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(
        &snapshot,
        state.sidebar.width() as f64,
        state.sidebar.height() as f64,
    );
    let node = snapshot
        .to_node()
        .expect("fixture has a rendered GTK scene");
    state
        .window
        .renderer()
        .unwrap()
        .render_texture(
            &node,
            Some(&gtk::graphene::Rect::new(
                0.0,
                0.0,
                state.sidebar.width() as f32,
                260.0,
            )),
        )
        .save_to_png(format!(
            "/tmp/line-gtk-chat-menu-{}.png",
            if compact { "compact" } else { "regular" }
        ))
        .unwrap();
}

fn status_icon(state: &AppState, mid: &str, name: &str, visible: bool) {
    let icon = descendants(row(state, mid).upcast_ref())
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Image>().ok())
        .find(|i| i.icon_name().as_deref() == Some(name))
        .expect("native row status icon exists");
    assert_eq!(icon.is_visible(), visible, "{mid}: {name}");
    if visible {
        assert!(
            icon.is_mapped(),
            "status stays mapped in compact and regular rows"
        );
        let key = if name == "view-pin-symbolic" {
            "chat_pinned_status"
        } else {
            "chat_muted_status"
        };
        assert_eq!(
            icon.tooltip_text().as_deref(),
            Some(crate::i18n::t(key).as_str())
        );
    }
}

fn chat_fixture(name: &str, application_id: &str) -> (PathBuf, PathBuf, Application, AppState) {
    libadwaita::init().unwrap();
    gtk::Settings::default()
        .unwrap()
        .set_gtk_enable_animations(false);
    let temp = std::env::temp_dir().join(format!("line-gtk-{name}-{}", std::process::id()));
    std::fs::create_dir_all(temp.join("protocol")).unwrap();
    let fake_protocol = temp.join("protocol/line-gtk-protocol");
    std::fs::write(&fake_protocol, "#!/bin/sh\nexit 0\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake_protocol, std::fs::Permissions::from_mode(0o700)).unwrap();
    let data = temp.join("data");
    let config = AppConfig {
        animations: false,
        tray_enabled: false,
        close_to_tray: false,
        notifications: false,
        auto_mark_read: false,
        language: "en".into(),
        ..AppConfig::default()
    };
    config.save(&data);
    let app = Application::builder()
        .application_id(application_id)
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let sidecar = Rc::new(Sidecar::spawn(&temp, &data).unwrap());
    let (state, _) = build_state(
        &app,
        PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        data.clone(),
        sidecar,
    );
    (temp, data, app, state)
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_chat_switch_loading_has_static_label_without_spinner() {
    let (temp, data, _app, mut state) = chat_fixture(
        "chat-switch-loading",
        "dev.linegtk.ChatSwitchLoadingFixture",
    );
    std::fs::write(
        temp.join("protocol/line-gtk-protocol"),
        "#!/bin/sh\ncat >/dev/null\n",
    )
    .unwrap();
    state.sidecar = Rc::new(Sidecar::spawn(&temp, &data).unwrap());
    *state.session_ready.borrow_mut() = true;
    state.config.borrow_mut().animations = true;
    apply_ui_motion(&state);
    wire_scroll_pin(&state);
    assert_eq!(
        state.msg_stack.transition_type(),
        gtk::StackTransitionType::None
    );
    state.stack.set_visible_child_name("shell");
    state.window.set_default_size(1000, 700);
    state.window.present();

    let messages = |mid: &str, start: i64| {
        (start..start + 60)
            .map(|index| {
                serde_json::from_value::<MessageInfo>(serde_json::json!({
                    "id": format!("{mid}-{index}"),
                    "from": mid,
                    "text": format!("Loaded message {index}"),
                    "contentType": "NONE",
                    "createdTime": 1700000000000_i64 + index
                }))
                .unwrap()
            })
            .collect()
    };

    let read_chat = |mid: &str, activity| {
        let mut c = chat(mid, activity);
        c.unread = 0;
        c
    };

    for mid in [
        "u11111111111111111111111111111111",
        "u22222222222222222222222222222222",
    ] {
        open_chat(&state, &read_chat(mid, 1));
        assert_eq!(
            state.msg_stack.visible_child_name().as_deref(),
            Some("loading")
        );
        let loading = state.msg_stack.visible_child().unwrap();
        let widgets = descendants(&loading);
        assert!(widgets.iter().any(|widget| {
            widget
                .downcast_ref::<gtk::Label>()
                .is_some_and(|label| label.text() == crate::i18n::t("loading_messages"))
        }));
        assert!(!widgets.iter().any(|widget| widget.is::<gtk::Spinner>()));
        assert!(
            widgets
                .iter()
                .any(|widget| widget.has_css_class("line-message-skeleton"))
        );

        let progress = |stage: &str| {
            handle_event(
                &state,
                ProtocolEvent::Progress {
                    scope: "messages".into(),
                    chat_mid: Some(mid.into()),
                    state: stage.into(),
                    error: None,
                },
            );
        };
        handle_event(
            &state,
            ProtocolEvent::Messages {
                chat_mid: mid.into(),
                messages: messages(mid, 0),
            },
        );
        progress("ready");
        progress("loading");
        assert_eq!(state.message_scroll.opacity(), 0.0);
        wait_for(|| state.message_list.first_child().is_some());
        progress("ready");
        assert_eq!(state.message_scroll.opacity(), 0.0);
        wait_for(|| !state.history.borrow().rendering);
        assert_eq!(state.message_scroll.opacity(), 0.0);
        wait_for(|| state.message_scroll.opacity() == 1.0);
        let adj = state.message_scroll.vadjustment();
        assert!(adj.upper() > adj.page_size());
        assert!((adj.value() - (adj.upper() - adj.page_size())).abs() <= 1.0);
        let visible_position = adj.value();
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
        while std::time::Instant::now() < deadline {
            drain();
            assert!((adj.value() - visible_position).abs() <= 1.0);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        apply_messages(&state, messages(mid, 1));
        assert_eq!(state.message_scroll.opacity(), 0.0);
        wait_for(|| state.message_scroll.opacity() == 1.0);
        assert!(!state.history.borrow().rendering);
        assert!((adj.value() - (adj.upper() - adj.page_size())).abs() <= 1.0);
    }

    open_chat(&state, &read_chat("u-rapid-first", 1));
    apply_messages(&state, messages("u-rapid-first", 0));
    assert_eq!(state.message_scroll.opacity(), 0.0);
    wait_for(|| !state.history.borrow().rendering);
    assert_eq!(state.message_scroll.opacity(), 0.0);
    open_chat(&state, &read_chat("u-rapid-second", 2));
    drain();
    assert_eq!(
        state.msg_stack.visible_child_name().as_deref(),
        Some("loading")
    );
    assert_eq!(state.message_scroll.opacity(), 1.0);
    assert!(state.message_list.rows().is_empty());
    apply_messages(&state, messages("u-rapid-second", 0));
    assert_eq!(state.message_scroll.opacity(), 0.0);
    wait_for(|| state.message_scroll.opacity() == 1.0);
    assert!(
        state
            .seen_msg_ids
            .borrow()
            .iter()
            .all(|id| id.starts_with("u-rapid-second"))
    );

    let mut unread_chat = chat("u-unread", 3);
    unread_chat.unread = 30;
    open_chat(&state, &unread_chat);
    apply_messages(&state, messages("u-unread", 0));
    wait_for(|| !state.history.borrow().rendering && state.message_scroll.opacity() == 1.0);
    let rows = state.message_list.rows();
    let marker = state.new_sep_row.borrow().clone().expect("unread marker");
    let marker_index = rows
        .iter()
        .position(|row| row == marker.upcast_ref::<gtk::Widget>())
        .unwrap();
    assert_eq!(rows[marker_index + 1].widget_name(), "u-unread-30");
    let adj = state.message_scroll.vadjustment();
    assert!(adj.value() + adj.page_size() + 20.0 < adj.upper());

    state.window.close();
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_chat_updates_preserve_typing_focus_and_draft() {
    let (temp, _, _app, state) = chat_fixture("typing-focus", "dev.linegtk.TypingFocusFixture");
    *state.restored_last_chat.borrow_mut() = true;
    state.stack.set_visible_child_name("shell");
    state.window.set_default_size(1000, 700);
    apply_chats(
        &state,
        vec![chat("u-selected", 100), chat("c-other", 10)],
        false,
    );
    state.current_chat.borrow_mut().replace("u-selected".into());
    select_sidebar_chat(&state, Some("u-selected"));
    state.window.present();
    wait_for(|| state.composer.is_mapped());
    set_composer_text(&state.composer, "draft message");
    assert!(state.composer.grab_focus());
    drain();
    let buffer = state.composer.buffer();
    buffer.place_cursor(&buffer.iter_at_offset(5));
    assert_eq!(buffer.cursor_position(), 5);
    let typing_focus = gtk::prelude::GtkWindowExt::focus(&state.window)
        .expect("composer has a focused text widget");
    assert!(typing_focus == state.composer || typing_focus.is_ancestor(&state.composer));

    let incoming: MessageInfo = serde_json::from_value(serde_json::json!({
        "id": "focus-message", "from": "u-member", "to": "c-other",
        "mine": false, "text": "new notification", "createdTime": 200,
    }))
    .unwrap();
    handle_event(&state, ProtocolEvent::Message(Box::new(incoming)));
    drain();
    assert_eq!(state.chats.borrow()[0].mid, "c-other");
    assert_eq!(state.current_chat.borrow().as_deref(), Some("u-selected"));
    assert_eq!(
        state.chat_list.selected_row(),
        Some(row(&state, "u-selected"))
    );
    assert_eq!(
        gtk::prelude::GtkWindowExt::focus(&state.window),
        Some(typing_focus.clone()),
        "incoming message must preserve composer focus"
    );
    assert_eq!(composer_text(&state.composer), "draft message");
    assert_eq!(state.composer.buffer().cursor_position(), 5);

    let refreshed = state.chats.borrow().clone();
    apply_chats(&state, refreshed, true);
    drain();
    assert_eq!(
        state.chat_list.selected_row(),
        Some(row(&state, "u-selected"))
    );
    assert_eq!(
        gtk::prelude::GtkWindowExt::focus(&state.window),
        Some(typing_focus),
        "chat list refresh must preserve composer focus"
    );
    assert_eq!(composer_text(&state.composer), "draft message");
    assert_eq!(state.composer.buffer().cursor_position(), 5);

    state.window.destroy();
    state.discord.shutdown();
    drain();
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_chat_upserts_preserve_resolved_names_and_accept_renames() {
    let (temp, _, _app, state) = chat_fixture("name-fixture", "dev.linegtk.ChatNameFixture");
    *state.restored_last_chat.borrow_mut() = true;
    for compact in [false, true] {
        *state.sidebar_compact.borrow_mut() = compact;
        apply_chats(&state, vec![chat("c-target", 10)], false);
        let mut named_group = chat("c-target", 10);
        named_group.name = "กลุ่มเพื่อน".into();
        upsert_chat_row(&state, named_group);
        for (incoming_name, expected_name) in [
            ("c-target", "กลุ่มเพื่อน"),
            ("กลุ่มชื่อใหม่", "กลุ่มชื่อใหม่"),
            ("", "กลุ่มชื่อใหม่"),
        ] {
            let mut incoming = chat("c-target", 10);
            incoming.name = incoming_name.into();
            upsert_chat_row(&state, incoming);
            let target = row(&state, "c-target");
            let label = descendants(target.upcast_ref())
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Label>().ok())
                .find(|label| label.has_css_class("line-chat-name"))
                .unwrap();
            assert_eq!(label.text().as_str(), expected_name);
            assert_eq!(target.tooltip_text().as_deref(), Some(expected_name));
            assert_eq!(
                state
                    .chats
                    .borrow()
                    .iter()
                    .find(|c| c.mid == "c-target")
                    .unwrap()
                    .name,
                expected_name
            );
        }
    }
    state.window.destroy();
    state.discord.shutdown();
    drain();
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_menu_actions_mutate_real_state_and_show_status_icons() {
    let (temp, data, app, state) =
        chat_fixture("menu-interaction", "dev.linegtk.ChatInteractionFixture");
    wire_actions(&state);
    *state.session_ready.borrow_mut() = true;
    *state.restored_last_chat.borrow_mut() = true;
    state.stack.set_visible_child_name("shell");
    state.window.set_default_size(1000, 700);
    apply_chats(
        &state,
        vec![chat("u-selected", 100), chat("c-target", 10)],
        false,
    );
    let incoming: MessageInfo = serde_json::from_value(serde_json::json!({
        "id": "group-message", "from": "u-member", "to": "c-target",
        "mine": false, "text": "group hello", "createdTime": 200,
    }))
    .unwrap();
    handle_event(&state, ProtocolEvent::Message(Box::new(incoming)));
    assert_eq!(
        state.chats.borrow()[0].mid,
        "c-target",
        "incoming group message promotes the group instead of the member"
    );
    assert_eq!(state.chats.borrow().len(), 2, "no member DM is created");
    assert_eq!(state.chats.borrow()[0].unread, 8);
    assert!(
        state.chat_previews.borrow()["c-target"]
            .text()
            .contains("group hello")
    );
    assert_eq!(state.chats.borrow()[1].unread, 7);
    state.current_chat.borrow_mut().replace("c-target".into());
    for (id, from, mine, text) in [
        ("group-message-open", "u-member", false, "open group hello"),
        ("group-message-own", "u-self", true, "own group hello"),
    ] {
        let message: MessageInfo = serde_json::from_value(serde_json::json!({
            "id": id, "from": from, "to": "c-target", "mine": mine,
            "text": text, "createdTime": 201,
        }))
        .unwrap();
        handle_event(&state, ProtocolEvent::Message(Box::new(message)));
        assert!(state.seen_msg_ids.borrow().contains(id));
        let model = state.message_list.widget().model().unwrap();
        assert!(
            (0..model.n_items()).any(|index| {
                let item = model
                    .item(index)
                    .and_downcast::<glib::BoxedAnyObject>()
                    .unwrap();
                descendants(&item.borrow::<gtk::Widget>())
                    .into_iter()
                    .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                    .any(|label| label.text() == text)
            }),
            "open group renders the incoming or own message text"
        );
        assert_eq!(state.chats.borrow()[0].mid, "c-target");
        assert_eq!(
            state.chats.borrow().len(),
            2,
            "no member or own DM is created"
        );
        assert!(
            state.chat_previews.borrow()["c-target"]
                .text()
                .contains(text)
        );
    }
    state.current_chat.borrow_mut().take();
    let room_message: MessageInfo = serde_json::from_value(serde_json::json!({
        "id": "room-message", "from": "u-member", "to": "r-room",
        "mine": false, "text": "room hello", "createdTime": 202,
    }))
    .unwrap();
    handle_event(&state, ProtocolEvent::Message(Box::new(room_message)));
    assert_eq!(state.chats.borrow()[0].mid, "r-room");
    assert_eq!(state.chats.borrow()[0].kind, "group");
    assert_eq!(state.chats.borrow()[0].unread, 1);
    assert_eq!(state.chats.borrow().len(), 3);
    let activation_count = Rc::new(std::cell::Cell::new(0));
    let count = activation_count.clone();
    state
        .chat_list
        .connect_row_activated(move |_, _| count.set(count.get() + 1));

    for compact in [false, true] {
        state.config.borrow_mut().language = if compact { "th" } else { "en" }.into();
        apply_ui_language(&state);
        let width = if compact { 80 } else { 320 };
        state.sidebar_paned.set_position(width);
        apply_sidebar_compact(&state, width);
        apply_chats(
            &state,
            vec![chat("u-selected", 100), chat("c-target", 10)],
            false,
        );
        state.current_chat.borrow_mut().replace("u-selected".into());
        select_sidebar_chat(&state, Some("u-selected"));
        drain();

        activate_visible_item(&state, "c-target", 1);
        assert!(state.config.borrow().chat_muted("c-target", false));
        assert_eq!(state.current_chat.borrow().as_deref(), Some("u-selected"));
        status_icon(&state, "c-target", "notifications-disabled-symbolic", true);
        activate_visible_item(&state, "c-target", 2);
        assert!(state.config.borrow().chat_pinned("c-target"));
        assert_eq!(state.chats.borrow()[0].mid, "c-target");
        assert_eq!(
            state.chat_list.selected_row(),
            Some(row(&state, "u-selected"))
        );
        status_icon(&state, "c-target", "view-pin-symbolic", true);
        status_icon(&state, "c-target", "notifications-disabled-symbolic", true);
        upsert_chat_row(&state, chat("c-target", 10));
        promote_chat_to_top(&state, "u-selected");
        assert_eq!(state.chats.borrow()[0].mid, "c-target");
        let refreshed = state.chats.borrow().clone();
        apply_chats(&state, refreshed, true);
        status_icon(&state, "c-target", "view-pin-symbolic", true);
        status_icon(&state, "c-target", "notifications-disabled-symbolic", true);
        snapshot_fixture(&state, compact);
        crate::config::flush_pending_saves();
        let restarted = AppConfig::load(&data);
        assert!(restarted.chat_pinned("c-target"));
        assert!(restarted.chat_muted("c-target", false));

        activate_visible_item(&state, "c-target", 1);
        assert!(!state.config.borrow().chat_muted("c-target", true));
        status_icon(&state, "c-target", "notifications-disabled-symbolic", false);
        activate_visible_item(&state, "c-target", 2);
        assert!(!state.config.borrow().chat_pinned("c-target"));
        assert_eq!(state.chats.borrow()[0].mid, "u-selected");
        status_icon(&state, "c-target", "view-pin-symbolic", false);

        state.current_chat.borrow_mut().replace("c-target".into());
        select_sidebar_chat(&state, Some("c-target"));
        state.mute_btn.emit_clicked();
        assert!(state.config.borrow().chat_muted("c-target", false));
        status_icon(&state, "c-target", "notifications-disabled-symbolic", true);
        state.mute_btn.emit_clicked();
        status_icon(&state, "c-target", "notifications-disabled-symbolic", false);

        // No override on this DM: server state must update the same row indicator.
        handle_event(
            &state,
            ProtocolEvent::ChatMute {
                mid: "u-selected".into(),
                muted: true,
            },
        );
        status_icon(
            &state,
            "u-selected",
            "notifications-disabled-symbolic",
            true,
        );
        handle_event(
            &state,
            ProtocolEvent::ChatMute {
                mid: "u-selected".into(),
                muted: false,
            },
        );
        status_icon(
            &state,
            "u-selected",
            "notifications-disabled-symbolic",
            false,
        );
        activate_visible_item(&state, "c-target", 0);
        assert!(state.config.borrow().chat_hidden("c-target"));
        assert!(!row(&state, "c-target").is_visible());
        assert!(state.current_chat.borrow().is_none());
        ensure_chat_visible(&state, &chat("c-target", 200));
        promote_chat_to_top(&state, "c-target");
        assert!(!row(&state, "c-target").is_visible());
        let refreshed = state.chats.borrow().clone();
        apply_chats(&state, refreshed, true);
        assert!(!row(&state, "c-target").is_visible());
        set_chat_hidden(&state, "c-target", false);
        drain();
        assert!(row(&state, "c-target").is_visible());
        crate::config::flush_pending_saves();
        assert!(!AppConfig::load(&data).chat_hidden("c-target"));
        assert!(!state.config.borrow().chat_muted("c-target", true));
        // Reopen and reverse both context actions with the target selected.
        state.current_chat.borrow_mut().replace("c-target".into());
        select_sidebar_chat(&state, Some("c-target"));
        activate_visible_item(&state, "c-target", 1);
        activate_visible_item(&state, "c-target", 2);
        assert_eq!(state.current_chat.borrow().as_deref(), Some("c-target"));
        assert_eq!(
            state.chat_list.selected_row(),
            Some(row(&state, "c-target"))
        );
        status_icon(&state, "c-target", "view-pin-symbolic", true);
        status_icon(&state, "c-target", "notifications-disabled-symbolic", true);
        activate_visible_item(&state, "c-target", 1);
        activate_visible_item(&state, "c-target", 2);
        handle_event(
            &state,
            ProtocolEvent::ChatMute {
                mid: "c-target".into(),
                muted: true,
            },
        );
        status_icon(&state, "c-target", "notifications-disabled-symbolic", false);
        let refreshed = state.chats.borrow().clone();
        apply_chats(&state, refreshed, true);
        status_icon(&state, "c-target", "notifications-disabled-symbolic", false);
        state.current_chat.borrow_mut().replace("u-selected".into());
        select_sidebar_chat(&state, Some("u-selected"));
        activate_visible_item(&state, "c-target", 0);
        assert_eq!(state.current_chat.borrow().as_deref(), Some("u-selected"));
        assert!(!row(&state, "c-target").is_visible());
        set_chat_hidden(&state, "c-target", false);
        state.config.borrow_mut().chat_preferences.clear();
    }
    assert_eq!(
        activation_count.get(),
        0,
        "right-click never opens the target chat"
    );
    state.window.destroy();
    state.discord.shutdown();
    for name in [
        "hide-chat",
        "mute-chat",
        "pin-chat",
        "chat-categories",
        "rename-friend",
    ] {
        app.remove_action(name);
    }
    drain();
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_incoming_sender_avatars_cache_late_updates_and_cleanup() {
    libadwaita::init().unwrap();
    gtk::Settings::default()
        .unwrap()
        .set_gtk_enable_animations(false);
    let temp = std::env::temp_dir().join(format!("line-gtk-avatar-fixture-{}", std::process::id()));
    std::fs::create_dir_all(temp.join("protocol")).unwrap();
    let fake_protocol = temp.join("protocol/line-gtk-protocol");
    std::fs::write(&fake_protocol, "#!/bin/sh\nexit 0\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake_protocol, std::fs::Permissions::from_mode(0o700)).unwrap();
    let data = temp.join("data");
    let config = AppConfig {
        animations: false,
        tray_enabled: false,
        close_to_tray: false,
        notifications: false,
        auto_mark_read: false,
        language: "en".into(),
        ..AppConfig::default()
    };
    config.save(&data);
    let app = Application::builder()
        .application_id("dev.linegtk.MessageAvatarFixture")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let sidecar = Rc::new(Sidecar::spawn(&temp, &data).unwrap());
    let (state, _) = build_state(
        &app,
        PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        data.clone(),
        sidecar,
    );

    *state.session_ready.borrow_mut() = true;
    *state.restored_last_chat.borrow_mut() = true;
    state.stack.set_visible_child_name("shell");
    state.msg_stack.set_visible_child_name("list");
    state.window.set_default_size(820, 650);
    state.chat_title.set_text("Avatar fixture");
    *state.current_chat.borrow_mut() = Some("c-fixture".into());
    let first = format!("u{}", "1".repeat(32));
    let second = format!("u{}", "2".repeat(32));
    let third = format!("u{}", "3".repeat(32));
    let cache = data.join("cache/avatars");
    std::fs::create_dir_all(&cache).unwrap();
    let first_path = cache.join(format!("{first}.jpg"));
    let second_path = cache.join(format!("{second}.jpg"));
    image::RgbImage::from_pixel(80, 80, image::Rgb([219, 94, 67]))
        .save(&first_path)
        .unwrap();
    image::RgbImage::from_pixel(80, 80, image::Rgb([44, 139, 164]))
        .save(&second_path)
        .unwrap();
    let message = |id: &str, sender: &str, mine: bool, text: &str| -> MessageInfo {
        serde_json::from_value(
            serde_json::json!({"id":id,"from":sender,"to":"c-fixture","mine":mine,"text":text}),
        )
        .unwrap()
    };
    append_message(
        &state,
        &message("first", &first, false, "Hello from the first sender"),
        false,
    );
    append_message(
        &state,
        &message("second", &second, false, "Hello from a different sender"),
        false,
    );
    append_message(
        &state,
        &message("mine", &first, true, "My reply has no avatar"),
        false,
    );
    append_message(
        &state,
        &message(
            "late-one",
            &third,
            false,
            "A photo arriving after history loads",
        ),
        false,
    );
    append_message(
        &state,
        &message("late-two", &third, false, "The same sender in another row"),
        false,
    );
    let row_at = |index| {
        let item = state
            .message_list
            .widget()
            .model()
            .unwrap()
            .item(index)
            .unwrap()
            .downcast::<glib::BoxedAnyObject>()
            .unwrap();
        item.borrow::<gtk::Widget>().clone()
    };
    let avatar_at = |index| -> Option<gtk::Picture> {
        descendants(&row_at(index))
            .into_iter()
            .find(|w| w.has_css_class("line-message-avatar"))
            .and_then(|w| {
                descendants(&w)
                    .into_iter()
                    .find_map(|w| w.downcast::<gtk::Picture>().ok())
            })
    };
    let a = avatar_at(0).unwrap();
    let b = avatar_at(1).unwrap();
    assert!(
        avatar_at(2).is_none(),
        "outgoing rows keep their original layout"
    );
    let late_one = avatar_at(3).unwrap();
    let late_two = avatar_at(4).unwrap();
    wait_for(|| a.paintable().is_some() && b.paintable().is_some());
    let pixels = |picture: &gtk::Picture| {
        let texture = picture
            .paintable()
            .unwrap()
            .downcast::<gdk::Texture>()
            .unwrap();
        let mut bytes = vec![0; texture.width() as usize * texture.height() as usize * 4];
        texture.download(&mut bytes, texture.width() as usize * 4);
        bytes
    };
    assert_ne!(
        pixels(&a),
        pixels(&b),
        "different senders display their own cached photos"
    );
    assert!(late_one.paintable().is_none());
    handle_event(
        &state,
        ProtocolEvent::AvatarReady {
            mid: third.clone(),
            avatar_path: second_path.to_string_lossy().into_owned(),
        },
    );
    wait_for(|| late_one.paintable().is_some() && late_two.paintable().is_some());
    assert_eq!(pixels(&late_one), pixels(&b));
    assert_eq!(pixels(&late_two), pixels(&b));
    state.window.present();
    wait_for(|| a.is_mapped() && state.conversation.width() > 100);
    let frame = Rc::new(std::cell::Cell::new(false));
    let ready = frame.clone();
    state.window.add_tick_callback(move |_, _| {
        ready.set(true);
        glib::ControlFlow::Break
    });
    wait_for(|| frame.get());
    let paintable = gtk::WidgetPaintable::new(Some(&state.conversation));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(
        &snapshot,
        state.conversation.width() as f64,
        state.conversation.height() as f64,
    );
    let node = snapshot.to_node().unwrap();
    state
        .window
        .renderer()
        .unwrap()
        .render_texture(&node, None)
        .save_to_png("/tmp/line-gtk-message-avatars.png")
        .unwrap();
    append_message(
        &state,
        &message(
            "long-incoming",
            &first,
            false,
            "A longer incoming message should wrap within this narrow conversation while its sender profile picture stays aligned with the top of the bubble.",
        ),
        false,
    );
    state.sidebar_paned.set_end_child(None::<&gtk::Widget>);
    let narrow = gtk::Window::builder()
        .application(&app)
        .transient_for(&state.window)
        .modal(true)
        .default_width(600)
        .default_height(720)
        .title("Avatar narrow fixture")
        .build();
    narrow.set_child(Some(&state.conversation));
    narrow.present();
    wait_for(|| state.conversation.width() >= 540 && state.conversation.width() <= 650);
    let long_row = row_at(5);
    let avatar_frame = descendants(&long_row)
        .into_iter()
        .find(|w| w.has_css_class("line-message-avatar"))
        .unwrap();
    let bubble = descendants(&long_row)
        .into_iter()
        .find(|w| w.has_css_class("line-bubble-in"))
        .unwrap();
    wait_for(|| long_row.is_mapped() && bubble.height() > 40);
    let avatar_bounds = avatar_frame.compute_bounds(&long_row).unwrap();
    let bubble_bounds = bubble.compute_bounds(&long_row).unwrap();
    assert!(
        (avatar_bounds.y() - bubble_bounds.y()).abs() < 1.0,
        "avatar stays top aligned beside wrapped text: avatar={avatar_bounds:?}, bubble={bubble_bounds:?}"
    );
    assert!(
        bubble_bounds.x() + bubble_bounds.width() <= state.conversation.width() as f32,
        "wrapped bubble fits narrow conversation"
    );
    let frame = Rc::new(std::cell::Cell::new(false));
    let ready = frame.clone();
    narrow.add_tick_callback(move |_, _| {
        ready.set(true);
        glib::ControlFlow::Break
    });
    wait_for(|| frame.get());
    let paintable = gtk::WidgetPaintable::new(Some(&state.conversation));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(
        &snapshot,
        state.conversation.width() as f64,
        state.conversation.height() as f64,
    );
    let node = snapshot.to_node().unwrap();
    narrow
        .renderer()
        .unwrap()
        .render_texture(&node, None)
        .save_to_png("/tmp/line-gtk-message-avatars-narrow.png")
        .unwrap();
    narrow.set_child(None::<&gtk::Widget>);
    narrow.destroy();
    drop(narrow);
    state.sidebar_paned.set_end_child(Some(&state.conversation));
    drop(long_row);
    drop(avatar_frame);
    drop(bubble);
    let old_weak = a.downgrade();
    drop(a);
    clear_messages(&state);
    drain();
    wait_for(|| old_weak.upgrade().is_none());
    *state.current_chat.borrow_mut() = Some("c-other".into());
    append_message(
        &state,
        &message("new-chat", &second, false, "New conversation"),
        false,
    );
    let fresh = avatar_at(0).unwrap();
    wait_for(|| fresh.paintable().is_some());
    let before = pixels(&fresh);
    handle_event(
        &state,
        ProtocolEvent::AvatarReady {
            mid: first,
            avatar_path: second_path.to_string_lossy().into_owned(),
        },
    );
    drain();
    assert_eq!(
        pixels(&fresh),
        before,
        "old sender event cannot change another chat sender"
    );
    append_message(
        &state,
        &message("remembered", &third, false, "Remembered sender avatar"),
        false,
    );
    let remembered = avatar_at(1).unwrap();
    wait_for(|| remembered.paintable().is_some());
    assert_eq!(
        pixels(&remembered),
        before,
        "ready paths survive row rebuilds"
    );
    append_message(
        &state,
        &message(
            "invalid-sender",
            first_path.with_extension("").to_str().unwrap(),
            false,
            "Invalid sender keeps fallback",
        ),
        false,
    );
    let invalid = avatar_at(2).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(100);
    while std::time::Instant::now() < deadline {
        drain();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        invalid.paintable().is_none(),
        "untrusted sender paths cannot be loaded as avatars"
    );
    state.window.close();
    clear_messages(&state);
    drain();
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
#[ignore = "requires GTK and an X11 display with xdotool"]
fn gtk_message_reply_right_click_and_lifecycle() {
    let (temp, _, _app, state) = chat_fixture("message-reply", "dev.linegtk.ReplyFixture");
    let log = temp.join("requests.jsonl");
    std::fs::write(
        temp.join("protocol/line-gtk-protocol"),
        format!(
            "#!/bin/sh\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; done\n",
            log.display()
        ),
    )
    .unwrap();
    state.sidecar.restart().unwrap();
    *state.session_ready.borrow_mut() = true;
    let peer = "u11111111111111111111111111111111";
    *state.current_chat.borrow_mut() = Some(peer.into());
    let mut person = chat(peer, 1);
    person.name = "Alice".into();
    state.chats.borrow_mut().push(person);
    state.stack.set_visible_child_name("shell");
    state.msg_stack.set_visible_child_name("list");
    state
        .window
        .set_title(Some("LINE reply interaction fixture"));
    state.window.present();
    let original: MessageInfo = serde_json::from_value(serde_json::json!({"id":"123456789","text":"Original selectable text","from":peer,"to":"u22222222222222222222222222222222","createdTime":1})).unwrap();
    append_message(&state, &original, false);
    wait_for(|| {
        descendants(state.window.upcast_ref())
            .iter()
            .any(|w| w.has_css_class("line-bubble-text") && w.is_mapped())
    });
    let label = descendants(state.window.upcast_ref())
        .into_iter()
        .find(|w| w.has_css_class("line-bubble-text"))
        .unwrap();
    assert!(
        label
            .clone()
            .downcast::<gtk::Label>()
            .unwrap()
            .is_selectable()
    );
    let bubble = label.parent().unwrap();
    let menu = descendants(&bubble)
        .into_iter()
        .find_map(|w| w.downcast::<gtk::Popover>().ok())
        .unwrap();
    let controllers = bubble.observe_controllers();
    assert!((0..controllers.n_items()).any(|i| {
        controllers
            .item(i)
            .and_then(|c| c.downcast::<gtk::GestureClick>().ok())
            .is_some_and(|c| {
                c.button() == 3 && c.propagation_phase() == gtk::PropagationPhase::Capture
            })
    }));
    unsafe extern "C" {
        fn gdk_x11_surface_get_xid(surface: *mut gdk::ffi::GdkSurface) -> std::os::raw::c_ulong;
    }
    use glib::translate::ToGlibPtr;
    let surface = state.window.surface().unwrap();
    let window = unsafe { gdk_x11_surface_get_xid(surface.to_glib_none().0) }.to_string();
    gdk::Display::default().unwrap().flush();
    wait_for(|| label.width() > 0 && label.height() > 0);
    let point = label
        .compute_point(&state.window, &gtk::graphene::Point::new(10.0, 10.0))
        .unwrap();
    std::process::Command::new("xdotool")
        .args(["windowmap", &window])
        .status()
        .unwrap();
    std::process::Command::new("xdotool")
        .args(["windowraise", &window])
        .status()
        .unwrap();
    assert!(
        std::process::Command::new("xdotool")
            .args([
                "mousemove",
                "--window",
                &window,
                &(point.x() as i32).to_string(),
                &(point.y() as i32).to_string(),
                "click",
                "3"
            ])
            .status()
            .unwrap()
            .success()
    );
    wait_for(|| menu.is_visible());
    let actions: Vec<_> = descendants(menu.upcast_ref())
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .collect();
    assert!(
        actions
            .iter()
            .any(|b| b.label().as_deref() == Some(&crate::i18n::t("qr_copy")))
    );
    actions
        .iter()
        .find(|b| b.label().as_deref() == Some("❤️"))
        .unwrap()
        .emit_clicked();
    wait_for(|| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("react_message")
    });
    let reaction_request: serde_json::Value = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|r| r["method"] == "react_message")
        .unwrap();
    assert_eq!(reaction_request["params"]["messageId"], original.id);
    assert_eq!(reaction_request["params"]["reaction"], 3);
    actions
        .iter()
        .find(|b| b.label().as_deref() == Some(&crate::i18n::t("reply")))
        .unwrap()
        .emit_clicked();
    assert_eq!(
        state.reply_target.borrow().as_ref().unwrap().id,
        original.id
    );
    assert!(state.reply_label.text().contains("Alice"));
    state
        .reply_strip
        .last_child()
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    assert!(state.reply_target.borrow().is_none());
    set_reply(&state, reply_target(&state, &original));
    set_composer_text(&state.composer, "A real reply");
    send_current(&state);
    assert!(state.reply_target.borrow().is_none());
    wait_for(|| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("A real reply")
    });
    let request: serde_json::Value = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|r| r["method"] == "send_message")
        .unwrap();
    assert_eq!(request["params"]["reply"]["id"], original.id);
    let id = request["id"].as_u64().unwrap();
    handle_event(
        &state,
        ProtocolEvent::Response {
            id,
            ok: false,
            result: serde_json::Value::Null,
            error: Some("fixture failed".into()),
        },
    );
    assert_eq!(composer_text(&state.composer), "A real reply");
    assert_eq!(
        state.reply_target.borrow().as_ref().unwrap().id,
        original.id
    );
    let audio: MessageInfo = serde_json::from_value(serde_json::json!({"id":"234567890","text":"Voice message","from":peer,"to":"u22222222222222222222222222222222","contentType":"AUDIO","reply":{"chatMid":peer,"id":original.id,"sender":"Alice","preview":"Original selectable text"}})).unwrap();
    append_message(&state, &audio, false);
    let audio_bubble = state.media_slots.borrow().get(&audio.id).unwrap().clone();
    attach_audio_to_slot(&state, &audio.id, "/tmp/line-reply-fixture-unavailable.m4a");
    let hydrated = descendants(audio_bubble.upcast_ref());
    assert!(hydrated.iter().any(|w| w.is::<gtk::Popover>()));
    assert!(hydrated.iter().any(|w| w.has_css_class("line-reply-quote")));
    assert!(
        reply_target(
            &state,
            &serde_json::from_value::<MessageInfo>(
                serde_json::json!({"id":"pending-1","from":peer})
            )
            .unwrap()
        )
        .is_none()
    );
    let other = chat("u33333333333333333333333333333333", 2);
    open_chat(&state, &other);
    assert!(state.reply_target.borrow().is_none());
    set_reply(&state, reply_target(&state, &original));
    assert!(
        state.reply_target.borrow().is_none(),
        "cross-chat targets are rejected"
    );
    state.window.close();
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
#[ignore = "requires GTK display"]
fn gtk_location_receive_send_and_failure() {
    let (temp, _, app, state) = chat_fixture("location", "dev.linegtk.LocationFixture");
    let log = temp.join("requests.jsonl");
    std::fs::write(
        temp.join("protocol/line-gtk-protocol"),
        format!(
            "#!/bin/sh\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; done\n",
            log.display()
        ),
    )
    .unwrap();
    state.sidecar.restart().unwrap();
    *state.session_ready.borrow_mut() = true;
    let peer = "u11111111111111111111111111111111";
    *state.current_chat.borrow_mut() = Some(peer.into());
    state.stack.set_visible_child_name("shell");
    state.msg_stack.set_visible_child_name("list");
    state.window.present();
    let incoming: MessageInfo = serde_json::from_value(serde_json::json!({"id":"location-1","from":peer,"to":"u22222222222222222222222222222222","contentType":"LOCATION","location":{"title":"Bangkok","address":"Thailand","latitude":13.7563,"longitude":100.5018}})).unwrap();
    append_message(&state, &incoming, false);
    wait_for(|| {
        descendants(state.window.upcast_ref())
            .iter()
            .any(|w| w.is::<gtk::LinkButton>() && w.is_mapped())
    });
    let link = descendants(state.window.upcast_ref())
        .into_iter()
        .find_map(|w| w.downcast::<gtk::LinkButton>().ok())
        .unwrap();
    assert_eq!(
        link.uri(),
        "https://www.google.com/maps/search/?api=1&query=13.7563%2C100.5018"
    );
    let opened = Rc::new(RefCell::new(false));
    link.connect_activate_link({
        let opened = opened.clone();
        move |_| {
            *opened.borrow_mut() = true;
            glib::Propagation::Stop
        }
    });
    link.emit_by_name::<bool>("activate-link", &[]);
    assert!(*opened.borrow());
    wire_actions(&state);
    *state.reply_target.borrow_mut() = Some(crate::protocol::ReplyTarget {
        chat_mid: peer.into(),
        id: "123".into(),
        sender: "Alice".into(),
        preview: "Reply".into(),
    });
    state.location_btn.emit_clicked();
    drain();
    assert_eq!(app.windows().len(), 1);
    clear_reply(&state);
    state.location_btn.emit_clicked();
    drain();
    let window = app
        .windows()
        .into_iter()
        .find(|w| w.as_ptr() != state.window.as_ptr().cast())
        .unwrap();
    wait_for(|| window.is_mapped() && window.width() > 0);
    let paintable = gtk::WidgetPaintable::new(Some(&window));
    let frame = Rc::new(std::cell::Cell::new(false));
    let ready = frame.clone();
    window.add_tick_callback(move |_, _| {
        ready.set(true);
        glib::ControlFlow::Break
    });
    wait_for(|| frame.get());
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, window.width() as f64, window.height() as f64);
    if let Some(node) = snapshot.to_node() {
        window
            .renderer()
            .unwrap()
            .render_texture(&node, None)
            .save_to_png("/tmp/line-gtk-location-dialog.png")
            .unwrap();
    }
    let entries: Vec<gtk::Entry> = descendants(window.upcast_ref())
        .into_iter()
        .filter_map(|w| w.downcast().ok())
        .collect();
    assert_eq!(entries.len(), 3);
    entries[0].set_text("0, -120.123456789");
    entries[1].set_text("Test place");
    entries[2].set_text("Test address");
    let send = descendants(window.upcast_ref())
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|b| b.has_css_class("suggested-action"))
        .unwrap();
    *state.current_chat.borrow_mut() = Some("c33333333333333333333333333333333".into());
    *state.reply_target.borrow_mut() = Some(crate::protocol::ReplyTarget {
        chat_mid: peer.into(),
        id: "123".into(),
        sender: "Alice".into(),
        preview: "Reply".into(),
    });
    send.emit_clicked();
    drain();
    assert!(
        !std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("send_location")
    );
    clear_reply(&state);
    send.emit_clicked();
    wait_for(|| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("send_location")
    });
    let requests: Vec<serde_json::Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter_map(|s| serde_json::from_str(s).ok())
        .collect();
    let request = requests
        .iter()
        .find(|r| r["method"] == "send_location")
        .unwrap();
    assert_eq!(request["params"]["chatMid"], peer);
    assert_eq!(request["params"]["location"]["longitude"], -120.123456789);
    assert!(!send.is_sensitive());
    let id = request["id"].as_u64().unwrap();
    handle_event(
        &state,
        ProtocolEvent::Response {
            id,
            ok: false,
            result: serde_json::Value::Null,
            error: Some("Test failure".into()),
        },
    );
    assert!(send.is_sensitive());
    assert_eq!(entries[0].text(), "0, -120.123456789");
    let previous = std::fs::read_to_string(&log).unwrap();
    entries[0].set_text("NaN,0");
    send.emit_clicked();
    drain();
    assert_eq!(std::fs::read_to_string(&log).unwrap(), previous);
    entries[0].set_text("0, -120.123456789");
    send.emit_clicked();
    wait_for(|| {
        state
            .pending
            .borrow()
            .values()
            .any(|p| matches!(p, Pending::LocationSend { .. }))
    });
    let id = *state
        .pending
        .borrow()
        .iter()
        .find(|(_, p)| matches!(p, Pending::LocationSend { .. }))
        .unwrap()
        .0;
    *state.current_chat.borrow_mut() = Some(peer.into());
    handle_event(
        &state,
        ProtocolEvent::Response {
            id,
            ok: true,
            error: None,
            result: serde_json::json!({"message":{"id":"sent-location","to":peer,"mine":true,"contentType":"LOCATION","location":{"latitude":0,"longitude":-120.123456789,"title":"Test place","address":"Test address"}}}),
        },
    );
    assert!(!window.is_visible());
    assert!(state.seen_msg_ids.borrow().contains("sent-location"));
    let unavailable = gtk::Box::new(gtk::Orientation::Vertical, 0);
    locations::append_location_card(&unavailable, None);
    assert!(
        !descendants(unavailable.upcast_ref())
            .iter()
            .any(|w| w.is::<gtk::LinkButton>())
    );
    state.window.destroy();
    state.discord.shutdown();
    drain();
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
#[ignore = "requires GTK and an X11 display"]
fn gtk_reaction_refresh_preserves_scroll_position() {
    let (_temp, _, _app, state) =
        chat_fixture("reaction-scroll", "dev.linegtk.ReactionScrollFixture");
    *state.current_chat.borrow_mut() = Some("u-peer".into());
    state.stack.set_visible_child_name("shell");
    state.msg_stack.set_visible_child_name("list");
    state.window.present();
    let messages: Vec<MessageInfo> = (0..60).map(|i| serde_json::from_value(serde_json::json!({
        "id": (i+1).to_string(), "from":"u-peer", "to":"u-self", "text":format!("Message {i}"), "createdTime":i+1
    })).unwrap()).collect();
    apply_messages(&state, messages.clone());
    wait_for(|| {
        state.message_scroll.vadjustment().upper()
            > state.message_scroll.vadjustment().page_size() + 400.0
    });
    let adj = state.message_scroll.vadjustment();
    *state.scroll_pinning.borrow_mut() = true;
    adj.set_value(150.0);
    *state.scroll_pinning.borrow_mut() = false;
    *state.stick_bottom.borrow_mut() = false;
    let before = adj.value();
    let mut refreshed = messages;
    refreshed[0].reactions =
        serde_json::from_value(serde_json::json!([{"from":"u-peer", "type":3}])).unwrap();
    state.pending.borrow_mut().insert(
        999,
        Pending::RefreshReactions {
            chat_mid: "u-peer".into(),
        },
    );
    handle_event(
        &state,
        ProtocolEvent::Response {
            id: 999,
            ok: false,
            result: serde_json::Value::Null,
            error: Some("offline".into()),
        },
    );
    assert_eq!(
        state.msg_stack.visible_child_name().as_deref(),
        Some("list")
    );
    apply_messages_preserving_scroll(&state, refreshed);
    wait_for(|| !*state.scroll_pinning.borrow());
    assert!(
        (adj.value() - before).abs() < 2.0,
        "expected {before}, got {}",
        adj.value()
    );
    assert!(!*state.stick_bottom.borrow());
    state.window.close();
    clear_messages(&state);
    drain();
}

#[test]
#[ignore = "requires GTK display"]
fn gtk_flex_chat_integration() {
    let (temp, _, _app, state) = chat_fixture("flex", "dev.linegtk.FlexFixture");
    *state.session_ready.borrow_mut() = true;
    let peer = "u11111111111111111111111111111111";
    *state.current_chat.borrow_mut() = Some(peer.into());
    state.stack.set_visible_child_name("shell");
    state.msg_stack.set_visible_child_name("list");
    let contents = if let Ok(path) = std::env::var("LINE_FLEX_FIXTURE") {
        let roots: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        roots[0].clone()
    } else {
        serde_json::json!({"type":"bubble","header":{"type":"box","layout":"vertical","backgroundColor":"#0b6b5a","contents":[{"type":"text","text":"พรุ่งนี้มี 1 รายการ","color":"#ffffff","wrap":true,"weight":"bold"}]},"body":{"type":"box","layout":"vertical","contents":[{"type":"text","text":"ประชุมรับการประเมินคุณภาพมาตรฐานโรงพยาบาล","wrap":true},{"type":"text","text":"09:00–11:00 น.","wrap":true}]}})
    };
    let incoming: MessageInfo = serde_json::from_value(serde_json::json!({"id":"flex-1","from":peer,"contentType":"FLEX","flex":{"altText":"Schedule","contents":contents}})).unwrap();
    append_message(&state, &incoming, false);
    state.window.present();
    wait_for(|| {
        descendants(state.conversation.upcast_ref())
            .iter()
            .any(|w| w.has_css_class("line-bubble-flex") && w.is_mapped())
    });
    let bubble = descendants(state.conversation.upcast_ref())
        .into_iter()
        .find(|w| w.has_css_class("line-bubble-flex"))
        .unwrap();
    let card = bubble.first_child().unwrap();
    assert_eq!(
        bubble.width(),
        card.width(),
        "structured cards have no extra speech bubble padding"
    );
    assert!(
        card.width() <= 360,
        "card remains bounded inside conversation"
    );
    assert!(bubble.compute_bounds(&state.conversation).unwrap().x() >= 0.0);
    let frame = Rc::new(std::cell::Cell::new(false));
    let ready = frame.clone();
    state.window.add_tick_callback(move |_, _| {
        ready.set(true);
        glib::ControlFlow::Break
    });
    wait_for(|| frame.get());
    let paintable = gtk::WidgetPaintable::new(Some(&state.conversation));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(
        &snapshot,
        state.conversation.width() as f64,
        state.conversation.height() as f64,
    );
    state
        .window
        .renderer()
        .unwrap()
        .render_texture(snapshot.to_node().unwrap(), None)
        .save_to_png("/tmp/line-gtk-flex-chat.png")
        .unwrap();
    state.window.close();
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_flex_images_and_icons_load_via_flex_image_ready_and_preserve_icon_width() {
    let (temp, _, _app, state) = chat_fixture("flex-images", "dev.linegtk.FlexImagesIconsFixture");
    *state.session_ready.borrow_mut() = true;
    let peer = "u11111111111111111111111111111111";
    *state.current_chat.borrow_mut() = Some(peer.into());
    state.stack.set_visible_child_name("shell");
    state.msg_stack.set_visible_child_name("list");

    let hero_path = temp.join("hero.png");
    let icon_path = temp.join("icon.png");
    image::RgbImage::from_pixel(120, 40, image::Rgb([12, 107, 92]))
        .save(&hero_path)
        .unwrap();
    image::RgbImage::from_pixel(64, 64, image::Rgb([50, 103, 233]))
        .save(&icon_path)
        .unwrap();

    let hero_url = "https://example.test/flex/hero-banner.png";
    let icon_url = "https://example.test/flex/calendar-icon.png";
    let contents = serde_json::json!({
        "type": "bubble",
        "size": "giga",
        "hero": {
            "type": "image",
            "url": hero_url,
            "size": "full",
            "aspectRatio": "3:1",
            "aspectMode": "cover"
        },
        "body": {
            "type": "box",
            "layout": "vertical",
            "spacing": "md",
            "contents": [
                {
                    "type": "box",
                    "layout": "horizontal",
                    "spacing": "sm",
                    "contents": [
                        {
                            "type": "icon",
                            "url": icon_url,
                            "size": "19px"
                        },
                        {
                            "type": "text",
                            "text": "วันที่",
                            "flex": 2,
                            "size": "sm",
                            "color": "#6d7f7b",
                            "wrap": true
                        },
                        {
                            "type": "text",
                            "text": "ศุกร์ 30 ตุลาคม 2569",
                            "flex": 5,
                            "size": "sm",
                            "wrap": true
                        }
                    ]
                }
            ]
        }
    });

    let incoming: MessageInfo = serde_json::from_value(serde_json::json!({
        "id": "flex-img-1",
        "from": peer,
        "contentType": "FLEX",
        "flex": {
            "altText": "Appointment",
            "contents": contents
        }
    }))
    .unwrap();

    append_message(&state, &incoming, false);
    state.window.present();
    wait_for(|| {
        descendants(state.conversation.upcast_ref())
            .iter()
            .any(|w| w.has_css_class("line-bubble-flex") && w.is_mapped())
    });
    wait_for_frame(&state);

    let bubble = descendants(state.conversation.upcast_ref())
        .into_iter()
        .find(|w| w.has_css_class("line-bubble-flex"))
        .unwrap();
    let card = bubble.first_child().unwrap();
    let hero_widget = card.first_child().unwrap();
    let hero_bounds = hero_widget.compute_bounds(&card).unwrap();
    assert!(
        hero_bounds.x().abs() < 1.0 && (hero_bounds.width() - card.width() as f32).abs() < 1.0,
        "hero image should be full-bleed with no 20px padding (hero={hero_bounds:?}, card_w={})",
        card.width()
    );

    let pictures: Vec<gtk::Picture> = descendants(&card)
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Picture>().ok())
        .collect();
    assert_eq!(
        pictures.len(),
        2,
        "expected hero image and body icon pictures"
    );
    for pic in &pictures {
        assert!(
            pic.paintable().is_none(),
            "picture should start empty before FlexImageReady"
        );
        let stack = pic
            .parent()
            .unwrap()
            .downcast::<gtk::Stack>()
            .expect("picture parent must be gtk::Stack");
        assert_eq!(
            stack.visible_child_name().as_deref(),
            Some("placeholder"),
            "placeholder should be visible before FlexImageReady"
        );
    }

    let icon_pic = &pictures[1];
    let icon_stack = icon_pic.parent().unwrap();
    let icon_box = icon_stack.parent().unwrap();
    assert!(
        icon_box.width() > 0 && icon_box.width() <= 30,
        "icon widget must stay compact in horizontal row, got {}px",
        icon_box.width()
    );

    handle_event(
        &state,
        ProtocolEvent::FlexImageReady {
            url: hero_url.into(),
            path: hero_path.to_string_lossy().into_owned(),
        },
    );
    handle_event(
        &state,
        ProtocolEvent::FlexImageReady {
            url: icon_url.into(),
            path: icon_path.to_string_lossy().into_owned(),
        },
    );

    wait_for(|| pictures.iter().all(|pic| pic.paintable().is_some()));
    wait_for_frame(&state);

    for pic in &pictures {
        assert!(pic.paintable().is_some());
        let stack = pic
            .parent()
            .unwrap()
            .downcast::<gtk::Stack>()
            .expect("picture parent must be gtk::Stack");
        assert_eq!(stack.visible_child_name().as_deref(), Some("image"));
    }
    assert!(
        icon_box.width() > 0 && icon_box.width() <= 30,
        "icon widget must remain compact after texture load, got {}px",
        icon_box.width()
    );

    state.window.close();
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
#[ignore = "requires GTK display"]
fn gtk_history_prepend_keeps_reading_anchor_and_live_rows() {
    let (temp, _, _app, state) = chat_fixture("history", "dev.linegtk.HistoryFixture");
    wire_scroll_pin(&state);
    let mid = "u11111111111111111111111111111111";
    *state.session_ready.borrow_mut() = true;
    *state.current_chat.borrow_mut() = Some(mid.into());
    history::reset(&state, mid);
    state.stack.set_visible_child_name("shell");
    state.msg_stack.set_visible_child_name("list");
    state.window.present();
    let message = |n: usize| -> MessageInfo {
        serde_json::from_value(serde_json::json!({"id":n.to_string(),"from":mid,"text":format!("Message {n} with enough text to exercise a full visible chat row"),"contentType":"NONE","createdTime":1700000000000_i64 + n as i64 * 1000,"historyCursor":{"messageId":n.to_string(),"deliveredTime":n.to_string()}})).unwrap()
    };
    apply_messages(&state, (40..80).map(message).collect());
    wait_for(|| {
        !state.history.borrow().rendering
            && state.message_scroll.vadjustment().upper()
                > state.message_scroll.vadjustment().page_size()
    });
    state.history.borrow_mut().phase = history::LoadPhase::Loading(76);
    history::failed(&state, 76, mid);
    assert!(matches!(
        state.history.borrow().phase,
        history::LoadPhase::Failed
    ));
    assert_eq!(state.seen_msg_ids.borrow().len(), 40);
    state.history.borrow_mut().phase = history::LoadPhase::Loading(77);
    history::update_status(&state);
    *state.stick_bottom.borrow_mut() = false;
    *state.scroll_pinning.borrow_mut() = false;
    state.message_scroll.vadjustment().set_value(0.0);
    wait_for_frame(&state);
    let anchor = state
        .message_list
        .rows()
        .into_iter()
        .find(|row| {
            row.is_mapped()
                && row.has_css_class("line-history-message")
                && row
                    .compute_bounds(&state.message_scroll)
                    .is_some_and(|r| r.y() + r.height() > 0.0)
        })
        .unwrap();
    let position = anchor.compute_bounds(&state.message_scroll).unwrap().y();
    append_message(&state, &message(80), true);
    let mut pending = message(81);
    pending.id = "pending-history-test".into();
    pending.mine = true;
    append_message(&state, &pending, false);
    let old_incoming = state.last_incoming_id.borrow().clone();
    let page: Vec<_> = (0..40).map(|n| serde_json::json!({"id":n.to_string(),"from":mid,"text":format!("Older message {n}"),"contentType":"NONE","createdTime":1700000000000_i64+n*1000,"historyCursor":{"messageId":n.to_string(),"deliveredTime":n.to_string()}})).collect();
    history::received(
        &state,
        77,
        mid,
        &serde_json::json!({"messages":page,"before":{"messageId":"0","deliveredTime":"0"},"hasMore":false}),
    );
    let settled = Rc::new(std::cell::Cell::new(0));
    let ticks = settled.clone();
    state.window.add_tick_callback(move |_, _| {
        ticks.set(ticks.get() + 1);
        if ticks.get() >= 6 {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
    wait_for(|| settled.get() >= 6);
    wait_for(|| {
        anchor.is_mapped()
            && anchor
                .compute_bounds(&state.message_scroll)
                .is_some_and(|r| (r.y() - position).abs() < 2.0)
    });
    let rows = state.message_list.rows();
    let index = rows.iter().position(|row| row == &anchor).unwrap();
    if index > 0 {
        let growing = &rows[index - 1];
        growing.set_size_request(-1, growing.height() + 80);
        let settled = Rc::new(std::cell::Cell::new(0));
        let ticks = settled.clone();
        state.window.add_tick_callback(move |_, _| {
            ticks.set(ticks.get() + 1);
            if ticks.get() >= 6 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        wait_for(|| settled.get() >= 6);
        assert!(
            (anchor.compute_bounds(&state.message_scroll).unwrap().y() - position).abs() < 2.0,
            "delayed media resize preserves reading anchor"
        );
    }
    let paintable = gtk::WidgetPaintable::new(Some(&state.conversation));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(
        &snapshot,
        state.conversation.width() as f64,
        state.conversation.height() as f64,
    );
    state
        .window
        .renderer()
        .unwrap()
        .render_texture(snapshot.to_node().unwrap(), None)
        .save_to_png("/tmp/line-gtk-history.png")
        .unwrap();
    assert!(state.seen_msg_ids.borrow().contains("80"));
    assert!(
        state
            .pending_rows
            .borrow()
            .contains_key("pending-history-test")
    );
    assert_eq!(*state.last_incoming_id.borrow(), old_incoming);
    assert_eq!(state.history.borrow().messages.len(), 82);
    assert_eq!(
        state
            .message_list
            .rows()
            .iter()
            .filter(|row| row.has_css_class("line-day-sep-row"))
            .count(),
        1
    );
    assert!(matches!(
        state.history.borrow().phase,
        history::LoadPhase::Exhausted
    ));
    assert!(!*state.stick_bottom.borrow());
    let before = state.message_list.rows().len();
    history::received(
        &state,
        77,
        mid,
        &serde_json::json!({"messages":page,"hasMore":false}),
    );
    assert_eq!(state.message_list.rows().len(), before);
    state.history.borrow_mut().phase = history::LoadPhase::Loading(90);
    history::interrupted(&state);
    assert!(matches!(
        state.history.borrow().phase,
        history::LoadPhase::Failed
    ));
    assert_eq!(state.history.borrow().messages.len(), 82);
    history::received(
        &state,
        90,
        mid,
        &serde_json::json!({"messages":page,"hasMore":false}),
    );
    assert_eq!(state.history.borrow().messages.len(), 82);
    apply_messages(&state, (200..240).map(message).collect());
    history::reset(&state, "u22222222222222222222222222222222");
    *state.current_chat.borrow_mut() = Some("u22222222222222222222222222222222".into());
    apply_messages(&state, vec![message(100)]);
    wait_for(|| !state.history.borrow().rendering);
    assert_eq!(state.seen_msg_ids.borrow().len(), 1);
    history::received(
        &state,
        77,
        mid,
        &serde_json::json!({"messages":page,"hasMore":false}),
    );
    assert_eq!(state.seen_msg_ids.borrow().len(), 1);
    state.window.close();
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_chat_upsert_metadata_update_preserves_order_and_only_promotes_new_activity() {
    let (temp, _, _app, state) =
        chat_fixture("chat-upsert-order", "dev.linegtk.ChatUpsertOrderFixture");
    *state.restored_last_chat.borrow_mut() = true;
    apply_chats(
        &state,
        vec![
            chat("c-active-1", 500),
            chat("c-active-2", 200),
            chat("u-inactive", 0),
        ],
        false,
    );

    let mut meta_update = chat("u-inactive", 0);
    meta_update.name = "Renamed Friend".into();
    handle_event(&state, ProtocolEvent::ChatUpsert { chat: meta_update });
    drain();
    assert_eq!(
        state
            .chats
            .borrow()
            .iter()
            .map(|c| c.mid.as_str())
            .collect::<Vec<_>>(),
        ["c-active-1", "c-active-2", "u-inactive"],
        "metadata-only ChatUpsert must not promote inactive chat above active chats"
    );
    let label = descendants(row(&state, "u-inactive").upcast_ref())
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Label>().ok())
        .find(|label| label.has_css_class("line-chat-name"))
        .unwrap();
    assert_eq!(label.text().as_str(), "Renamed Friend");

    let mut new_inactive = chat("u-added-friend", 0);
    new_inactive.name = "Added Friend".into();
    handle_event(&state, ProtocolEvent::ChatUpsert { chat: new_inactive });
    drain();
    assert_eq!(
        state
            .chats
            .borrow()
            .iter()
            .map(|c| c.mid.as_str())
            .collect::<Vec<_>>(),
        ["c-active-1", "c-active-2", "u-added-friend", "u-inactive"],
        "newly added inactive chat inserts below active chats"
    );

    let mut active_bump = chat("u-inactive", 900);
    active_bump.preview = "new message".into();
    handle_event(&state, ProtocolEvent::ChatUpsert { chat: active_bump });
    drain();
    assert_eq!(
        state
            .chats
            .borrow()
            .iter()
            .map(|c| c.mid.as_str())
            .collect::<Vec<_>>(),
        ["u-inactive", "c-active-1", "c-active-2", "u-added-friend"],
        "real newer lastActivity promotes chat to top"
    );

    state.window.destroy();
    state.discord.shutdown();
    drain();
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_filtered_sidebar_keeps_visible_rows_clickable_after_hidden_chats_move() {
    let (temp, _, _app, state) = chat_fixture("filtered-sidebar", "dev.linegtk.FilteredSidebar");
    state.stack.set_visible_child_name("shell");
    let groups = ["c-one", "c-two", "c-three"];
    let mut chats: Vec<_> = groups.iter().map(|mid| chat(mid, 200)).collect();
    chats.extend((0..128).map(|n| chat(&format!("u-{n}"), 128 - n)));
    apply_chats(&state, chats, true);
    categories::select_category(&state, "groups");
    state.window.present();
    wait_for(|| row(&state, "c-three").height() > 0);
    assert!(!row(&state, "u-0").is_visible());

    for n in 0..128 {
        promote_chat_to_top(&state, &format!("u-{n}"));
    }
    wait_for_frame(&state);

    for mid in groups {
        let target = row(&state, mid);
        let point = target
            .compute_point(&state.chat_list, &gtk::graphene::Point::new(12.0, 12.0))
            .unwrap();
        assert_eq!(state.chat_list.row_at_y(point.y() as i32), Some(target));
    }
    state.window.close();
    let _ = std::fs::remove_dir_all(temp);
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_chat_categories_filter_manage_persist_and_compact() {
    let (temp, data, app, state) =
        chat_fixture("chat-categories", "dev.linegtk.ChatCategoriesFixture");
    wire_actions(&state);
    *state.session_ready.borrow_mut() = true;
    *state.restored_last_chat.borrow_mut() = true;
    state.config.borrow_mut().language = "th".into();
    apply_ui_language(&state);
    state.stack.set_visible_child_name("shell");
    state.window.set_default_size(1040, 720);
    state.sidebar_paned.set_position(340);
    apply_sidebar_compact(&state, 340);
    state.window.present();

    let make = |mid: &str, name: &str, kind: &str, activity: i64, unread: i64| -> ChatInfo {
        ChatInfo {
            mid: mid.into(),
            name: name.into(),
            kind: kind.into(),
            avatar_path: None,
            last_activity: activity,
            unread,
            preview: format!("ข้อความจาก {name}"),
            muted: false,
        }
    };

    state
        .config
        .borrow_mut()
        .chat_preferences
        .entry("u-hidden".into())
        .or_default()
        .hidden = true;

    apply_chats(
        &state,
        vec![
            make("u-alice", "อลิซ", "dm", 500, 2),
            make("c-team", "ทีมพัฒนา", "group", 400, 3),
            make("u-shop", "LINE Official Shop", "bot", 300, 1),
            make("m-open1", "โอเพนแชท Linux", "openchat", 200, 4),
            make("u-hidden", "แชทซ่อน", "dm", 600, 9),
        ],
        false,
    );
    drain();

    let tab_buttons = || -> Vec<gtk::Button> {
        let mut out = Vec::new();
        let mut child = state.category_tabs.first_child();
        while let Some(w) = child {
            if let Ok(btn) = w.clone().downcast::<gtk::Button>() {
                out.push(btn);
            }
            child = w.next_sibling();
        }
        out
    };

    let tab_labels = || -> Vec<String> {
        tab_buttons()
            .into_iter()
            .map(|btn| {
                descendants(btn.upcast_ref())
                    .into_iter()
                    .filter_map(|w| w.downcast::<gtk::Label>().ok())
                    .find(|l| !l.has_css_class("line-cat-unread"))
                    .unwrap()
                    .text()
                    .to_string()
            })
            .collect()
    };

    let visible_mids = || -> Vec<String> {
        let chats = state.chats.borrow();
        let mut mids = Vec::new();
        for (idx, c) in chats.iter().enumerate() {
            if state
                .chat_list
                .row_at_index(idx as i32)
                .is_some_and(|r| r.is_visible())
            {
                mids.push(c.mid.clone());
            }
        }
        mids
    };

    let badge_text = |id: &str| -> String {
        state
            .category_unread_badges
            .borrow()
            .get(id)
            .filter(|l| l.is_visible())
            .map(|l| l.text().to_string())
            .unwrap_or_default()
    };

    // 1. Default 5 Thai tabs in exact order + unread badges (excluding hidden chat's 9).
    assert_eq!(
        tab_labels(),
        ["รวม", "เพื่อน", "กลุ่ม", "บัญชีทางการ", "โอเพนแชท"]
    );
    assert_eq!(badge_text("all"), "10");
    assert_eq!(badge_text("friends"), "2");
    assert_eq!(badge_text("groups"), "3");
    assert_eq!(badge_text("official_accounts"), "1");
    assert_eq!(badge_text("openchat"), "4");
    assert_eq!(visible_mids(), ["u-alice", "c-team", "u-shop", "m-open1"]);

    // Verify horizontal scrollbar is external (never covers pills), chevrons scroll, and render snapshot.
    let cat_scroll = descendants(state.category_bar_row.upcast_ref())
        .into_iter()
        .find_map(|w| w.downcast::<gtk::ScrolledWindow>().ok())
        .expect("category scrolled window exists");
    assert_eq!(
        cat_scroll.hscrollbar_policy(),
        gtk::PolicyType::External,
        "category bar hides scrollbar so it never overlaps category pills"
    );
    let scroll_left_btn = descendants(state.category_bar_row.upcast_ref())
        .into_iter()
        .find(|w| w.widget_name() == "cat-scroll-left-btn")
        .and_then(|w| w.downcast::<gtk::Button>().ok())
        .expect("left scroll chevron exists");
    let scroll_right_btn = descendants(state.category_bar_row.upcast_ref())
        .into_iter()
        .find(|w| w.widget_name() == "cat-scroll-right-btn")
        .and_then(|w| w.downcast::<gtk::Button>().ok())
        .expect("right scroll chevron exists");
    {
        let wait_frame = || {
            let frame = Rc::new(std::cell::Cell::new(false));
            let ready = frame.clone();
            state.window.add_tick_callback(move |_, _| {
                ready.set(true);
                glib::ControlFlow::Break
            });
            wait_for(|| frame.get());
        };
        wait_frame();
        assert!(!scroll_left_btn.is_visible());
        assert!(scroll_right_btn.is_visible());
        scroll_right_btn.emit_clicked();
        wait_frame();
        let hadj = cat_scroll.hadjustment();
        assert!(hadj.value() > 0.0, "right chevron scrolls category strip");
        assert!(scroll_left_btn.is_visible());
        let paintable = gtk::WidgetPaintable::new(Some(&state.sidebar));
        let snapshot = gtk::Snapshot::new();
        let w = state.sidebar.width().max(340) as f64;
        let h = state.sidebar.height().max(520) as f64;
        paintable.snapshot(&snapshot, w, h);
        let node = snapshot.to_node().expect("sidebar renders GTK scene");
        state
            .window
            .renderer()
            .unwrap()
            .render_texture(
                &node,
                Some(&gtk::graphene::Rect::new(0.0, 0.0, w as f32, 460.0)),
            )
            .save_to_png("/tmp/line-gtk-categories-sidebar.png")
            .unwrap();
        scroll_left_btn.emit_clicked();
        wait_frame();
    }

    // 2. Click each built-in tab and verify filtering.
    let click_tab = |id: &str| {
        let target_name = format!("cat-tab-{id}");
        let btn = tab_buttons()
            .into_iter()
            .find(|b| b.widget_name() == target_name)
            .unwrap_or_else(|| panic!("tab {id} exists"));
        btn.emit_clicked();
        drain();
    };

    click_tab("friends");
    assert_eq!(visible_mids(), ["u-alice"]);
    click_tab("groups");
    assert_eq!(visible_mids(), ["c-team"]);
    click_tab("official_accounts");
    assert_eq!(visible_mids(), ["u-shop"]);
    click_tab("openchat");
    assert_eq!(visible_mids(), ["m-open1"]);
    click_tab("all");
    assert_eq!(visible_mids(), ["u-alice", "c-team", "u-shop", "m-open1"]);

    // 3. Language switch updates all 5 built-in tabs to English and back to Thai.
    state.config.borrow_mut().language = "en".into();
    apply_ui_language(&state);
    drain();
    assert_eq!(
        tab_labels(),
        ["All", "Friends", "Groups", "Official Accounts", "OpenChat"]
    );
    state.config.borrow_mut().language = "th".into();
    apply_ui_language(&state);
    drain();
    assert_eq!(
        tab_labels(),
        ["รวม", "เพื่อน", "กลุ่ม", "บัญชีทางการ", "โอเพนแชท"]
    );

    // 4. Open Category Manager, create custom category "งาน" with u-alice + c-team.
    state.category_manage_btn.emit_clicked();
    drain();
    let mgr_win = state
        .category_manager_ui
        .borrow()
        .as_ref()
        .expect("manager window opens")
        .window
        .clone();
    let find_widget = |root: &gtk::Widget, name: &str| -> gtk::Widget {
        descendants(root)
            .into_iter()
            .find(|w| w.widget_name() == name)
            .unwrap_or_else(|| panic!("widget {name} exists"))
    };

    find_widget(mgr_win.upcast_ref(), "cat-manager-new-btn")
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    drain();
    find_widget(mgr_win.upcast_ref(), "cat-editor-name")
        .downcast::<gtk::Entry>()
        .unwrap()
        .set_text("งาน");
    find_widget(mgr_win.upcast_ref(), "cat-pick-check-u-alice")
        .downcast::<gtk::CheckButton>()
        .unwrap()
        .set_active(true);
    find_widget(mgr_win.upcast_ref(), "cat-pick-check-c-team")
        .downcast::<gtk::CheckButton>()
        .unwrap()
        .set_active(true);
    find_widget(mgr_win.upcast_ref(), "cat-editor-save-btn")
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    drain();

    assert_eq!(
        tab_labels(),
        ["รวม", "เพื่อน", "กลุ่ม", "บัญชีทางการ", "โอเพนแชท", "งาน"]
    );
    assert_eq!(badge_text("custom-1"), "5");
    click_tab("custom-1");
    assert_eq!(visible_mids(), ["u-alice", "c-team"]);

    // 5. Reorder custom-1 up and hide openchat; verify persistence on disk.
    find_widget(mgr_win.upcast_ref(), "cat-up-custom-1")
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    drain();
    find_widget(mgr_win.upcast_ref(), "cat-vis-openchat")
        .downcast::<gtk::Switch>()
        .unwrap()
        .set_active(false);
    drain();
    assert_eq!(tab_labels(), ["รวม", "เพื่อน", "กลุ่ม", "บัญชีทางการ", "งาน"]);
    let persisted = AppConfig::load(&data);
    assert_eq!(persisted.chat_categories.active_category_id, "custom-1");
    assert!(!persisted.chat_categories.find("openchat").unwrap().visible);

    // 6. Create an empty custom category and confirm empty state shows cat_empty.
    find_widget(mgr_win.upcast_ref(), "cat-manager-new-btn")
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    drain();
    find_widget(mgr_win.upcast_ref(), "cat-editor-name")
        .downcast::<gtk::Entry>()
        .unwrap()
        .set_text("ว่าง");
    find_widget(mgr_win.upcast_ref(), "cat-editor-save-btn")
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    drain();
    click_tab("custom-2");
    assert_eq!(
        state.side_stack.visible_child_name().as_deref(),
        Some("empty")
    );
    assert_eq!(
        state.side_empty.text().as_str(),
        crate::i18n::t("cat_empty")
    );

    // Deleting active custom category falls back to "all".
    {
        let mut cfg = state.config.borrow_mut();
        cfg.chat_categories.delete_custom("custom-2").unwrap();
        cfg.save(&data);
    }
    categories::rebuild_category_bar(&state);
    refresh_chat_visibility(&state);
    drain();
    assert_eq!(
        state.config.borrow().chat_categories.active_category_id,
        "all"
    );
    assert_eq!(
        state.side_stack.visible_child_name().as_deref(),
        Some("list")
    );
    mgr_win.close();
    drain();

    // 7. Right-click u-alice -> activate item 3 ("chat-categories") -> inline-create "VIP".
    activate_visible_item(&state, "u-alice", 3);
    drain();
    let assign_win = state
        .category_assign_ui
        .borrow()
        .clone()
        .expect("quick-assign dialog opens from right-click menu");
    find_widget(assign_win.upcast_ref(), "cat-assign-quick-entry")
        .downcast::<gtk::Entry>()
        .unwrap()
        .set_text("VIP");
    find_widget(assign_win.upcast_ref(), "cat-assign-quick-add-btn")
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    drain();
    assert!(
        AppConfig::load(&data)
            .chat_categories
            .custom_categories()
            .any(|c| c.display_name() == "VIP"
                && c.custom_mids() == Some(&["u-alice".to_string()][..]))
    );
    assign_win.close();
    drain();

    // 8. Compact sidebar hides tab bar and reveals compact category button + popover.
    state.sidebar_paned.set_position(80);
    apply_sidebar_compact(&state, 80);
    drain();
    assert!(!state.category_bar_row.is_visible());
    assert!(state.compact_category_btn.is_visible());
    state.compact_category_btn.emit_clicked();
    drain();
    assert!(state.compact_category_popover.is_visible());
    state.compact_category_popover.popdown();
    drain();

    state.window.destroy();
    state.discord.shutdown();
    for name in [
        "hide-chat",
        "mute-chat",
        "pin-chat",
        "chat-categories",
        "rename-friend",
    ] {
        app.remove_action(name);
    }
    drain();
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
fn composer_key_classification_distinguishes_shift_enter_from_enter() {
    assert_eq!(
        classify_composer_key(gdk::Key::Return, gdk::ModifierType::empty()),
        ComposerReturnAction::Send
    );
    assert_eq!(
        classify_composer_key(gdk::Key::KP_Enter, gdk::ModifierType::empty()),
        ComposerReturnAction::Send
    );
    assert_eq!(
        classify_composer_key(gdk::Key::Return, gdk::ModifierType::SHIFT_MASK),
        ComposerReturnAction::InsertNewline
    );
    assert_eq!(
        classify_composer_key(gdk::Key::KP_Enter, gdk::ModifierType::SHIFT_MASK),
        ComposerReturnAction::InsertNewline
    );
    assert_eq!(
        classify_composer_key(
            gdk::Key::Return,
            gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK
        ),
        ComposerReturnAction::Ignore
    );
    assert_eq!(
        classify_composer_key(gdk::Key::a, gdk::ModifierType::SHIFT_MASK),
        ComposerReturnAction::Ignore
    );
}

#[test]
#[ignore = "requires a native GTK display"]
fn gtk_composer_shift_enter_inserts_newline_and_enter_sends() {
    use glib::translate::IntoGlib;

    let (temp, _, _app, state) = chat_fixture("composer-keys", "dev.linegtk.ComposerKeysFixture");
    let log = temp.join("requests.jsonl");
    std::fs::write(
        temp.join("protocol/line-gtk-protocol"),
        format!(
            "#!/bin/sh\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; done\n",
            log.display()
        ),
    )
    .unwrap();
    state.sidecar.restart().unwrap();
    wire_actions(&state);
    state.stack.set_visible_child_name("shell");
    *state.session_ready.borrow_mut() = true;
    *state.current_chat.borrow_mut() = Some("u11111111111111111111111111111111".into());
    state.window.present();
    wait_for(|| state.composer.is_mapped());

    assert!(state.composer_placeholder.is_visible());
    set_composer_text(&state.composer, "line 1");
    drain();
    assert!(!state.composer_placeholder.is_visible());
    let buffer = state.composer.buffer();
    buffer.place_cursor(&buffer.end_iter());

    let dispatch_key = |key: gdk::Key, mods: gdk::ModifierType| -> bool {
        let controllers = state.composer.observe_controllers();
        for i in 0..controllers.n_items() {
            if let Some(ctrl) = controllers.item(i).and_downcast::<gtk::EventControllerKey>()
                && ctrl.propagation_phase() == gtk::PropagationPhase::Capture
                && ctrl.emit_by_name::<bool>("key-pressed", &[&key.into_glib(), &0u32, &mods])
            {
                return true;
            }
        }
        false
    };

    // Shift+Return inserts a newline without sending.
    assert!(dispatch_key(gdk::Key::Return, gdk::ModifierType::SHIFT_MASK));
    buffer.insert_at_cursor("line 2");
    drain();
    assert_eq!(composer_text(&state.composer), "line 1\nline 2");
    assert!(std::fs::read_to_string(&log).unwrap_or_default().is_empty());

    // Plain Return sends the multi-line message and clears the composer.
    assert!(dispatch_key(gdk::Key::Return, gdk::ModifierType::empty()));
    wait_for(|| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("send_message")
    });
    let request: serde_json::Value = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|r| r["method"] == "send_message")
        .unwrap();
    assert_eq!(request["params"]["text"], "line 1\nline 2");
    assert_eq!(composer_text(&state.composer), "");
    assert!(state.composer_placeholder.is_visible());

    state.window.destroy();
    state.discord.shutdown();
    drain();
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
#[ignore = "requires a GTK display"]
fn gtk_friend_rename_context_menus_dialog_and_live_sync() {
    let (temp, _, app, state) = chat_fixture("friend-rename", "dev.linegtk.FriendRenameFixture");
    let log = temp.join("requests.jsonl");
    std::fs::write(
        temp.join("protocol/line-gtk-protocol"),
        format!(
            "#!/bin/sh\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; done\n",
            log.display()
        ),
    )
    .unwrap();
    state.sidecar.restart().unwrap();
    wire_actions(&state);
    *state.session_ready.borrow_mut() = true;
    *state.restored_last_chat.borrow_mut() = true;
    state.stack.set_visible_child_name("shell");
    state.window.set_default_size(1000, 700);
    state.window.present();

    let mut alice = chat("u-alice", 200);
    alice.name = "Alice".into();
    alice.kind = "dm".into();
    let mut bob = chat("u-bob", 100);
    bob.name = "Bob".into();
    bob.kind = "dm".into();
    let mut group = chat("c-group", 50);
    group.name = "Team".into();
    group.kind = "group".into();
    apply_chats(&state, vec![alice.clone(), bob.clone(), group], false);
    state.current_chat.borrow_mut().replace("u-alice".into());
    state.chat_title.set_text("Alice");
    select_sidebar_chat(&state, Some("u-alice"));

    // 1. FriendsUi right-click: section header shows no popover, friend row shows 1-item Rename menu.
    let renamed_friends = Rc::new(RefCell::new(Vec::<ChatInfo>::new()));
    let renamed_capture = renamed_friends.clone();
    let ui = friends::open_friends(
        &state.window,
        friends::FriendsDeps {
            sidecar: state.sidecar.clone(),
            toast: Rc::new(|_| {}),
            on_open: Rc::new(|_| {}),
            on_rename: Rc::new(move |friend| {
                renamed_capture.borrow_mut().push(friend);
            }),
            request_list: Rc::new(|| {}),
        },
    );
    friends::apply_friends(&ui, vec![alice.clone(), bob.clone()]);
    wait_for(|| {
        ui.list
            .row_at_index(1)
            .is_some_and(|r| r.is_mapped() && r.height() > 0)
    });
    assert!(ui.row_mids.borrow()[0].is_none());
    assert_eq!(ui.row_mids.borrow()[1].as_deref(), Some("u-alice"));

    let friend_gesture = ui
        .list
        .observe_controllers()
        .iter::<glib::Object>()
        .filter_map(Result::ok)
        .find_map(|c| {
            c.downcast::<gtk::GestureClick>()
                .ok()
                .filter(|g| g.button() == 3)
        })
        .expect("friends list has right-click gesture");

    let header_row = ui.list.row_at_index(0).unwrap();
    let header_pt = header_row
        .compute_point(&ui.list, &gtk::graphene::Point::new(12.0, 6.0))
        .unwrap();
    friend_gesture.emit_by_name::<()>(
        "pressed",
        &[&1i32, &(header_pt.x() as f64), &(header_pt.y() as f64)],
    );
    drain();
    let header_popover = descendants(ui.list.upcast_ref()).into_iter().find_map(|w| {
        w.downcast::<gtk::PopoverMenu>()
            .ok()
            .filter(|p| p.is_visible())
    });
    assert!(
        header_popover.is_none(),
        "right-clicking a section header must not open a PopoverMenu"
    );

    let friend_row = ui.list.row_at_index(1).unwrap();
    let friend_pt = friend_row
        .compute_point(&ui.list, &gtk::graphene::Point::new(12.0, 12.0))
        .unwrap();
    friend_gesture.emit_by_name::<()>(
        "pressed",
        &[&1i32, &(friend_pt.x() as f64), &(friend_pt.y() as f64)],
    );
    drain();
    let popover = descendants(ui.list.upcast_ref())
        .into_iter()
        .find_map(|w| {
            w.downcast::<gtk::PopoverMenu>()
                .ok()
                .filter(|p| p.is_visible())
        })
        .expect("right-clicking a friend row opens visible PopoverMenu");
    let buttons: Vec<_> = descendants(popover.upcast_ref())
        .into_iter()
        .filter(|w| w.type_().name() == "GtkModelButton")
        .collect();
    assert_eq!(buttons.len(), 1);
    assert!(buttons[0].is_mapped());
    assert!(buttons[0].is_sensitive());
    assert!(buttons[0].activate());
    drain();
    assert!(!popover.is_visible());
    assert!(popover.parent().is_none());
    assert_eq!(renamed_friends.borrow().len(), 1);
    assert_eq!(renamed_friends.borrow()[0].mid, "u-alice");

    *state.friends_ui.borrow_mut() = Some(ui);

    // 2. open_rename_friend_dialog pre-fills current name; editing & clicking Save closes dialog.
    open_rename_friend_dialog(&state, &state.window, "u-alice");
    drain();
    let dialog = state
        .rename_friend_ui
        .borrow()
        .clone()
        .expect("rename dialog stored in state");
    assert_eq!(dialog.widget_name(), "friend-rename-window");
    let dialog_widgets = descendants(dialog.upcast_ref());
    let entry = dialog_widgets
        .iter()
        .find_map(|w| {
            w.downcast_ref::<gtk::Entry>()
                .filter(|e| e.widget_name() == "friend-rename-entry")
                .cloned()
        })
        .expect("rename entry exists");
    assert_eq!(entry.text(), "Alice");
    entry.set_text("  Zara  ");
    let save_btn = dialog_widgets
        .iter()
        .find_map(|w| {
            w.downcast_ref::<gtk::Button>()
                .filter(|b| b.widget_name() == "friend-rename-save")
                .cloned()
        })
        .expect("rename save button exists");
    save_btn.emit_clicked();
    drain();
    assert!(!dialog.is_visible());
    assert!(state.rename_friend_ui.borrow().is_none());
    wait_for(|| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("rename_friend")
    });
    let request: serde_json::Value = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|r| r["method"] == "rename_friend")
        .unwrap();
    assert_eq!(request["params"]["mid"], "u-alice");
    assert_eq!(request["params"]["name"], "Zara");

    // 3. Sidebar right-click on DM shows 5 items, item 4 opens rename dialog, ChatUpsert syncs everywhere.
    activate_visible_item(&state, "u-alice", 4);
    let sidebar_dialog = state
        .rename_friend_ui
        .borrow()
        .clone()
        .expect("sidebar item 4 opens rename dialog");
    assert_eq!(sidebar_dialog.widget_name(), "friend-rename-window");
    sidebar_dialog.close();
    drain();
    assert!(state.rename_friend_ui.borrow().is_none());

    let mut renamed_chat = alice.clone();
    renamed_chat.name = "Zara".into();
    handle_event(&state, ProtocolEvent::ChatUpsert { chat: renamed_chat });
    drain();

    let sidebar_row = row(&state, "u-alice");
    let sidebar_label = descendants(sidebar_row.upcast_ref())
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Label>().ok())
        .find(|label| label.has_css_class("line-chat-name"))
        .unwrap();
    assert_eq!(sidebar_label.text(), "Zara");
    assert_eq!(state.chat_title.text(), "Zara");
    {
        let friends_ui_ref = state.friends_ui.borrow();
        let ui = friends_ui_ref.as_ref().unwrap();
        assert_eq!(
            ui.friends
                .borrow()
                .iter()
                .find(|f| f.mid == "u-alice")
                .unwrap()
                .name,
            "Zara"
        );
        let friend_labels: Vec<String> = descendants(ui.list.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Label>().ok())
            .map(|l| l.text().to_string())
            .collect();
        assert!(friend_labels.iter().any(|t| t == "Zara"));
        assert!(friend_labels.iter().any(|t| t == "Z"));
    }

    if let Some(ui) = state.friends_ui.borrow_mut().take() {
        ui.window.close();
    }
    state.window.destroy();
    state.discord.shutdown();
    for name in [
        "hide-chat",
        "mute-chat",
        "pin-chat",
        "chat-categories",
        "rename-friend",
    ] {
        app.remove_action(name);
    }
    drain();
    std::fs::remove_dir_all(temp).unwrap();
}
