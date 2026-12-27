use crate::protocol::FlexAction;
use gtk::prelude::*;
use serde::Deserialize;
use serde_json::Value;
use std::rc::Rc;

type Activate = Rc<dyn Fn(FlexAction)>;
pub(super) type ImageAttach = Rc<dyn Fn(&str, gtk::Picture, i32)>;

#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Bubble,
    Carousel,
    Box,
    Text,
    Span,
    Button,
    Separator,
    Spacer,
    Filler,
    Image,
    Icon,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Node {
    #[serde(rename = "type")]
    kind: Kind,
    contents: Vec<Node>,
    header: Option<Box<Node>>,
    hero: Option<Box<Node>>,
    body: Option<Box<Node>>,
    footer: Option<Box<Node>>,
    styles: Styles,
    layout: String,
    align_items: String,
    justify_content: String,
    line_spacing: String,
    text: String,
    size: String,
    weight: String,
    color: String,
    align: String,
    gravity: String,
    wrap: bool,
    max_lines: Option<i32>,
    decoration: String,
    flex: Option<i32>,
    spacing: String,
    margin: String,
    padding_all: String,
    padding_top: String,
    padding_bottom: String,
    padding_start: String,
    padding_end: String,
    background_color: String,
    border_color: String,
    border_width: String,
    corner_radius: String,
    width: String,
    height: String,
    style: String,
    url: String,
    aspect_ratio: String,
    aspect_mode: String,
    action: Option<Action>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Styles {
    header: SectionStyle,
    hero: SectionStyle,
    body: SectionStyle,
    footer: SectionStyle,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SectionStyle {
    background_color: String,
    separator: bool,
    separator_color: String,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Action {
    #[serde(rename = "type")]
    kind: String,
    label: String,
    text: Option<String>,
    data: Option<String>,
    uri: Option<String>,
}

impl Action {
    fn protocol(&self) -> FlexAction {
        FlexAction {
            kind: self.kind.clone(),
            label: self.label.clone(),
            data: if self.kind == "message" {
                self.text.clone()
            } else {
                self.data.clone()
            },
            uri: self.uri.clone(),
        }
    }
}

pub(super) fn render(
    contents: &Value,
    activate: Activate,
    on_image: ImageAttach,
) -> Option<gtk::Widget> {
    let node: Node = serde_json::from_value(contents.clone()).ok()?;
    if !matches!(node.kind, Kind::Bubble | Kind::Carousel | Kind::Box) {
        return None;
    }
    let avail_width = if node.kind == Kind::Bubble {
        bubble_width(&node.size)
    } else {
        320
    };
    let mut budget = 1500;
    render_node(
        &node,
        &activate,
        &on_image,
        avail_width,
        false,
        0,
        &mut budget,
    )
}

fn render_node(
    node: &Node,
    activate: &Activate,
    on_image: &ImageAttach,
    avail_width: i32,
    in_flex_slot: bool,
    depth: usize,
    budget: &mut usize,
) -> Option<gtk::Widget> {
    if depth > 32 || *budget == 0 {
        return None;
    }
    *budget -= 1;
    let widget: gtk::Widget = match node.kind {
        Kind::Bubble => {
            let card_width = bubble_width(&node.size);
            let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
            card.set_size_request(card_width, -1);
            card.set_halign(gtk::Align::Start);
            card.set_valign(gtk::Align::Start);
            card.set_overflow(gtk::Overflow::Hidden);
            style(
                &card,
                "background-color: #ffffff; color: #253c3b; border-radius: 16px; font-size: 16px;",
            );
            for (is_hero, section, section_style) in [
                (false, &node.header, &node.styles.header),
                (true, &node.hero, &node.styles.hero),
                (false, &node.body, &node.styles.body),
                (false, &node.footer, &node.styles.footer),
            ] {
                if let Some(section) = section {
                    if section_style.separator {
                        let separator = gtk::Separator::new(gtk::Orientation::Horizontal);
                        if let Some(color) = color(&section_style.separator_color) {
                            style(
                                &separator,
                                &format!("background-color: {color}; min-height: 1px;"),
                            );
                        }
                        card.append(&separator);
                    }
                    let default_pad =
                        !(is_hero && section.kind == Kind::Image) && section.padding_all.is_empty();
                    let default_left = if default_pad && section.padding_start.is_empty() {
                        20
                    } else {
                        0
                    };
                    let default_right = if default_pad && section.padding_end.is_empty() {
                        20
                    } else {
                        0
                    };
                    let section_avail = (card_width - default_left - default_right).max(40);
                    if let Some(child) = render_node(
                        section,
                        activate,
                        on_image,
                        section_avail,
                        false,
                        depth + 1,
                        budget,
                    ) {
                        let padding = if default_pad { "padding: 20px;" } else { "" };
                        let background = color(&section_style.background_color)
                            .map(|c| format!("background-color: {c};"))
                            .unwrap_or_default();
                        style(
                            &child,
                            &format!("{padding}{background}{}", node_css(section)),
                        );
                        card.append(&child);
                    }
                }
            }
            card.upcast()
        }
        Kind::Carousel => {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            for child in &node.contents {
                let child_avail = if child.kind == Kind::Bubble {
                    bubble_width(&child.size)
                } else {
                    avail_width
                };
                if let Some(widget) = render_node(
                    child,
                    activate,
                    on_image,
                    child_avail,
                    false,
                    depth + 1,
                    budget,
                ) {
                    row.append(&widget);
                }
            }
            gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Automatic)
                .vscrollbar_policy(gtk::PolicyType::Never)
                .max_content_width(420)
                .propagate_natural_width(true)
                .child(&row)
                .build()
                .upcast()
        }
        Kind::Text | Kind::Span => {
            let label = gtk::Label::new(None);
            label.set_xalign(match node.align.as_str() {
                "center" => 0.5,
                "end" => 1.0,
                _ => 0.0,
            });
            label.set_yalign(match node.gravity.as_str() {
                "center" => 0.5,
                "bottom" => 1.0,
                _ => 0.0,
            });
            label.set_wrap(node.wrap);
            label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            label.set_hexpand(node.flex != Some(0));
            if node.wrap {
                label.set_width_chars(1);
                label.set_max_width_chars(1);
            } else {
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            }
            if let Some(lines) = node.max_lines.filter(|n| *n > 0) {
                label.set_lines(lines);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            }
            if node.contents.is_empty() {
                label.set_text(&node.text);
            } else {
                label.set_markup(&node.contents.iter().map(span_markup).collect::<String>());
            }
            if let Some(spacing) = length(&node.line_spacing) {
                label.layout().set_spacing(spacing * 1024);
            }
            label.upcast()
        }
        Kind::Button => {
            let action = node.action.as_ref()?;
            let button = gtk::Button::with_label(&action.label);
            let handler = activate.clone();
            let action = action.protocol();
            button.connect_clicked(move |_| handler(action.clone()));
            let button_css = match node.style.as_str() {
                "primary" => "background: #06c755; color: white; border: none;",
                "secondary" => "background: #eeeeee; color: #111111; border: none;",
                _ => "background: transparent; color: #42659a; border: none; box-shadow: none;",
            };
            style(&button, button_css);
            button.upcast()
        }
        Kind::Separator => gtk::Separator::new(gtk::Orientation::Horizontal).upcast(),
        Kind::Spacer | Kind::Filler => {
            let space = gtk::Box::new(gtk::Orientation::Vertical, 0);
            space.set_size_request(-1, length(&node.size).unwrap_or(0));
            space.set_hexpand(true);
            space.upcast()
        }
        Kind::Image | Kind::Icon => {
            let ratio = parse_aspect_ratio(&node.aspect_ratio);
            let (target_w, target_h, is_full) = if node.kind == Kind::Icon {
                let h = icon_size(&node.size).clamp(8, 128);
                let w = ((h as f64) * ratio).round() as i32;
                (w.clamp(8, 128), h, false)
            } else {
                let pad_all = length(&node.padding_all).unwrap_or(0);
                let pad_h = length(&node.padding_start).unwrap_or(pad_all)
                    + length(&node.padding_end).unwrap_or(pad_all);
                let (w, is_full) = image_width(&node.size, (avail_width - pad_h).max(16));
                let h = ((w as f64) / ratio).round() as i32;
                (w, h.clamp(16, 600), is_full)
            };
            let shrinkable = is_full || (in_flex_slot && node.kind == Kind::Image);
            let stack = gtk::Stack::new();
            stack.set_hhomogeneous(false);
            stack.set_vhomogeneous(false);
            stack.set_overflow(gtk::Overflow::Hidden);
            stack.set_hexpand(true);
            stack.set_vexpand(true);
            let placeholder = gtk::Image::from_icon_name("image-x-generic-symbolic");
            placeholder.set_pixel_size(
                target_w
                    .min(target_h)
                    .min(if node.kind == Kind::Icon { 18 } else { 32 })
                    .max(1),
            );
            placeholder.set_halign(gtk::Align::Center);
            placeholder.set_valign(gtk::Align::Center);
            placeholder.set_opacity(0.35);
            let picture = gtk::Picture::new();
            picture.set_can_shrink(true);
            picture.set_hexpand(true);
            picture.set_vexpand(true);
            picture.set_content_fit(if node.kind == Kind::Image && node.aspect_mode == "cover" {
                gtk::ContentFit::Cover
            } else {
                gtk::ContentFit::Contain
            });
            stack.add_named(&placeholder, Some("placeholder"));
            stack.add_named(&picture, Some("image"));
            stack.set_visible_child_name("placeholder");
            {
                let stack_weak = stack.downgrade();
                picture.connect_paintable_notify(move |pic| {
                    if pic.paintable().is_some()
                        && let Some(stack) = stack_weak.upgrade()
                    {
                        stack.set_visible_child_name("image");
                    }
                });
            }
            let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
            container.set_overflow(gtk::Overflow::Hidden);
            let manager: FlexMediaLayout = glib::Object::new();
            {
                use glib::subclass::types::ObjectSubclassIsExt;
                manager.imp().width.set(target_w);
                manager.imp().height.set(target_h);
                manager.imp().is_full.set(shrinkable);
            }
            container.set_layout_manager(Some(manager));
            container.append(&stack);
            if node.kind == Kind::Icon {
                container.set_size_request(target_w, target_h);
                container.set_hexpand(false);
                container.set_vexpand(false);
                container.set_halign(gtk::Align::Center);
                container.set_valign(gtk::Align::Center);
            } else if shrinkable {
                container.set_hexpand(true);
                container.set_halign(gtk::Align::Fill);
                container.set_size_request(-1, target_h);
            } else {
                container.set_size_request(target_w, target_h);
                container.set_hexpand(false);
                container.set_halign(match node.align.as_str() {
                    "start" => gtk::Align::Start,
                    "end" => gtk::Align::End,
                    _ => gtk::Align::Center,
                });
            }
            if !node.url.is_empty() {
                let max_px = (target_w.max(target_h) * 2).clamp(64, 1024);
                on_image(&node.url, picture, max_px);
            }
            container.upcast()
        }
        Kind::Box | Kind::Unknown => {
            let box_width = length(&node.width).unwrap_or(avail_width);
            let pad_all = length(&node.padding_all).unwrap_or(0);
            let pad_start = length(&node.padding_start).unwrap_or(pad_all);
            let pad_end = length(&node.padding_end).unwrap_or(pad_all);
            let inner_width = (box_width - pad_start - pad_end).max(40);
            let horizontal = matches!(node.layout.as_str(), "horizontal" | "baseline");
            if horizontal {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                let child_weight = |c: &Node| -> i32 {
                    if c.kind == Kind::Icon || !c.width.is_empty() {
                        0
                    } else {
                        c.flex.unwrap_or(1).clamp(0, 100)
                    }
                };
                let spacing_px = length(&node.spacing).unwrap_or(0);
                let total_spacing = spacing_px * (node.contents.len() as i32 - 1).max(0);
                let fixed_sum: i32 = node
                    .contents
                    .iter()
                    .map(|c| {
                        if c.kind == Kind::Icon {
                            let h = icon_size(&c.size).clamp(8, 128);
                            ((h as f64) * parse_aspect_ratio(&c.aspect_ratio))
                                .round()
                                .clamp(8.0, 128.0) as i32
                        } else {
                            length(&c.width).unwrap_or_default()
                        }
                    })
                    .sum();
                let remaining = (inner_width - fixed_sum - total_spacing).max(16);
                let total_flex: i32 = node.contents.iter().map(child_weight).sum::<i32>().max(1);
                let mut weights = Vec::new();
                for child in &node.contents {
                    let w = child_weight(child);
                    let child_avail = if let Some(explicit_w) = length(&child.width) {
                        explicit_w.max(16)
                    } else if w > 0 {
                        ((remaining as f64) * (w as f64) / (total_flex as f64))
                            .round()
                            .clamp(16.0, inner_width as f64) as i32
                    } else {
                        inner_width
                    };
                    if let Some(widget) = render_node(
                        child,
                        activate,
                        on_image,
                        child_avail,
                        w > 0,
                        depth + 1,
                        budget,
                    ) {
                        if let Some(margin) = length(&child.margin) {
                            widget.set_margin_top(0);
                            widget.set_margin_start(margin);
                        }
                        widget.set_valign(match node.align_items.as_str() {
                            "center" => gtk::Align::Center,
                            "flex-end" => gtk::Align::End,
                            "flex-start" => gtk::Align::Start,
                            _ if child.kind == Kind::Icon => gtk::Align::Center,
                            _ => gtk::Align::Fill,
                        });
                        weights.push(w);
                        row.append(&widget);
                    }
                }
                let manager: FlexRowLayout = glib::Object::new();
                use glib::subclass::types::ObjectSubclassIsExt;
                *manager.imp().weights.borrow_mut() = weights;
                manager.imp().spacing.set(spacing_px);
                row.set_layout_manager(Some(manager));
                row.upcast()
            } else {
                let column = gtk::Box::new(
                    gtk::Orientation::Vertical,
                    length(&node.spacing).unwrap_or(0),
                );
                if !node.text.is_empty() {
                    column.append(&gtk::Label::new(Some(&node.text)));
                }
                for child in &node.contents {
                    if let Some(widget) = render_node(
                        child,
                        activate,
                        on_image,
                        inner_width,
                        false,
                        depth + 1,
                        budget,
                    ) {
                        match node.align_items.as_str() {
                            "center" => widget.set_halign(gtk::Align::Center),
                            "flex-end" => widget.set_halign(gtk::Align::End),
                            "flex-start" => widget.set_halign(gtk::Align::Start),
                            _ if !matches!(child.kind, Kind::Image | Kind::Icon) => {
                                widget.set_halign(gtk::Align::Fill);
                            }
                            _ => {}
                        }
                        column.append(&widget);
                    }
                }
                column.upcast()
            }
        }
    };
    let widget = if matches!(node.kind, Kind::Box | Kind::Unknown)
        && matches!(node.justify_content.as_str(), "center" | "flex-end")
    {
        let horizontal = matches!(node.layout.as_str(), "horizontal" | "baseline");
        let container = gtk::Box::new(
            if horizontal {
                gtk::Orientation::Horizontal
            } else {
                gtk::Orientation::Vertical
            },
            0,
        );
        let align = if node.justify_content == "center" {
            gtk::Align::Center
        } else {
            gtk::Align::End
        };
        if horizontal {
            widget.set_hexpand(true);
            widget.set_halign(align);
        } else {
            widget.set_vexpand(true);
            widget.set_valign(align);
        }
        container.append(&widget);
        container.upcast::<gtk::Widget>()
    } else {
        widget
    };
    if !node.corner_radius.is_empty() {
        widget.set_overflow(gtk::Overflow::Hidden);
    }
    style(&widget, &node_css(node));
    if let Some(margin) = length(&node.margin) {
        widget.set_margin_top(margin);
    }
    if let Some(width) = length(&node.width) {
        widget.set_size_request(width, widget.height_request());
    }
    if let Some(height) = length(&node.height) {
        widget.set_size_request(widget.width_request(), height);
    }
    if node.kind != Kind::Button
        && let Some(action) = &node.action
    {
        let click = gtk::GestureClick::new();
        click.set_button(1);
        let action = action.protocol();
        let handler = activate.clone();
        click.connect_released(move |_, _, _, _| handler(action.clone()));
        widget.add_controller(click);
        widget.set_cursor_from_name(Some("pointer"));
    }
    Some(widget)
}

fn bubble_width(size: &str) -> i32 {
    match size {
        "nano" => 180,
        "micro" => 220,
        "kilo" => 260,
        "giga" => 360,
        _ => 320,
    }
}

fn parse_aspect_ratio(value: &str) -> f64 {
    let Some((w, h)) = value.trim().split_once(':') else {
        return 1.0;
    };
    let (Ok(w), Ok(h)) = (w.trim().parse::<f64>(), h.trim().parse::<f64>()) else {
        return 1.0;
    };
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return 1.0;
    }
    (w / h).clamp(0.1, 10.0)
}

fn icon_size(value: &str) -> i32 {
    match value {
        "xxs" => 11,
        "xs" => 13,
        "sm" => 14,
        "md" => 16,
        "lg" => 19,
        "xl" => 22,
        "xxl" => 29,
        "3xl" => 35,
        "4xl" => 48,
        "5xl" => 74,
        _ => length(value).map(|px| px.clamp(8, 128)).unwrap_or(16),
    }
}

fn image_width(value: &str, avail_width: i32) -> (i32, bool) {
    let max_w = avail_width.max(16);
    match value {
        "full" => (max_w, true),
        "xxs" => (40.min(max_w), false),
        "xs" => (60.min(max_w), false),
        "sm" => (80.min(max_w), false),
        "md" => (100.min(max_w), false),
        "lg" => (120.min(max_w), false),
        "xl" => (140.min(max_w), false),
        "xxl" => (160.min(max_w), false),
        "3xl" => (180.min(max_w), false),
        "4xl" => (200.min(max_w), false),
        "5xl" => (220.min(max_w), false),
        _ => {
            if let Some(pct) = value
                .strip_suffix('%')
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite() && *n > 0.0)
            {
                let px = ((max_w as f64) * pct / 100.0).round() as i32;
                return (px.clamp(16, max_w), false);
            }
            if let Some(px) = length(value) {
                return (px.clamp(16, max_w), false);
            }
            (100.min(max_w), false)
        }
    }
}

fn color(value: &str) -> Option<&str> {
    let hex = value.strip_prefix('#')?;
    (matches!(hex.len(), 6 | 8) && hex.bytes().all(|c| c.is_ascii_hexdigit())).then_some(value)
}

fn length(value: &str) -> Option<i32> {
    match value {
        "none" => Some(0),
        "xs" => Some(2),
        "sm" => Some(4),
        "md" => Some(8),
        "lg" => Some(12),
        "xl" => Some(16),
        "xxl" => Some(20),
        _ => value
            .strip_suffix("px")?
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0 && *n <= 1000.0)
            .map(|n| n.round() as i32),
    }
}

fn font_size(size: &str) -> Option<i32> {
    match size {
        "xxs" => Some(10),
        "xs" => Some(12),
        "sm" => Some(13),
        "md" => Some(14),
        "lg" => Some(16),
        "xl" => Some(20),
        "xxl" => Some(24),
        "3xl" => Some(30),
        "4xl" => Some(36),
        "5xl" => Some(48),
        _ => length(size),
    }
}

fn node_css(node: &Node) -> String {
    let mut css = String::new();
    for (property, value) in [
        ("background-color", &node.background_color),
        ("color", &node.color),
        ("border-color", &node.border_color),
    ] {
        if let Some(value) = color(value) {
            css.push_str(&format!("{property}: {value};"));
        }
    }
    for (property, value) in [
        ("padding", &node.padding_all),
        ("padding-top", &node.padding_top),
        ("padding-bottom", &node.padding_bottom),
        ("padding-left", &node.padding_start),
        ("padding-right", &node.padding_end),
        ("border-radius", &node.corner_radius),
        ("border-width", &node.border_width),
    ] {
        if let Some(value) = length(value) {
            css.push_str(&format!("{property}: {value}px;"));
        }
    }
    if !node.border_width.is_empty() {
        css.push_str("border-style: solid;");
    }
    if matches!(node.kind, Kind::Text | Kind::Span) {
        if let Some(size) = Some(font_size(&node.size).unwrap_or(16)) {
            css.push_str(&format!("font-size: {size}px;"));
        }
        if node.weight == "bold" {
            css.push_str("font-weight: 700;");
        }
        if matches!(node.decoration.as_str(), "underline" | "line-through") {
            css.push_str(&format!("text-decoration-line: {};", node.decoration));
        }
    }
    css
}

fn span_markup(node: &Node) -> String {
    let mut attrs = String::new();
    if let Some(color) = color(&node.color) {
        attrs.push_str(&format!(" foreground=\"{}\"", &color[..7]));
    }
    if let Some(size) = font_size(&node.size) {
        attrs.push_str(&format!(" size=\"{}\"", size * 1024));
    }
    if node.weight == "bold" {
        attrs.push_str(" weight=\"bold\"");
    }
    match node.decoration.as_str() {
        "underline" => attrs.push_str(" underline=\"single\""),
        "line-through" => attrs.push_str(" strikethrough=\"true\""),
        _ => {}
    }
    format!(
        "<span{attrs}>{}</span>",
        glib::markup_escape_text(&node.text)
    )
}

fn style(widget: &impl IsA<gtk::Widget>, css: &str) {
    if css.is_empty() {
        return;
    }
    thread_local! {
        static FLEX_CSS_CACHE: std::cell::RefCell<std::collections::HashMap<String, gtk::CssProvider>> =
            std::cell::RefCell::new(std::collections::HashMap::new());
    }
    let provider = FLEX_CSS_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(existing) = map.get(css) {
            return existing.clone();
        }
        let provider = gtk::CssProvider::new();
        provider.load_from_string(&format!("* {{ {css} }}"));
        if map.len() >= 512 {
            map.clear();
        }
        map.insert(css.to_string(), provider.clone());
        provider
    });
    #[allow(deprecated)]
    widget
        .style_context()
        .add_provider(&provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 30);
}

mod row_layout {
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    pub struct FlexRowLayout {
        pub weights: RefCell<Vec<i32>>,
        pub spacing: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FlexRowLayout {
        const NAME: &'static str = "LineFlexRowLayout";
        type Type = super::FlexRowLayout;
        type ParentType = gtk::LayoutManager;
    }
    impl ObjectImpl for FlexRowLayout {}

    impl FlexRowLayout {
        fn children(&self, widget: &gtk::Widget) -> Vec<gtk::Widget> {
            let mut result = Vec::new();
            let mut child = widget.first_child();
            while let Some(current) = child {
                child = current.next_sibling();
                if current.should_layout() {
                    result.push(current);
                }
            }
            result
        }

        fn widths(&self, children: &[gtk::Widget], width: i32) -> Vec<i32> {
            let weights = self.weights.borrow();
            let fixed = children
                .iter()
                .enumerate()
                .map(|(i, child)| {
                    if weights.get(i) == Some(&0) {
                        child.measure(gtk::Orientation::Horizontal, -1).1
                    } else {
                        0
                    }
                })
                .collect::<Vec<_>>();
            let remaining = (width
                - fixed.iter().sum::<i32>()
                - self.spacing.get() * (children.len() as i32 - 1).max(0))
            .max(0);
            let total = weights.iter().sum::<i32>().max(1);
            let mut used = 0;
            let mut previous = 0;
            fixed
                .into_iter()
                .enumerate()
                .map(|(i, fixed)| {
                    let weight = weights.get(i).copied().unwrap_or(1);
                    if weight == 0 {
                        return fixed;
                    }
                    used += weight;
                    let edge = remaining * used / total;
                    let width = edge - previous;
                    previous = edge;
                    width
                })
                .collect()
        }
    }

    impl LayoutManagerImpl for FlexRowLayout {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            widget: &gtk::Widget,
            orientation: gtk::Orientation,
            for_size: i32,
        ) -> (i32, i32, i32, i32) {
            let children = self.children(widget);
            if orientation == gtk::Orientation::Horizontal {
                let spacing = self.spacing.get() * (children.len() as i32 - 1).max(0);
                let (minimum, natural) =
                    children
                        .iter()
                        .fold((spacing, spacing), |(minimum, natural), child| {
                            let (min, nat, _, _) = child.measure(orientation, -1);
                            (minimum + min, natural + nat.max(min))
                        });
                return (minimum, natural, -1, -1);
            }
            let widths = self.widths(&children, if for_size < 0 { 320 } else { for_size });
            let (minimum, natural) =
                children
                    .iter()
                    .zip(widths)
                    .fold((0, 0), |(minimum, natural), (child, width)| {
                        let (min, nat, _, _) = child.measure(orientation, width);
                        (minimum.max(min), natural.max(nat.max(min)))
                    });
            (minimum, natural, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _: i32) {
            let children = self.children(widget);
            let widths = self.widths(&children, width);
            let mut x = 0;
            for (child, width) in children.iter().zip(widths) {
                let transform =
                    gtk::gsk::Transform::new().translate(&gtk::graphene::Point::new(x as f32, 0.0));
                child.allocate(width, height, -1, Some(transform));
                x += width + self.spacing.get();
            }
        }
    }
}

glib::wrapper! {
    pub struct FlexRowLayout(ObjectSubclass<row_layout::FlexRowLayout>) @extends gtk::LayoutManager;
}

mod media_layout {
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use std::cell::Cell;

    #[derive(Default)]
    pub struct FlexMediaLayout {
        pub width: Cell<i32>,
        pub height: Cell<i32>,
        pub is_full: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FlexMediaLayout {
        const NAME: &'static str = "LineFlexMediaLayout";
        type Type = super::FlexMediaLayout;
        type ParentType = gtk::LayoutManager;
    }
    impl ObjectImpl for FlexMediaLayout {}

    impl LayoutManagerImpl for FlexMediaLayout {
        fn measure(
            &self,
            widget: &gtk::Widget,
            orientation: gtk::Orientation,
            for_size: i32,
        ) -> (i32, i32, i32, i32) {
            if let Some(child) = widget.first_child()
                && child.should_layout()
            {
                let _ = child.measure(orientation, for_size);
            }
            match orientation {
                gtk::Orientation::Horizontal => {
                    let w = self.width.get().max(1);
                    let min = if self.is_full.get() { 0 } else { w };
                    (min, w, -1, -1)
                }
                gtk::Orientation::Vertical => {
                    let h = self.height.get().max(1);
                    (h, h, -1, -1)
                }
                _ => (0, 0, -1, -1),
            }
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, baseline: i32) {
            let mut child = widget.first_child();
            while let Some(current) = child {
                child = current.next_sibling();
                if current.should_layout() {
                    current.allocate(width, height, baseline, None);
                }
            }
        }
    }
}

glib::wrapper! {
    pub struct FlexMediaLayout(ObjectSubclass<media_layout::FlexMediaLayout>) @extends gtk::LayoutManager;
}

#[cfg(test)]
mod tests;
