use crate::i18n;
use crate::protocol::ChatInfo;
use crate::sidecar::Sidecar;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

pub struct FriendsUi {
    pub window: gtk::Window,
    pub list: gtk::ListBox,
    pub stack: gtk::Stack,
    pub empty: gtk::Label,
    pub search: gtk::SearchEntry,
    pub avatars: Rc<RefCell<HashMap<String, gtk::Picture>>>,
    pub friends: Rc<RefCell<Vec<ChatInfo>>>,
    /// Parallel to list rows: None = section header, Some(mid) = friend.
    pub row_mids: Rc<RefCell<Vec<Option<String>>>>,
}

pub struct FriendsDeps {
    pub sidecar: Rc<Sidecar>,
    pub toast: Rc<dyn Fn(&str)>,
    pub on_open: Rc<dyn Fn(ChatInfo)>,
    pub on_rename: Rc<dyn Fn(ChatInfo)>,
    pub request_list: Rc<dyn Fn()>,
}

const THAI_CONSONANTS: &str = "กขฃคฅฆงจฉชซฌญฎฏฐฑฒณดตถทธนบปผฝพฟภมยรลวศษสหฬอฮ";

pub fn open_friends(parent: &impl IsA<gtk::Window>, deps: FriendsDeps) -> FriendsUi {
    let window = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .default_width(420)
        .default_height(560)
        .title(i18n::t("friends"))
        .build();

    let header = libadwaita::HeaderBar::builder()
        .title_widget(
            &gtk::Label::builder()
                .label(i18n::t("friends"))
                .css_classes(["heading"])
                .build(),
        )
        .build();

    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .build();
    root.append(&header);

    let search = gtk::SearchEntry::builder()
        .placeholder_text(i18n::t("friends_search"))
        .hexpand(true)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(8)
        .css_classes(["line-search"])
        .build();

    let stack = gtk::Stack::builder().vexpand(true).hexpand(true).build();
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["line-friend-list"])
        .build();
    scroll.set_child(Some(&list));

    let loading = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .valign(gtk::Align::Center)
        .halign(gtk::Align::Center)
        .build();
    let spin = gtk::Spinner::builder().spinning(true).build();
    spin.set_size_request(28, 28);
    loading.append(&spin);
    loading.append(
        &gtk::Label::builder()
            .label(i18n::t("loading_friends"))
            .css_classes(["dim-label"])
            .build(),
    );

    let empty = gtk::Label::builder()
        .label(i18n::t("no_friends"))
        .css_classes(["dim-label", "title-4"])
        .justify(gtk::Justification::Center)
        .build();

    stack.add_named(&loading, Some("loading"));
    stack.add_named(&scroll, Some("list"));
    stack.add_named(&empty, Some("empty"));
    stack.set_visible_child_name("loading");

    let add_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(16)
        .css_classes(["line-friend-add"])
        .build();
    add_box.append(
        &gtk::Label::builder()
            .label(i18n::t("add_friend"))
            .xalign(0.0)
            .css_classes(["heading"])
            .build(),
    );
    let add_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    let id_entry = gtk::Entry::builder()
        .placeholder_text(i18n::t("line_id"))
        .hexpand(true)
        .build();
    let add_btn = gtk::Button::builder()
        .label(i18n::t("add"))
        .css_classes(["suggested-action"])
        .build();
    add_row.append(&id_entry);
    add_row.append(&add_btn);
    add_box.append(&add_row);

    {
        let sidecar = deps.sidecar.clone();
        let toast = deps.toast.clone();
        let id_entry2 = id_entry.clone();
        let request_list = deps.request_list.clone();
        add_btn.connect_clicked(move |_| {
            let userid = id_entry2.text().trim().to_string();
            if userid.is_empty() {
                toast(&i18n::t("enter_line_id"));
                return;
            }
            match sidecar.add_friend(&userid) {
                Ok(_) => {
                    toast(&i18n::t("friend_ok"));
                    id_entry2.set_text("");
                    request_list();
                }
                Err(e) => toast(&i18n::tf("friend_failed", &[("error", &e.to_string())])),
            }
        });
    }

    root.append(&search);
    root.append(&stack);
    root.append(&add_box);
    window.set_child(Some(&root));

    // Plain GtkWindow does not close on Escape; SearchEntry/Entry also eat Esc.
    // Capture-phase handler makes Esc always dismiss this modal.
    {
        let window2 = window.clone();
        let esc = gtk::EventControllerKey::new();
        esc.set_propagation_phase(gtk::PropagationPhase::Capture);
        esc.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                window2.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(esc);
    }

    let friends = Rc::new(RefCell::new(Vec::<ChatInfo>::new()));
    let avatars = Rc::new(RefCell::new(HashMap::<String, gtk::Picture>::new()));
    let row_mids = Rc::new(RefCell::new(Vec::<Option<String>>::new()));

    {
        let list2 = list.clone();
        let friends2 = friends.clone();
        let row_mids2 = row_mids.clone();
        search.connect_search_changed(move |entry| {
            filter_friend_rows_inner(&list2, &friends2, &row_mids2, &entry.text());
        });
    }

    {
        let group = gio::SimpleActionGroup::new();
        let rename = gio::SimpleAction::new("rename", Some(glib::VariantTy::STRING));
        let on_rename = deps.on_rename.clone();
        let friends2 = friends.clone();
        rename.connect_activate(move |_, param| {
            let Some(mid) = param.and_then(|v| v.str()) else {
                return;
            };
            if let Some(friend) = friends2.borrow().iter().find(|f| f.mid == mid).cloned() {
                on_rename(friend);
            }
        });
        group.add_action(&rename);
        list.insert_action_group("friend", Some(&group));

        let gesture = gtk::GestureClick::new();
        gesture.set_button(3);
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
        let list2 = list.clone();
        let row_mids2 = row_mids.clone();
        gesture.connect_pressed(move |gesture, _, x, y| {
            let Some(row) = list2.row_at_y(y as i32) else {
                return;
            };
            let idx = row.index();
            if idx < 0 {
                return;
            }
            let mid = row_mids2.borrow().get(idx as usize).and_then(|m| m.clone());
            let Some(mid) = mid else {
                return;
            };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let menu = gio::Menu::new();
            let item = gio::MenuItem::new(Some(&i18n::t("rename_friend")), None);
            item.set_action_and_target_value(Some("friend.rename"), Some(&mid.to_variant()));
            menu.append_item(&item);
            show_friend_context_popover(&list2, &menu, x, y);
        });
        list.add_controller(gesture);
    }

    {
        let on_open = deps.on_open.clone();
        let friends2 = friends.clone();
        let row_mids2 = row_mids.clone();
        let window2 = window.clone();
        list.connect_row_activated(move |_, row| {
            let idx = row.index();
            if idx < 0 {
                return;
            }
            let mid = row_mids2.borrow().get(idx as usize).and_then(|m| m.clone());
            let Some(mid) = mid else { return };
            if let Some(friend) = friends2.borrow().iter().find(|f| f.mid == mid).cloned() {
                on_open(friend);
                window2.close();
            }
        });
    }

    window.present();

    FriendsUi {
        window,
        list,
        stack,
        empty,
        search,
        avatars,
        friends,
        row_mids,
    }
}

pub fn apply_friends(ui: &FriendsUi, mut friends: Vec<ChatInfo>) {
    friends.sort_by_cached_key(|f| (friend_sort_key(&f.name), f.mid.clone()));
    *ui.friends.borrow_mut() = friends.clone();
    ui.avatars.borrow_mut().clear();
    ui.row_mids.borrow_mut().clear();
    while let Some(row) = ui.list.row_at_index(0) {
        ui.list.remove(&row);
    }

    if friends.is_empty() {
        ui.stack.set_visible_child_name("empty");
        return;
    }
    ui.stack.set_visible_child_name("list");

    let mut last_bucket: Option<String> = None;
    for friend in &friends {
        let bucket = letter_bucket(&friend.name);
        if last_bucket.as_deref() != Some(bucket.as_str()) {
            append_section_header(ui, &bucket);
            last_bucket = Some(bucket);
        }
        append_friend_row(ui, friend);
    }

    filter_friend_rows(ui);
}

fn append_section_header(ui: &FriendsUi, letter: &str) {
    let row = gtk::ListBoxRow::builder()
        .selectable(false)
        .activatable(false)
        .css_classes(["line-friend-section-row"])
        .build();
    let label = gtk::Label::builder()
        .label(letter)
        .xalign(0.0)
        .css_classes(["line-friend-section"])
        .build();
    row.set_child(Some(&label));
    ui.list.append(&row);
    ui.row_mids.borrow_mut().push(None);
}

fn append_friend_row(ui: &FriendsUi, friend: &ChatInfo) {
    let row = gtk::ListBoxRow::builder()
        .css_classes(["line-friend-row"])
        .build();
    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .margin_start(12)
        .margin_end(12)
        .margin_top(8)
        .margin_bottom(8)
        .build();

    let avatar_frame = gtk::Box::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["line-avatar-frame", "line-avatar-sm"])
        .build();
    let avatar = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .width_request(40)
        .height_request(40)
        .css_classes(["line-avatar", "line-avatar-sm"])
        .build();
    if let Some(path) = friend.avatar_path.as_deref()
        && std::path::Path::new(path).exists()
    {
        super::media::attach_texture_async(avatar.clone(), path.to_string(), 80);
    }
    avatar_frame.append(&avatar);
    ui.avatars.borrow_mut().insert(friend.mid.clone(), avatar);

    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    text.append(
        &gtk::Label::builder()
            .label(&friend.name)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build(),
    );
    let sub = if friend.kind.eq_ignore_ascii_case("bot") {
        i18n::t("friend_bot")
    } else {
        i18n::t("friend_tap_chat")
    };
    text.append(
        &gtk::Label::builder()
            .label(&sub)
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .build(),
    );

    box_.append(&avatar_frame);
    box_.append(&text);
    row.set_child(Some(&box_));
    ui.list.append(&row);
    ui.row_mids.borrow_mut().push(Some(friend.mid.clone()));
}

fn filter_friend_rows(ui: &FriendsUi) {
    filter_friend_rows_inner(&ui.list, &ui.friends, &ui.row_mids, &ui.search.text());
}

fn filter_friend_rows_inner(
    list: &gtk::ListBox,
    friends: &Rc<RefCell<Vec<ChatInfo>>>,
    row_mids: &Rc<RefCell<Vec<Option<String>>>>,
    query: &str,
) {
    let q = query.to_lowercase();
    let mids = row_mids.borrow();
    let friends = friends.borrow();

    let by_mid: HashMap<&str, &ChatInfo> = if q.is_empty() {
        HashMap::new()
    } else {
        friends.iter().map(|f| (f.mid.as_str(), f)).collect()
    };

    let mut rows: Vec<gtk::Widget> = Vec::with_capacity(mids.len());
    let mut child = list.first_child();
    while let Some(w) = child {
        let next = w.next_sibling();
        rows.push(w);
        child = next;
    }

    // First pass: visibility of friend rows.
    let mut visible_friend = vec![false; mids.len()];
    for (i, mid) in mids.iter().enumerate() {
        let Some(mid) = mid else { continue };
        let show = q.is_empty()
            || by_mid.get(mid.as_str()).is_some_and(|f| {
                f.name.to_lowercase().contains(&q) || f.mid.to_lowercase().contains(&q)
            });
        visible_friend[i] = show;
        if let Some(row) = rows.get(i) {
            row.set_visible(show);
        }
    }

    // Second pass: show a section header if any following friends (until next header) match.
    let mut i = 0;
    while i < mids.len() {
        if mids[i].is_some() {
            i += 1;
            continue;
        }
        let mut any = false;
        let mut j = i + 1;
        while j < mids.len() && mids[j].is_some() {
            if visible_friend[j] {
                any = true;
            }
            j += 1;
        }
        if let Some(row) = rows.get(i) {
            row.set_visible(q.is_empty() || any);
        }
        i = j;
    }
}

/// Sort: Thai ก–ฮ, then A–Z, then digits/#, then other.
fn friend_sort_key(name: &str) -> (u8, u32, String) {
    let bucket = letter_bucket(name);
    let (group, ord) = bucket_ord(&bucket);
    (group, ord, name.to_lowercase())
}

fn bucket_ord(bucket: &str) -> (u8, u32) {
    if bucket.chars().count() == 1 {
        let ch = bucket.chars().next().unwrap();
        if let Some(pos) = THAI_CONSONANTS.chars().position(|c| c == ch) {
            return (0, pos as u32);
        }
        if ch.is_ascii_uppercase() {
            return (1, (ch as u32) - ('A' as u32));
        }
    }
    if bucket == "#" {
        return (2, 0);
    }
    (3, 0)
}

fn letter_bucket(name: &str) -> String {
    let Some(ch) = first_index_char(name) else {
        return "#".into();
    };
    if THAI_CONSONANTS.contains(ch) {
        return ch.to_string();
    }
    // Thai leading vowels → following consonant when possible.
    if "เแโใไ".contains(ch) {
        if let Some(cons) = following_thai_consonant(name) {
            return cons.to_string();
        }
        return ch.to_string();
    }
    // Other Thai letters (vowels / tones used as first glyph) → #
    if is_thai(ch) {
        return "#".into();
    }
    if ch.is_ascii_alphabetic() {
        return ch.to_ascii_uppercase().to_string();
    }
    if ch.is_ascii_digit() {
        return "#".into();
    }
    "#".into()
}

fn first_index_char(name: &str) -> Option<char> {
    for ch in name.chars() {
        if ch.is_whitespace() {
            continue;
        }
        // Skip common emoji / symbol ranges used as name prefixes.
        if is_decorative(ch) {
            continue;
        }
        return Some(ch);
    }
    name.chars().find(|c| !c.is_whitespace())
}

fn following_thai_consonant(name: &str) -> Option<char> {
    let mut seen_lead = false;
    for ch in name.chars() {
        if ch.is_whitespace() || is_decorative(ch) {
            continue;
        }
        if !seen_lead {
            if "เแโใไ".contains(ch) {
                seen_lead = true;
                continue;
            }
            return None;
        }
        if THAI_CONSONANTS.contains(ch) {
            return Some(ch);
        }
        if is_thai(ch) {
            continue;
        }
        break;
    }
    None
}

fn is_thai(ch: char) -> bool {
    ('\u{0E00}'..='\u{0E7F}').contains(&ch)
}

fn is_decorative(ch: char) -> bool {
    matches!(
        ch,
        '\u{2600}'..='\u{27BF}'
            | '\u{1F300}'..='\u{1FAFF}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{200D}'
            | '\u{20E3}'
            | '•' | '·' | '|' | '~' | '-' | '_' | '.'
    ) || ch.is_ascii_punctuation()
}

pub fn set_friends_loading(ui: &FriendsUi) {
    ui.stack.set_visible_child_name("loading");
}

fn show_friend_context_popover(
    list: &gtk::ListBox,
    menu: &gio::Menu,
    x: f64,
    y: f64,
) -> gtk::PopoverMenu {
    let popover = gtk::PopoverMenu::from_model(Some(menu));
    popover.set_has_arrow(false);
    popover.set_parent(list);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    let weak = popover.downgrade();
    let destroy_handler = RefCell::new(Some(list.connect_destroy(move |_| {
        if let Some(p) = weak.upgrade()
            && p.parent().is_some()
        {
            p.unparent();
        }
    })));
    let weak_list = list.downgrade();
    popover.connect_closed(move |p| {
        if let Some(handler) = destroy_handler.borrow_mut().take()
            && let Some(list) = weak_list.upgrade()
        {
            list.disconnect(handler);
        }
        let p = p.clone();
        glib::idle_add_local_once(move || {
            if p.parent().is_some() {
                p.unparent();
            }
        });
    });
    popover.popup();
    popover
}

pub fn open_rename_dialog(
    parent: &impl IsA<gtk::Window>,
    friend: &ChatInfo,
    on_submit: Rc<dyn Fn(String)>,
) -> gtk::Window {
    let title = i18n::t("rename_friend_title");
    let window = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .default_width(380)
        .resizable(false)
        .title(&title)
        .build();
    window.set_widget_name("friend-rename-window");

    let header = libadwaita::HeaderBar::builder()
        .title_widget(
            &gtk::Label::builder()
                .label(&title)
                .css_classes(["heading"])
                .build(),
        )
        .build();

    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .build();
    root.append(&header);

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_start(16)
        .margin_end(16)
        .margin_top(16)
        .margin_bottom(16)
        .build();

    let entry = gtk::Entry::builder()
        .text(&friend.name)
        .placeholder_text(i18n::t("rename_friend_placeholder"))
        .hexpand(true)
        .build();
    entry.set_widget_name("friend-rename-entry");

    let hint = gtk::Label::builder()
        .label(i18n::t("rename_friend_hint"))
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label", "caption"])
        .build();

    let btn_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .halign(gtk::Align::End)
        .margin_top(4)
        .build();

    let cancel_btn = gtk::Button::builder().label(i18n::t("cancel")).build();
    cancel_btn.set_widget_name("friend-rename-cancel");

    let save_btn = gtk::Button::builder()
        .label(i18n::t("save"))
        .css_classes(["suggested-action"])
        .build();
    save_btn.set_widget_name("friend-rename-save");

    btn_row.append(&cancel_btn);
    btn_row.append(&save_btn);

    content.append(&entry);
    content.append(&hint);
    content.append(&btn_row);
    root.append(&content);
    window.set_child(Some(&root));

    {
        let win_weak = window.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(win) = win_weak.upgrade() {
                win.close();
            }
        });
    }

    let submitted = Rc::new(Cell::new(false));
    let do_submit: Rc<dyn Fn()> = {
        let entry2 = entry.clone();
        let win_weak = window.downgrade();
        let on_submit = on_submit.clone();
        let submitted = submitted.clone();
        Rc::new(move || {
            if submitted.replace(true) {
                return;
            }
            let new_name = entry2.text().trim().to_string();
            on_submit(new_name);
            if let Some(win) = win_weak.upgrade() {
                win.close();
            }
        })
    };

    {
        let submit = do_submit.clone();
        save_btn.connect_clicked(move |_| submit());
    }
    {
        let submit = do_submit.clone();
        entry.connect_activate(move |_| submit());
    }
    {
        let win_weak = window.downgrade();
        let esc = gtk::EventControllerKey::new();
        esc.set_propagation_phase(gtk::PropagationPhase::Capture);
        esc.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                if let Some(win) = win_weak.upgrade() {
                    win.close();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(esc);
    }

    window.present();
    entry.grab_focus();
    entry.select_region(0, -1);
    window
}

pub fn update_friend_name(ui: &FriendsUi, mid: &str, new_name: &str) {
    if new_name.is_empty() {
        return;
    }
    let updated = {
        let mut friends = ui.friends.borrow_mut();
        let Some(friend) = friends.iter_mut().find(|f| f.mid == mid) else {
            return;
        };
        if friend.name == new_name {
            return;
        }
        friend.name = new_name.to_string();
        friends.clone()
    };
    apply_friends(ui, updated);
}
