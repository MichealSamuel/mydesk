//! Reusable widgets. Every colour, face and radius comes from the active
//! [`Theme`]'s roles; nothing here knows which theme it is.

use eframe::egui::{
    self, pos2, vec2, Color32, CornerRadius, CursorIcon, Margin, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2,
};

use crate::icons::{self, Icon};
use crate::theme::{alpha, mix, Theme};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// The theme's primary style (cobalt, paper or lipped ultramarine).
    Primary,
    /// Surface fill with a rule-strong border (and lip where the theme has one).
    Secondary,
    /// A pressed toggle.
    Toggled,
    /// Stop / control. Red means control and nothing else.
    Danger,
    /// No frame until hovered.
    Ghost,
    /// Explicit colours, e.g. a paper button on a colour block.
    Custom { fill: Color32, text: Color32, border: Color32, lip: Color32 },
}

/// Button builder: `Btn::new(Kind::Primary, "Connect").icon(Icon::Plus).show(ui, t)`.
pub struct Btn<'a> {
    kind: Kind,
    text: &'a str,
    icon: Option<Icon>,
    trailing: Option<Icon>,
    width: f32,
    large: bool,
    enabled: bool,
}

impl<'a> Btn<'a> {
    pub fn new(kind: Kind, text: &'a str) -> Self {
        Self { kind, text, icon: None, trailing: None, width: 0.0, large: false, enabled: true }
    }
    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }
    pub fn trailing(mut self, i: Icon) -> Self {
        self.trailing = Some(i);
        self
    }
    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }
    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }
    pub fn enabled(mut self, e: bool) -> Self {
        self.enabled = e;
        self
    }

    pub fn show(self, ui: &mut Ui, t: &Theme) -> Response {
        let face = if self.large { t.ty.ui } else { t.ty.ui.sized(13.0) };
        let height = if self.large { t.shape.button_h_large } else { t.shape.button_h };
        let galley = (!self.text.is_empty()).then(|| face.galley(ui.ctx(), self.text, Color32::PLACEHOLDER, None));
        let icon_sz = 15.0;
        let gap = 8.0;
        let text_w = galley.as_ref().map_or(0.0, |g| g.size().x);
        let mut content_w = text_w;
        if self.icon.is_some() {
            content_w += icon_sz + if galley.is_some() { gap } else { 0.0 };
        }
        if self.trailing.is_some() {
            content_w += 12.0 + gap;
        }
        let pad = if galley.is_some() { 14.0 } else { (height - icon_sz) / 2.0 };
        let w = (content_w + 2.0 * pad).max(self.width).max(height);
        let (fill, text, border, lip) = self.colours(t);
        let lip_h = if lip != Color32::TRANSPARENT { t.shape.lip } else { 0.0 };
        let sense = if self.enabled { Sense::click() } else { Sense::hover() };
        let (outer, resp) = ui.allocate_exact_size(vec2(w, height + lip_h), sense);
        let resp = if self.enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp };
        if !ui.is_rect_visible(outer) {
            return resp;
        }
        let rect = Rect::from_min_size(outer.min, vec2(w, height));
        let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered() && self.enabled, 0.12);
        // Tactile press: the face moves 2 px down into its lip (90 ms in, 160 ms out).
        let down = resp.is_pointer_button_down_on();
        let press = ui.ctx().animate_bool_with_time(resp.id.with("press"), down, if down { 0.09 } else { 0.16 });
        let cr = CornerRadius::same(t.shape.button_r);
        let p = ui.painter();
        let mut face_rect = rect;
        if lip_h > 0.0 {
            p.rect_filled(rect.translate(vec2(0.0, lip_h)), cr, lip);
            face_rect = rect.translate(vec2(0.0, press * (lip_h - 1.0)));
        } else if down {
            face_rect = rect.shrink(0.5);
        }
        let hover_fill = match self.kind {
            Kind::Primary | Kind::Danger | Kind::Custom { .. } => mix(fill, if t.dark { Color32::WHITE } else { Color32::BLACK }, 0.08),
            Kind::Ghost => t.sunk,
            _ => mix(fill, t.sunk, 0.6),
        };
        let fill = mix(fill, hover_fill, hover);
        let bw = if border == Color32::TRANSPARENT { 0.0 } else { t.shape.border_w };
        p.rect(face_rect, cr, fill, Stroke::new(bw, border), StrokeKind::Inside);
        let text = if self.enabled { text } else { alpha(text, 0.45) };
        let mut x = face_rect.center().x - content_w / 2.0;
        let cy = face_rect.center().y;
        if let Some(i) = self.icon {
            icons::paint(p, i, Rect::from_min_size(pos2(x, cy - icon_sz / 2.0), Vec2::splat(icon_sz)), text);
            x += icon_sz + gap;
        }
        if let Some(g) = galley {
            let h = g.size().y;
            p.galley(pos2(x, cy - h / 2.0), g, text);
            x += text_w + gap;
        }
        if let Some(i) = self.trailing {
            icons::paint(p, i, Rect::from_min_size(pos2(x, cy - 6.0), Vec2::splat(12.0)), text);
        }
        resp
    }

    fn colours(&self, t: &Theme) -> (Color32, Color32, Color32, Color32) {
        let none = Color32::TRANSPARENT;
        match self.kind {
            Kind::Primary => (t.primary_fill, t.primary_text, none, t.primary_lip),
            Kind::Secondary => (t.secondary_fill, t.ink, t.rule_strong, if t.shape.lip > 0.0 { t.rule_strong } else { none }),
            Kind::Toggled => (t.toggled_fill, t.toggled_text, t.toggled_border, none),
            Kind::Danger => (t.stop_fill, t.stop_on_fill, none, t.stop_lip),
            Kind::Ghost => (none, t.ink2, none, none),
            Kind::Custom { fill, text, border, lip } => (fill, text, border, if t.shape.lip > 0.0 { lip } else { none }),
        }
    }
}

/// Section label: `02 — Nearby` (A), `NEARBY` (B, C).
pub fn section_label(ui: &mut Ui, t: &Theme, n: usize, s: &str) -> Response {
    ui.label(t.ty.label.rich(&label_text(t, n, s), t.ink3))
}

pub fn label_text(t: &Theme, n: usize, s: &str) -> String {
    if t.numbered_sections {
        format!("{n:02} — {s}")
    } else {
        s.to_string()
    }
}

#[derive(Clone, Copy)]
pub enum ChipStyle {
    Online,
    Neutral,
}

/// A 24 px pill: "Online" with a dot, "Away", "Coming soon".
pub fn chip(ui: &mut Ui, t: &Theme, s: &str, style: ChipStyle) -> Response {
    let (bg, fg, border, dot) = match style {
        ChipStyle::Online => (t.online_bg, t.online_text, Color32::TRANSPARENT, Some(t.online_dot)),
        ChipStyle::Neutral => (Color32::TRANSPARENT, t.ink2, t.rule, None),
    };
    chip_colored(ui, t, s, bg, fg, border, dot)
}

pub fn chip_colored(ui: &mut Ui, t: &Theme, s: &str, bg: Color32, fg: Color32, border: Color32, dot: Option<Color32>) -> Response {
    let g = t.ty.small.weight(600).galley(ui.ctx(), s, fg, None);
    let dot_w = if dot.is_some() { 12.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 18.0 + dot_w, 24.0), Sense::hover());
    let p = ui.painter();
    p.rect(rect, CornerRadius::same(255), bg, Stroke::new(if border == Color32::TRANSPARENT { 0.0 } else { 1.0 }, border), StrokeKind::Inside);
    if let Some(d) = dot {
        p.circle_filled(pos2(rect.left() + 12.0, rect.center().y), 3.0, d);
    }
    p.galley(pos2(rect.left() + 9.0 + dot_w, rect.center().y - g.size().y / 2.0), g, fg);
    resp
}

/// On/off switch (accent track when on, control-line outline when off).
pub fn switch(ui: &mut Ui, t: &Theme, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 24.0), Sense::click());
    let resp2 = resp.clone().on_hover_cursor(CursorIcon::PointingHand);
    if resp2.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let k = ui.ctx().animate_bool_with_time(resp.id, *on, 0.15);
    let p = ui.painter();
    let track = if *on { t.primary_fill } else { Color32::TRANSPARENT };
    p.rect(rect, CornerRadius::same(12), mix(t.sunk, track, k), Stroke::new(1.5, mix(t.control_line, track, k)), StrokeKind::Inside);
    let knob = pos2(rect.left() + 12.0 + 16.0 * k, rect.center().y);
    p.circle_filled(knob, 8.0, mix(t.control_line, t.primary_text, k));
    resp
}

/// Rounded-rect outline as a closed polyline, for dashed borders.
pub fn rounded_rect_path(rect: Rect, r: f32) -> Vec<Pos2> {
    let r = r.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    let mut pts = Vec::new();
    let corners = [
        (pos2(rect.right() - r, rect.top() + r), -90.0f32),
        (pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (pos2(rect.left() + r, rect.bottom() - r), 90.0),
        (pos2(rect.left() + r, rect.top() + r), 180.0),
    ];
    for (c, start) in corners {
        for i in 0..=8 {
            let a = (start + 90.0 * i as f32 / 8.0).to_radians();
            pts.push(c + vec2(a.cos(), a.sin()) * r);
        }
    }
    pts.push(pts[0]);
    pts
}

pub fn dashed_rounded_rect(p: &egui::Painter, rect: Rect, r: f32, stroke: Stroke, dash: f32, gap: f32) {
    p.extend(Shape::dashed_line(&rounded_rect_path(rect, r), stroke, dash, gap));
}

/// Single-line text field in the theme.
pub fn text_field(ui: &mut Ui, t: &Theme, value: &mut String, width: f32) -> Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .font(t.ty.body.font())
            .text_color(t.ink)
            .desired_width(width)
            .margin(Margin::symmetric(12, 9)),
    )
}

/// 13 px secondary text.
pub fn secondary_caption(ui: &mut Ui, t: &Theme, s: &str) -> Response {
    ui.label(t.ty.caption.rich(s, t.ink2))
}

/// A plain text link (13/600, underlined on hover).
pub fn link(ui: &mut Ui, t: &Theme, s: &str) -> Response {
    let id = ui.next_auto_id();
    let hovered = ui.ctx().read_response(id).is_some_and(|r| r.hovered());
    let mut text = t.ty.caption.weight(600).rich(s, t.link);
    if hovered || t.dark {
        text = text.underline();
    }
    let r = ui.add(egui::Label::new(text).sense(Sense::click()));
    r.on_hover_cursor(CursorIcon::PointingHand)
}

/// A compact icon-only control (transfer Pause / Resume / Cancel): no frame
/// until hovered, `tip` as its tooltip.
pub fn icon_button(ui: &mut Ui, t: &Theme, icon: Icon, tip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip);
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
    let p = ui.painter();
    if hover > 0.0 {
        p.rect_filled(rect, CornerRadius::same(t.shape.button_r.min(8)), alpha(t.sunk, hover));
    }
    icons::paint(p, icon, rect.shrink(6.0), mix(t.ink2, t.ink, hover));
    resp
}

/// A horizontal hairline across the available width.
pub fn rule(ui: &mut Ui, t: &Theme) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, CornerRadius::ZERO, t.rule);
}

pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else if v >= 100.0 {
        format!("{v:.0} {}", UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// Transfer speed, same units as [`human_bytes`]: "12.3 MB/s", "850 KB/s".
pub fn human_rate(bytes_per_s: f64) -> String {
    let mb = bytes_per_s / (1024.0 * 1024.0);
    if mb >= 100.0 {
        format!("{mb:.0} MB/s")
    } else if mb >= 1.0 {
        format!("{mb:.1} MB/s")
    } else {
        format!("{:.0} KB/s", bytes_per_s / 1024.0)
    }
}

/// "8 s left", "3 min 10 s left", "1 h 5 min left".
pub fn human_time_left(secs: f64) -> String {
    let s = secs.max(0.0).ceil() as u64;
    match s {
        0..=59 => format!("{} s left", s.max(1)),
        60..=599 => format!("{} min {} s left", s / 60, s % 60),
        600..=3599 => format!("{} min left", (s + 30) / 60),
        _ => format!("{} h {} min left", s / 3600, s % 3600 / 60),
    }
}

/// "just now", "5 min ago", "2 h ago", "yesterday", "4 days ago".
pub fn ago(unix: u64, now: u64) -> String {
    let d = now.saturating_sub(unix);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86_399 => format!("{} h ago", d / 3600),
        86_400..=172_799 => "yesterday".into(),
        _ => format!("{} days ago", d / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(3_355_443), "3.2 MB");
        assert_eq!(ago(1000, 1030), "just now");
        assert_eq!(ago(1000, 1000 + 7200), "2 h ago");
        assert_eq!(ago(0, 100_000), "yesterday");
        assert_eq!(human_rate(12.3 * 1024.0 * 1024.0), "12.3 MB/s");
        assert_eq!(human_rate(850.0 * 1024.0), "850 KB/s");
        assert_eq!(human_rate(250.0 * 1024.0 * 1024.0), "250 MB/s");
        assert_eq!(human_time_left(0.2), "1 s left");
        assert_eq!(human_time_left(42.0), "42 s left");
        assert_eq!(human_time_left(190.0), "3 min 10 s left");
        assert_eq!(human_time_left(1234.0), "21 min left");
        assert_eq!(human_time_left(3900.0), "1 h 5 min left");
    }

    #[test]
    fn rounded_path_is_closed() {
        let p = rounded_rect_path(Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 50.0)), 10.0);
        assert_eq!(p.first(), p.last());
        assert!(p.iter().all(|q| q.x >= -0.01 && q.x <= 100.01 && q.y >= -0.01 && q.y <= 50.01));
    }

    #[test]
    fn section_labels_follow_the_theme() {
        assert_eq!(label_text(&crate::theme::PRECISION_LIGHT, 2, "Nearby"), "02 — Nearby");
        assert_eq!(label_text(&crate::theme::NIGHT_STUDIO, 2, "Nearby"), "Nearby");
    }
}
