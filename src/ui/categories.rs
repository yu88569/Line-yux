use super::*;
use crate::chat_categories::{
    BuiltInCategory, ChatCategory, ChatCategoryKind, ChatKind, MAX_CATEGORY_NAME_CHARS,
    MoveDirection, classify_chat,
};
use crate::i18n;

#[derive(Clone, Debug, PartialEq, Eq)]
enum EditorMode {
    Create,
    Edit { category_id: String },
}

#[derive(Clone)]
pub(super) struct CategoryManagerUi {
    pub window: gtk::Window,
    stack: gtk::Stack,
    list_title: gtk::Label,
    list_desc: gtk::Label,
    list_new_btn: gtk::Button,
    list_box: gtk::ListBox,
    reset_btn: gtk::Button,
    editor_title: gtk::Label,
    editor_back_btn: gtk::Button,
    editor_save_btn: gtk::Button,
    editor_name_heading: gtk::Label,
    editor_name_entry: gtk::Entry,
    editor_error: gtk::Label,
    editor_picker_heading: gtk::Label,
    editor_selected_label: gtk::Label,
    editor_clear_btn: gtk::Button,
    editor_search: gtk::SearchEntry,
    editor_chat_list: gtk::ListBox,
    editor_empty_label: gtk::Label,
    editor_mode: Rc<RefCell<EditorMode>>,
    editor_selected_mids: Rc<RefCell<HashSet<String>>>,
    editor_row_meta: Rc<RefCell<Vec<(String, String, gtk::CheckButton)>>>,
}

pub(super) fn wire_controls(state: &AppState) {
    let s = state.clone();
    state.category_manage_btn.connect_clicked(move |_| {
        open_manager(&s);
    });

    let s = state.clone();
    state.compact_category_btn.connect_clicked(move |_| {
        populate_compact_category_popover(&s);
        s.compact_category_popover.popup();
    });
}

pub(super) fn close_windows(state: &AppState) {
    if let Some(ui) = state.category_manager_ui.borrow_mut().take() {
        ui.window.close();
    }
    if let Some(win) = state.category_assign_ui.borrow_mut().take() {
        win.close();
    }
}

pub(super) fn apply_language(state: &AppState) {
    state
        .category_manage_btn
        .set_tooltip_text(Some(&i18n::t("cat_manage")));
    rebuild_category_bar(state);
    if let Some(ui) = state.category_manager_ui.borrow().clone() {
        apply_manager_language(&ui);
        render_manager_list(state, &ui);
        if ui.stack.visible_child_name().as_deref() == Some("editor") {
            let mode = ui.editor_mode.borrow().clone();
            let title_key = match mode {
                EditorMode::Create => "cat_create_title",
                EditorMode::Edit { .. } => "cat_edit_title",
            };
            ui.editor_title.set_text(&i18n::t(title_key));
            update_editor_selection_label(&ui);
        }
    }
}

pub(super) fn rebuild_category_bar(state: &AppState) {
    while let Some(child) = state.category_tabs.first_child() {
        state.category_tabs.remove(&child);
    }
    state.category_unread_badges.borrow_mut().clear();

    let (visible_cats, active_id, active_name) = {
        let cfg = state.config.borrow();
        let active = cfg.chat_categories.active_category();
        let active_id = active.id.clone();
        let active_name = active.display_name();
        let cats: Vec<(String, String)> = cfg
            .chat_categories
            .visible_categories()
            .map(|c| (c.id.clone(), c.display_name()))
            .collect();
        (cats, active_id, active_name)
    };

    for (cat_id, display_name) in visible_cats {
        let is_active = cat_id == active_id;
        let btn = gtk::Button::builder()
            .can_focus(false)
            .focus_on_click(false)
            .css_classes(if is_active {
                vec!["line-cat-tab", "line-cat-tab-active"]
            } else {
                vec!["line-cat-tab"]
            })
            .build();
        btn.set_widget_name(&format!("cat-tab-{cat_id}"));
        btn.set_tooltip_text(Some(&display_name));

        let inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(5)
            .valign(gtk::Align::Center)
            .build();
        let label = gtk::Label::builder()
            .label(&display_name)
            .single_line_mode(true)
            .build();
        let badge = gtk::Label::builder()
            .label("")
            .visible(false)
            .css_classes(["line-cat-unread"])
            .build();
        inner.append(&label);
        inner.append(&badge);
        btn.set_child(Some(&inner));

        state
            .category_unread_badges
            .borrow_mut()
            .insert(cat_id.clone(), badge);

        let s = state.clone();
        let id = cat_id.clone();
        btn.connect_clicked(move |_| {
            select_category(&s, &id);
        });
        state.category_tabs.append(&btn);
    }

    state
        .compact_category_btn
        .set_tooltip_text(Some(&active_name));
    refresh_category_badges(state);
}

pub(super) fn refresh_category_badges(state: &AppState) {
    let counts: Vec<(String, i64)> = {
        let cfg = state.config.borrow();
        let chats = state.chats.borrow();
        let visible: Vec<&ChatCategory> = cfg.chat_categories.visible_categories().collect();
        let custom_sets: Vec<Option<HashSet<&str>>> = visible
            .iter()
            .map(|cat| match &cat.kind {
                ChatCategoryKind::BuiltIn { .. } => None,
                ChatCategoryKind::Custom { chat_mids, .. } => {
                    Some(chat_mids.iter().map(String::as_str).collect())
                }
            })
            .collect();
        let mut totals = vec![0i64; visible.len()];
        for chat in chats.iter() {
            if chat.unread <= 0 || cfg.chat_hidden(&chat.mid) {
                continue;
            }
            let kind = classify_chat(chat);
            for (idx, cat) in visible.iter().enumerate() {
                let matched = match (&cat.kind, &custom_sets[idx]) {
                    (ChatCategoryKind::BuiltIn { builtin }, _) => match builtin {
                        BuiltInCategory::All => true,
                        BuiltInCategory::Friends => kind == ChatKind::Friend,
                        BuiltInCategory::Groups => kind == ChatKind::Group,
                        BuiltInCategory::OfficialAccounts => kind == ChatKind::OfficialAccount,
                        BuiltInCategory::OpenChat => kind == ChatKind::OpenChat,
                    },
                    (ChatCategoryKind::Custom { .. }, Some(set)) => set.contains(chat.mid.as_str()),
                    (ChatCategoryKind::Custom { .. }, None) => false,
                };
                if matched {
                    totals[idx] += chat.unread;
                }
            }
        }
        visible
            .into_iter()
            .zip(totals)
            .map(|(cat, unread)| (cat.id.clone(), unread))
            .collect()
    };

    let badges = state.category_unread_badges.borrow();
    for (id, unread) in counts {
        if let Some(badge) = badges.get(&id) {
            if unread > 0 {
                let text = if unread > 99 {
                    "99+".to_string()
                } else {
                    unread.to_string()
                };
                badge.set_text(&text);
                badge.set_visible(true);
            } else {
                badge.set_text("");
                badge.set_visible(false);
            }
        }
    }
}

pub(super) fn select_category(state: &AppState, id: &str) {
    let active_name = {
        let mut cfg = state.config.borrow_mut();
        if cfg.chat_categories.active_category_id == id {
            None
        } else if cfg.chat_categories.set_active(id) {
            cfg.save_async(&state.data_dir);
            Some(cfg.chat_categories.active_category().display_name())
        } else {
            None
        }
    };
    if let Some(active_name) = active_name {
        let target_name = format!("cat-tab-{id}");
        let mut child = state.category_tabs.first_child();
        while let Some(w) = child {
            if w.widget_name() == target_name {
                w.add_css_class("line-cat-tab-active");
            } else {
                w.remove_css_class("line-cat-tab-active");
            }
            child = w.next_sibling();
        }
        state
            .compact_category_btn
            .set_tooltip_text(Some(&active_name));
        filter_chat_rows_only(state);
    }
}

fn populate_compact_category_popover(state: &AppState) {
    let container = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .css_classes(["line-compact-cat-list"])
        .build();

    let items: Vec<(String, String, bool, i64)> = {
        let cfg = state.config.borrow();
        let chats = state.chats.borrow();
        let active_id = cfg.chat_categories.active_category().id.clone();
        cfg.chat_categories
            .visible_categories()
            .map(|cat| {
                let unread = cfg
                    .chat_categories
                    .unread_count(cat, &chats, |mid| cfg.chat_hidden(mid));
                (
                    cat.id.clone(),
                    cat.display_name(),
                    cat.id == active_id,
                    unread,
                )
            })
            .collect()
    };

    for (cat_id, name, active, unread) in items {
        let btn = gtk::Button::builder()
            .css_classes(["flat", "line-compact-cat-item"])
            .build();
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let check = gtk::Image::from_icon_name("object-select-symbolic");
        check.set_pixel_size(14);
        check.set_opacity(if active { 1.0 } else { 0.0 });
        let label = gtk::Label::builder()
            .label(&name)
            .xalign(0.0)
            .hexpand(true)
            .build();
        row.append(&check);
        row.append(&label);
        if unread > 0 {
            let badge = gtk::Label::builder()
                .label(if unread > 99 {
                    "99+".into()
                } else {
                    unread.to_string()
                })
                .css_classes(["line-cat-unread"])
                .build();
            row.append(&badge);
        }
        btn.set_child(Some(&row));

        let s = state.clone();
        let pop = state.compact_category_popover.clone();
        btn.connect_clicked(move |_| {
            pop.popdown();
            select_category(&s, &cat_id);
        });
        container.append(&btn);
    }

    container.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let manage_btn = gtk::Button::builder()
        .css_classes(["flat", "line-compact-cat-item"])
        .build();
    let manage_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    manage_row.append(&gtk::Image::from_icon_name("folder-new-symbolic"));
    manage_row.append(
        &gtk::Label::builder()
            .label(i18n::t("cat_manage_short"))
            .xalign(0.0)
            .hexpand(true)
            .build(),
    );
    manage_btn.set_child(Some(&manage_row));
    {
        let s = state.clone();
        let pop = state.compact_category_popover.clone();
        manage_btn.connect_clicked(move |_| {
            pop.popdown();
            open_manager(&s);
        });
    }
    container.append(&manage_btn);

    state.compact_category_popover.set_child(Some(&container));
}

pub(super) fn open_manager(state: &AppState) {
    if let Some(existing) = state.category_manager_ui.borrow().clone()
        && (existing.window.is_visible() || existing.window.is_mapped())
    {
        render_manager_list(state, &existing);
        existing.stack.set_visible_child_name("list");
        existing.window.present();
        return;
    }
    *state.category_manager_ui.borrow_mut() = None;

    let window = gtk::Window::builder()
        .transient_for(&state.window)
        .modal(true)
        .default_width(520)
        .default_height(600)
        .title(i18n::t("cat_manage"))
        .css_classes(["line-cat-window"])
        .build();

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::SlideLeftRight)
        .transition_duration(if state.config.borrow().animations {
            160
        } else {
            0
        })
        .hexpand(true)
        .vexpand(true)
        .build();

    // ---- List page ----
    let list_page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .build();

    let list_title = gtk::Label::builder()
        .label(i18n::t("cat_manage"))
        .css_classes(["heading"])
        .build();
    let list_header = libadwaita::HeaderBar::builder()
        .title_widget(&list_title)
        .build();
    let list_new_btn = gtk::Button::builder()
        .css_classes(["suggested-action"])
        .build();
    list_new_btn.set_widget_name("cat-manager-new-btn");
    let new_btn_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .build();
    new_btn_box.append(&gtk::Image::from_icon_name("list-add-symbolic"));
    new_btn_box.append(&gtk::Label::new(Some(&i18n::t("cat_new"))));
    list_new_btn.set_child(Some(&new_btn_box));
    list_header.pack_end(&list_new_btn);
    list_page.append(&list_header);

    let list_body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(12)
        .vexpand(true)
        .build();

    let list_desc = gtk::Label::builder()
        .label(i18n::t("cat_manage_desc"))
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    list_body.append(&list_desc);

    let list_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    let list_box = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    list_scroll.set_child(Some(&list_box));
    list_body.append(&list_scroll);

    let footer = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .halign(gtk::Align::End)
        .build();
    let reset_btn = gtk::Button::builder()
        .label(i18n::t("cat_reset_defaults"))
        .css_classes(["flat"])
        .build();
    reset_btn.set_widget_name("cat-manager-reset-btn");
    footer.append(&reset_btn);
    list_body.append(&footer);

    list_page.append(&list_body);

    // ---- Editor page ----
    let editor_page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .build();

    let editor_title = gtk::Label::builder()
        .label(i18n::t("cat_create_title"))
        .css_classes(["heading"])
        .build();
    let editor_header = libadwaita::HeaderBar::builder()
        .title_widget(&editor_title)
        .build();
    let editor_back_btn = gtk::Button::builder()
        .icon_name("go-previous-symbolic")
        .tooltip_text(i18n::t("cat_back"))
        .build();
    let editor_save_btn = gtk::Button::builder()
        .label(i18n::t("cat_save"))
        .css_classes(["suggested-action"])
        .build();
    editor_save_btn.set_widget_name("cat-editor-save-btn");
    editor_header.pack_start(&editor_back_btn);
    editor_header.pack_end(&editor_save_btn);
    editor_page.append(&editor_header);

    let editor_body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(16)
        .vexpand(true)
        .build();

    let editor_name_heading = gtk::Label::builder()
        .label(i18n::t("cat_name_label"))
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    let editor_name_entry = gtk::Entry::builder()
        .placeholder_text(i18n::t("cat_name_placeholder"))
        .max_length(MAX_CATEGORY_NAME_CHARS as i32)
        .build();
    editor_name_entry.set_widget_name("cat-editor-name");
    let editor_error = gtk::Label::builder()
        .label("")
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .css_classes(["line-cat-error"])
        .build();

    editor_body.append(&editor_name_heading);
    editor_body.append(&editor_name_entry);
    editor_body.append(&editor_error);

    let picker_header = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .margin_top(6)
        .build();
    let editor_picker_heading = gtk::Label::builder()
        .label(i18n::t("cat_select_chats"))
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["heading"])
        .build();
    let editor_selected_label = gtk::Label::builder()
        .label("")
        .css_classes(["dim-label", "caption"])
        .build();
    let editor_clear_btn = gtk::Button::builder()
        .label(i18n::t("cat_clear_selection"))
        .css_classes(["flat"])
        .sensitive(false)
        .build();
    picker_header.append(&editor_picker_heading);
    picker_header.append(&editor_selected_label);
    picker_header.append(&editor_clear_btn);
    editor_body.append(&picker_header);

    let editor_search = gtk::SearchEntry::builder()
        .placeholder_text(i18n::t("cat_search_chats"))
        .css_classes(["line-search"])
        .build();
    editor_body.append(&editor_search);

    let editor_empty_label = gtk::Label::builder()
        .label(i18n::t("cat_no_chats_to_pick"))
        .css_classes(["dim-label"])
        .margin_top(24)
        .visible(false)
        .build();
    let editor_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    let editor_chat_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["line-cat-picker-list"])
        .build();
    editor_scroll.set_child(Some(&editor_chat_list));

    editor_body.append(&editor_empty_label);
    editor_body.append(&editor_scroll);
    editor_page.append(&editor_body);

    stack.add_named(&list_page, Some("list"));
    stack.add_named(&editor_page, Some("editor"));
    stack.set_visible_child_name("list");

    window.set_child(Some(&stack));

    let ui = CategoryManagerUi {
        window: window.clone(),
        stack: stack.clone(),
        list_title,
        list_desc,
        list_new_btn: list_new_btn.clone(),
        list_box,
        reset_btn: reset_btn.clone(),
        editor_title,
        editor_back_btn: editor_back_btn.clone(),
        editor_save_btn: editor_save_btn.clone(),
        editor_name_heading,
        editor_name_entry: editor_name_entry.clone(),
        editor_error,
        editor_picker_heading,
        editor_selected_label,
        editor_clear_btn: editor_clear_btn.clone(),
        editor_search: editor_search.clone(),
        editor_chat_list: editor_chat_list.clone(),
        editor_empty_label,
        editor_mode: Rc::new(RefCell::new(EditorMode::Create)),
        editor_selected_mids: Rc::new(RefCell::new(HashSet::new())),
        editor_row_meta: Rc::new(RefCell::new(Vec::new())),
    };

    // Escape returns to list from editor, or closes window from list.
    {
        let stack2 = stack.clone();
        let win2 = window.clone();
        let esc = gtk::EventControllerKey::new();
        esc.set_propagation_phase(gtk::PropagationPhase::Capture);
        esc.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                if stack2.visible_child_name().as_deref() == Some("editor") {
                    stack2.set_visible_child_name("list");
                } else {
                    win2.close();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(esc);
    }

    {
        let s = state.clone();
        let ui2 = ui.clone();
        list_new_btn.connect_clicked(move |_| {
            open_editor_create(&s, &ui2);
        });
    }

    {
        let s = state.clone();
        let ui2 = ui.clone();
        reset_btn.connect_clicked(move |_| {
            {
                let mut cfg = s.config.borrow_mut();
                cfg.chat_categories.reset_defaults();
                cfg.save(&s.data_dir);
            }
            rebuild_category_bar(&s);
            refresh_chat_visibility(&s);
            render_manager_list(&s, &ui2);
            toast(&s, &i18n::t("cat_reset_done"));
        });
    }

    {
        let stack2 = stack.clone();
        editor_back_btn.connect_clicked(move |_| {
            stack2.set_visible_child_name("list");
        });
    }

    {
        let s = state.clone();
        let ui2 = ui.clone();
        editor_save_btn.connect_clicked(move |_| {
            save_editor(&s, &ui2);
        });
    }

    {
        let s = state.clone();
        let ui2 = ui.clone();
        editor_name_entry.connect_activate(move |_| {
            save_editor(&s, &ui2);
        });
    }

    {
        let ui2 = ui.clone();
        editor_name_entry.connect_changed(move |_| {
            ui2.editor_error.set_visible(false);
        });
    }

    {
        let ui2 = ui.clone();
        editor_clear_btn.connect_clicked(move |_| {
            ui2.editor_selected_mids.borrow_mut().clear();
            let checks: Vec<gtk::CheckButton> = ui2
                .editor_row_meta
                .borrow()
                .iter()
                .map(|(_, _, chk)| chk.clone())
                .collect();
            for chk in checks {
                chk.set_active(false);
            }
            update_editor_selection_label(&ui2);
        });
    }

    {
        let ui2 = ui.clone();
        editor_search.connect_search_changed(move |entry| {
            filter_editor_chats(&ui2, &entry.text());
        });
    }

    {
        let ui2 = ui.clone();
        editor_chat_list.connect_row_activated(move |_, row| {
            let idx = row.index();
            if idx < 0 {
                return;
            }
            let chk = ui2
                .editor_row_meta
                .borrow()
                .get(idx as usize)
                .map(|(_, _, c)| c.clone());
            if let Some(chk) = chk {
                chk.set_active(!chk.is_active());
            }
        });
    }

    {
        let s = state.clone();
        window.connect_destroy(move |_| {
            *s.category_manager_ui.borrow_mut() = None;
        });
    }

    *state.category_manager_ui.borrow_mut() = Some(ui.clone());
    render_manager_list(state, &ui);
    window.present();
}

fn apply_manager_language(ui: &CategoryManagerUi) {
    ui.window.set_title(Some(&i18n::t("cat_manage")));
    ui.list_title.set_text(&i18n::t("cat_manage"));
    ui.list_desc.set_text(&i18n::t("cat_manage_desc"));
    if let Some(child) = ui.list_new_btn.child()
        && let Ok(bx) = child.downcast::<gtk::Box>()
        && let Some(last) = bx.last_child()
        && let Ok(lbl) = last.downcast::<gtk::Label>()
    {
        lbl.set_text(&i18n::t("cat_new"));
    }
    ui.reset_btn.set_label(&i18n::t("cat_reset_defaults"));
    ui.editor_back_btn
        .set_tooltip_text(Some(&i18n::t("cat_back")));
    ui.editor_save_btn.set_label(&i18n::t("cat_save"));
    ui.editor_name_heading.set_text(&i18n::t("cat_name_label"));
    ui.editor_name_entry
        .set_placeholder_text(Some(&i18n::t("cat_name_placeholder")));
    ui.editor_picker_heading
        .set_text(&i18n::t("cat_select_chats"));
    ui.editor_clear_btn
        .set_label(&i18n::t("cat_clear_selection"));
    ui.editor_search
        .set_placeholder_text(Some(&i18n::t("cat_search_chats")));
    ui.editor_empty_label
        .set_text(&i18n::t("cat_no_chats_to_pick"));
}

fn render_manager_list(state: &AppState, ui: &CategoryManagerUi) {
    clear_list(&ui.list_box);

    let snapshot: Vec<(ChatCategory, usize)> = {
        let cfg = state.config.borrow();
        let chats = state.chats.borrow();
        cfg.chat_categories
            .categories
            .iter()
            .map(|cat| {
                let count = if cat.is_builtin() {
                    cfg.chat_categories
                        .chat_count(cat, &chats, |mid| cfg.chat_hidden(mid))
                } else {
                    cat.custom_mids().map_or(0, <[String]>::len)
                };
                (cat.clone(), count)
            })
            .collect()
    };

    let total = snapshot.len();
    for (idx, (cat, count)) in snapshot.into_iter().enumerate() {
        let row = gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .build();
        row.set_widget_name(&format!("cat-mgr-row-{}", cat.id));

        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_start(12)
            .margin_end(12)
            .margin_top(10)
            .margin_bottom(10)
            .build();

        let text_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();

        let title_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let name_lbl = gtk::Label::builder()
            .label(cat.display_name())
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        let badge = gtk::Label::builder()
            .label(if cat.is_builtin() {
                i18n::t("cat_badge_default")
            } else {
                i18n::t("cat_badge_custom")
            })
            .css_classes(if cat.is_builtin() {
                vec!["line-cat-badge"]
            } else {
                vec!["line-cat-badge", "line-cat-badge-custom"]
            })
            .valign(gtk::Align::Center)
            .build();
        title_row.append(&name_lbl);
        title_row.append(&badge);

        let sub_text = if cat.is_builtin() {
            i18n::tf("cat_chat_count", &[("n", &count.to_string())])
        } else {
            i18n::tf("cat_member_count", &[("n", &count.to_string())])
        };
        let sub_lbl = gtk::Label::builder()
            .label(&sub_text)
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .build();

        text_col.append(&title_row);
        text_col.append(&sub_lbl);
        outer.append(&text_col);

        if cat.is_all() {
            let always_lbl = gtk::Label::builder()
                .label(i18n::t("cat_always_shown"))
                .css_classes(["dim-label", "caption"])
                .valign(gtk::Align::Center)
                .build();
            outer.append(&always_lbl);
        } else {
            let controls = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(4)
                .valign(gtk::Align::Center)
                .build();

            let up_btn = gtk::Button::builder()
                .icon_name("go-up-symbolic")
                .tooltip_text(i18n::t("cat_move_up"))
                .sensitive(idx > 1)
                .css_classes(["flat", "circular"])
                .build();
            up_btn.set_widget_name(&format!("cat-up-{}", cat.id));
            {
                let s = state.clone();
                let ui2 = ui.clone();
                let id = cat.id.clone();
                up_btn.connect_clicked(move |_| {
                    let moved = {
                        let mut cfg = s.config.borrow_mut();
                        let ok = cfg.chat_categories.move_category(&id, MoveDirection::Up);
                        if ok {
                            cfg.save(&s.data_dir);
                        }
                        ok
                    };
                    if moved {
                        rebuild_category_bar(&s);
                        render_manager_list(&s, &ui2);
                    }
                });
            }

            let down_btn = gtk::Button::builder()
                .icon_name("go-down-symbolic")
                .tooltip_text(i18n::t("cat_move_down"))
                .sensitive(idx + 1 < total)
                .css_classes(["flat", "circular"])
                .build();
            down_btn.set_widget_name(&format!("cat-down-{}", cat.id));
            {
                let s = state.clone();
                let ui2 = ui.clone();
                let id = cat.id.clone();
                down_btn.connect_clicked(move |_| {
                    let moved = {
                        let mut cfg = s.config.borrow_mut();
                        let ok = cfg.chat_categories.move_category(&id, MoveDirection::Down);
                        if ok {
                            cfg.save(&s.data_dir);
                        }
                        ok
                    };
                    if moved {
                        rebuild_category_bar(&s);
                        render_manager_list(&s, &ui2);
                    }
                });
            }

            let vis_switch = gtk::Switch::builder()
                .active(cat.visible)
                .tooltip_text(i18n::t("cat_show_tab"))
                .valign(gtk::Align::Center)
                .margin_start(4)
                .margin_end(4)
                .build();
            vis_switch.set_widget_name(&format!("cat-vis-{}", cat.id));
            {
                let s = state.clone();
                let id = cat.id.clone();
                vis_switch.connect_active_notify(move |sw| {
                    let active = sw.is_active();
                    let ok = {
                        let mut cfg = s.config.borrow_mut();
                        let res = cfg.chat_categories.set_visible(&id, active);
                        if res.is_ok() {
                            cfg.save(&s.data_dir);
                        }
                        res.is_ok()
                    };
                    if ok {
                        rebuild_category_bar(&s);
                        refresh_chat_visibility(&s);
                    }
                });
            }

            controls.append(&up_btn);
            controls.append(&down_btn);
            controls.append(&vis_switch);

            if !cat.is_builtin() {
                let edit_btn = gtk::Button::builder()
                    .icon_name("document-edit-symbolic")
                    .tooltip_text(i18n::t("cat_edit"))
                    .css_classes(["flat", "circular"])
                    .build();
                edit_btn.set_widget_name(&format!("cat-edit-{}", cat.id));
                {
                    let s = state.clone();
                    let ui2 = ui.clone();
                    let id = cat.id.clone();
                    edit_btn.connect_clicked(move |_| {
                        open_editor_edit(&s, &ui2, &id);
                    });
                }

                let del_btn = gtk::Button::builder()
                    .icon_name("user-trash-symbolic")
                    .tooltip_text(i18n::t("cat_delete"))
                    .css_classes(["flat", "circular", "destructive-action"])
                    .build();
                del_btn.set_widget_name(&format!("cat-del-{}", cat.id));
                {
                    let s = state.clone();
                    let ui2 = ui.clone();
                    let id = cat.id.clone();
                    let name = cat.display_name();
                    del_btn.connect_clicked(move |_| {
                        confirm_delete_category(&s, &ui2, &id, &name);
                    });
                }

                controls.append(&edit_btn);
                controls.append(&del_btn);
            }

            outer.append(&controls);
        }

        row.set_child(Some(&outer));
        ui.list_box.append(&row);
    }
}

fn confirm_delete_category(
    state: &AppState,
    ui: &CategoryManagerUi,
    category_id: &str,
    category_name: &str,
) {
    let dialog = libadwaita::AlertDialog::new(
        Some(&i18n::tf(
            "cat_delete_confirm_title",
            &[("name", category_name)],
        )),
        Some(&i18n::t("cat_delete_confirm_body")),
    );
    dialog.add_response("cancel", &i18n::t("cancel"));
    dialog.add_response("delete", &i18n::t("cat_delete_confirm_action"));
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.set_response_appearance("delete", libadwaita::ResponseAppearance::Destructive);

    let s = state.clone();
    let ui2 = ui.clone();
    let id = category_id.to_string();
    let name = category_name.to_string();
    dialog.connect_response(None, move |_, response| {
        if response != "delete" {
            return;
        }
        let deleted = {
            let mut cfg = s.config.borrow_mut();
            let res = cfg.chat_categories.delete_custom(&id);
            if res.is_ok() {
                cfg.save(&s.data_dir);
            }
            res.is_ok()
        };
        if deleted {
            rebuild_category_bar(&s);
            refresh_chat_visibility(&s);
            render_manager_list(&s, &ui2);
            toast(&s, &i18n::tf("cat_deleted", &[("name", &name)]));
        }
    });
    dialog.present(Some(&ui.window));
}

fn open_editor_create(state: &AppState, ui: &CategoryManagerUi) {
    *ui.editor_mode.borrow_mut() = EditorMode::Create;
    ui.editor_title.set_text(&i18n::t("cat_create_title"));
    ui.editor_name_entry.set_text("");
    ui.editor_error.set_visible(false);
    ui.editor_search.set_text("");
    ui.editor_selected_mids.borrow_mut().clear();
    populate_editor_chats(state, ui);
    ui.stack.set_visible_child_name("editor");
    ui.editor_name_entry.grab_focus();
}

fn open_editor_edit(state: &AppState, ui: &CategoryManagerUi, category_id: &str) {
    let existing = {
        let cfg = state.config.borrow();
        cfg.chat_categories.find(category_id).and_then(|cat| {
            cat.custom_mids()
                .map(|mids| (cat.display_name(), mids.to_vec()))
        })
    };
    let Some((name, mids)) = existing else {
        return;
    };

    *ui.editor_mode.borrow_mut() = EditorMode::Edit {
        category_id: category_id.to_string(),
    };
    ui.editor_title.set_text(&i18n::t("cat_edit_title"));
    ui.editor_name_entry.set_text(&name);
    ui.editor_error.set_visible(false);
    ui.editor_search.set_text("");
    {
        let mut sel = ui.editor_selected_mids.borrow_mut();
        sel.clear();
        sel.extend(mids);
    }
    populate_editor_chats(state, ui);
    ui.stack.set_visible_child_name("editor");
    ui.editor_name_entry.grab_focus();
}

fn populate_editor_chats(state: &AppState, ui: &CategoryManagerUi) {
    clear_list(&ui.editor_chat_list);
    ui.editor_row_meta.borrow_mut().clear();

    let chats: Vec<ChatInfo> = {
        let cfg = state.config.borrow();
        state
            .chats
            .borrow()
            .iter()
            .filter(|c| !cfg.chat_hidden(&c.mid))
            .cloned()
            .collect()
    };

    ui.editor_empty_label.set_visible(chats.is_empty());

    let selected_snapshot = ui.editor_selected_mids.borrow().clone();
    for chat in chats {
        let row = gtk::ListBoxRow::builder()
            .activatable(true)
            .selectable(false)
            .build();
        row.set_widget_name(&format!("cat-pick-{}", chat.mid));

        let box_ = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .margin_start(8)
            .margin_end(8)
            .margin_top(6)
            .margin_bottom(6)
            .build();

        let check = gtk::CheckButton::builder()
            .active(selected_snapshot.contains(&chat.mid))
            .valign(gtk::Align::Center)
            .build();
        check.set_widget_name(&format!("cat-pick-check-{}", chat.mid));
        {
            let selected = ui.editor_selected_mids.clone();
            let ui2 = ui.clone();
            let mid = chat.mid.clone();
            check.connect_toggled(move |chk| {
                if chk.is_active() {
                    selected.borrow_mut().insert(mid.clone());
                } else {
                    selected.borrow_mut().remove(&mid);
                }
                update_editor_selection_label(&ui2);
            });
        }

        let avatar_frame = gtk::Box::builder()
            .width_request(36)
            .height_request(36)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .css_classes(["line-avatar-frame", "line-avatar-xs"])
            .build();
        let avatar = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .width_request(36)
            .height_request(36)
            .css_classes(["line-avatar", "line-avatar-xs"])
            .build();
        if let Some(path) = chat.avatar_path.as_deref()
            && std::path::Path::new(path).exists()
        {
            attach_texture_async(avatar.clone(), path.to_string(), 72);
        }
        avatar_frame.append(&avatar);

        let text_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        let name_lbl = gtk::Label::builder()
            .label(&chat.name)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        let kind_lbl = gtk::Label::builder()
            .label(i18n::t(classify_chat(&chat).i18n_key()))
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .build();
        text_col.append(&name_lbl);
        text_col.append(&kind_lbl);

        box_.append(&check);
        box_.append(&avatar_frame);
        box_.append(&text_col);
        row.set_child(Some(&box_));
        ui.editor_chat_list.append(&row);
        ui.editor_row_meta
            .borrow_mut()
            .push((chat.mid, chat.name.to_lowercase(), check));
    }

    update_editor_selection_label(ui);
}

fn filter_editor_chats(ui: &CategoryManagerUi, query: &str) {
    let q = query.trim().to_lowercase();
    let meta = ui.editor_row_meta.borrow();
    for (idx, (mid, name_lower, _)) in meta.iter().enumerate() {
        if let Some(row) = ui.editor_chat_list.row_at_index(idx as i32) {
            let visible =
                q.is_empty() || name_lower.contains(&q) || mid.to_lowercase().contains(&q);
            row.set_visible(visible);
        }
    }
}

fn update_editor_selection_label(ui: &CategoryManagerUi) {
    let n = ui.editor_selected_mids.borrow().len();
    ui.editor_selected_label
        .set_text(&i18n::tf("cat_selected_count", &[("n", &n.to_string())]));
    ui.editor_clear_btn.set_sensitive(n > 0);
}

fn save_editor(state: &AppState, ui: &CategoryManagerUi) {
    let raw_name = ui.editor_name_entry.text().to_string();
    let trimmed = raw_name.trim().to_string();
    let mode = ui.editor_mode.borrow().clone();

    // Preserve deterministic member order: visible chat order first, then any preserved unloaded mids.
    let selected = ui.editor_selected_mids.borrow().clone();
    let mut ordered_mids: Vec<String> = ui
        .editor_row_meta
        .borrow()
        .iter()
        .filter(|(mid, _, _)| selected.contains(mid))
        .map(|(mid, _, _)| mid.clone())
        .collect();
    let mut extra: Vec<String> = selected
        .into_iter()
        .filter(|mid| !ordered_mids.contains(mid))
        .collect();
    extra.sort();
    ordered_mids.extend(extra);

    let result = {
        let mut cfg = state.config.borrow_mut();
        let res = match &mode {
            EditorMode::Create => cfg
                .chat_categories
                .create_custom(&raw_name, ordered_mids)
                .map(|_| ()),
            EditorMode::Edit { category_id } => {
                cfg.chat_categories
                    .update_custom(category_id, &raw_name, ordered_mids)
            }
        };
        if res.is_ok() {
            cfg.save(&state.data_dir);
        }
        res
    };

    match result {
        Ok(()) => {
            ui.editor_error.set_visible(false);
            rebuild_category_bar(state);
            refresh_chat_visibility(state);
            render_manager_list(state, ui);
            ui.stack.set_visible_child_name("list");
            let toast_key = match mode {
                EditorMode::Create => "cat_created",
                EditorMode::Edit { .. } => "cat_updated",
            };
            toast(state, &i18n::tf(toast_key, &[("name", &trimmed)]));
        }
        Err(err) => {
            ui.editor_error.set_text(&i18n::t(err.i18n_key()));
            ui.editor_error.set_visible(true);
            ui.editor_name_entry.grab_focus();
        }
    }
}

pub(super) fn open_assign_dialog(state: &AppState, mid: &str) {
    if let Some(prev) = state.category_assign_ui.borrow_mut().take() {
        prev.close();
    }

    let (chat_name, chat_kind_key) = {
        let chats = state.chats.borrow();
        match chats.iter().find(|c| c.mid == mid) {
            Some(c) => (
                if c.name.is_empty() {
                    c.mid.clone()
                } else {
                    c.name.clone()
                },
                classify_chat(c).i18n_key(),
            ),
            None => (mid.to_string(), "cat_kind_friend"),
        }
    };

    let window = gtk::Window::builder()
        .transient_for(&state.window)
        .modal(true)
        .default_width(380)
        .default_height(440)
        .title(i18n::t("cat_assign_title"))
        .css_classes(["line-cat-window"])
        .build();
    window.set_widget_name("cat-assign-window");

    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .build();
    let header = libadwaita::HeaderBar::builder()
        .title_widget(
            &gtk::Label::builder()
                .label(i18n::t("cat_assign_title"))
                .css_classes(["heading"])
                .build(),
        )
        .build();
    root.append(&header);

    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(14)
        .vexpand(true)
        .build();

    let name_lbl = gtk::Label::builder()
        .label(&chat_name)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["title-4"])
        .build();
    let default_info = gtk::Label::builder()
        .label(i18n::tf(
            "cat_assign_default_info",
            &[("kind", &i18n::t(chat_kind_key))],
        ))
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    body.append(&name_lbl);
    body.append(&default_info);

    let empty_lbl = gtk::Label::builder()
        .label(i18n::t("cat_assign_empty"))
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .margin_top(8)
        .margin_bottom(8)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    let list_box = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    scroll.set_child(Some(&list_box));

    body.append(&empty_lbl);
    body.append(&scroll);

    let quick_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    let quick_entry = gtk::Entry::builder()
        .placeholder_text(i18n::t("cat_quick_add_placeholder"))
        .max_length(MAX_CATEGORY_NAME_CHARS as i32)
        .hexpand(true)
        .build();
    quick_entry.set_widget_name("cat-assign-quick-entry");
    let quick_add_btn = gtk::Button::builder()
        .label(i18n::t("add"))
        .css_classes(["suggested-action"])
        .build();
    quick_add_btn.set_widget_name("cat-assign-quick-add-btn");
    quick_row.append(&quick_entry);
    quick_row.append(&quick_add_btn);

    let quick_err = gtk::Label::builder()
        .label("")
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .css_classes(["line-cat-error"])
        .build();

    let manage_all_btn = gtk::Button::builder()
        .label(i18n::t("cat_manage_all"))
        .css_classes(["flat"])
        .halign(gtk::Align::End)
        .build();

    body.append(&quick_row);
    body.append(&quick_err);
    body.append(&manage_all_btn);
    root.append(&body);
    window.set_child(Some(&root));

    let populate_assign_list = {
        let state = state.clone();
        let list_box = list_box.clone();
        let empty_lbl = empty_lbl.clone();
        let scroll = scroll.clone();
        let target_mid = mid.to_string();
        Rc::new(move || {
            clear_list(&list_box);
            let customs: Vec<(String, String, bool)> = {
                let cfg = state.config.borrow();
                cfg.chat_categories
                    .custom_categories()
                    .map(|cat| {
                        (
                            cat.id.clone(),
                            cat.display_name(),
                            cfg.chat_categories.chat_in_custom(&cat.id, &target_mid),
                        )
                    })
                    .collect()
            };
            let is_empty = customs.is_empty();
            empty_lbl.set_visible(is_empty);
            scroll.set_visible(!is_empty);

            for (cat_id, name, member) in customs {
                let row = gtk::ListBoxRow::builder()
                    .activatable(false)
                    .selectable(false)
                    .build();
                let hbox = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(10)
                    .margin_start(12)
                    .margin_end(12)
                    .margin_top(8)
                    .margin_bottom(8)
                    .build();
                let chk = gtk::CheckButton::builder()
                    .active(member)
                    .label(&name)
                    .hexpand(true)
                    .build();
                chk.set_widget_name(&format!("cat-assign-check-{cat_id}"));
                {
                    let s = state.clone();
                    let cid = cat_id.clone();
                    let mid_c = target_mid.clone();
                    chk.connect_toggled(move |_| {
                        let ok = {
                            let mut cfg = s.config.borrow_mut();
                            let res = cfg.chat_categories.toggle_chat_in_custom(&cid, &mid_c);
                            if res.is_ok() {
                                cfg.save(&s.data_dir);
                            }
                            res.is_ok()
                        };
                        if ok {
                            refresh_chat_visibility(&s);
                            if let Some(mgr) = s.category_manager_ui.borrow().clone() {
                                render_manager_list(&s, &mgr);
                            }
                        }
                    });
                }
                hbox.append(&chk);
                row.set_child(Some(&hbox));
                list_box.append(&row);
            }
        })
    };

    populate_assign_list();

    let submit_quick_add = {
        let s = state.clone();
        let entry = quick_entry.clone();
        let err_lbl = quick_err.clone();
        let refresh = populate_assign_list.clone();
        let target_mid = mid.to_string();
        Rc::new(move || {
            let raw = entry.text().to_string();
            let trimmed = raw.trim().to_string();
            let res = {
                let mut cfg = s.config.borrow_mut();
                let res = cfg
                    .chat_categories
                    .create_custom(&raw, vec![target_mid.clone()]);
                if res.is_ok() {
                    cfg.save(&s.data_dir);
                }
                res
            };
            match res {
                Ok(_) => {
                    err_lbl.set_visible(false);
                    entry.set_text("");
                    rebuild_category_bar(&s);
                    refresh_chat_visibility(&s);
                    refresh();
                    if let Some(mgr) = s.category_manager_ui.borrow().clone() {
                        render_manager_list(&s, &mgr);
                    }
                    toast(&s, &i18n::tf("cat_created", &[("name", &trimmed)]));
                }
                Err(err) => {
                    err_lbl.set_text(&i18n::t(err.i18n_key()));
                    err_lbl.set_visible(true);
                    entry.grab_focus();
                }
            }
        })
    };

    {
        let submit = submit_quick_add.clone();
        quick_add_btn.connect_clicked(move |_| submit());
    }
    {
        let submit = submit_quick_add.clone();
        quick_entry.connect_activate(move |_| submit());
    }
    {
        let err_lbl = quick_err.clone();
        quick_entry.connect_changed(move |_| err_lbl.set_visible(false));
    }
    {
        let s = state.clone();
        let win2 = window.clone();
        manage_all_btn.connect_clicked(move |_| {
            win2.close();
            open_manager(&s);
        });
    }
    {
        let win2 = window.clone();
        let esc = gtk::EventControllerKey::new();
        esc.set_propagation_phase(gtk::PropagationPhase::Capture);
        esc.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                win2.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(esc);
    }
    {
        let s = state.clone();
        let win_weak = window.downgrade();
        window.connect_destroy(move |_| {
            let mut slot = s.category_assign_ui.borrow_mut();
            if slot
                .as_ref()
                .is_some_and(|w| win_weak.upgrade().is_some_and(|cur| w == &cur))
            {
                *slot = None;
            }
        });
    }

    *state.category_assign_ui.borrow_mut() = Some(window.clone());
    window.present();
}
