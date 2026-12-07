//! The look: neutral dark greys with a blue accent, Segoe UI text, Windows' own icon font, and
//! the small custom widgets (buttons, switches, rows, cards…).

use egui::{
    pos2, vec2, Align, Align2, Color32, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Layout, Rect, Response,
    Rounding, Sense, Stroke, Ui, Vec2,
};

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub const WINDOW: Color32 = rgb(0x1F, 0x1F, 0x1F);
pub const SIDEBAR: Color32 = rgb(0x1B, 0x1B, 0x1B);
pub const CONTENT: Color32 = rgb(0x23, 0x23, 0x23);
pub const CARD: Color32 = rgb(0x2B, 0x2B, 0x2B);
pub const CARD_HOVER: Color32 = rgb(0x31, 0x31, 0x31);
pub const LINE: Color32 = rgb(0x35, 0x35, 0x35);
pub const LINE_SOFT: Color32 = rgb(0x2E, 0x2E, 0x2E);
pub const INPUT: Color32 = rgb(0x1A, 0x1A, 0x1A);
pub const INPUT_LINE: Color32 = rgb(0x40, 0x40, 0x40);
pub const SELECTED: Color32 = rgb(0x2D, 0x2D, 0x2D);
pub const BUTTON: Color32 = rgb(0x33, 0x33, 0x33);
pub const BUTTON_HOVER: Color32 = rgb(0x3D, 0x3D, 0x3D);
pub const BUTTON_LINE: Color32 = rgb(0x44, 0x44, 0x44);
pub const TEXT: Color32 = rgb(0xF2, 0xF2, 0xF2);
pub const TEXT_SOFT: Color32 = rgb(0xD6, 0xD6, 0xD6);
pub const MUTED: Color32 = rgb(0xA8, 0xA8, 0xA8);
pub const FAINT: Color32 = rgb(0x7A, 0x7A, 0x7A);
pub const ACCENT: Color32 = rgb(0x3B, 0x82, 0xF6);
pub const ACCENT_HOVER: Color32 = rgb(0x2F, 0x6F, 0xE0);
pub const ACCENT_TEXT: Color32 = rgb(0x6E, 0xA8, 0xFF);
pub const ACCENT_SOFT: Color32 = rgb(0x16, 0x27, 0x4A);
pub const ACCENT_SOFT_LINE: Color32 = rgb(0x24, 0x42, 0x7A);
pub const OK: Color32 = rgb(0x3E, 0xCF, 0x6E);
pub const WARN: Color32 = rgb(0xF0, 0xB2, 0x32);
pub const BAD: Color32 = rgb(0xF0, 0x54, 0x54);
pub const BAD_SOFT: Color32 = rgb(0x3A, 0x1E, 0x1E);
pub const CLOSE_RED: Color32 = rgb(0xC4, 0x2B, 0x1C);

// ------------------------------------------------------------------ icons (Segoe Fluent Icons / MDL2 Assets)

pub mod icon {
    pub const HOME: char = '\u{E80F}';
    pub const BACKUP: char = '\u{E74E}';
    pub const SYNC: char = '\u{E895}';
    pub const CLONE: char = '\u{E8C8}';
    pub const DRIVE: char = '\u{EDA2}';
    pub const RESTORE: char = '\u{E777}';
    pub const TOOLS: char = '\u{E90F}';
    pub const HISTORY: char = '\u{E81C}';
    pub const SETTINGS: char = '\u{E713}';
    pub const MINIMIZE: char = '\u{E921}';
    pub const MAXIMIZE: char = '\u{E922}';
    pub const UNMAXIMIZE: char = '\u{E923}';
    pub const CLOSE: char = '\u{E8BB}';
    pub const ADD: char = '\u{E710}';
    pub const PLAY: char = '\u{E768}';
    pub const PAUSE: char = '\u{E769}';
    pub const STOP: char = '\u{E71A}';
    pub const DELETE: char = '\u{E74D}';
    pub const EDIT: char = '\u{E70F}';
    pub const FOLDER: char = '\u{E8B7}';
    pub const FILE: char = '\u{E8A5}';
    pub const SEARCH: char = '\u{E721}';
    pub const REFRESH: char = '\u{E72C}';
    pub const DOWNLOAD: char = '\u{E896}';
    pub const UPDATE: char = '\u{E895}';
    pub const WARNING: char = '\u{E7BA}';
    pub const ERROR: char = '\u{EA39}';
    pub const DONE: char = '\u{E930}';
    pub const INFO: char = '\u{E946}';
    pub const GAME: char = '\u{E7FC}';
    pub const MAIL: char = '\u{E715}';
    pub const WIFI: char = '\u{E701}';
    pub const LOCK: char = '\u{E72E}';
    pub const GLOBE: char = '\u{E774}';
    pub const PHONE: char = '\u{E8EA}';
    pub const CLOCK: char = '\u{E823}';
    pub const SHIELD: char = '\u{EA18}';
    pub const CHEVRON_RIGHT: char = '\u{E76C}';
    pub const BACK: char = '\u{E72B}';
    pub const NETWORK: char = '\u{E968}';
    pub const PICTURE: char = '\u{E91B}';
    pub const CHECK: char = '\u{E73E}';
    pub const CANCEL: char = '\u{E711}';
    pub const DEVICES: char = '\u{E772}';
    pub const BROOM: char = '\u{EA99}';
    pub const SPEED: char = '\u{EC4A}';
    pub const BELL: char = '\u{EA8F}';
    pub const KEY: char = '\u{E8D7}';
    pub const DISK: char = '\u{E7F8}';
    pub const WINDOWS: char = '\u{E782}';
    pub const EYE: char = '\u{E7B3}';
    pub const OPEN: char = '\u{E8A7}';
    pub const SAVE: char = '\u{E74E}';
    pub const SHREDDER: char = '\u{E74D}';
    pub const POINT: char = '\u{E81C}';
    pub const EXPORT: char = '\u{EDE1}';
    pub const IMPORT: char = '\u{E8B5}';
    pub const LOG: char = '\u{E7C3}';
    pub const POWER: char = '\u{E7E8}';
    pub const MOUSE: char = '\u{E962}';
    pub const USB: char = '\u{E88E}';
}

pub fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}

pub fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}

pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, bold_family())
}

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, icons())
}

fn windows_font(names: &[&str]) -> Option<Vec<u8>> {
    let dir = std::env::var("SystemRoot").map(|r| format!(r"{r}\Fonts")).unwrap_or_else(|_| r"C:\Windows\Fonts".into());
    names.iter().find_map(|n| std::fs::read(format!(r"{dir}\{n}")).ok())
}

/// Segoe UI for text, Segoe UI Semibold for headings, and Windows' icon font.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut bold_list = Vec::new();
    if let Some(data) = windows_font(&["segoeui.ttf"]) {
        fonts.font_data.insert("segoe".into(), FontData::from_owned(data));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "segoe".into());
    }
    if let Some(data) = windows_font(&["seguisb.ttf", "segoeuib.ttf"]) {
        fonts.font_data.insert("segoe-bold".into(), FontData::from_owned(data));
        bold_list.push("segoe-bold".to_string());
    }
    bold_list.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(bold_family(), bold_list);
    let mut icon_list = Vec::new();
    if let Some(data) = windows_font(&["SegoeIcons.ttf", "segmdl2.ttf"]) {
        fonts.font_data.insert("icons".into(), FontData::from_owned(data));
        icon_list.push("icons".to_string());
    }
    icon_list.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(icons(), icon_list);
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (egui::TextStyle::Heading, font(22.0)),
        (egui::TextStyle::Body, font(14.0)),
        (egui::TextStyle::Button, font(14.0)),
        (egui::TextStyle::Small, font(12.0)),
        (egui::TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.interact_size = vec2(32.0, 30.0);
    style.spacing.scroll = egui::style::ScrollStyle::thin();
    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = CONTENT;
    v.window_fill = CARD;
    v.window_stroke = Stroke::new(1.0_f32, LINE);
    v.window_rounding = Rounding::same(10.0);
    v.extreme_bg_color = INPUT;
    v.faint_bg_color = CARD;
    v.selection.bg_fill = ACCENT_SOFT_LINE;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT_TEXT);
    v.hyperlink_color = ACCENT_TEXT;
    v.override_text_color = Some(TEXT_SOFT);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open, &mut v.widgets.noninteractive] {
        w.rounding = Rounding::same(6.0);
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SOFT);
    v.widgets.inactive.bg_fill = BUTTON;
    v.widgets.inactive.weak_bg_fill = BUTTON;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BUTTON_LINE);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.hovered.bg_fill = BUTTON_HOVER;
    v.widgets.hovered.weak_bg_fill = BUTTON_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, rgb(0x55, 0x55, 0x55));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.active.bg_fill = rgb(0x45, 0x45, 0x45);
    v.widgets.active.weak_bg_fill = rgb(0x45, 0x45, 0x45);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.open.bg_fill = BUTTON_HOVER;
    v.widgets.open.weak_bg_fill = BUTTON_HOVER;
    v.popup_shadow = egui::epaint::Shadow { offset: vec2(0.0, 6.0), blur: 18.0, spread: 0.0, color: Color32::from_black_alpha(120) };
    v.window_shadow = egui::epaint::Shadow { offset: vec2(0.0, 10.0), blur: 30.0, spread: 0.0, color: Color32::from_black_alpha(140) };
    ctx.set_style(style);
}

// ------------------------------------------------------------------ widgets

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Danger,
    Ghost,
}

fn text_size(ui: &Ui, text: &str, f: &FontId) -> Vec2 {
    ui.fonts(|fonts| fonts.layout_no_wrap(text.to_string(), f.clone(), TEXT).size())
}

/// A button with optional icon. `enabled = false` greys it out.
pub fn button_ex(ui: &mut Ui, kind: Kind, glyph: Option<char>, text: &str, enabled: bool) -> Response {
    let f = font(13.5);
    let tw = text_size(ui, text, &f).x;
    let iw = if glyph.is_some() { 22.0 } else { 0.0 };
    let pad = if text.is_empty() { 8.0 } else { 16.0 };
    let size = vec2((tw + iw + pad * 2.0).max(if text.is_empty() { 32.0 } else { 72.0 }), 32.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let hovered = enabled && resp.hovered();
    let (fill, stroke, fg) = match kind {
        Kind::Primary => (if hovered { ACCENT_HOVER } else { ACCENT }, Color32::TRANSPARENT, Color32::WHITE),
        Kind::Secondary => (if hovered { BUTTON_HOVER } else { BUTTON }, BUTTON_LINE, TEXT),
        Kind::Danger => (if hovered { rgb(0x4A, 0x22, 0x22) } else { BAD_SOFT }, rgb(0x6A, 0x30, 0x30), rgb(0xFF, 0x9A, 0x9A)),
        Kind::Ghost => (if hovered { BUTTON_HOVER } else { Color32::TRANSPARENT }, Color32::TRANSPARENT, TEXT_SOFT),
    };
    let (fill, fg) = if enabled { (fill, fg) } else { (fill.gamma_multiply(0.5), FAINT) };
    let p = ui.painter();
    p.rect(rect, Rounding::same(6.0), fill, Stroke::new(1.0_f32, stroke));
    let mut x = rect.center().x - (tw + iw) / 2.0;
    if let Some(g) = glyph {
        p.text(pos2(x + 8.0, rect.center().y), Align2::CENTER_CENTER, g, icon_font(14.0), fg);
        x += iw;
    }
    if !text.is_empty() {
        p.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, text, f, fg);
    }
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

pub fn button(ui: &mut Ui, kind: Kind, text: &str) -> Response {
    button_ex(ui, kind, None, text, true)
}

pub fn icon_button(ui: &mut Ui, glyph: char, tip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, Rounding::same(6.0), BUTTON_HOVER);
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, icon_font(15.0), if resp.hovered() { TEXT } else { MUTED });
    resp.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand)
}

/// An on/off switch (blue when on).
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 20.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let fill = lerp_color(rgb(0x3A, 0x3A, 0x3A), ACCENT, t);
    ui.painter().rect_filled(rect, Rounding::same(10.0), fill);
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, t);
    let knob = lerp_color(rgb(0x9A, 0x9A, 0x9A), rgb(0x0D, 0x1B, 0x33), t);
    ui.painter().circle_filled(pos2(x, rect.center().y), 7.0, knob);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// A tick box with its label.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, label: &str) -> Response {
    let f = font(13.5);
    let tw = text_size(ui, label, &f).x;
    let (rect, mut resp) = ui.allocate_exact_size(vec2(22.0 + tw, 22.0), Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    let b = Rect::from_center_size(pos2(rect.left() + 9.0, rect.center().y), vec2(16.0, 16.0));
    let p = ui.painter();
    if *checked {
        p.rect_filled(b, Rounding::same(4.0), ACCENT);
        p.text(b.center(), Align2::CENTER_CENTER, icon::CHECK, icon_font(11.0), Color32::WHITE);
    } else {
        p.rect(b, Rounding::same(4.0), INPUT, Stroke::new(1.0_f32, if resp.hovered() { MUTED } else { INPUT_LINE }));
    }
    p.text(pos2(rect.left() + 24.0, rect.center().y), Align2::LEFT_CENTER, label, f, TEXT_SOFT);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn radio(ui: &mut Ui, selected: bool, label: &str) -> Response {
    let f = font(13.5);
    let tw = text_size(ui, label, &f).x;
    let (rect, resp) = ui.allocate_exact_size(vec2(22.0 + tw, 22.0), Sense::click());
    let c = pos2(rect.left() + 9.0, rect.center().y);
    let p = ui.painter();
    p.circle(c, 8.0, INPUT, Stroke::new(1.0_f32, if selected { ACCENT } else if resp.hovered() { MUTED } else { INPUT_LINE }));
    if selected {
        p.circle_filled(c, 4.5, ACCENT);
    }
    p.text(pos2(rect.left() + 24.0, rect.center().y), Align2::LEFT_CENTER, label, f, TEXT_SOFT);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A grouped card (rows inside are separated with `row_line`).
pub fn card() -> egui::Frame {
    egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0_f32, LINE)).rounding(Rounding::same(8.0)).inner_margin(egui::Margin::ZERO)
}

/// Section heading above a card.
pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(text).font(font(12.5)).color(MUTED));
    ui.add_space(2.0);
}

pub fn row_line(ui: &mut Ui) {
    let r = ui.available_rect_before_wrap();
    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0_f32, LINE));
}

/// A row in a card: icon, title and subtitle on the left; `right` draws controls on the right.
///
/// The returned response senses clicks on the whole row. It is registered *before* the row's
/// own buttons (using last frame's size), so those buttons stay clickable on top of it.
/// Use `.clicked()` / `.double_clicked()` on it directly — never `.interact()` again.
pub fn row(ui: &mut Ui, glyph: Option<(char, Color32)>, title: &str, sub: &str, right: impl FnOnce(&mut Ui)) -> Response {
    let id = ui.next_auto_id().with("row_bg");
    let last: Option<egui::Rect> = ui.data(|d| d.get_temp(id));
    let bg = last.map(|r| ui.interact(r, id, Sense::click()));
    // Settings rows (no icon) aren't clickable as a whole, so they don't light up.
    if glyph.is_some() && bg.as_ref().map(|b| b.hovered()).unwrap_or(false) {
        if let Some(r) = last {
            ui.painter().rect_filled(r, Rounding::ZERO, CARD_HOVER);
        }
    }
    let inner = egui::Frame::none().inner_margin(egui::Margin::symmetric(16.0, 11.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            if let Some((g, c)) = glyph {
                ui.add_sized([22.0, 22.0], egui::Label::new(egui::RichText::new(g.to_string()).font(icon_font(18.0)).color(c)));
                ui.add_space(4.0);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                right(ui);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(egui::Label::new(egui::RichText::new(title).font(font(14.0)).color(TEXT)).truncate());
                        if !sub.is_empty() {
                            ui.add(egui::Label::new(egui::RichText::new(sub).font(font(12.0)).color(FAINT)).truncate());
                        }
                    });
                });
            });
        });
    });
    let rect = inner.response.rect;
    ui.data_mut(|d| d.insert_temp(id, rect));
    if last != Some(rect) {
        ui.ctx().request_repaint();
    }
    bg.unwrap_or(inner.response)
}

/// A thin progress bar; `fraction` < 0 shows a moving stripe.
pub fn progress_bar(ui: &mut Ui, fraction: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(height / 2.0), rgb(0x3A, 0x3A, 0x3A));
    if fraction >= 0.0 {
        let mut r = rect;
        r.set_width(rect.width() * fraction.clamp(0.0, 1.0));
        if r.width() > 0.5 {
            p.rect_filled(r, Rounding::same(height / 2.0), ACCENT);
        }
    } else {
        let t = (ui.input(|i| i.time) as f32 * 0.6).fract();
        let w = rect.width() * 0.3;
        let x = rect.left() - w + (rect.width() + w) * t;
        let r = Rect::from_min_max(pos2(x.max(rect.left()), rect.top()), pos2((x + w).min(rect.right()), rect.bottom()));
        p.rect_filled(r, Rounding::same(height / 2.0), ACCENT);
        ui.ctx().request_repaint();
    }
}

/// A small coloured label ("Failed", "Encrypted"…).
pub fn badge(ui: &mut Ui, text: &str, color: Color32) {
    let f = font(11.5);
    let w = text_size(ui, text, &f).x + 14.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    ui.painter().rect_filled(rect, Rounding::same(10.0), color.gamma_multiply(0.18));
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, f, color);
}

pub fn status_color(s: crate::model::RunStatus) -> Color32 {
    use crate::model::RunStatus::*;
    match s {
        Succeeded => OK,
        CompletedWithWarnings | Partial => WARN,
        Failed => BAD,
        Cancelled => MUTED,
        Running => ACCENT_TEXT,
    }
}

/// A text box filling `width` (0 = all available).
pub fn text_input(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> Response {
    let w = if width <= 0.0 { ui.available_width() } else { width };
    ui.add(egui::TextEdit::singleline(value).hint_text(egui::RichText::new(hint).color(FAINT)).desired_width(w).margin(vec2(8.0, 6.0)))
}

pub fn password_input(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> Response {
    let w = if width <= 0.0 { ui.available_width() } else { width };
    ui.add(egui::TextEdit::singleline(value).password(true).hint_text(egui::RichText::new(hint).color(FAINT)).desired_width(w).margin(vec2(8.0, 6.0)))
}

pub fn number_input(ui: &mut Ui, value: &mut i32, min: i32, max: i32, width: f32) -> Response {
    let r = ui.add_sized([width, 30.0], egui::DragValue::new(value).range(min..=max));
    *value = (*value).clamp(min, max);
    r
}

/// A drop-down picking one of `options` (value, label).
pub fn dropdown<T: PartialEq + Clone>(ui: &mut Ui, id: &str, value: &mut T, options: &[(T, String)], width: f32) -> Response {
    let current = options.iter().find(|o| o.0 == *value).map(|o| o.1.clone()).unwrap_or_default();
    let mut changed = false;
    let mut r = egui::ComboBox::from_id_salt(id)
        .width(width)
        .selected_text(current)
        .show_ui(ui, |ui| {
            for (v, label) in options {
                if ui.selectable_label(*value == *v, label).clicked() && *value != *v {
                    *value = v.clone();
                    changed = true;
                }
            }
        })
        .response;
    if changed {
        r.mark_changed();
    }
    r
}

pub fn heading(ui: &mut Ui, title: &str, sub: &str) {
    ui.label(egui::RichText::new(title).font(bold(22.0)).color(TEXT));
    if !sub.is_empty() {
        ui.add_space(2.0);
        ui.label(egui::RichText::new(sub).font(font(13.0)).color(MUTED));
    }
    ui.add_space(10.0);
}

pub fn muted(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Label::new(egui::RichText::new(text).font(font(12.5)).color(MUTED)).wrap())
}

pub fn faint(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Label::new(egui::RichText::new(text).font(font(12.0)).color(FAINT)).wrap())
}

/// A settings row: label and hint on the left, a control on the right.
pub fn setting(ui: &mut Ui, title: &str, sub: &str, control: impl FnOnce(&mut Ui)) {
    row(ui, None, title, sub, control);
}

/// A message strip (info, warning or error).
pub fn banner(ui: &mut Ui, glyph: char, color: Color32, text: &str) {
    egui::Frame::none().fill(color.gamma_multiply(0.12)).stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.35))).rounding(Rounding::same(8.0)).inner_margin(egui::Margin::symmetric(12.0, 9.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(glyph.to_string()).font(icon_font(15.0)).color(color));
            ui.add(egui::Label::new(egui::RichText::new(text).font(font(13.0)).color(TEXT_SOFT)).wrap());
        });
    });
}

/// Paints the logo texture (or a blue circle if it's missing).
pub fn logo(ui: &mut Ui, tex: Option<&egui::TextureHandle>, size: f32) {
    match tex {
        Some(t) => {
            ui.add(egui::Image::new(t).fit_to_exact_size(vec2(size, size)));
        }
        None => {
            let (r, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
            ui.painter().circle_filled(r.center(), size / 2.0, ACCENT);
        }
    }
}
