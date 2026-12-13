use super::*;
use crate::protocol::{
    CommentPage, CreateNoteCommentResult, NoteAttachments, NoteComment, NoteCommentAttachments,
    NoteItem, NotePage,
};
use std::rc::Weak;

#[derive(Clone, Debug, PartialEq, Eq)]
enum ListPhase {
    Unsupported(String),
    Loading,
    Ready,
    Empty,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PageState {
    Available,
    Loading,
    Failed(String),
    Exhausted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum EditorMode {
    Create,
    Edit { note_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum WriteState {
    Idle,
    Submitting,
    Failed {
        message: String,
        ambiguous_timeout: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewPage {
    List,
    Detail,
    Editor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CommentsPhase {
    Loading,
    Ready,
    Empty,
    Failed(String),
}

struct NotesModel {
    view: ViewPage,
    list_phase: ListPhase,
    list_page: PageState,
    list_gen: u64,
    notes: Vec<NoteItem>,
    seen_note_ids: HashSet<String>,
    list_cursor: Option<String>,
    visited_list_cursors: HashSet<String>,
    list_pagination_warning: Option<String>,

    selected_note: Option<NoteItem>,
    detail_gen: u64,
    detail_error: Option<String>,

    comments_phase: CommentsPhase,
    comments_page: PageState,
    comments_gen: u64,
    comments: Vec<NoteComment>,
    seen_comment_ids: HashSet<String>,
    comments_cursor: Option<String>,
    visited_comment_cursors: HashSet<String>,
    comment_write: WriteState,
    comment_write_gen: u64,

    editor_mode: EditorMode,
    editor_write: WriteState,
    editor_write_gen: u64,

    delete_write: WriteState,
    delete_write_gen: u64,
    confirm_dialog: Option<gtk::Window>,
}

impl Default for NotesModel {
    fn default() -> Self {
        Self {
            view: ViewPage::List,
            list_phase: ListPhase::Loading,
            list_page: PageState::Available,
            list_gen: 0,
            notes: Vec::new(),
            seen_note_ids: HashSet::new(),
            list_cursor: None,
            visited_list_cursors: HashSet::new(),
            list_pagination_warning: None,
            selected_note: None,
            detail_gen: 0,
            detail_error: None,
            comments_phase: CommentsPhase::Loading,
            comments_page: PageState::Available,
            comments_gen: 0,
            comments: Vec::new(),
            seen_comment_ids: HashSet::new(),
            comments_cursor: None,
            visited_comment_cursors: HashSet::new(),
            comment_write: WriteState::Idle,
            comment_write_gen: 0,
            editor_mode: EditorMode::Create,
            editor_write: WriteState::Idle,
            editor_write_gen: 0,
            delete_write: WriteState::Idle,
            delete_write_gen: 0,
            confirm_dialog: None,
        }
    }
}

pub(super) struct NotesSession {
    pub(super) window: gtk::Window,
    pub(super) chat_mid: String,
    view_stack: gtk::Stack,

    // List page widgets
    list_refresh_btn: gtk::Button,
    list_new_btn: gtk::Button,
    list_stack: gtk::Stack,
    list_box: gtk::ListBox,
    list_empty_label: gtk::Label,
    list_error_label: gtk::Label,
    list_error_retry_btn: gtk::Button,
    list_unsupported_label: gtk::Label,
    list_footer_status: gtk::Label,
    list_more_btn: gtk::Button,

    // Detail page widgets
    detail_back_btn: gtk::Button,
    detail_refresh_btn: gtk::Button,
    detail_edit_btn: gtk::Button,
    detail_delete_btn: gtk::Button,
    detail_author_label: gtk::Label,
    detail_time_label: gtk::Label,
    detail_body_label: gtk::Label,
    detail_attachments_box: gtk::Box,
    detail_links_box: gtk::Box,
    detail_banner: gtk::Label,
    detail_meta_label: gtk::Label,
    detail_error_label: gtk::Label,
    comments_heading: gtk::Label,
    comments_status_label: gtk::Label,
    comments_box: gtk::Box,
    comments_more_btn: gtk::Button,
    comment_composer_box: gtk::Box,
    comment_disabled_label: gtk::Label,
    comment_input: gtk::TextView,
    comment_send_btn: gtk::Button,
    comment_error_label: gtk::Label,
    comment_retry_btn: gtk::Button,

    // Editor page widgets
    editor_back_btn: gtk::Button,
    editor_title_label: gtk::Label,
    editor_submit_btn: gtk::Button,
    editor_input: gtk::TextView,
    editor_error_label: gtk::Label,
    editor_retry_btn: gtk::Button,

    model: RefCell<NotesModel>,
}

fn is_valid_hex32(rest: &str) -> bool {
    rest.len() == 32 && rest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn unsupported_chat_reason(chat_mid: &str, chat_kind: &str) -> Option<String> {
    if chat_kind.eq_ignore_ascii_case("bot") {
        return Some(crate::i18n::t("notes_unsupported_bot"));
    }
    if let Some(rest) = chat_mid.strip_prefix('r')
        && is_valid_hex32(rest)
    {
        return Some(crate::i18n::t("notes_unsupported_room"));
    }
    let supported = chat_mid
        .strip_prefix('c')
        .or_else(|| chat_mid.strip_prefix('u'))
        .is_some_and(is_valid_hex32);
    if !supported {
        return Some(crate::i18n::t("notes_unsupported_chat"));
    }
    None
}

fn is_timeout_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("timeout") || lower.contains("timed out") || lower.contains("aborterror")
}

fn localize_note_error(error: &str) -> String {
    match error.trim() {
        "notes_unsupported_chat" => crate::i18n::t("notes_unsupported_chat"),
        "note_not_owner" => crate::i18n::t("notes_edit_disabled"),
        "note_rich_edit_unsupported" => crate::i18n::t("notes_edit_rich_disabled"),
        "note_edit_not_allowed" => crate::i18n::t("notes_edit_disabled"),
        "note_text_empty" => crate::i18n::t("notes_empty_text"),
        "protocol_offline" => crate::i18n::t("protocol_offline"),
        other => other.to_string(),
    }
}

fn format_note_time(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return String::new();
    }
    let secs = ts_ms / 1000;
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|utc| {
            let local = utc.with_timezone(&chrono::Local);
            local.format("%Y-%m-%d %H:%M").to_string()
        })
        .unwrap_or_default()
}

fn display_author(author_name: &str) -> String {
    let trimmed = author_name.trim();
    if trimmed.is_empty() {
        crate::i18n::t("notes_unknown_author")
    } else {
        trimmed.to_string()
    }
}

fn attachment_labels(attachments: &NoteAttachments) -> Vec<String> {
    let mut labels = Vec::new();
    if attachments.photo_count > 0 {
        labels.push(crate::i18n::tf(
            "notes_att_photos",
            &[("count", &attachments.photo_count.to_string())],
        ));
    }
    if attachments.video_count > 0 {
        labels.push(crate::i18n::tf(
            "notes_att_videos",
            &[("count", &attachments.video_count.to_string())],
        ));
    }
    if attachments.sticker_count > 0 {
        labels.push(crate::i18n::tf(
            "notes_att_stickers",
            &[("count", &attachments.sticker_count.to_string())],
        ));
    }
    if attachments.location_count > 0 {
        labels.push(crate::i18n::tf(
            "notes_att_locations",
            &[("count", &attachments.location_count.to_string())],
        ));
    }
    if attachments.has_link_preview {
        labels.push(crate::i18n::t("notes_att_link"));
    }
    if attachments.has_other_rich_content {
        labels.push(crate::i18n::t("notes_att_other"));
    }
    labels
}

fn comment_attachment_labels(attachments: &NoteCommentAttachments) -> Vec<String> {
    let mut labels = Vec::new();
    if attachments.photo_count > 0 {
        labels.push(crate::i18n::tf(
            "notes_att_photos",
            &[("count", &attachments.photo_count.to_string())],
        ));
    }
    if attachments.sticker_count > 0 {
        labels.push(crate::i18n::tf(
            "notes_att_stickers",
            &[("count", &attachments.sticker_count.to_string())],
        ));
    }
    if attachments.other_count > 0 {
        labels.push(crate::i18n::t("notes_att_other"));
    }
    labels
}

fn snippet_preview(note: &NoteItem) -> String {
    let trimmed = note.text.trim();
    if !trimmed.is_empty() {
        let mut lines = trimmed.lines().take(4).collect::<Vec<_>>().join("\n");
        if lines.chars().count() > 200 {
            lines = lines.chars().take(200).collect::<String>();
            lines.push('…');
        }
        return lines;
    }
    let badges = attachment_labels(&note.attachments);
    if !badges.is_empty() {
        return badges.join(" · ");
    }
    crate::i18n::t("notes_att_other")
}

fn text_view_string(view: &gtk::TextView) -> String {
    let buf = view.buffer();
    buf.text(&buf.start_iter(), &buf.end_iter(), false)
        .to_string()
}

fn set_text_view_string(view: &gtk::TextView, text: &str) {
    view.buffer().set_text(text);
}

fn clear_box(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn close_confirm_dialog(session: &NotesSession) {
    if let Some(dialog) = session.model.borrow_mut().confirm_dialog.take() {
        dialog.close();
    }
}

fn remove_window_session(state: &AppState, target: &NotesSession) {
    close_confirm_dialog(target);
    state
        .note_windows
        .borrow_mut()
        .retain(|s| !std::ptr::eq(Rc::as_ptr(s), target as *const NotesSession));
}

pub(super) fn open_notes(
    state: &AppState,
    chat_mid: &str,
    chat_name: &str,
    chat_kind: &str,
) -> Rc<NotesSession> {
    if let Some(existing) = state
        .note_windows
        .borrow()
        .iter()
        .find(|s| s.chat_mid == chat_mid && s.window.is_visible())
        .cloned()
    {
        existing.window.present();
        return existing;
    }

    let display_chat = if chat_name.trim().is_empty() {
        chat_mid
    } else {
        chat_name.trim()
    };
    let title = crate::i18n::tf("notes_title", &[("name", display_chat)]);
    let window = gtk::Window::builder()
        .title(&title)
        .transient_for(&state.window)
        .default_width(640)
        .default_height(680)
        .css_classes(["line-notes-window"])
        .build();

    let view_stack = gtk::Stack::builder()
        .hexpand(true)
        .vexpand(true)
        .transition_type(gtk::StackTransitionType::None)
        .build();

    // ---- List page ----
    let list_page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_start(14)
        .margin_end(14)
        .margin_top(12)
        .margin_bottom(12)
        .build();
    let list_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let list_title = gtk::Label::builder()
        .label(&title)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["title-4"])
        .build();
    let list_refresh_btn = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(crate::i18n::t("notes_refresh"))
        .css_classes(["flat", "circular"])
        .build();
    let list_new_btn = gtk::Button::builder()
        .label(crate::i18n::t("notes_new"))
        .css_classes(["suggested-action"])
        .build();
    let list_close_btn = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(crate::i18n::t("media_close"))
        .css_classes(["flat", "circular"])
        .build();
    list_header.append(&list_title);
    list_header.append(&list_refresh_btn);
    list_header.append(&list_new_btn);
    list_header.append(&list_close_btn);
    list_page.append(&list_header);

    let list_stack = gtk::Stack::builder().hexpand(true).vexpand(true).build();

    let list_loading_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    let list_spinner = gtk::Spinner::builder().spinning(true).build();
    list_spinner.set_size_request(28, 28);
    let list_loading_label = gtk::Label::builder()
        .label(crate::i18n::t("notes_loading"))
        .css_classes(["dim-label"])
        .build();
    list_loading_box.append(&list_spinner);
    list_loading_box.append(&list_loading_label);

    let list_empty_label = gtk::Label::builder()
        .label(crate::i18n::t("notes_empty"))
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["dim-label", "title-4"])
        .build();

    let list_unsupported_label = gtk::Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .margin_start(20)
        .margin_end(20)
        .css_classes(["dim-label", "title-4"])
        .build();

    let list_error_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .margin_start(20)
        .margin_end(20)
        .build();
    let list_error_label = gtk::Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["line-note-error"])
        .build();
    let list_error_retry_btn = gtk::Button::with_label(&crate::i18n::t("notes_retry"));
    list_error_retry_btn.set_halign(gtk::Align::Center);
    list_error_box.append(&list_error_label);
    list_error_box.append(&list_error_retry_btn);

    let list_ready_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let list_box = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["line-note-list"])
        .build();
    let list_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&list_box)
        .build();
    let list_footer_status = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .css_classes(["dim-label", "caption"])
        .build();
    let list_more_btn = gtk::Button::builder()
        .label(crate::i18n::t("notes_more"))
        .visible(false)
        .build();
    list_ready_box.append(&list_scroll);
    list_ready_box.append(&list_footer_status);
    list_ready_box.append(&list_more_btn);

    list_stack.add_named(&list_loading_box, Some("loading"));
    list_stack.add_named(&list_empty_label, Some("empty"));
    list_stack.add_named(&list_unsupported_label, Some("unsupported"));
    list_stack.add_named(&list_error_box, Some("failed"));
    list_stack.add_named(&list_ready_box, Some("ready"));
    list_page.append(&list_stack);

    // ---- Detail page ----
    let detail_page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_start(14)
        .margin_end(14)
        .margin_top(12)
        .margin_bottom(12)
        .build();
    let detail_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let detail_back_btn = gtk::Button::builder()
        .icon_name("go-previous-symbolic")
        .tooltip_text(crate::i18n::t("notes_back"))
        .css_classes(["flat", "circular"])
        .build();
    let detail_title = gtk::Label::builder()
        .label(crate::i18n::t("notes_detail_title"))
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["title-4"])
        .build();
    let detail_refresh_btn = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(crate::i18n::t("notes_refresh"))
        .css_classes(["flat", "circular"])
        .build();
    let detail_edit_btn = gtk::Button::builder()
        .label(crate::i18n::t("notes_edit"))
        .visible(false)
        .build();
    let detail_delete_btn = gtk::Button::builder()
        .label(crate::i18n::t("notes_delete"))
        .css_classes(["destructive-action"])
        .visible(false)
        .build();
    detail_header.append(&detail_back_btn);
    detail_header.append(&detail_title);
    detail_header.append(&detail_refresh_btn);
    detail_header.append(&detail_edit_btn);
    detail_header.append(&detail_delete_btn);
    detail_page.append(&detail_header);

    let detail_scroll_content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let detail_card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .css_classes(["line-note-card"])
        .build();
    let detail_meta_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let detail_author_label = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["heading"])
        .build();
    let detail_time_label = gtk::Label::builder()
        .xalign(1.0)
        .css_classes(["dim-label", "caption"])
        .build();
    detail_meta_row.append(&detail_author_label);
    detail_meta_row.append(&detail_time_label);

    let detail_banner = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .css_classes(["line-note-banner", "caption"])
        .build();
    let detail_body_label = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .build();
    let detail_attachments_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .visible(false)
        .build();
    let detail_links_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .visible(false)
        .build();
    let detail_meta_label = gtk::Label::builder()
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    let detail_error_label = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .css_classes(["line-note-error", "caption"])
        .build();
    detail_card.append(&detail_meta_row);
    detail_card.append(&detail_banner);
    detail_card.append(&detail_body_label);
    detail_card.append(&detail_attachments_box);
    detail_card.append(&detail_links_box);
    detail_card.append(&detail_meta_label);
    detail_card.append(&detail_error_label);
    detail_scroll_content.append(&detail_card);

    let comments_heading = gtk::Label::builder()
        .label(crate::i18n::t("notes_comments"))
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    let comments_status_label = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .css_classes(["dim-label", "caption"])
        .build();
    let comments_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let comments_more_btn = gtk::Button::builder()
        .label(crate::i18n::t("notes_comments_more"))
        .visible(false)
        .build();
    detail_scroll_content.append(&comments_heading);
    detail_scroll_content.append(&comments_status_label);
    detail_scroll_content.append(&comments_box);
    detail_scroll_content.append(&comments_more_btn);

    let detail_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&detail_scroll_content)
        .build();
    detail_page.append(&detail_scroll);

    let comment_disabled_label = gtk::Label::builder()
        .label(crate::i18n::t("notes_comment_disabled"))
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .css_classes(["dim-label", "caption"])
        .build();
    detail_page.append(&comment_disabled_label);

    let comment_composer_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let comment_input = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .css_classes(["line-note-editor"])
        .build();
    let comment_input_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(56)
        .max_content_height(110)
        .css_classes(["line-note-editor-frame"])
        .child(&comment_input)
        .build();
    let comment_action_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let comment_error_label = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .visible(false)
        .css_classes(["line-note-error", "caption"])
        .build();
    let comment_retry_btn = gtk::Button::builder()
        .label(crate::i18n::t("notes_retry"))
        .visible(false)
        .build();
    let comment_send_btn = gtk::Button::builder()
        .label(crate::i18n::t("notes_comment_send"))
        .css_classes(["suggested-action"])
        .build();
    comment_action_row.append(&comment_error_label);
    comment_action_row.append(&comment_retry_btn);
    comment_action_row.append(&comment_send_btn);
    comment_composer_box.append(&comment_input_scroll);
    comment_composer_box.append(&comment_action_row);
    detail_page.append(&comment_composer_box);

    // ---- Editor page ----
    let editor_page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_start(14)
        .margin_end(14)
        .margin_top(12)
        .margin_bottom(12)
        .build();
    let editor_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let editor_back_btn = gtk::Button::builder()
        .icon_name("go-previous-symbolic")
        .tooltip_text(crate::i18n::t("notes_cancel"))
        .css_classes(["flat", "circular"])
        .build();
    let editor_title_label = gtk::Label::builder()
        .label(crate::i18n::t("notes_new"))
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["title-4"])
        .build();
    let editor_submit_btn = gtk::Button::builder()
        .label(crate::i18n::t("notes_post"))
        .css_classes(["suggested-action"])
        .build();
    editor_header.append(&editor_back_btn);
    editor_header.append(&editor_title_label);
    editor_header.append(&editor_submit_btn);
    editor_page.append(&editor_header);

    let editor_input = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .vexpand(true)
        .css_classes(["line-note-editor"])
        .build();
    let editor_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .css_classes(["line-note-editor-frame"])
        .child(&editor_input)
        .build();
    editor_page.append(&editor_scroll);

    let editor_error_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let editor_error_label = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .visible(false)
        .css_classes(["line-note-error", "caption"])
        .build();
    let editor_retry_btn = gtk::Button::builder()
        .label(crate::i18n::t("notes_retry"))
        .visible(false)
        .build();
    editor_error_row.append(&editor_error_label);
    editor_error_row.append(&editor_retry_btn);
    editor_page.append(&editor_error_row);

    view_stack.add_named(&list_page, Some("list"));
    view_stack.add_named(&detail_page, Some("detail"));
    view_stack.add_named(&editor_page, Some("editor"));
    view_stack.set_visible_child_name("list");
    window.set_child(Some(&view_stack));

    let session = Rc::new(NotesSession {
        window,
        chat_mid: chat_mid.to_string(),
        view_stack,
        list_refresh_btn,
        list_new_btn,
        list_stack,
        list_box,
        list_empty_label,
        list_error_label,
        list_error_retry_btn,
        list_unsupported_label,
        list_footer_status,
        list_more_btn,
        detail_back_btn,
        detail_refresh_btn,
        detail_edit_btn,
        detail_delete_btn,
        detail_author_label,
        detail_time_label,
        detail_body_label,
        detail_attachments_box,
        detail_links_box,
        detail_banner,
        detail_meta_label,
        detail_error_label,
        comments_heading,
        comments_status_label,
        comments_box,
        comments_more_btn,
        comment_composer_box,
        comment_disabled_label,
        comment_input,
        comment_send_btn,
        comment_error_label,
        comment_retry_btn,
        editor_back_btn,
        editor_title_label,
        editor_submit_btn,
        editor_input,
        editor_error_label,
        editor_retry_btn,
        model: RefCell::new(NotesModel::default()),
    });

    // Wire close & destroy using Weak so closing drops Rc<NotesSession>.
    {
        let weak_win = session.window.downgrade();
        list_close_btn.connect_clicked(move |_| {
            if let Some(win) = weak_win.upgrade() {
                win.close();
            }
        });
    }
    {
        let s = state.clone();
        let weak = Rc::downgrade(&session);
        session.window.connect_close_request(move |_| {
            if let Some(sess) = weak.upgrade() {
                remove_window_session(&s, &sess);
            }
            glib::Propagation::Proceed
        });
    }
    {
        let s = state.clone();
        let weak = Rc::downgrade(&session);
        session.window.connect_destroy(move |_| {
            if let Some(sess) = weak.upgrade() {
                remove_window_session(&s, &sess);
            }
        });
    }

    // Wire list controls
    {
        let s = state.clone();
        let weak = Rc::downgrade(&session);
        session.list_refresh_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                request_list(&s, &sess, false);
            }
        });
    }
    {
        let s = state.clone();
        let weak = Rc::downgrade(&session);
        session.list_error_retry_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                request_list(&s, &sess, false);
            }
        });
    }
    {
        let s = state.clone();
        let weak = Rc::downgrade(&session);
        session.list_more_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                request_list(&s, &sess, true);
            }
        });
    }
    {
        let weak = Rc::downgrade(&session);
        session.list_new_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                open_editor(&sess, EditorMode::Create, "");
            }
        });
    }

    // Wire detail controls
    {
        let weak = Rc::downgrade(&session);
        session.detail_back_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                close_confirm_dialog(&sess);
                sess.model.borrow_mut().view = ViewPage::List;
                render_view(&sess);
            }
        });
    }
    {
        let s = state.clone();
        let weak = Rc::downgrade(&session);
        session.detail_refresh_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                let note_id = sess
                    .model
                    .borrow()
                    .selected_note
                    .as_ref()
                    .map(|n| n.id.clone());
                if let Some(note_id) = note_id {
                    request_detail(&s, &sess, &note_id);
                    request_comments(&s, &sess, &note_id, false);
                }
            }
        });
    }
    {
        let weak = Rc::downgrade(&session);
        session.detail_edit_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                let selected = sess.model.borrow().selected_note.clone();
                if let Some(note) = selected
                    && note.is_mine
                    && note.author_mid.is_some()
                    && note.editable
                {
                    open_editor(&sess, EditorMode::Edit { note_id: note.id }, &note.text);
                }
            }
        });
    }
    {
        let s = state.clone();
        let weak = Rc::downgrade(&session);
        session.detail_delete_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                open_delete_confirmation(&s, &sess);
            }
        });
    }
    {
        let s = state.clone();
        let weak = Rc::downgrade(&session);
        session.comments_more_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                let note_id = sess
                    .model
                    .borrow()
                    .selected_note
                    .as_ref()
                    .map(|n| n.id.clone());
                if let Some(note_id) = note_id {
                    request_comments(&s, &sess, &note_id, true);
                }
            }
        });
    }
    {
        let s = state.clone();
        let weak = Rc::downgrade(&session);
        session.comment_send_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                submit_comment(&s, &sess);
            }
        });
    }
    {
        let s = state.clone();
        let weak = Rc::downgrade(&session);
        session.comment_retry_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                submit_comment(&s, &sess);
            }
        });
    }

    // Wire editor controls
    {
        let weak = Rc::downgrade(&session);
        session.editor_back_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                let mut model = sess.model.borrow_mut();
                if matches!(model.editor_write, WriteState::Submitting) {
                    return;
                }
                model.editor_write = WriteState::Idle;
                model.view = match model.editor_mode {
                    EditorMode::Create => ViewPage::List,
                    EditorMode::Edit { .. } => ViewPage::Detail,
                };
                drop(model);
                render_view(&sess);
            }
        });
    }
    {
        let s = state.clone();
        let weak = Rc::downgrade(&session);
        session.editor_submit_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                submit_editor(&s, &sess);
            }
        });
    }
    {
        let s = state.clone();
        let weak = Rc::downgrade(&session);
        session.editor_retry_btn.connect_clicked(move |_| {
            if let Some(sess) = weak.upgrade() {
                submit_editor(&s, &sess);
            }
        });
    }

    state.note_windows.borrow_mut().push(session.clone());
    session.window.present();

    if let Some(reason) = unsupported_chat_reason(chat_mid, chat_kind) {
        session.model.borrow_mut().list_phase = ListPhase::Unsupported(reason);
        render_list(state, &session);
    } else {
        request_list(state, &session, false);
    }

    session
}

fn render_view(session: &NotesSession) {
    let view = session.model.borrow().view;
    let name = match view {
        ViewPage::List => "list",
        ViewPage::Detail => "detail",
        ViewPage::Editor => "editor",
    };
    session.view_stack.set_visible_child_name(name);
}

fn render_list(state: &AppState, session: &NotesSession) {
    let (phase, page_state, notes, warning) = {
        let model = session.model.borrow();
        (
            model.list_phase.clone(),
            model.list_page.clone(),
            model.notes.clone(),
            model.list_pagination_warning.clone(),
        )
    };
    let unsupported = matches!(phase, ListPhase::Unsupported(_));
    session.list_new_btn.set_visible(!unsupported);
    session.list_refresh_btn.set_visible(!unsupported);
    session
        .list_refresh_btn
        .set_sensitive(!matches!(phase, ListPhase::Loading));

    match phase {
        ListPhase::Unsupported(reason) => {
            session.list_unsupported_label.set_text(&reason);
            session.list_stack.set_visible_child_name("unsupported");
            return;
        }
        ListPhase::Loading => {
            session.list_stack.set_visible_child_name("loading");
            return;
        }
        ListPhase::Empty => {
            session
                .list_empty_label
                .set_text(&crate::i18n::t("notes_empty"));
            session.list_stack.set_visible_child_name("empty");
            return;
        }
        ListPhase::Failed(err) => {
            session.list_error_label.set_text(&err);
            session.list_stack.set_visible_child_name("failed");
            return;
        }
        ListPhase::Ready => {
            session.list_stack.set_visible_child_name("ready");
        }
    }

    clear_list(&session.list_box);
    for note in &notes {
        let row = build_note_row(state, session, note);
        session.list_box.append(&row);
    }

    match page_state {
        PageState::Available => {
            session
                .list_more_btn
                .set_label(&crate::i18n::t("notes_more"));
            session.list_more_btn.set_sensitive(true);
            session.list_more_btn.set_visible(true);
            session.list_footer_status.set_visible(false);
        }
        PageState::Loading => {
            session
                .list_more_btn
                .set_label(&crate::i18n::t("notes_loading"));
            session.list_more_btn.set_sensitive(false);
            session.list_more_btn.set_visible(true);
            session.list_footer_status.set_visible(false);
        }
        PageState::Failed(err) => {
            session
                .list_more_btn
                .set_label(&crate::i18n::t("notes_retry"));
            session.list_more_btn.set_sensitive(true);
            session.list_more_btn.set_visible(true);
            session.list_footer_status.set_text(&err);
            session.list_footer_status.set_visible(true);
        }
        PageState::Exhausted => {
            session.list_more_btn.set_visible(false);
            if let Some(msg) = warning {
                session.list_footer_status.set_text(&msg);
                session.list_footer_status.set_visible(true);
            } else {
                session.list_footer_status.set_visible(false);
            }
        }
    }
}

fn build_note_row(state: &AppState, session: &NotesSession, note: &NoteItem) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::builder().activatable(false).build();
    let card_btn = gtk::Button::builder()
        .css_classes(["flat", "line-note-card"])
        .hexpand(true)
        .build();
    let card = gtk::Box::new(gtk::Orientation::Vertical, 6);

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let author = gtk::Label::builder()
        .label(display_author(&note.author_name))
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["heading"])
        .build();
    let time = gtk::Label::builder()
        .label(format_note_time(note.created_time))
        .xalign(1.0)
        .css_classes(["dim-label", "caption"])
        .build();
    top.append(&author);
    top.append(&time);
    card.append(&top);

    let preview = gtk::Label::builder()
        .label(snippet_preview(note))
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .lines(4)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    card.append(&preview);

    let badges = attachment_labels(&note.attachments);
    if !badges.is_empty() {
        let badge_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for badge in badges {
            let chip = gtk::Label::builder()
                .label(&badge)
                .css_classes(["line-note-badge"])
                .build();
            badge_row.append(&chip);
        }
        card.append(&badge_row);
    }

    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let likes = gtk::Label::builder()
        .label(crate::i18n::tf(
            "notes_likes_count",
            &[("count", &note.like_count.to_string())],
        ))
        .css_classes(["dim-label", "caption"])
        .build();
    let comments = gtk::Label::builder()
        .label(crate::i18n::tf(
            "notes_comments_count",
            &[("count", &note.comment_count.to_string())],
        ))
        .css_classes(["dim-label", "caption"])
        .build();
    footer.append(&likes);
    footer.append(&comments);
    card.append(&footer);

    card_btn.set_child(Some(&card));
    let s = state.clone();
    let weak = state
        .note_windows
        .borrow()
        .iter()
        .find(|cand| std::ptr::eq(Rc::as_ptr(cand), session as *const NotesSession))
        .map(Rc::downgrade)
        .unwrap_or_default();
    let note_clone = note.clone();
    card_btn.connect_clicked(move |_| {
        if let Some(sess) = weak.upgrade() {
            open_detail(&s, &sess, note_clone.clone());
        }
    });
    row.set_child(Some(&card_btn));
    row
}

fn open_detail(state: &AppState, session: &Rc<NotesSession>, note: NoteItem) {
    let note_id = note.id.clone();
    {
        let mut model = session.model.borrow_mut();
        model.selected_note = Some(note);
        model.detail_error = None;
        model.comments.clear();
        model.seen_comment_ids.clear();
        model.comments_cursor = None;
        model.visited_comment_cursors.clear();
        model.comments_phase = CommentsPhase::Loading;
        model.comments_page = PageState::Available;
        model.comment_write = WriteState::Idle;
        model.delete_write = WriteState::Idle;
        model.view = ViewPage::Detail;
    }
    set_text_view_string(&session.comment_input, "");
    render_detail(session);
    render_comments(session);
    render_view(session);
    request_detail(state, session, &note_id);
    request_comments(state, session, &note_id, false);
}

fn render_detail(session: &NotesSession) {
    let (note_opt, detail_error, delete_write) = {
        let model = session.model.borrow();
        (
            model.selected_note.clone(),
            model.detail_error.clone(),
            model.delete_write.clone(),
        )
    };
    let Some(note) = note_opt else {
        return;
    };

    session
        .detail_author_label
        .set_text(&display_author(&note.author_name));
    session
        .detail_time_label
        .set_text(&format_note_time(note.created_time));

    let owns = note.is_mine && note.author_mid.is_some();
    let deleting = matches!(delete_write, WriteState::Submitting);
    session.detail_edit_btn.set_visible(owns);
    session
        .detail_edit_btn
        .set_sensitive(owns && note.editable && !deleting);
    session.detail_delete_btn.set_visible(owns);
    session.detail_delete_btn.set_sensitive(owns && !deleting);

    if owns && !note.editable {
        let reason = if note.edit_disabled_reason.as_deref() == Some("rich_content") {
            crate::i18n::t("notes_edit_rich_disabled")
        } else {
            crate::i18n::t("notes_edit_disabled")
        };
        session.detail_edit_btn.set_tooltip_text(Some(&reason));
        session.detail_banner.set_text(&reason);
        session.detail_banner.set_visible(true);
    } else {
        session.detail_edit_btn.set_tooltip_text(None);
        session.detail_banner.set_visible(false);
    }

    if note.text.trim().is_empty() {
        let badges = attachment_labels(&note.attachments);
        session.detail_body_label.set_text(&if badges.is_empty() {
            crate::i18n::t("notes_att_other")
        } else {
            badges.join(" · ")
        });
    } else {
        session.detail_body_label.set_text(&note.text);
    }

    clear_box(&session.detail_attachments_box);
    let badges = attachment_labels(&note.attachments);
    session
        .detail_attachments_box
        .set_visible(!badges.is_empty());
    for badge in badges {
        let chip = gtk::Label::builder()
            .label(&badge)
            .css_classes(["line-note-badge"])
            .build();
        session.detail_attachments_box.append(&chip);
    }

    clear_box(&session.detail_links_box);
    let mut urls = extract_urls(&note.text);
    if let Some(link_url) = note.attachments.link_url.as_ref()
        && (link_url.starts_with("http://") || link_url.starts_with("https://"))
        && !urls.iter().any(|u| u == link_url)
    {
        urls.push(link_url.clone());
    }
    session.detail_links_box.set_visible(!urls.is_empty());
    for url in urls {
        let label = note
            .attachments
            .link_title
            .as_deref()
            .filter(|t| !t.is_empty() && note.attachments.link_url.as_deref() == Some(url.as_str()))
            .map(str::to_string)
            .unwrap_or_else(|| format!("{} · {url}", crate::i18n::t("notes_open_link")));
        let btn = gtk::Button::builder()
            .label(&label)
            .halign(gtk::Align::Start)
            .css_classes(["flat", "link"])
            .build();
        let target = url.clone();
        btn.connect_clicked(move |_| open_uri(&target));
        session.detail_links_box.append(&btn);
    }

    let meta_text = format!(
        "{} · {}",
        crate::i18n::tf(
            "notes_likes_count",
            &[("count", &note.like_count.to_string())]
        ),
        crate::i18n::tf(
            "notes_comments_count",
            &[("count", &note.comment_count.to_string())],
        ),
    );
    session.detail_meta_label.set_text(&meta_text);

    let err_msg = match delete_write {
        WriteState::Failed {
            message,
            ambiguous_timeout,
        } => {
            if ambiguous_timeout {
                Some(format!(
                    "{message}\n{}",
                    crate::i18n::t("notes_timeout_warning")
                ))
            } else {
                Some(message)
            }
        }
        _ => detail_error,
    };
    if let Some(err) = err_msg {
        session.detail_error_label.set_text(&err);
        session.detail_error_label.set_visible(true);
    } else {
        session.detail_error_label.set_visible(false);
    }

    session.comment_composer_box.set_visible(note.allow_comment);
    session
        .comment_disabled_label
        .set_visible(!note.allow_comment);
}

fn render_comments(session: &NotesSession) {
    let (phase, page_state, comments, write_state, note_comment_count) = {
        let model = session.model.borrow();
        (
            model.comments_phase.clone(),
            model.comments_page.clone(),
            model.comments.clone(),
            model.comment_write.clone(),
            model
                .selected_note
                .as_ref()
                .map(|n| n.comment_count)
                .unwrap_or(0),
        )
    };
    let count = note_comment_count.max(comments.len() as u32);
    session
        .comments_heading
        .set_text(&format!("{} ({})", crate::i18n::t("notes_comments"), count));

    clear_box(&session.comments_box);
    match phase {
        CommentsPhase::Loading => {
            session
                .comments_status_label
                .set_text(&crate::i18n::t("notes_comments_loading"));
            session.comments_status_label.set_visible(true);
            session.comments_more_btn.set_visible(false);
        }
        CommentsPhase::Empty => {
            session
                .comments_status_label
                .set_text(&crate::i18n::t("notes_comments_empty"));
            session.comments_status_label.set_visible(true);
            session.comments_more_btn.set_visible(false);
        }
        CommentsPhase::Failed(err) => {
            session.comments_status_label.set_text(&err);
            session.comments_status_label.set_visible(true);
            session
                .comments_more_btn
                .set_label(&crate::i18n::t("notes_retry"));
            session.comments_more_btn.set_sensitive(true);
            session.comments_more_btn.set_visible(true);
        }
        CommentsPhase::Ready => {
            for comment in &comments {
                let card = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(4)
                    .css_classes(["line-note-comment"])
                    .build();
                let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                let author = gtk::Label::builder()
                    .label(display_author(&comment.author_name))
                    .xalign(0.0)
                    .hexpand(true)
                    .css_classes(["heading"])
                    .build();
                let time = gtk::Label::builder()
                    .label(format_note_time(comment.created_time))
                    .xalign(1.0)
                    .css_classes(["dim-label", "caption"])
                    .build();
                header.append(&author);
                header.append(&time);
                card.append(&header);

                let badges = comment_attachment_labels(&comment.attachments);
                if !comment.text.trim().is_empty() {
                    let text = gtk::Label::builder()
                        .label(&comment.text)
                        .xalign(0.0)
                        .wrap(true)
                        .wrap_mode(gtk::pango::WrapMode::WordChar)
                        .selectable(true)
                        .build();
                    card.append(&text);
                } else if badges.is_empty() {
                    let fallback = gtk::Label::builder()
                        .label(crate::i18n::t("notes_att_other"))
                        .xalign(0.0)
                        .css_classes(["dim-label"])
                        .build();
                    card.append(&fallback);
                }
                if !badges.is_empty() {
                    let badge_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                    for badge in badges {
                        let chip = gtk::Label::builder()
                            .label(&badge)
                            .css_classes(["line-note-badge"])
                            .build();
                        badge_row.append(&chip);
                    }
                    card.append(&badge_row);
                }
                session.comments_box.append(&card);
            }

            match page_state {
                PageState::Available => {
                    session.comments_status_label.set_visible(false);
                    session
                        .comments_more_btn
                        .set_label(&crate::i18n::t("notes_comments_more"));
                    session.comments_more_btn.set_sensitive(true);
                    session.comments_more_btn.set_visible(true);
                }
                PageState::Loading => {
                    session.comments_status_label.set_visible(false);
                    session
                        .comments_more_btn
                        .set_label(&crate::i18n::t("notes_comments_loading"));
                    session.comments_more_btn.set_sensitive(false);
                    session.comments_more_btn.set_visible(true);
                }
                PageState::Failed(err) => {
                    session.comments_status_label.set_text(&err);
                    session.comments_status_label.set_visible(true);
                    session
                        .comments_more_btn
                        .set_label(&crate::i18n::t("notes_retry"));
                    session.comments_more_btn.set_sensitive(true);
                    session.comments_more_btn.set_visible(true);
                }
                PageState::Exhausted => {
                    session.comments_status_label.set_visible(false);
                    session.comments_more_btn.set_visible(false);
                }
            }
        }
    }

    match write_state {
        WriteState::Idle => {
            session.comment_input.set_sensitive(true);
            session.comment_send_btn.set_sensitive(true);
            session
                .comment_send_btn
                .set_label(&crate::i18n::t("notes_comment_send"));
            session.comment_error_label.set_visible(false);
            session.comment_retry_btn.set_visible(false);
        }
        WriteState::Submitting => {
            session.comment_input.set_sensitive(false);
            session.comment_send_btn.set_sensitive(false);
            session
                .comment_send_btn
                .set_label(&crate::i18n::t("notes_submitting"));
            session.comment_error_label.set_visible(false);
            session.comment_retry_btn.set_visible(false);
        }
        WriteState::Failed {
            message,
            ambiguous_timeout,
        } => {
            session.comment_input.set_sensitive(true);
            session.comment_send_btn.set_sensitive(true);
            session
                .comment_send_btn
                .set_label(&crate::i18n::t("notes_comment_send"));
            let text = if ambiguous_timeout {
                format!("{message}\n{}", crate::i18n::t("notes_timeout_warning"))
            } else {
                message
            };
            session.comment_error_label.set_text(&text);
            session.comment_error_label.set_visible(true);
            session.comment_retry_btn.set_visible(true);
            session.comment_retry_btn.set_sensitive(true);
        }
    }
}

fn open_editor(session: &NotesSession, mode: EditorMode, initial_text: &str) {
    {
        let mut model = session.model.borrow_mut();
        model.editor_mode = mode;
        model.editor_write = WriteState::Idle;
        model.view = ViewPage::Editor;
    }
    set_text_view_string(&session.editor_input, initial_text);
    render_editor(session);
    render_view(session);
    session.editor_input.grab_focus();
}

fn render_editor(session: &NotesSession) {
    let (mode, write_state) = {
        let model = session.model.borrow();
        (model.editor_mode.clone(), model.editor_write.clone())
    };
    let (title_key, submit_key) = match mode {
        EditorMode::Create => ("notes_new", "notes_post"),
        EditorMode::Edit { .. } => ("notes_edit", "notes_save"),
    };
    session
        .editor_title_label
        .set_text(&crate::i18n::t(title_key));
    match write_state {
        WriteState::Idle => {
            session.editor_input.set_sensitive(true);
            session.editor_back_btn.set_sensitive(true);
            session.editor_submit_btn.set_sensitive(true);
            session
                .editor_submit_btn
                .set_label(&crate::i18n::t(submit_key));
            session.editor_error_label.set_visible(false);
            session.editor_retry_btn.set_visible(false);
        }
        WriteState::Submitting => {
            session.editor_input.set_sensitive(false);
            session.editor_back_btn.set_sensitive(false);
            session.editor_submit_btn.set_sensitive(false);
            session
                .editor_submit_btn
                .set_label(&crate::i18n::t("notes_submitting"));
            session.editor_error_label.set_visible(false);
            session.editor_retry_btn.set_visible(false);
        }
        WriteState::Failed {
            message,
            ambiguous_timeout,
        } => {
            session.editor_input.set_sensitive(true);
            session.editor_back_btn.set_sensitive(true);
            session.editor_submit_btn.set_sensitive(true);
            session
                .editor_submit_btn
                .set_label(&crate::i18n::t(submit_key));
            let text = if ambiguous_timeout {
                format!("{message}\n{}", crate::i18n::t("notes_timeout_warning"))
            } else {
                message
            };
            session.editor_error_label.set_text(&text);
            session.editor_error_label.set_visible(true);
            session.editor_retry_btn.set_visible(true);
            session.editor_retry_btn.set_sensitive(true);
        }
    }
}

fn request_list(state: &AppState, session: &Rc<NotesSession>, append: bool) {
    let (request_gen, cursor) = {
        let mut model = session.model.borrow_mut();
        if matches!(model.list_phase, ListPhase::Unsupported(_)) {
            return;
        }
        if append {
            if matches!(model.list_page, PageState::Loading | PageState::Exhausted) {
                return;
            }
            let Some(cursor) = model.list_cursor.clone() else {
                model.list_page = PageState::Exhausted;
                drop(model);
                render_list(state, session);
                return;
            };
            model.list_gen += 1;
            model.list_page = PageState::Loading;
            (model.list_gen, Some(cursor))
        } else {
            model.list_gen += 1;
            model.list_cursor = None;
            model.visited_list_cursors.clear();
            model.list_pagination_warning = None;
            model.list_page = PageState::Loading;
            if model.notes.is_empty() {
                model.list_phase = ListPhase::Loading;
            }
            (model.list_gen, None)
        }
    };
    render_list(state, session);
    match state
        .sidecar
        .list_notes(&session.chat_mid, cursor.as_deref())
    {
        Ok(id) => {
            state.pending.borrow_mut().insert(
                id,
                Pending::NoteList {
                    session: Rc::downgrade(session),
                    chat_mid: session.chat_mid.clone(),
                    request_gen,
                    append,
                },
            );
        }
        Err(error) => {
            list_failed(
                &Rc::downgrade(session),
                &session.chat_mid,
                request_gen,
                append,
                &error.to_string(),
            );
        }
    }
}

fn request_detail(state: &AppState, session: &Rc<NotesSession>, note_id: &str) {
    let request_gen = {
        let mut model = session.model.borrow_mut();
        model.detail_gen += 1;
        model.detail_error = None;
        model.detail_gen
    };
    match state.sidecar.get_note(&session.chat_mid, note_id) {
        Ok(id) => {
            state.pending.borrow_mut().insert(
                id,
                Pending::NoteGet {
                    session: Rc::downgrade(session),
                    chat_mid: session.chat_mid.clone(),
                    note_id: note_id.to_string(),
                    request_gen,
                },
            );
        }
        Err(error) => {
            detail_failed(
                &Rc::downgrade(session),
                &session.chat_mid,
                note_id,
                request_gen,
                &error.to_string(),
            );
        }
    }
}

fn request_comments(state: &AppState, session: &Rc<NotesSession>, note_id: &str, append: bool) {
    let (request_gen, cursor) = {
        let mut model = session.model.borrow_mut();
        if append {
            if matches!(
                model.comments_page,
                PageState::Loading | PageState::Exhausted
            ) {
                return;
            }
            let Some(cursor) = model.comments_cursor.clone() else {
                model.comments_page = PageState::Exhausted;
                drop(model);
                render_comments(session);
                return;
            };
            model.comments_gen += 1;
            model.comments_page = PageState::Loading;
            (model.comments_gen, Some(cursor))
        } else {
            model.comments_gen += 1;
            model.comments_cursor = None;
            model.visited_comment_cursors.clear();
            model.comments_page = PageState::Loading;
            if model.comments.is_empty() {
                model.comments_phase = CommentsPhase::Loading;
            }
            (model.comments_gen, None)
        }
    };
    render_comments(session);
    match state
        .sidecar
        .list_note_comments(&session.chat_mid, note_id, cursor.as_deref())
    {
        Ok(id) => {
            state.pending.borrow_mut().insert(
                id,
                Pending::NoteComments {
                    session: Rc::downgrade(session),
                    chat_mid: session.chat_mid.clone(),
                    note_id: note_id.to_string(),
                    request_gen,
                    append,
                },
            );
        }
        Err(error) => {
            comments_failed(
                &Rc::downgrade(session),
                &session.chat_mid,
                note_id,
                request_gen,
                append,
                &error.to_string(),
            );
        }
    }
}

fn submit_editor(state: &AppState, session: &Rc<NotesSession>) {
    let text = text_view_string(&session.editor_input);
    if text.trim().is_empty() {
        session.model.borrow_mut().editor_write = WriteState::Failed {
            message: crate::i18n::t("notes_empty_text"),
            ambiguous_timeout: false,
        };
        render_editor(session);
        return;
    }
    let (mode, write_gen) = {
        let mut model = session.model.borrow_mut();
        if matches!(model.editor_write, WriteState::Submitting) {
            return;
        }
        model.editor_write = WriteState::Submitting;
        model.editor_write_gen += 1;
        (model.editor_mode.clone(), model.editor_write_gen)
    };
    render_editor(session);

    let result = match &mode {
        EditorMode::Create => state.sidecar.create_note(&session.chat_mid, &text),
        EditorMode::Edit { note_id } => {
            state.sidecar.update_note(&session.chat_mid, note_id, &text)
        }
    };
    match result {
        Ok(id) => {
            let pending = match mode {
                EditorMode::Create => Pending::NoteCreate {
                    session: Rc::downgrade(session),
                    chat_mid: session.chat_mid.clone(),
                    write_gen,
                },
                EditorMode::Edit { note_id } => Pending::NoteUpdate {
                    session: Rc::downgrade(session),
                    chat_mid: session.chat_mid.clone(),
                    note_id,
                    write_gen,
                },
            };
            state.pending.borrow_mut().insert(id, pending);
        }
        Err(error) => {
            editor_write_failed(
                &Rc::downgrade(session),
                &session.chat_mid,
                write_gen,
                &error.to_string(),
            );
        }
    }
}

fn open_delete_confirmation(state: &AppState, session: &Rc<NotesSession>) {
    let note = {
        let model = session.model.borrow();
        if matches!(model.delete_write, WriteState::Submitting) {
            return;
        }
        let Some(note) = model.selected_note.clone() else {
            return;
        };
        if !note.is_mine || note.author_mid.is_none() {
            return;
        }
        note
    };
    close_confirm_dialog(session);

    let dialog = gtk::Window::builder()
        .transient_for(&session.window)
        .modal(true)
        .title(crate::i18n::t("notes_delete_confirm_title"))
        .default_width(400)
        .resizable(false)
        .build();
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(18)
        .margin_end(18)
        .margin_top(16)
        .margin_bottom(16)
        .build();
    let heading = gtk::Label::builder()
        .label(crate::i18n::t("notes_delete_confirm_title"))
        .xalign(0.0)
        .css_classes(["title-4"])
        .build();
    let body = gtk::Label::builder()
        .label(crate::i18n::t("notes_delete_confirm_body"))
        .xalign(0.0)
        .wrap(true)
        .build();
    let preview = gtk::Label::builder()
        .label(snippet_preview(&note))
        .xalign(0.0)
        .wrap(true)
        .lines(3)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["line-note-card", "caption"])
        .build();
    let actions = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .halign(gtk::Align::End)
        .build();
    let cancel_btn = gtk::Button::with_label(&crate::i18n::t("notes_cancel"));
    let confirm_btn = gtk::Button::builder()
        .label(crate::i18n::t("notes_delete_confirm_action"))
        .css_classes(["destructive-action"])
        .build();
    actions.append(&cancel_btn);
    actions.append(&confirm_btn);

    root.append(&heading);
    root.append(&body);
    root.append(&preview);
    root.append(&actions);
    dialog.set_child(Some(&root));

    let weak_dialog = dialog.downgrade();
    cancel_btn.connect_clicked(move |_| {
        if let Some(win) = weak_dialog.upgrade() {
            win.close();
        }
    });
    {
        let s = state.clone();
        let weak = Rc::downgrade(session);
        let note_id = note.id.clone();
        let weak_dialog = dialog.downgrade();
        confirm_btn.connect_clicked(move |_| {
            if let Some(win) = weak_dialog.upgrade() {
                win.close();
            }
            if let Some(sess) = weak.upgrade() {
                submit_delete(&s, &sess, &note_id);
            }
        });
    }
    {
        let weak = Rc::downgrade(session);
        dialog.connect_close_request(move |_| {
            if let Some(sess) = weak.upgrade() {
                sess.model.borrow_mut().confirm_dialog = None;
            }
            glib::Propagation::Proceed
        });
    }
    session.model.borrow_mut().confirm_dialog = Some(dialog.clone());
    dialog.present();
}

fn submit_delete(state: &AppState, session: &Rc<NotesSession>, note_id: &str) {
    let write_gen = {
        let mut model = session.model.borrow_mut();
        if matches!(model.delete_write, WriteState::Submitting) {
            return;
        }
        let Some(selected) = model.selected_note.as_ref() else {
            return;
        };
        if selected.id != note_id || !selected.is_mine || selected.author_mid.is_none() {
            return;
        }
        model.delete_write = WriteState::Submitting;
        model.delete_write_gen += 1;
        model.delete_write_gen
    };
    render_detail(session);
    match state.sidecar.delete_note(&session.chat_mid, note_id) {
        Ok(id) => {
            state.pending.borrow_mut().insert(
                id,
                Pending::NoteDelete {
                    session: Rc::downgrade(session),
                    chat_mid: session.chat_mid.clone(),
                    note_id: note_id.to_string(),
                    write_gen,
                },
            );
        }
        Err(error) => {
            delete_failed(
                &Rc::downgrade(session),
                &session.chat_mid,
                note_id,
                write_gen,
                &error.to_string(),
            );
        }
    }
}

fn submit_comment(state: &AppState, session: &Rc<NotesSession>) {
    let text = text_view_string(&session.comment_input);
    if text.trim().is_empty() {
        session.model.borrow_mut().comment_write = WriteState::Failed {
            message: crate::i18n::t("notes_empty_text"),
            ambiguous_timeout: false,
        };
        render_comments(session);
        return;
    }
    let (note_id, write_gen) = {
        let mut model = session.model.borrow_mut();
        if matches!(model.comment_write, WriteState::Submitting) {
            return;
        }
        let Some(note) = model.selected_note.as_ref() else {
            return;
        };
        if !note.allow_comment {
            return;
        }
        let note_id = note.id.clone();
        model.comment_write = WriteState::Submitting;
        model.comment_write_gen += 1;
        (note_id, model.comment_write_gen)
    };
    render_comments(session);
    match state
        .sidecar
        .create_note_comment(&session.chat_mid, &note_id, &text)
    {
        Ok(id) => {
            state.pending.borrow_mut().insert(
                id,
                Pending::NoteCommentCreate {
                    session: Rc::downgrade(session),
                    chat_mid: session.chat_mid.clone(),
                    note_id,
                    write_gen,
                },
            );
        }
        Err(error) => {
            comment_create_failed(
                &Rc::downgrade(session),
                &session.chat_mid,
                &note_id,
                write_gen,
                &error.to_string(),
            );
        }
    }
}

pub(super) fn list_ready(
    state: &AppState,
    session: &Weak<NotesSession>,
    chat_mid: &str,
    request_gen: u64,
    append: bool,
    value: serde_json::Value,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    if session.model.borrow().list_gen != request_gen {
        return;
    }
    let page = match serde_json::from_value::<NotePage>(value) {
        Ok(page) => page,
        Err(error) => {
            list_failed(
                &Rc::downgrade(&session),
                chat_mid,
                request_gen,
                append,
                &error.to_string(),
            );
            return;
        }
    };
    {
        let mut model = session.model.borrow_mut();
        if !append {
            model.notes.clear();
            model.seen_note_ids.clear();
            model.visited_list_cursors.clear();
            model.list_pagination_warning = None;
        }
        let mut added = 0usize;
        for note in page.notes {
            if model.seen_note_ids.insert(note.id.clone()) {
                model.notes.push(note);
                added += 1;
            }
        }
        model.list_phase = if model.notes.is_empty() {
            ListPhase::Empty
        } else {
            ListPhase::Ready
        };
        match page.next_cursor {
            Some(cursor) if !cursor.is_empty() && added > 0 => {
                if model.visited_list_cursors.insert(cursor.clone()) {
                    model.list_cursor = Some(cursor);
                    model.list_page = PageState::Available;
                } else {
                    model.list_cursor = None;
                    model.list_page = PageState::Exhausted;
                    model.list_pagination_warning =
                        Some(crate::i18n::t("notes_pagination_stopped"));
                }
            }
            Some(cursor) if !cursor.is_empty() => {
                model.list_cursor = None;
                model.list_page = PageState::Exhausted;
                if !model.visited_list_cursors.insert(cursor) {
                    model.list_pagination_warning =
                        Some(crate::i18n::t("notes_pagination_stopped"));
                }
            }
            _ => {
                model.list_cursor = None;
                model.list_page = PageState::Exhausted;
            }
        }
    }
    render_list(state, &session);
}

pub(super) fn list_failed(
    session: &Weak<NotesSession>,
    chat_mid: &str,
    request_gen: u64,
    append: bool,
    error: &str,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    if session.model.borrow().list_gen != request_gen {
        return;
    }
    let localized = localize_note_error(error);
    {
        let mut model = session.model.borrow_mut();
        if error.trim() == "notes_unsupported_chat" {
            model.list_phase = ListPhase::Unsupported(localized);
        } else if append || !model.notes.is_empty() {
            model.list_phase = ListPhase::Ready;
            model.list_page = PageState::Failed(localized);
        } else {
            model.list_phase = ListPhase::Failed(localized);
            model.list_page = PageState::Failed(String::new());
        }
    }
    // Update UI without needing AppState when failing
    let (phase, page_state) = {
        let model = session.model.borrow();
        (model.list_phase.clone(), model.list_page.clone())
    };
    match phase {
        ListPhase::Unsupported(reason) => {
            session.list_new_btn.set_visible(false);
            session.list_refresh_btn.set_visible(false);
            session.list_unsupported_label.set_text(&reason);
            session.list_stack.set_visible_child_name("unsupported");
        }
        ListPhase::Failed(err) => {
            session.list_refresh_btn.set_sensitive(true);
            session.list_error_label.set_text(&err);
            session.list_stack.set_visible_child_name("failed");
        }
        ListPhase::Ready => {
            session.list_refresh_btn.set_sensitive(true);
            if let PageState::Failed(err) = page_state {
                session.list_footer_status.set_text(&err);
                session.list_footer_status.set_visible(true);
                session
                    .list_more_btn
                    .set_label(&crate::i18n::t("notes_retry"));
                session.list_more_btn.set_sensitive(true);
                session.list_more_btn.set_visible(true);
            }
        }
        _ => {}
    }
}

pub(super) fn detail_ready(
    session: &Weak<NotesSession>,
    chat_mid: &str,
    note_id: &str,
    request_gen: u64,
    value: serde_json::Value,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    if session.model.borrow().detail_gen != request_gen {
        return;
    }
    let note = match serde_json::from_value::<NoteItem>(value) {
        Ok(note) if note.id == note_id => note,
        Ok(_) => return,
        Err(error) => {
            detail_failed(
                &Rc::downgrade(&session),
                chat_mid,
                note_id,
                request_gen,
                &error.to_string(),
            );
            return;
        }
    };
    {
        let mut model = session.model.borrow_mut();
        if let Some(existing) = model.notes.iter_mut().find(|n| n.id == note.id) {
            *existing = note.clone();
        }
        if model
            .selected_note
            .as_ref()
            .is_some_and(|n| n.id == note.id)
        {
            model.selected_note = Some(note);
            model.detail_error = None;
        }
    }
    render_detail(&session);
    render_comments(&session);
}

pub(super) fn detail_failed(
    session: &Weak<NotesSession>,
    chat_mid: &str,
    note_id: &str,
    request_gen: u64,
    error: &str,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    {
        let mut model = session.model.borrow_mut();
        if model.detail_gen != request_gen
            || model.selected_note.as_ref().is_none_or(|n| n.id != note_id)
        {
            return;
        }
        model.detail_error = Some(localize_note_error(error));
    }
    render_detail(&session);
}

pub(super) fn create_ready(
    state: &AppState,
    session: &Weak<NotesSession>,
    chat_mid: &str,
    write_gen: u64,
    value: serde_json::Value,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    if session.model.borrow().editor_write_gen != write_gen {
        return;
    }
    let note = match serde_json::from_value::<NoteItem>(value) {
        Ok(note) => note,
        Err(error) => {
            editor_write_failed(
                &Rc::downgrade(&session),
                chat_mid,
                write_gen,
                &error.to_string(),
            );
            return;
        }
    };
    {
        let mut model = session.model.borrow_mut();
        model.editor_write = WriteState::Idle;
        model.view = ViewPage::List;
        if model.seen_note_ids.insert(note.id.clone()) {
            model.notes.insert(0, note);
        }
        model.list_phase = ListPhase::Ready;
    }
    set_text_view_string(&session.editor_input, "");
    render_editor(&session);
    render_list(state, &session);
    render_view(&session);
    toast(state, &crate::i18n::t("notes_created"));
    request_list(state, &session, false);
}

pub(super) fn update_ready(
    state: &AppState,
    session: &Weak<NotesSession>,
    chat_mid: &str,
    note_id: &str,
    write_gen: u64,
    value: serde_json::Value,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    if session.model.borrow().editor_write_gen != write_gen {
        return;
    }
    let note = match serde_json::from_value::<NoteItem>(value) {
        Ok(note) => note,
        Err(error) => {
            editor_write_failed(
                &Rc::downgrade(&session),
                chat_mid,
                write_gen,
                &error.to_string(),
            );
            return;
        }
    };
    {
        let mut model = session.model.borrow_mut();
        model.editor_write = WriteState::Idle;
        if let Some(existing) = model.notes.iter_mut().find(|n| n.id == note_id) {
            *existing = note.clone();
        }
        model.selected_note = Some(note);
        model.view = ViewPage::Detail;
    }
    render_editor(&session);
    render_list(state, &session);
    render_detail(&session);
    render_view(&session);
    toast(state, &crate::i18n::t("notes_updated"));
}

pub(super) fn editor_write_failed(
    session: &Weak<NotesSession>,
    chat_mid: &str,
    write_gen: u64,
    error: &str,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    {
        let mut model = session.model.borrow_mut();
        if model.editor_write_gen != write_gen {
            return;
        }
        model.editor_write = WriteState::Failed {
            message: localize_note_error(error),
            ambiguous_timeout: is_timeout_error(error),
        };
    }
    render_editor(&session);
}

pub(super) fn delete_ready(
    state: &AppState,
    session: &Weak<NotesSession>,
    chat_mid: &str,
    note_id: &str,
    write_gen: u64,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    {
        let mut model = session.model.borrow_mut();
        if model.delete_write_gen != write_gen {
            return;
        }
        model.delete_write = WriteState::Idle;
        model.notes.retain(|n| n.id != note_id);
        model.seen_note_ids.remove(note_id);
        if model
            .selected_note
            .as_ref()
            .is_some_and(|n| n.id == note_id)
        {
            model.selected_note = None;
            model.view = ViewPage::List;
        }
        if model.notes.is_empty() {
            model.list_phase = ListPhase::Empty;
        }
    }
    render_list(state, &session);
    render_view(&session);
    toast(state, &crate::i18n::t("notes_deleted"));
}

pub(super) fn delete_failed(
    session: &Weak<NotesSession>,
    chat_mid: &str,
    note_id: &str,
    write_gen: u64,
    error: &str,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    {
        let mut model = session.model.borrow_mut();
        if model.delete_write_gen != write_gen
            || model.selected_note.as_ref().is_none_or(|n| n.id != note_id)
        {
            return;
        }
        model.delete_write = WriteState::Failed {
            message: localize_note_error(error),
            ambiguous_timeout: is_timeout_error(error),
        };
    }
    render_detail(&session);
}

pub(super) fn comments_ready(
    session: &Weak<NotesSession>,
    chat_mid: &str,
    note_id: &str,
    request_gen: u64,
    append: bool,
    value: serde_json::Value,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    {
        let model = session.model.borrow();
        if model.comments_gen != request_gen
            || model.selected_note.as_ref().is_none_or(|n| n.id != note_id)
        {
            return;
        }
    }
    let page = match serde_json::from_value::<CommentPage>(value) {
        Ok(page) => page,
        Err(error) => {
            comments_failed(
                &Rc::downgrade(&session),
                chat_mid,
                note_id,
                request_gen,
                append,
                &error.to_string(),
            );
            return;
        }
    };
    {
        let mut model = session.model.borrow_mut();
        if !append {
            model.comments.clear();
            model.seen_comment_ids.clear();
            model.visited_comment_cursors.clear();
        }
        let mut added = 0usize;
        for comment in page.comments {
            if model.seen_comment_ids.insert(comment.id.clone()) {
                model.comments.push(comment);
                added += 1;
            }
        }
        if let Some(total) = page.total_count
            && let Some(selected) = model.selected_note.as_mut()
        {
            selected.comment_count = total;
        }
        model.comments_phase = if model.comments.is_empty() {
            CommentsPhase::Empty
        } else {
            CommentsPhase::Ready
        };
        match page.next_cursor {
            Some(cursor)
                if !cursor.is_empty()
                    && added > 0
                    && model.visited_comment_cursors.insert(cursor.clone()) =>
            {
                model.comments_cursor = Some(cursor);
                model.comments_page = PageState::Available;
            }
            _ => {
                model.comments_cursor = None;
                model.comments_page = PageState::Exhausted;
            }
        }
    }
    render_detail(&session);
    render_comments(&session);
}

pub(super) fn comments_failed(
    session: &Weak<NotesSession>,
    chat_mid: &str,
    note_id: &str,
    request_gen: u64,
    append: bool,
    error: &str,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    {
        let mut model = session.model.borrow_mut();
        if model.comments_gen != request_gen
            || model.selected_note.as_ref().is_none_or(|n| n.id != note_id)
        {
            return;
        }
        let localized = localize_note_error(error);
        if append || !model.comments.is_empty() {
            model.comments_phase = CommentsPhase::Ready;
            model.comments_page = PageState::Failed(localized);
        } else {
            model.comments_phase = CommentsPhase::Failed(localized);
            model.comments_page = PageState::Failed(String::new());
        }
    }
    render_comments(&session);
}

pub(super) fn comment_create_ready(
    state: &AppState,
    session: &Weak<NotesSession>,
    chat_mid: &str,
    note_id: &str,
    write_gen: u64,
    value: serde_json::Value,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    let parsed = serde_json::from_value::<CreateNoteCommentResult>(value).ok();
    {
        let mut model = session.model.borrow_mut();
        if model.comment_write_gen != write_gen
            || model.selected_note.as_ref().is_none_or(|n| n.id != note_id)
        {
            return;
        }
        model.comment_write = WriteState::Idle;
        if let Some(comment) = parsed.and_then(|r| r.comment)
            && model.seen_comment_ids.insert(comment.id.clone())
        {
            model.comments.push(comment);
            model.comments_phase = CommentsPhase::Ready;
            if let Some(selected) = model.selected_note.as_mut() {
                selected.comment_count = selected.comment_count.saturating_add(1);
            }
            if let Some(list_item) = model.notes.iter_mut().find(|n| n.id == note_id) {
                list_item.comment_count = list_item.comment_count.saturating_add(1);
            }
        }
    }
    set_text_view_string(&session.comment_input, "");
    render_detail(&session);
    render_comments(&session);
    toast(state, &crate::i18n::t("notes_comment_sent"));
    request_comments(state, &session, note_id, false);
}

pub(super) fn comment_create_failed(
    session: &Weak<NotesSession>,
    chat_mid: &str,
    note_id: &str,
    write_gen: u64,
    error: &str,
) {
    let Some(session) = session.upgrade() else {
        return;
    };
    if session.chat_mid != chat_mid || !session.window.is_visible() {
        return;
    }
    {
        let mut model = session.model.borrow_mut();
        if model.comment_write_gen != write_gen
            || model.selected_note.as_ref().is_none_or(|n| n.id != note_id)
        {
            return;
        }
        model.comment_write = WriteState::Failed {
            message: localize_note_error(error),
            ambiguous_timeout: is_timeout_error(error),
        };
    }
    render_comments(&session);
}

pub(super) fn fail_pending_notes(state: &AppState) {
    let ids: Vec<u64> = state
        .pending
        .borrow()
        .iter()
        .filter_map(|(id, p)| {
            matches!(
                p,
                Pending::NoteList { .. }
                    | Pending::NoteGet { .. }
                    | Pending::NoteCreate { .. }
                    | Pending::NoteUpdate { .. }
                    | Pending::NoteDelete { .. }
                    | Pending::NoteComments { .. }
                    | Pending::NoteCommentCreate { .. }
            )
            .then_some(*id)
        })
        .collect();
    for id in ids {
        let Some(pending) = state.pending.borrow_mut().remove(&id) else {
            continue;
        };
        match pending {
            Pending::NoteList {
                session,
                chat_mid,
                request_gen,
                append,
            } => list_failed(&session, &chat_mid, request_gen, append, "protocol_offline"),
            Pending::NoteGet {
                session,
                chat_mid,
                note_id,
                request_gen,
            } => detail_failed(
                &session,
                &chat_mid,
                &note_id,
                request_gen,
                "protocol_offline",
            ),
            Pending::NoteCreate {
                session,
                chat_mid,
                write_gen,
            }
            | Pending::NoteUpdate {
                session,
                chat_mid,
                write_gen,
                ..
            } => editor_write_failed(&session, &chat_mid, write_gen, "protocol_offline"),
            Pending::NoteDelete {
                session,
                chat_mid,
                note_id,
                write_gen,
            } => delete_failed(&session, &chat_mid, &note_id, write_gen, "protocol_offline"),
            Pending::NoteComments {
                session,
                chat_mid,
                note_id,
                request_gen,
                append,
            } => comments_failed(
                &session,
                &chat_mid,
                &note_id,
                request_gen,
                append,
                "protocol_offline",
            ),
            Pending::NoteCommentCreate {
                session,
                chat_mid,
                note_id,
                write_gen,
            } => {
                comment_create_failed(&session, &chat_mid, &note_id, write_gen, "protocol_offline")
            }
            _ => {}
        }
    }
}

pub(super) fn close_all_notes(state: &AppState) {
    let windows: Vec<Rc<NotesSession>> = state.note_windows.borrow_mut().drain(..).collect();
    for session in windows {
        close_confirm_dialog(&session);
        session.window.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain() {
        while glib::MainContext::default().pending() {
            glib::MainContext::default().iteration(false);
        }
    }

    fn read_requests(log: &std::path::Path) -> Vec<serde_json::Value> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if let Ok(content) = std::fs::read_to_string(log) {
                let parsed: Vec<_> = content
                    .lines()
                    .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                    .collect();
                if !parsed.is_empty() {
                    return parsed;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out reading requests log"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn wait_request_count(log: &std::path::Path, count: usize) -> Vec<serde_json::Value> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if let Ok(content) = std::fs::read_to_string(log) {
                let parsed: Vec<_> = content
                    .lines()
                    .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                    .collect();
                if parsed.len() >= count {
                    return parsed;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "expected at least {count} requests"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn respond(
        state: &AppState,
        id: u64,
        ok: bool,
        result: serde_json::Value,
        error: Option<&str>,
    ) {
        handle_event(
            state,
            ProtocolEvent::Response {
                id,
                ok,
                result,
                error: error.map(str::to_string),
            },
        );
        drain();
    }

    fn find_button_by_label(root: &gtk::Widget, label: &str) -> Option<gtk::Button> {
        if let Ok(btn) = root.clone().downcast::<gtk::Button>()
            && btn.label().as_deref() == Some(label)
        {
            return Some(btn);
        }
        let mut child = root.first_child();
        while let Some(w) = child {
            if let Some(found) = find_button_by_label(&w, label) {
                return Some(found);
            }
            child = w.next_sibling();
        }
        None
    }

    fn collect_labels(root: &gtk::Widget, out: &mut Vec<String>) {
        if let Ok(lbl) = root.clone().downcast::<gtk::Label>() {
            out.push(lbl.text().to_string());
        }
        let mut child = root.first_child();
        while let Some(w) = child {
            collect_labels(&w, out);
            child = w.next_sibling();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sample_note_json(
        id: &str,
        chat_mid: &str,
        author_mid: Option<&str>,
        author_name: &str,
        is_mine: bool,
        text: &str,
        photo_count: u32,
        editable: bool,
        edit_disabled_reason: Option<&str>,
    ) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "chatMid": chat_mid,
            "homeId": chat_mid,
            "authorMid": author_mid,
            "authorName": author_name,
            "isMine": is_mine,
            "text": text,
            "createdTime": 1700000000000_i64,
            "updatedTime": 1700000005000_i64,
            "likeCount": 1,
            "commentCount": 1,
            "liked": false,
            "allowComment": true,
            "attachments": {
                "photoCount": photo_count,
                "videoCount": 0,
                "stickerCount": 0,
                "locationCount": 0,
                "hasLinkPreview": false,
                "linkTitle": null,
                "linkUrl": null,
                "hasOtherRichContent": false
            },
            "editable": editable,
            "editDisabledReason": edit_disabled_reason
        })
    }

    #[test]
    fn classifies_supported_and_unsupported_chats() {
        let group = format!("c{}", "1".repeat(32));
        let dm = format!("u{}", "2".repeat(32));
        let room = format!("r{}", "3".repeat(32));
        assert!(unsupported_chat_reason(&group, "group").is_none());
        assert!(unsupported_chat_reason(&dm, "dm").is_none());
        assert!(unsupported_chat_reason(&dm, "bot").is_some());
        assert!(unsupported_chat_reason(&room, "group").is_some());
        assert!(unsupported_chat_reason("invalid", "group").is_some());
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn gtk_notes_full_workflow_isolation_and_guards() {
        libadwaita::init().unwrap();
        gtk::Settings::default()
            .unwrap()
            .set_gtk_enable_animations(false);
        let temp = std::env::temp_dir().join(format!("line-notes-fixture-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(temp.join("protocol")).unwrap();
        let log = temp.join("requests.jsonl");
        let fake = temp.join("protocol/line-gtk-protocol");
        std::fs::write(
            &fake,
            format!(
                "#!/usr/bin/python3\nimport sys\nfor line in sys.stdin:\n with open({:?}, 'a') as log:\n  log.write(line)\n  log.flush()\n",
                log.to_string_lossy()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let data = temp.join("data");
        AppConfig {
            animations: false,
            tray_enabled: false,
            notifications: false,
            language: "th".into(),
            ..AppConfig::default()
        }
        .save(&data);

        let app = Application::builder()
            .application_id("dev.linegtk.NotesFixture")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let sidecar = Rc::new(Sidecar::spawn(&temp, &data).unwrap());
        let (state, _) = build_state(
            &app,
            PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data,
            sidecar,
        );
        wire_actions(&state);
        *state.session_ready.borrow_mut() = true;

        let group_a = format!("c{}", "1".repeat(32));
        let group_b = format!("c{}", "2".repeat(32));
        let bot_mid = format!("u{}", "3".repeat(32));
        let room_mid = format!("r{}", "4".repeat(32));
        let my_mid = format!("u{}", "a".repeat(32));
        let other_mid = format!("u{}", "b".repeat(32));

        *state.chats.borrow_mut() = vec![
            ChatInfo {
                mid: group_a.clone(),
                name: "กลุ่มทดสอบ".into(),
                kind: "group".into(),
                avatar_path: None,
                last_activity: 100,
                unread: 0,
                preview: String::new(),
                muted: false,
            },
            ChatInfo {
                mid: group_b.clone(),
                name: "กลุ่มสอง".into(),
                kind: "group".into(),
                avatar_path: None,
                last_activity: 90,
                unread: 0,
                preview: String::new(),
                muted: false,
            },
        ];

        // 1. Unsupported bot & legacy room explain restriction without sending requests.
        let bot_sess = open_notes(&state, &bot_mid, "OA Bot", "bot");
        drain();
        assert_eq!(
            bot_sess.list_stack.visible_child_name().as_deref(),
            Some("unsupported")
        );
        assert!(!bot_sess.list_new_btn.is_visible());
        assert!(state.pending.borrow().is_empty());
        bot_sess.window.close();
        drain();

        let room_sess = open_notes(&state, &room_mid, "Legacy Room", "group");
        drain();
        assert_eq!(
            room_sess.list_stack.visible_child_name().as_deref(),
            Some("unsupported")
        );
        assert!(state.pending.borrow().is_empty());
        room_sess.window.close();
        drain();

        // 2. Open chat A and click header notes_btn.
        *state.current_chat.borrow_mut() = Some(group_a.clone());
        state.notes_btn.set_sensitive(true);
        state.notes_btn.emit_clicked();
        drain();
        let reqs = read_requests(&log);
        assert_eq!(reqs.last().unwrap()["method"], "list_notes");
        assert_eq!(reqs.last().unwrap()["params"]["chatMid"], group_a);
        let list_id = reqs.last().unwrap()["id"].as_u64().unwrap();

        let session = state.note_windows.borrow()[0].clone();
        // Switch active chat to B while chat A's list request is still pending!
        *state.current_chat.borrow_mut() = Some(group_b.clone());

        respond(
            &state,
            list_id,
            true,
            serde_json::json!({
                "notes": [
                    sample_note_json("1001", &group_a, Some(&my_mid), "ฉัน", true, "โน้ตของฉัน", 0, true, None),
                    sample_note_json("1002", &group_a, Some(&my_mid), "ฉัน", true, "", 2, false, Some("rich_content")),
                    sample_note_json("1003", &group_a, Some(&other_mid), "เพื่อน", false, "โน้ตเพื่อน", 0, false, Some("not_owner")),
                    sample_note_json("1004", &group_a, None, "", false, "ไม่ทราบผู้เขียน", 0, false, Some("not_owner"))
                ],
                "nextCursor": "1004:1700000005000",
                "totalCount": 5
            }),
            None,
        );
        // Late response still populated chat A's notes window (never switched to B).
        assert_eq!(session.chat_mid, group_a);
        assert_eq!(
            session.list_stack.visible_child_name().as_deref(),
            Some("ready")
        );
        assert_eq!(session.model.borrow().notes.len(), 4);
        assert!(session.list_more_btn.is_visible());

        // Check photo-only note shows Thai attachment indicator and never looks blank.
        let mut list_labels = Vec::new();
        collect_labels(session.list_box.upcast_ref(), &mut list_labels);
        assert!(list_labels.iter().any(|l| l.contains("รูปภาพ 2 รายการ")));
        assert!(list_labels.iter().any(|l| l.contains("ไม่ทราบผู้เขียน")));

        // 3. Pagination & repeated cursor protection.
        let before_count = reqs.len();
        session.list_more_btn.emit_clicked();
        let reqs = wait_request_count(&log, before_count + 1);
        assert_eq!(reqs.last().unwrap()["params"]["chatMid"], group_a);
        let page2_id = reqs.last().unwrap()["id"].as_u64().unwrap();
        respond(
            &state,
            page2_id,
            true,
            serde_json::json!({
                "notes": [
                    sample_note_json("1005", &group_a, Some(&other_mid), "เพื่อน", false, "หน้า 2", 0, false, Some("not_owner"))
                ],
                "nextCursor": "1004:1700000005000",
                "totalCount": 5
            }),
            None,
        );
        assert_eq!(session.model.borrow().notes.len(), 5);
        assert!(!session.list_more_btn.is_visible());
        assert!(session.list_footer_status.is_visible());

        // 4. Create flow: double-click sends ONE write; timeout preserves draft + retry succeeds.
        session.list_new_btn.emit_clicked();
        drain();
        assert_eq!(
            session.view_stack.visible_child_name().as_deref(),
            Some("editor")
        );
        set_text_view_string(&session.editor_input, "โน้ตใหม่บรรทัด 1\nบรรทัด 2");
        let before_count = reqs.len();
        session.editor_submit_btn.emit_clicked();
        session.editor_submit_btn.emit_clicked();
        let reqs = wait_request_count(&log, before_count + 1);
        assert_eq!(reqs.len(), before_count + 1);
        assert_eq!(reqs.last().unwrap()["method"], "create_note");
        assert_eq!(reqs.last().unwrap()["params"]["chatMid"], group_a);
        let create_id = reqs.last().unwrap()["id"].as_u64().unwrap();
        assert!(!session.editor_submit_btn.is_sensitive());

        // Timeout failure preserves draft and shows timeout warning.
        respond(
            &state,
            create_id,
            false,
            serde_json::Value::Null,
            Some("request timed out"),
        );
        assert_eq!(
            text_view_string(&session.editor_input),
            "โน้ตใหม่บรรทัด 1\nบรรทัด 2"
        );
        assert!(session.editor_error_label.text().contains("รีเฟรช"));
        assert!(session.editor_retry_btn.is_visible());

        // Retry succeeds.
        let before_count = reqs.len();
        session.editor_retry_btn.emit_clicked();
        let reqs = wait_request_count(&log, before_count + 1);
        let retry_create_id = reqs.last().unwrap()["id"].as_u64().unwrap();
        respond(
            &state,
            retry_create_id,
            true,
            sample_note_json(
                "2001",
                &group_a,
                Some(&my_mid),
                "ฉัน",
                true,
                "โน้ตใหม่บรรทัด 1\nบรรทัด 2",
                0,
                true,
                None,
            ),
            None,
        );
        assert_eq!(
            session.view_stack.visible_child_name().as_deref(),
            Some("list")
        );
        // Drain the post-create refresh request.
        let reqs = wait_request_count(&log, before_count + 2);
        let refresh_id = reqs.last().unwrap()["id"].as_u64().unwrap();
        respond(
            &state,
            refresh_id,
            true,
            serde_json::json!({
                "notes": [
                    sample_note_json("2001", &group_a, Some(&my_mid), "ฉัน", true, "โน้ตใหม่บรรทัด 1\nบรรทัด 2", 0, true, None),
                    sample_note_json("1001", &group_a, Some(&my_mid), "ฉัน", true, "โน้ตของฉัน", 0, true, None),
                    sample_note_json("1002", &group_a, Some(&my_mid), "ฉัน", true, "", 2, false, Some("rich_content")),
                    sample_note_json("1003", &group_a, Some(&other_mid), "เพื่อน", false, "โน้ตเพื่อน", 0, false, Some("not_owner")),
                    sample_note_json("1004", &group_a, None, "", false, "ไม่ทราบผู้เขียน", 0, false, Some("not_owner"))
                ],
                "nextCursor": null,
                "totalCount": 5
            }),
            None,
        );

        // 5. Detail checks: rich own note disables edit; other/unknown hide edit & delete.
        let rich_note = session.model.borrow().notes[2].clone();
        open_detail(&state, &session, rich_note);
        drain();
        assert!(session.detail_edit_btn.is_visible());
        assert!(!session.detail_edit_btn.is_sensitive());
        assert!(session.detail_banner.is_visible());
        assert!(session.detail_delete_btn.is_visible());

        let unknown_note = session.model.borrow().notes[4].clone();
        open_detail(&state, &session, unknown_note);
        drain();
        assert!(!session.detail_edit_btn.is_visible());
        assert!(!session.detail_delete_btn.is_visible());

        // 6. Own plain-text note: edit enabled, comments display attachment-only comment & add comment, delete requires confirmation.
        let own_plain = session.model.borrow().notes[1].clone();
        open_detail(&state, &session, own_plain);
        drain();
        assert!(session.detail_edit_btn.is_visible());
        assert!(session.detail_edit_btn.is_sensitive());
        assert!(session.detail_delete_btn.is_visible());

        let cmt_req_id = *state
            .pending
            .borrow()
            .iter()
            .find(|(_, p)| matches!(p, Pending::NoteComments { note_id, .. } if note_id == "1001"))
            .unwrap()
            .0;
        respond(
            &state,
            cmt_req_id,
            true,
            serde_json::json!({
                "comments": [{
                    "id": "cmt-photo",
                    "noteId": "1001",
                    "authorMid": other_mid,
                    "authorName": "เพื่อน",
                    "isMine": false,
                    "text": "",
                    "createdTime": 1700000010000_i64,
                    "attachments": { "photoCount": 1, "stickerCount": 0, "otherCount": 0 }
                }],
                "nextCursor": null,
                "totalCount": 1
            }),
            None,
        );
        let mut cmt_labels = Vec::new();
        collect_labels(session.comments_box.upcast_ref(), &mut cmt_labels);
        assert!(cmt_labels.iter().any(|l| l.contains("รูปภาพ 1 รายการ")));

        // Comment double-click sends ONE request, failure preserves draft.
        let current_req_count = read_requests(&log).len();
        set_text_view_string(&session.comment_input, "คอมเมนต์ภาษาไทย");
        session.comment_send_btn.emit_clicked();
        session.comment_send_btn.emit_clicked();
        let reqs = wait_request_count(&log, current_req_count + 1);
        assert_eq!(reqs.len(), current_req_count + 1);
        assert_eq!(reqs.last().unwrap()["method"], "create_note_comment");
        let cmt_create_id = reqs.last().unwrap()["id"].as_u64().unwrap();
        respond(
            &state,
            cmt_create_id,
            false,
            serde_json::Value::Null,
            Some("server error"),
        );
        assert_eq!(text_view_string(&session.comment_input), "คอมเมนต์ภาษาไทย");
        assert!(session.comment_retry_btn.is_visible());

        // Delete confirmation dialog: Cancel sends 0 deletes; Confirm sends 1 delete.
        let before_del = read_requests(&log).len();
        session.detail_delete_btn.emit_clicked();
        drain();
        let dialog = session.model.borrow().confirm_dialog.clone().unwrap();
        let cancel_btn =
            find_button_by_label(dialog.upcast_ref(), &crate::i18n::t("notes_cancel")).unwrap();
        cancel_btn.emit_clicked();
        drain();
        assert_eq!(read_requests(&log).len(), before_del);

        session.detail_delete_btn.emit_clicked();
        drain();
        let dialog = session.model.borrow().confirm_dialog.clone().unwrap();
        let confirm_btn = find_button_by_label(
            dialog.upcast_ref(),
            &crate::i18n::t("notes_delete_confirm_action"),
        )
        .unwrap();
        confirm_btn.emit_clicked();
        let reqs = wait_request_count(&log, before_del + 1);
        assert_eq!(reqs.last().unwrap()["method"], "delete_note");
        assert_eq!(reqs.last().unwrap()["params"]["noteId"], "1001");
        let del_id = reqs.last().unwrap()["id"].as_u64().unwrap();
        respond(
            &state,
            del_id,
            true,
            serde_json::json!({"deleted": true}),
            None,
        );
        assert_eq!(
            session.view_stack.visible_child_name().as_deref(),
            Some("list")
        );
        assert!(!session.model.borrow().notes.iter().any(|n| n.id == "1001"));

        // 7. Closing Notes window drops Rc<NotesSession> so late responses are ignored.
        let weak_session = Rc::downgrade(&session);
        let refresh_before_close = read_requests(&log).len();
        session.list_refresh_btn.emit_clicked();
        let reqs = wait_request_count(&log, refresh_before_close + 1);
        let late_id = reqs.last().unwrap()["id"].as_u64().unwrap();
        let win = session.window.clone();
        drop(session);
        win.close();
        drain();
        assert!(weak_session.upgrade().is_none());
        // Late response after window closed must not panic.
        respond(
            &state,
            late_id,
            true,
            serde_json::json!({"notes": [], "nextCursor": null, "totalCount": 0}),
            None,
        );

        for window in gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Window>().ok())
        {
            window.close();
        }
        drain();
        let _ = std::fs::remove_dir_all(temp);
    }
}
