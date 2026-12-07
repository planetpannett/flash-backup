//! The setup's look, shared with Flash Monitors: colours (dark navy to match Flash Backup, blue
//! accent), fonts, the line icons, and the small custom widgets (buttons, switch, checkbox…).
use egui::{
    pos2, vec2, Align2, Color32, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Painter, Pos2, Rect,
    Response, Rounding, Sense, Stroke, TextStyle, Ui,
};

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub const ACCENT: Color32 = rgb(0x3B, 0x82, 0xF6);
pub const ACCENT_HOVER: Color32 = rgb(0x2F, 0x6F, 0xE0);
/// Blue for text and icons on dark backgrounds (easier to read than ACCENT).
pub const LINK: Color32 = rgb(0x6E, 0xA8, 0xFF);
pub const WHITE: Color32 = Color32::WHITE;
pub const ON_ACCENT_SOFT: Color32 = rgb(0xDC, 0xE9, 0xFF);
pub const CLOSE_RED: Color32 = rgb(0xC4, 0x2B, 0x1C);
pub const OK_GREEN: Color32 = rgb(0x3F, 0xB9, 0x50);
/// Status strip light while a game is running
pub const PLAYING_RED: Color32 = rgb(0xF8, 0x51, 0x49);
/// The game-count badge on the selected (blue) tab, and its text on an unselected tab.
pub const BADGE_ON_ACCENT: Color32 = rgb(0x0B, 0x3A, 0x8C);
pub const BADGE_TEXT: Color32 = rgb(0xC9, 0xCE, 0xD8);

#[derive(Clone, Copy)]
pub struct Pal {
    pub bg: Color32,
    pub card: Color32,
    pub border: Color32,
    pub outline: Color32,
    pub text: Color32,
    pub text_soft: Color32,
    pub muted: Color32,
    pub input: Color32,
    pub input_hover: Color32,
    pub dropdown: Color32,
    pub accent_soft: Color32,
    pub danger_text: Color32,
    pub remove_text: Color32,
    pub danger_hover: Color32,
}

impl Pal {
    pub fn new() -> Self {
        // Same neutral greys as the app, with the blue accent.
        Pal {
            bg: rgb(0x1F, 0x1F, 0x1F),
            card: rgb(0x2B, 0x2B, 0x2B),
            border: rgb(0x35, 0x35, 0x35),
            outline: rgb(0x44, 0x44, 0x44),
            text: rgb(0xF2, 0xF2, 0xF2),
            text_soft: rgb(0xD6, 0xD6, 0xD6),
            muted: rgb(0xA8, 0xA8, 0xA8),
            input: rgb(0x1A, 0x1A, 0x1A),
            input_hover: rgb(0x26, 0x26, 0x26),
            dropdown: rgb(0x23, 0x23, 0x23),
            accent_soft: rgb(0x16, 0x27, 0x4A),
            danger_text: rgb(0xF0, 0x70, 0x70),
            remove_text: rgb(0xD6, 0xD6, 0xD6),
            danger_hover: rgb(0x3A, 0x1E, 0x1E),
        }
    }
}

// ---------------------------------------------------------------------------- fonts

pub fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}

pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, bold_family())
}

/// Segoe UI (the Windows UI font) for text, Segoe UI Semibold for headings.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let dir = std::path::PathBuf::from(std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into())).join("Fonts");
    let mut load = |key: &str, file: &str| -> bool {
        match std::fs::read(dir.join(file)) {
            Ok(bytes) => {
                fonts.font_data.insert(key.to_owned(), FontData::from_owned(bytes));
                true
            }
            Err(_) => false,
        }
    };
    let regular = load("segoe", "segoeui.ttf");
    let semibold = load("segoe_semibold", "seguisb.ttf");
    let boldf = load("segoe_bold", "segoeuib.ttf");
    let symbol = load("segoe_symbol", "seguisym.ttf");

    let defaults = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut prop = Vec::new();
    if regular {
        prop.push("segoe".to_owned());
    }
    if symbol {
        prop.push("segoe_symbol".to_owned());
    }
    prop.extend(defaults.iter().cloned());
    let mut bold_list = Vec::new();
    if semibold {
        bold_list.push("segoe_semibold".to_owned());
    } else if boldf {
        bold_list.push("segoe_bold".to_owned());
    }
    bold_list.extend(prop.iter().cloned());
    fonts.families.insert(FontFamily::Proportional, prop);
    fonts.families.insert(bold_family(), bold_list);
    ctx.set_fonts(fonts);
}

// ---------------------------------------------------------------------------- global style

pub fn apply(ctx: &egui::Context, pal: &Pal) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = pal.bg;
    v.window_fill = pal.dropdown;
    v.window_stroke = Stroke::new(1.0_f32, pal.border);
    v.window_rounding = Rounding::same(10.0);
    v.menu_rounding = Rounding::same(9.0);
    v.extreme_bg_color = pal.input;
    v.faint_bg_color = pal.card;
    v.override_text_color = Some(pal.text);
    v.selection.bg_fill = pal.accent_soft;
    v.selection.stroke = Stroke::new(1.0_f32, LINK);
    v.hyperlink_color = LINK;
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.rounding = Rounding::same(8.0);
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke = Stroke::new(1.0_f32, pal.text);
        w.expansion = 0.0;
    }
    v.widgets.inactive.bg_fill = pal.input;
    v.widgets.inactive.weak_bg_fill = pal.input;
    v.widgets.hovered.bg_fill = pal.input_hover;
    v.widgets.hovered.weak_bg_fill = pal.input_hover;
    v.widgets.active.bg_fill = pal.input_hover;
    v.widgets.active.weak_bg_fill = pal.input_hover;
    v.widgets.open.bg_fill = pal.input_hover;
    v.widgets.open.weak_bg_fill = pal.input_hover;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    v.popup_shadow =
        egui::epaint::Shadow { offset: vec2(0.0, 6.0), blur: 18.0, spread: 0.0, color: Color32::from_black_alpha(90) };
    ctx.set_visuals(v);

    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(10.0, 7.0);
        s.spacing.interact_size.y = 32.0;
        s.spacing.combo_height = 320.0;
        s.text_styles.insert(TextStyle::Body, font(13.0));
        s.text_styles.insert(TextStyle::Button, font(13.0));
        s.text_styles.insert(TextStyle::Small, font(11.0));
        s.text_styles.insert(TextStyle::Heading, bold(18.0));
        s.interaction.tooltip_delay = 0.45;
    });
}

// ---------------------------------------------------------------------------- line icons

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Search,
    Monitor,
    Plus,
    Pencil,
    Cross,
    Chevron,
    Minimise,
    Maximise,
    Restore,
    Close,
    Refresh,
    Speaker,
    Headset,
    ViewCompact,
    ViewStandard,
    ViewLarge,
    ViewTiles,
}

/// Draw a line icon centred in `rect`. Shapes are on a 24-unit grid, like the design.
pub fn paint_icon(p: &Painter, rect: Rect, icon: Icon, colour: Color32, width: f32) {
    let s = rect.width().min(rect.height()) / 24.0;
    let o = rect.center() - vec2(12.0 * s, 12.0 * s);
    let at = |x: f32, y: f32| o + vec2(x * s, y * s);
    let st = Stroke::new(width, colour);
    let line = |a: Pos2, b: Pos2| p.line_segment([a, b], st);
    match icon {
        Icon::Search => {
            p.circle_stroke(at(11.0, 11.0), 7.0 * s, st);
            line(at(16.2, 16.2), at(20.0, 20.0));
        }
        Icon::Monitor => {
            p.rect_stroke(Rect::from_min_max(at(3.0, 4.0), at(21.0, 16.0)), 2.0 * s, st);
            line(at(8.0, 20.0), at(16.0, 20.0));
            line(at(12.0, 16.0), at(12.0, 20.0));
        }
        Icon::Plus => {
            line(at(12.0, 5.0), at(12.0, 19.0));
            line(at(5.0, 12.0), at(19.0, 12.0));
        }
        Icon::Pencil => {
            let pts = [at(4.0, 20.0), at(8.0, 20.0), at(19.0, 9.0), at(15.0, 5.0), at(4.0, 16.0), at(4.0, 20.0)];
            for w in pts.windows(2) {
                line(w[0], w[1]);
            }
            line(at(14.0, 6.0), at(18.0, 10.0));
        }
        Icon::Cross => {
            line(at(6.0, 6.0), at(18.0, 18.0));
            line(at(18.0, 6.0), at(6.0, 18.0));
        }
        Icon::Chevron => {
            line(at(6.0, 9.0), at(12.0, 15.0));
            line(at(12.0, 15.0), at(18.0, 9.0));
        }
        Icon::Minimise => {
            line(at(4.0, 12.0), at(20.0, 12.0));
        }
        Icon::Maximise => {
            p.rect_stroke(Rect::from_min_max(at(5.0, 5.0), at(19.0, 19.0)), 2.0 * s, st);
        }
        Icon::Restore => {
            p.rect_stroke(Rect::from_min_max(at(4.0, 8.0), at(16.0, 20.0)), 2.0 * s, st);
            line(at(8.0, 4.0), at(18.0, 4.0));
            line(at(20.0, 6.0), at(20.0, 16.0));
            line(at(18.0, 4.0), at(20.0, 6.0));
        }
        Icon::Close => {
            line(at(5.0, 5.0), at(19.0, 19.0));
            line(at(19.0, 5.0), at(5.0, 19.0));
        }
        Icon::Speaker => {
            let body =
                [at(4.0, 9.0), at(8.0, 9.0), at(13.0, 5.0), at(13.0, 19.0), at(8.0, 15.0), at(4.0, 15.0), at(4.0, 9.0)];
            for w in body.windows(2) {
                line(w[0], w[1]);
            }
            let wave: Vec<Pos2> = (0..=12)
                .map(|i| {
                    let a = (-50.0 + 100.0 * i as f32 / 12.0f32).to_radians();
                    at(14.0 + 4.0 * a.cos(), 12.0 + 4.0 * a.sin())
                })
                .collect();
            p.add(egui::Shape::line(wave, st));
        }
        Icon::Headset => {
            let band: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = (180.0 + 180.0 * i as f32 / 16.0f32).to_radians();
                    at(12.0 + 8.0 * a.cos(), 13.0 + 8.0 * a.sin())
                })
                .collect();
            p.add(egui::Shape::line(band, st));
            p.rect_stroke(Rect::from_min_max(at(3.0, 13.0), at(7.0, 20.0)), 1.5 * s, st);
            p.rect_stroke(Rect::from_min_max(at(17.0, 13.0), at(21.0, 20.0)), 1.5 * s, st);
        }
        Icon::ViewCompact => {
            for y in [5.0, 9.7, 14.3, 19.0] {
                line(at(3.0, y), at(21.0, y));
            }
        }
        Icon::ViewStandard => {
            p.rect_stroke(Rect::from_min_max(at(3.0, 3.5), at(21.0, 10.5)), 2.0 * s, st);
            p.rect_stroke(Rect::from_min_max(at(3.0, 13.5), at(21.0, 20.5)), 2.0 * s, st);
        }
        Icon::ViewLarge => {
            p.rect_stroke(Rect::from_min_max(at(3.0, 3.5), at(21.0, 20.5)), 3.0 * s, st);
        }
        Icon::ViewTiles => {
            for (x, y) in [(3.0, 3.0), (13.0, 3.0), (3.0, 13.0), (13.0, 13.0)] {
                p.rect_stroke(Rect::from_min_max(at(x, y), at(x + 8.0, y + 8.0)), 1.5 * s, st);
            }
        }
        Icon::Refresh => {
            // a circular arrow
            let pts: Vec<Pos2> = (0..=24)
                .map(|i| {
                    let a = (40.0 + 290.0 * i as f32 / 24.0).to_radians();
                    at(12.0 + 7.5 * a.cos(), 12.0 - 7.5 * a.sin())
                })
                .collect();
            p.add(egui::Shape::line(pts, st));
            let a0 = 40f32.to_radians();
            let tip = at(12.0 + 7.5 * a0.cos(), 12.0 - 7.5 * a0.sin());
            line(tip, tip + vec2(0.0, -5.0 * s));
            line(tip, tip + vec2(-5.0 * s, 0.0));
        }
    }
}

// ---------------------------------------------------------------------------- helpers

/// Shorten text with "…" so it fits in `max_w` pixels.
pub fn fit_text(ui: &Ui, text: &str, font: &FontId, max_w: f32) -> String {
    let width = |s: &str| ui.fonts(|f| f.layout_no_wrap(s.to_owned(), font.clone(), Color32::WHITE).size().x);
    if width(text) <= max_w {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let s: String = chars[..mid].iter().collect::<String>() + "…";
        if width(&s) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars[..lo].iter().collect::<String>().trim_end().to_owned() + "…"
}

fn text_width(ui: &Ui, text: &str, font: &FontId) -> f32 {
    ui.fonts(|f| f.layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE).size().x)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Solid blue, white text
    Accent,
    /// Card colour with a thin outline (toolbar buttons)
    Outline,
    /// Grey fill
    Neutral,
    /// No background until hovered, blue text
    Link,
    /// No background until hovered, normal text
    Plain,
}

/// A rounded button. `width` None sizes it to its text (never wraps or clips).
pub fn button(
    ui: &mut Ui,
    pal: &Pal,
    text: &str,
    icon: Option<Icon>,
    kind: Kind,
    width: Option<f32>,
    height: f32,
    enabled: bool,
) -> Response {
    let font_id = if matches!(kind, Kind::Accent | Kind::Link) { bold(12.5) } else { font(12.5) };
    let icon_w = if icon.is_some() { 15.0 + 7.0 } else { 0.0 };
    let natural = text_width(ui, text, &font_id) + icon_w + if icon.is_some() { 26.0 } else { 28.0 };
    let w = width.map(|w| w.max(natural)).unwrap_or(natural);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, height), if enabled { Sense::click() } else { Sense::hover() });
    let hovered = enabled && resp.hovered();
    let (fill, fg, icon_c, stroke) = match kind {
        Kind::Accent => (if hovered { ACCENT_HOVER } else { ACCENT }, WHITE, WHITE, Stroke::NONE),
        Kind::Outline => (
            if hovered { pal.input } else { pal.card },
            pal.text_soft,
            LINK,
            Stroke::new(1.0_f32, if hovered { pal.input_hover } else { pal.outline }),
        ),
        Kind::Neutral => (if hovered { pal.input_hover } else { pal.input }, pal.text, pal.text, Stroke::NONE),
        Kind::Link => (if hovered { pal.input } else { Color32::TRANSPARENT }, LINK, LINK, Stroke::NONE),
        Kind::Plain => (if hovered { pal.input } else { Color32::TRANSPARENT }, pal.text, pal.text, Stroke::NONE),
    };
    let (fill, fg, icon_c) = if enabled {
        (fill, fg, icon_c)
    } else if kind == Kind::Accent {
        (ACCENT.gamma_multiply(0.45), WHITE.gamma_multiply(0.7), WHITE.gamma_multiply(0.7))
    } else {
        (fill, pal.muted.gamma_multiply(0.8), pal.muted.gamma_multiply(0.8))
    };
    if ui.is_rect_visible(rect) {
        let r = 9.0;
        ui.painter().rect_filled(rect, r, fill);
        if stroke != Stroke::NONE {
            ui.painter().rect_stroke(rect.shrink(0.5), r, stroke);
        }
        let content_w = text_width(ui, text, &font_id) + icon_w;
        let mut x = rect.center().x - content_w / 2.0;
        if let Some(ic) = icon {
            let ir = Rect::from_center_size(pos2(x + 7.5, rect.center().y), vec2(15.0, 15.0));
            paint_icon(ui.painter(), ir, ic, icon_c, if ic == Icon::Plus { 2.4 } else { 1.8 });
            x += icon_w;
        }
        ui.painter().text(pos2(x, rect.center().y), Align2::LEFT_CENTER, text, font_id, fg);
    }
    if hovered {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// A square icon-only button (rename, remove, close…).
pub fn icon_button(ui: &mut Ui, pal: &Pal, icon: Icon, size: f32, filled: bool, danger: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let hovered = resp.hovered();
    let fill = match (filled, hovered, danger) {
        (_, true, true) => pal.danger_hover,
        (true, true, false) => pal.input_hover,
        (true, false, _) => pal.input,
        (false, true, false) => pal.input_hover,
        (false, false, _) => Color32::TRANSPARENT,
    };
    let colour = if danger && hovered {
        pal.danger_text
    } else if filled {
        pal.remove_text
    } else if hovered {
        pal.text
    } else {
        pal.muted
    };
    ui.painter().rect_filled(rect, if size > 30.0 { 9.0 } else { 6.0 }, fill);
    let icon_size = 14.0;
    let w = if matches!(icon, Icon::Cross) { 2.2 } else { 1.8 };
    paint_icon(ui.painter(), Rect::from_center_size(rect.center(), vec2(icon_size, icon_size)), icon, colour, w);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Segmented tabs ("Games 5 | Settings"). `badges` adds a small count after a label.
pub fn segmented(
    ui: &mut Ui,
    pal: &Pal,
    options: &[String],
    badges: &[Option<usize>],
    selected: usize,
) -> Option<usize> {
    let f = bold(12.0);
    let height = 36.0;
    let badge_text = |i: usize| badges.get(i).copied().flatten().map(|n| n.to_string());
    let widths: Vec<f32> = options
        .iter()
        .enumerate()
        .map(|(i, o)| match badge_text(i) {
            None => text_width(ui, o, &f) + 32.0,
            Some(b) => text_width(ui, o, &f) + (text_width(ui, &b, &bold(11.0)) + 10.0).max(20.0) + 33.0,
        })
        .collect();
    let total: f32 = widths.iter().sum::<f32>() + 6.0 + 2.0 * (options.len().saturating_sub(1)) as f32;
    let (rect, _) = ui.allocate_exact_size(vec2(total, height), Sense::hover());
    ui.painter().rect_filled(rect, 9.0, pal.input);
    let mut x = rect.left() + 3.0;
    let mut clicked = None;
    for (i, (opt, w)) in options.iter().zip(widths).enumerate() {
        let r = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(w, height - 6.0));
        let resp = ui.interact(r, ui.id().with(("seg", i, opt.as_str())), Sense::click());
        let is_sel = i == selected;
        let fill = if is_sel {
            if resp.hovered() {
                ACCENT_HOVER
            } else {
                ACCENT
            }
        } else if resp.hovered() {
            pal.input_hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(r, 7.0, fill);
        let fg = if is_sel { WHITE } else { pal.text };
        match badge_text(i) {
            None => {
                ui.painter().text(r.center(), Align2::CENTER_CENTER, opt, f.clone(), fg);
            }
            Some(b) => {
                let tx = r.left() + 16.0;
                ui.painter().text(pos2(tx, r.center().y), Align2::LEFT_CENTER, opt, f.clone(), fg);
                let bw = (text_width(ui, &b, &bold(11.0)) + 10.0).max(20.0);
                let br = Rect::from_center_size(pos2(r.right() - 10.0 - bw / 2.0, r.center().y), vec2(bw, 18.0));
                // a deeper blue pill cut into the selected tab; near-black on an unselected one
                let (bfill, bfg) = if is_sel { (BADGE_ON_ACCENT, WHITE) } else { (pal.bg, BADGE_TEXT) };
                ui.painter().rect_filled(br, 9.0, bfill);
                ui.painter().text(br.center(), Align2::CENTER_CENTER, b, bold(11.0), bfg);
            }
        }
        if resp.clicked() && !is_sel {
            clicked = Some(i);
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        x += w + 2.0;
    }
    clicked
}

/// An on/off switch.
pub fn switch(ui: &mut Ui, pal: &Pal, on: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(44.0, 24.0), Sense::click());
    let t = ui.ctx().animate_bool(resp.id, on);
    let track = if on { ACCENT } else { pal.input_hover };
    ui.painter().rect_filled(rect, rect.height() / 2.0, track);
    let r = 9.0;
    let cx = egui::lerp((rect.left() + 3.0 + r)..=(rect.right() - 3.0 - r), t);
    ui.painter().circle_filled(pos2(cx, rect.center().y), r, WHITE);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A checkbox (no label). The caller flips the value when it's clicked.
pub fn checkbox(ui: &mut Ui, pal: &Pal, checked: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let b = Rect::from_center_size(rect.center(), vec2(20.0, 20.0));
    if checked {
        ui.painter().rect_filled(b, 5.0, if resp.hovered() { ACCENT_HOVER } else { ACCENT });
        let pts = [
            pos2(b.left() + 5.0, b.center().y),
            pos2(b.left() + 8.5, b.bottom() - 6.0),
            pos2(b.right() - 4.5, b.top() + 5.5),
        ];
        ui.painter().line_segment([pts[0], pts[1]], Stroke::new(1.8_f32, WHITE));
        ui.painter().line_segment([pts[1], pts[2]], Stroke::new(1.8_f32, WHITE));
    } else {
        ui.painter().rect_stroke(b.shrink(1.0), 5.0, Stroke::new(2.0_f32, if resp.hovered() { LINK } else { pal.muted }));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// The tile shown until (or instead of) a game's icon: a letter on blue.
pub fn letter_icon(ui: &mut Ui, pal: &Pal, name: &str, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let letter = name.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_else(|| "?".into());
    // a few blues, picked by name so a game always gets the same one
    let shades = [ACCENT, rgb(0x2B, 0x5C, 0xB8), rgb(0x3A, 0x42, 0x56)];
    let h = name.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
    let fill = if size < 32.0 { pal.accent_soft } else { shades[h % shades.len()] };
    let fg = if size < 32.0 { LINK } else { WHITE };
    ui.painter().rect_filled(rect, size / 4.0, fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, letter, bold(size * 0.42), fg);
}

/// A game icon (texture), or the letter tile.
pub fn game_icon(ui: &mut Ui, pal: &Pal, tex: Option<&egui::TextureHandle>, name: &str, size: f32) {
    match tex {
        Some(t) => {
            let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(t.id(), rect, uv, WHITE);
        }
        None => letter_icon(ui, pal, name, size),
    }
}

/// A dropdown: a button showing the current choice (optionally with an icon) that opens a
/// list below it. Returns the index of the item picked.
pub fn dropdown(
    ui: &mut Ui,
    pal: &Pal,
    id: egui::Id,
    current: &str,
    icon: Option<Icon>,
    items: &[String],
    selected: Option<usize>,
    width: f32,
    enabled: bool,
) -> Option<usize> {
    dropdown_sized(ui, pal, id, current, icon, items, selected, width, 36.0, enabled)
}

/// A dropdown of a given height (smaller ones use smaller text).
#[allow(clippy::too_many_arguments)]
pub fn dropdown_sized(
    ui: &mut Ui,
    pal: &Pal,
    id: egui::Id,
    current: &str,
    icon: Option<Icon>,
    items: &[String],
    selected: Option<usize>,
    width: f32,
    height: f32,
    enabled: bool,
) -> Option<usize> {
    let text_size = if height < 33.0 { 12.0 } else { 13.0 };
    let (rect, resp) =
        ui.allocate_exact_size(vec2(width, height), if enabled { Sense::click() } else { Sense::hover() });
    let open = ui.memory(|m| m.is_popup_open(id));
    let hovered = enabled && resp.hovered();
    let fill = if open || hovered { pal.input_hover } else { pal.input };
    ui.painter().rect_filled(rect, 9.0, fill);
    let fg = if enabled { pal.text } else { pal.muted };
    let mut x = rect.left() + 12.0;
    if let Some(ic) = icon {
        let ir = Rect::from_center_size(pos2(x + 7.5, rect.center().y), vec2(15.0, 15.0));
        paint_icon(ui.painter(), ir, ic, if enabled { LINK } else { pal.muted }, 1.8);
        x += 15.0 + 9.0;
    }
    let max_text = rect.right() - 30.0 - x;
    let shown = fit_text(ui, current, &font(text_size), max_text);
    ui.painter().text(pos2(x, rect.center().y), Align2::LEFT_CENTER, shown, font(text_size), fg);
    let cr = Rect::from_center_size(pos2(rect.right() - 17.0, rect.center().y), vec2(12.0, 12.0));
    paint_icon(ui.painter(), cr, Icon::Chevron, pal.muted, 2.0);

    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    let resp = if hovered { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp };
    let mut picked = None;
    egui::popup_below_widget(ui, id, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(width - 12.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        for (i, item) in items.iter().enumerate() {
            let is_sel = selected == Some(i);
            let (r, row) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
            if is_sel {
                ui.painter().rect_filled(r, 6.0, pal.accent_soft);
            } else if row.hovered() {
                ui.painter().rect_filled(r, 6.0, pal.input_hover);
            }
            let text = fit_text(ui, item, &font(13.0), r.width() - 20.0);
            ui.painter().text(pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, text, font(13.0), pal.text);
            if row.clicked() {
                picked = Some(i);
            }
        }
        if items.is_empty() {
            ui.label(egui::RichText::new("Nothing to choose").font(font(12.0)).color(pal.muted));
        }
    });
    picked
}

/// A card: rounded, bordered panel.
pub fn card(pal: &Pal, radius: f32) -> egui::Frame {
    egui::Frame::none().fill(pal.card).stroke(Stroke::new(1.0_f32, pal.border)).rounding(radius)
}

/// A thin horizontal line inside a card.
pub fn separator(ui: &mut Ui, pal: &Pal) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0_f32, pal.border));
}

/// A small grey section heading ("MONITORS").
pub fn section(ui: &mut Ui, pal: &Pal, text: &str) {
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(text).font(bold(11.0)).color(pal.muted).extra_letter_spacing(0.8));
    });
}

/// Minimise / maximise / close, drawn in the app's top-right corner. Returns which was clicked.
#[derive(Clone, Copy, PartialEq)]
pub enum WindowButton {
    Minimise,
    Maximise,
    Close,
}

pub fn window_controls(ui: &mut Ui, pal: &Pal, maximised: bool) -> Option<WindowButton> {
    let mut clicked = None;
    let size = vec2(46.0, 40.0);
    let buttons = [
        (WindowButton::Minimise, Icon::Minimise, "Minimise"),
        (
            WindowButton::Maximise,
            if maximised { Icon::Restore } else { Icon::Maximise },
            if maximised { "Restore" } else { "Maximise" },
        ),
        (WindowButton::Close, Icon::Close, "Close"),
    ];
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (which, icon, tip) in buttons {
            let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
            let hovered = resp.hovered();
            let (fill, fg) = match (which, hovered) {
                (WindowButton::Close, true) => (CLOSE_RED, WHITE),
                (_, true) => (pal.input, pal.text),
                _ => (Color32::TRANSPARENT, pal.muted),
            };
            let rounding = if which == WindowButton::Close && !maximised {
                Rounding { nw: 0.0, ne: 8.0, sw: 0.0, se: 0.0 }
            } else {
                Rounding::ZERO
            };
            ui.painter().rect_filled(rect, rounding, fill);
            paint_icon(ui.painter(), Rect::from_center_size(rect.center(), vec2(12.0, 12.0)), icon, fg, 1.2);
            if resp.on_hover_text(tip).clicked() {
                clicked = Some(which);
            }
        }
    });
    clicked
}

/// A row of icon-only toggle buttons (the quick View switch). Returns the newly clicked index.
pub fn icon_segmented(ui: &mut Ui, pal: &Pal, icons: &[(Icon, &str)], selected: usize) -> Option<usize> {
    let (bw, h) = (36.0, 34.0);
    let total = bw * icons.len() as f32 + 6.0 + 2.0 * (icons.len().saturating_sub(1)) as f32;
    let (rect, _) = ui.allocate_exact_size(vec2(total, h), Sense::hover());
    ui.painter().rect_filled(rect, 9.0, pal.input);
    let mut clicked = None;
    for (i, (icon, tip)) in icons.iter().enumerate() {
        let r =
            Rect::from_min_size(pos2(rect.left() + 3.0 + i as f32 * (bw + 2.0), rect.top() + 3.0), vec2(bw, h - 6.0));
        let resp = ui.interact(r, ui.id().with(("icon-seg", i)), Sense::click());
        let sel = i == selected;
        let fill = if sel {
            if resp.hovered() {
                ACCENT_HOVER
            } else {
                ACCENT
            }
        } else if resp.hovered() {
            pal.input_hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(r, 7.0, fill);
        let fg = if sel { WHITE } else { pal.text_soft };
        paint_icon(ui.painter(), Rect::from_center_size(r.center(), vec2(15.0, 15.0)), *icon, fg, 1.6);
        if resp.clone().on_hover_text(*tip).clicked() && !sel {
            clicked = Some(i);
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
    }
    clicked
}
