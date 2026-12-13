//! Signature renderers (THEMES §2 and §5). Each theme has its own version of
//! the device avatar, the link between two devices and the pairing hero;
//! this module is the only place that dispatches on [`Signature`].
//!
//! Everything is solid fills, strokes, rounded rects and dashed lines. Motion
//! asks for repaints only while it is actually moving, and every moving mark
//! has a static form for "Reduce motion".

use std::f32::consts::PI;
use std::time::Duration;

use eframe::egui::{
    self, epaint::Mesh, pos2, vec2, Align2, Color32, CornerRadius, Painter, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2,
};
use mydesk_core::proto::Platform;

use crate::theme::{alpha, mix, Glyph, Signature, Slot, Theme};
use crate::widgets::rounded_rect_path;

// ==================================================================== motion

pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        2.0 * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
    }
}

pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(2)
}

/// Ease-out-back with a ~6% overshoot (Warm Tactile's slide-in).
pub fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 1.2;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

/// Keep animating at ~60 Hz.
fn frame(p: &Painter) {
    p.ctx().request_repaint_after(Duration::from_millis(16));
}

/// Wake up again in `secs` (resting phase of a periodic pulse).
fn wake_in(p: &Painter, secs: f32) {
    p.ctx().request_repaint_after(Duration::from_secs_f32(secs.max(0.016)));
}

fn now(p: &Painter) -> f32 {
    p.ctx().input(|i| i.time) as f32
}

// =================================================================== devices

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Phone,
    /// Tablet and laptop silhouettes exist for peers that will announce them;
    /// `Platform` cannot say so yet.
    #[allow(dead_code)]
    Tablet,
    #[allow(dead_code)]
    Laptop,
    Desktop,
}

impl Kind {
    pub fn of(p: Platform) -> Self {
        match p {
            Platform::Android | Platform::Ios => Kind::Phone,
            Platform::Windows | Platform::MacOs | Platform::Linux | Platform::Other => Kind::Desktop,
        }
    }

    /// From a trust-store entry; unknown (older entries) draws as a phone.
    pub fn of_opt(p: Option<Platform>) -> Self {
        p.map_or(Kind::Phone, Self::of)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Online,
    /// Paired but not connected: A and B dim to 50%, C uses its tint.
    Offline,
    /// Connected, waiting for Allow: drawn in its colour with a dashed edge.
    Pending,
    /// No colour yet: dashed outline, neutral glyph.
    Unpaired,
}

#[derive(Debug, Clone, Copy)]
pub struct Avatar {
    pub kind: Kind,
    pub color: u8,
    pub presence: Presence,
}

impl Avatar {
    pub fn new(kind: Kind, color: u8, presence: Presence) -> Self {
        Self { kind, color, presence }
    }
}

/// Maps a 24-unit icon grid into a square.
struct Grid {
    o: Pos2,
    k: f32,
}

impl Grid {
    fn new(center: Pos2, side: f32) -> Self {
        Self { o: center - Vec2::splat(side / 2.0), k: side / 24.0 }
    }
    fn p(&self, x: f32, y: f32) -> Pos2 {
        self.o + vec2(x, y) * self.k
    }
    fn r(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(self.p(x, y), vec2(w, h) * self.k)
    }
}

/// Device silhouettes. `rounded` = A's 2.2-radius line art, else B's boxier set.
fn silhouette(p: &Painter, kind: Kind, center: Pos2, side: f32, stroke: Stroke, boxy: bool) {
    let g = Grid::new(center, side);
    let rr = |x, y, w, h, r: f32| {
        p.add(Shape::closed_line(rounded_rect_path(g.r(x, y, w, h), r * g.k), stroke));
    };
    let line = |pts: &[(f32, f32)]| {
        p.add(Shape::line(pts.iter().map(|&(x, y)| g.p(x, y)).collect(), stroke));
    };
    match (kind, boxy) {
        (Kind::Phone, false) => {
            rr(7.0, 2.5, 10.0, 19.0, 2.2);
            line(&[(10.5, 18.5), (13.5, 18.5)]);
        }
        (Kind::Tablet, false) => {
            rr(4.5, 2.5, 15.0, 19.0, 2.2);
            line(&[(10.5, 18.5), (13.5, 18.5)]);
        }
        (Kind::Desktop, false) => {
            rr(2.5, 4.0, 19.0, 12.5, 1.8);
            line(&[(12.0, 16.5), (12.0, 20.5)]);
            line(&[(8.5, 20.5), (15.5, 20.5)]);
        }
        (Kind::Laptop, _) => {
            line(&[(4.5, 15.0), (4.5, 6.5), (6.0, 5.0), (18.0, 5.0), (19.5, 6.5), (19.5, 15.0)]);
            p.add(Shape::closed_line(
                [(2.5, 15.0), (21.5, 15.0), (20.5, 18.2), (19.4, 19.0), (4.6, 19.0), (3.5, 18.2)]
                    .iter()
                    .map(|&(x, y)| g.p(x, y))
                    .collect(),
                stroke,
            ));
        }
        (Kind::Phone, true) => {
            rr(6.0, 2.0, 12.0, 20.0, 2.5);
            line(&[(11.0, 18.0), (13.0, 18.0)]);
        }
        (Kind::Tablet, true) => {
            rr(4.0, 2.0, 16.0, 20.0, 2.5);
            line(&[(11.0, 18.0), (13.0, 18.0)]);
        }
        (Kind::Desktop, true) => {
            rr(3.0, 4.0, 18.0, 12.0, 2.0);
            line(&[(8.0, 20.0), (16.0, 20.0)]);
            line(&[(12.0, 16.0), (12.0, 20.0)]);
        }
    }
}

/// Warm Tactile's filled slot glyphs.
pub fn glyph(p: &Painter, gl: Glyph, center: Pos2, side: f32, color: Color32) {
    let g = Grid::new(center, side);
    match gl {
        Glyph::HalfSun => {
            let mut pts: Vec<Pos2> = (0..=24)
                .map(|i| {
                    let a = PI + PI * i as f32 / 24.0;
                    g.p(12.0 + 8.0 * a.cos(), 16.0 + 8.0 * a.sin())
                })
                .collect();
            pts.push(g.p(12.0, 16.0));
            // Convex: the half-disc with its flat base.
            p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Glyph::Circle => {
            p.circle_filled(g.p(12.0, 12.0), 7.0 * g.k, color);
        }
        Glyph::Diamond => {
            let r = 7.4;
            p.add(Shape::convex_polygon(
                vec![g.p(12.0, 12.0 - r), g.p(12.0 + r, 12.0), g.p(12.0, 12.0 + r), g.p(12.0 - r, 12.0)],
                color,
                Stroke::new(1.6 * g.k, color),
            ));
        }
        Glyph::Triangle => {
            p.add(Shape::convex_polygon(
                vec![g.p(12.0, 5.5), g.p(19.0, 18.0), g.p(5.0, 18.0)],
                color,
                Stroke::new(2.0 * g.k, color),
            ));
        }
        Glyph::Square => {
            p.rect_filled(g.r(6.0, 6.0, 12.0, 12.0), CornerRadius::same((2.5 * g.k) as u8), color);
        }
        Glyph::Hexagon => {
            let pts = (0..6)
                .map(|i| {
                    let a = PI / 3.0 * i as f32;
                    g.p(12.0 + 7.6 * a.cos(), 12.0 + 7.6 * a.sin())
                })
                .collect();
            p.add(Shape::convex_polygon(pts, color, Stroke::new(1.2 * g.k, color)));
        }
    }
}

fn dashed_round_rect(p: &Painter, rect: Rect, r: f32, stroke: Stroke, dash: f32, gap: f32) {
    p.extend(Shape::dashed_line(&rounded_rect_path(rect, r), stroke, dash, gap));
}

/// The device avatar (THEMES §2), filling the square `rect`.
pub fn avatar(p: &Painter, rect: Rect, t: &Theme, a: &Avatar) {
    let side = rect.width().min(rect.height());
    let rect = Rect::from_center_size(rect.center(), Vec2::splat(side));
    let s = t.slot(a.color);
    match t.sig {
        Signature::Line => avatar_line(p, rect, t, s, a),
        Signature::Channel => avatar_channel(p, rect, t, s, a),
        Signature::Bridge => avatar_bridge(p, rect, t, s, a),
    }
}

fn avatar_line(p: &Painter, rect: Rect, t: &Theme, s: &Slot, a: &Avatar) {
    let side = rect.width();
    let r = (side * 0.3).round();
    let glyph_side = (side * 0.54).round();
    let stroke_w = (1.5 * glyph_side / 24.0).max(1.0);
    let (fill, hue, dashed) = match a.presence {
        Presence::Online => (s.tint, s.hue, None),
        Presence::Offline => (alpha(s.tint, 0.5), alpha(s.hue, 0.5), None),
        Presence::Pending => (s.tint, s.hue, Some(s.hue)),
        Presence::Unpaired => (Color32::TRANSPARENT, t.ink2, Some(t.control_line)),
    };
    p.rect_filled(rect, CornerRadius::same(r as u8), fill);
    if let Some(c) = dashed {
        dashed_round_rect(p, rect.shrink(0.75), r, Stroke::new(1.5, c), 4.0, 3.0);
    }
    silhouette(p, a.kind, rect.center(), glyph_side, Stroke::new(stroke_w, hue), false);
}

fn avatar_channel(p: &Painter, rect: Rect, t: &Theme, s: &Slot, a: &Avatar) {
    let side = rect.width();
    let r = (side * 0.29).round();
    let glyph_side = (side * 0.46).round();
    let stroke_w = (2.0 * glyph_side / 24.0).max(1.2);
    let cr = CornerRadius::same(r as u8);
    match a.presence {
        Presence::Unpaired => {
            dashed_round_rect(p, rect.shrink(0.5), r, Stroke::new(1.0, t.control_line), 3.0, 3.0);
            silhouette(p, a.kind, rect.center(), glyph_side, Stroke::new(stroke_w, t.ink2), true);
        }
        Presence::Pending => {
            p.rect_filled(rect, cr, alpha(s.hue, 0.12));
            dashed_round_rect(p, rect.shrink(0.5), r, Stroke::new(1.0, alpha(s.hue, 0.6)), 3.0, 3.0);
            silhouette(p, a.kind, rect.center(), glyph_side, Stroke::new(stroke_w, s.hue), true);
        }
        Presence::Online | Presence::Offline => {
            let k = if a.presence == Presence::Offline { 0.5 } else { 1.0 };
            p.rect(rect.shrink(0.5), cr, alpha(s.hue, 0.12 * k), Stroke::new(1.0, alpha(s.hue, 0.35 * k)), StrokeKind::Inside);
            silhouette(p, a.kind, rect.center(), glyph_side, Stroke::new(stroke_w, alpha(s.hue, k)), true);
        }
    }
}

fn avatar_bridge(p: &Painter, rect: Rect, t: &Theme, s: &Slot, a: &Avatar) {
    let side = rect.width();
    let r = (side * 0.32).round();
    let cr = CornerRadius::same(r as u8);
    let glyph_side = (side * 0.56).round();
    let lip = if side >= 30.0 { 3.0 } else { 0.0 };
    match a.presence {
        Presence::Unpaired => {
            dashed_round_rect(p, rect.shrink(1.0), r, Stroke::new(2.0, t.control_line), 6.0, 5.0);
            silhouette(p, a.kind, rect.center(), side * 0.46, Stroke::new((2.0 * side * 0.46 / 24.0).max(1.2), t.ink2), true);
        }
        Presence::Offline => {
            p.rect_filled(rect, cr, s.tint);
            glyph(p, s.glyph, rect.center(), glyph_side, s.hue);
        }
        Presence::Online | Presence::Pending => {
            if lip > 0.0 {
                p.rect_filled(rect.translate(vec2(0.0, lip)), cr, s.lip);
            }
            p.rect_filled(rect, cr, s.hue);
            glyph(p, s.glyph, rect.center(), glyph_side, Color32::WHITE);
            if a.presence == Presence::Pending {
                dashed_round_rect(p, rect.expand(3.0), r + 3.0, Stroke::new(1.5, s.hue), 5.0, 4.0);
            }
        }
    }
}

/// Allocate and paint an avatar in a `ui`.
pub fn avatar_ui(ui: &mut Ui, t: &Theme, side: f32, a: &Avatar) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    avatar(ui.painter(), rect, t, a);
    resp
}


// ====================================================================== link

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LinkState {
    /// Looking for the other device.
    Searching,
    /// Asking; waiting for Allow on the phone.
    Pending,
    /// Paired, not in a session (part of the renderer API, THEMES §5). Also
    /// the still line of a cancelled transfer in the history.
    Idle,
    /// In a session (`rtt_ms` and `fps` feed Night Studio's meter).
    Live { rtt_ms: Option<f32>, fps: f32 },
    /// A file moving from `from` to `to`; `progress` 0..=1.
    Transfer(f32),
    /// No frames for 1 s.
    Stall,
}

#[derive(Debug, Clone)]
pub struct Link<'a> {
    pub state: LinkState,
    pub left: Option<u8>,
    pub right: Option<u8>,
    /// Direction of control or of the transfer: left → right if true.
    pub toward_right: bool,
    pub reduce_motion: bool,
    /// Mono readout ("7 ms · 60 fps · direct Wi-Fi"); where it is drawn is up
    /// to the renderer (on the line, above the channel, or not at all).
    pub label: Option<&'a str>,
    /// Ground under the link, used to mask the line behind a label.
    pub ground: Color32,
}

impl<'a> Link<'a> {
    pub fn new(state: LinkState, left: Option<u8>, right: Option<u8>, ground: Color32) -> Self {
        Self { state, left, right, toward_right: true, reduce_motion: false, label: None, ground }
    }
    pub fn reduce_motion(mut self, v: bool) -> Self {
        self.reduce_motion = v;
        self
    }
    pub fn label(mut self, l: &'a str) -> Self {
        self.label = Some(l);
        self
    }
}

/// Connection quality as 0..=5 bars.
pub fn signal_bars(rtt_ms: Option<f32>) -> u8 {
    match rtt_ms {
        None => 3,
        Some(ms) if ms < 30.0 => 5,
        Some(ms) if ms < 60.0 => 4,
        Some(ms) if ms < 100.0 => 3,
        Some(ms) if ms < 200.0 => 2,
        Some(_) => 1,
    }
}

/// The link between two devices, drawn horizontally across `rect`.
pub fn link(p: &Painter, rect: Rect, t: &Theme, l: &Link<'_>) {
    match t.sig {
        Signature::Line => link_line(p, rect, t, l),
        Signature::Channel => link_channel(p, rect, t, l),
        Signature::Bridge => link_bridge(p, rect, t, l),
    }
}

/// A's travelling pulse: head dot with a tint halo and a fading trail.
#[allow(clippy::too_many_arguments)]
fn pulse(p: &Painter, t: &Theme, at: Pos2, dir: f32, r: f32, trail: f32, color: Color32, opacity: f32) {
    let n = 8;
    for i in 0..n {
        let a0 = i as f32 / n as f32;
        let a1 = (i + 1) as f32 / n as f32;
        let x0 = at.x - dir * trail * (1.0 - a0);
        let x1 = at.x - dir * trail * (1.0 - a1);
        p.line_segment([pos2(x0, at.y), pos2(x1, at.y)], Stroke::new(3.0, alpha(color, a1 * opacity)));
    }
    let halo = if t.dark { alpha(color, 0.25 * opacity) } else { alpha(t.accent_tint, opacity) };
    p.circle_filled(at, r + 3.0, halo);
    p.circle_filled(at, r, alpha(color, opacity));
}

fn arrowhead(p: &Painter, tip: Pos2, dir: f32, h: f32, color: Color32) {
    let w = h * 0.7;
    p.add(Shape::convex_polygon(
        vec![tip, pos2(tip.x - dir * w, tip.y - h / 2.0), pos2(tip.x - dir * w, tip.y + h / 2.0)],
        color,
        Stroke::NONE,
    ));
}

fn mono_pill(p: &Painter, t: &Theme, center: Pos2, text: &str, ground: Color32, border: bool) -> Rect {
    let g = t.ty.mono_small.galley(p.ctx(), text, t.ink2, None);
    let r = Rect::from_center_size(center, g.size() + vec2(if border { 24.0 } else { 16.0 }, if border { 8.0 } else { 4.0 }));
    let stroke = if border { Stroke::new(1.0, t.rule) } else { Stroke::NONE };
    p.rect(r, CornerRadius::same(255), ground, stroke, StrokeKind::Inside);
    p.galley(r.center() - g.size() / 2.0, g, t.ink2);
    r
}

fn link_line(p: &Painter, rect: Rect, t: &Theme, l: &Link<'_>) {
    let y = rect.center().y;
    let (x0, x1) = (rect.left(), rect.right());
    let tick_h = (rect.height() * 0.9).clamp(8.0, 16.0);
    let tick = |x: f32| p.line_segment([pos2(x, y - tick_h / 2.0), pos2(x, y + tick_h / 2.0)], Stroke::new(1.0, t.control_line));
    let dir = if l.toward_right { 1.0 } else { -1.0 };
    let (from, to) = if l.toward_right { (x0, x1) } else { (x1, x0) };
    let time = now(p);
    match l.state {
        LinkState::Searching => {
            p.extend(Shape::dashed_line(&[pos2(x0, y), pos2(x1, y)], Stroke::new(1.0, t.control_line), 4.0, 4.0));
            tick(x0);
            tick(x1);
        }
        LinkState::Idle => {
            p.line_segment([pos2(x0, y), pos2(x1, y)], Stroke::new(1.0, t.control_line));
            tick(x0);
            tick(x1);
        }
        LinkState::Pending => {
            let mid = (x0 + x1) / 2.0;
            p.line_segment([pos2(x0, y), pos2(mid, y)], Stroke::new(2.0, t.accent));
            p.line_segment([pos2(mid, y), pos2(x1, y)], Stroke::new(2.0, t.control_line));
            tick(x0);
            tick(x1);
            // The handshake pulse runs from the asking side (right) to the left.
            if l.reduce_motion {
                p.circle_filled(pos2(mid, y), 4.0, t.accent);
            } else {
                let ph = (time / 1.1).fract();
                let e = ease_out(ph);
                let x = x1 - (x1 - x0) * e;
                let o = ((PI * ph).sin() * 2.2).min(1.0);
                pulse(p, t, pos2(x, y), -1.0, 5.0, 64.0f32.min((x1 - x0) * 0.4), t.accent, o);
                frame(p);
            }
        }
        LinkState::Live { .. } | LinkState::Stall => {
            let live = matches!(l.state, LinkState::Live { .. });
            let c = if live { t.accent } else { t.control_line };
            let ah = (rect.height() * 0.8).clamp(8.0, 10.0);
            p.line_segment([pos2(from, y), pos2(to - dir * ah * 0.6, y)], Stroke::new(2.0, c));
            arrowhead(p, pos2(to, y), dir, ah, c);
            if live {
                let len = (x1 - x0).abs();
                if l.reduce_motion {
                    p.circle_filled(pos2((x0 + x1) / 2.0, y), 4.0, t.accent);
                } else {
                    // One pulse every 1.6 s: 0.9 s ease-in-out travel, then rest.
                    let ph = time % 1.6;
                    if ph < 0.9 {
                        let e = ease_in_out(ph / 0.9);
                        let x = from + dir * (len - ah) * e;
                        let o = (e * 6.0).min(1.0) * ((1.0 - e) * 6.0).min(1.0);
                        pulse(p, t, pos2(x, y), dir, 4.0, (len * 0.36).min(40.0), t.accent, o);
                        frame(p);
                    } else {
                        wake_in(p, 1.6 - ph);
                    }
                }
            }
            if let Some(label) = l.label {
                mono_pill(p, t, rect.center(), label, l.ground, false);
            }
        }
        LinkState::Transfer(f) => {
            let f = f.clamp(0.0, 1.0);
            p.line_segment([pos2(x0, y), pos2(x1, y)], Stroke::new(1.0, t.control_line));
            let head = from + dir * (x1 - x0).abs() * f;
            if f >= 1.0 {
                let ah = 8.0;
                p.line_segment([pos2(from, y), pos2(to - dir * ah * 0.6, y)], Stroke::new(2.0, t.accent));
                arrowhead(p, pos2(to, y), dir, ah, t.accent);
            } else {
                p.line_segment([pos2(from, y), pos2(head, y)], Stroke::new(2.0, t.accent));
                let halo = if t.dark { alpha(t.accent, 0.25) } else { t.accent_tint };
                p.circle_filled(pos2(head, y), 7.0, halo);
                p.circle_filled(pos2(head, y), 4.0, t.accent);
            }
            if let Some(label) = l.label {
                mono_pill(p, t, rect.center(), label, l.ground, false);
            }
        }
    }
}

/// A horizontal 2 px line with a colour gradient through `stops` (x fraction, colour).
fn gradient_line(p: &Painter, x0: f32, x1: f32, y: f32, h: f32, stops: &[(f32, Color32)]) {
    let mut mesh = Mesh::default();
    for w in stops.windows(2) {
        let (a, ca) = w[0];
        let (b, cb) = w[1];
        let xa = x0 + (x1 - x0) * a;
        let xb = x0 + (x1 - x0) * b;
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(pos2(xa, y - h / 2.0), ca);
        mesh.colored_vertex(pos2(xb, y - h / 2.0), cb);
        mesh.colored_vertex(pos2(xb, y + h / 2.0), cb);
        mesh.colored_vertex(pos2(xa, y + h / 2.0), ca);
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i, i + 2, i + 3);
    }
    p.add(Shape::mesh(mesh));
}

/// B's soft glow: 2–3 alpha rings around a shape.
fn glow_rect(p: &Painter, t: &Theme, r: Rect, radius: f32, strength: f32) {
    if t.glow == Color32::TRANSPARENT {
        return;
    }
    for (grow, a) in [(6.0, 0.06), (4.0, 0.10), (2.0, 0.16)] {
        p.rect_filled(r.expand(grow), CornerRadius::same((radius + grow) as u8), alpha(t.accent, a * strength));
    }
}

fn meter(p: &Painter, t: &Theme, bottom_left: Pos2, bars: u8) {
    let lit = if bars >= 4 { t.accent } else { t.ink2 };
    for i in 0..5u8 {
        let h = 4.0 + 2.0 * i as f32;
        let r = Rect::from_min_size(pos2(bottom_left.x + i as f32 * 5.0, bottom_left.y - h), vec2(3.0, h));
        p.rect_filled(r, CornerRadius::ZERO, if i < bars { lit } else { t.rule_strong });
    }
}

fn link_channel(p: &Painter, rect: Rect, t: &Theme, l: &Link<'_>) {
    let tint = |c: Option<u8>| c.map_or(t.control_line, |c| t.slot(c).hue);
    let (lt, rt) = (tint(l.left), tint(l.right));
    let tall = rect.height() >= 26.0;
    let y = if tall { rect.bottom() - 5.0 } else { rect.center().y };
    let (x0, x1) = (rect.left(), rect.right());
    let time = now(p);
    let dir = if l.toward_right { 1.0 } else { -1.0 };
    let (from, _to) = if l.toward_right { (x0, x1) } else { (x1, x0) };
    let readout = |bars: Option<u8>| {
        if !tall {
            return;
        }
        let g = l.label.map(|s| t.ty.mono_small.galley(p.ctx(), s, t.ink, None));
        let gw = g.as_ref().map_or(0.0, |g| g.size().x);
        let mw = if bars.is_some() { 23.0 + 8.0 } else { 0.0 };
        let total = mw + gw;
        let left = rect.center().x - total / 2.0;
        let base = rect.top() + 14.0;
        if let Some(b) = bars {
            meter(p, t, pos2(left, base), b);
        }
        if let Some(g) = g {
            p.galley(pos2(left + mw, base - g.size().y + 2.0), g, t.ink);
        }
    };
    match l.state {
        LinkState::Searching => {
            p.extend(Shape::dashed_line(&[pos2(x0, y), pos2(x1, y)], Stroke::new(1.5, t.control_line), 4.0, 4.0));
        }
        LinkState::Pending => {
            let mid = (x0 + x1) / 2.0;
            gradient_line(p, x0, mid - 3.0, y, 2.0, &[(0.0, lt), (1.0, alpha(lt, 0.4))]);
            gradient_line(p, mid + 3.0, x1, y, 2.0, &[(0.0, alpha(rt, 0.4)), (1.0, rt)]);
            p.rect_filled(Rect::from_center_size(pos2(mid, y), vec2(4.0, 6.0)), CornerRadius::ZERO, t.control_line);
        }
        LinkState::Idle => {
            gradient_line(p, x0, x1, y, 1.0, &[(0.0, lt), (1.0, rt)]);
        }
        LinkState::Live { rtt_ms, .. } => {
            let bars = signal_bars(rtt_ms);
            readout(Some(bars));
            // The channel breathes: glow 35% → 55% over a 2.4 s sine.
            let breath = if l.reduce_motion {
                0.45
            } else {
                frame(p);
                0.45 + 0.10 * (time * 2.0 * PI / 2.4).sin()
            };
            let line = Rect::from_x_y_ranges(x0..=x1, (y - 1.0)..=(y + 1.0));
            glow_rect(p, t, line, 1.0, breath / 0.45);
            gradient_line(p, x0, x1, y, 2.0, &[(0.0, lt), (0.25, t.accent), (0.75, t.accent), (1.0, rt)]);
        }
        LinkState::Stall => {
            readout(Some(0));
            gradient_line(p, x0, x1, y, 2.0, &[(0.0, lt), (0.25, t.control_line), (0.75, t.control_line), (1.0, rt)]);
        }
        LinkState::Transfer(f) if f >= 1.0 => {
            // Finished: a plain line from the sender's tint to the receiver's.
            let (a, b) = if l.toward_right { (lt, rt) } else { (rt, lt) };
            gradient_line(p, x0, x1, y, 2.0, &[(0.0, a), (1.0, b)]);
            let tip = if l.toward_right { x1 } else { x0 };
            arrowhead(p, pos2(tip, y), dir, 8.0, b);
        }
        LinkState::Transfer(f) => {
            readout(None);
            let f = f.clamp(0.0, 1.0);
            let len = x1 - x0;
            p.line_segment([pos2(x0, y), pos2(x1, y)], Stroke::new(2.0, t.rule_strong));
            let head = from + dir * len * f;
            let (a, b) = if dir > 0.0 { (from, head) } else { (head, from) };
            if b - a > 0.5 {
                let r = Rect::from_x_y_ranges(a..=b, (y - 1.0)..=(y + 1.0));
                glow_rect(p, t, r, 1.0, 0.8);
                p.rect_filled(r, CornerRadius::ZERO, t.accent);
            }
            // Trailing packets travel from the sender to the head, fading 60% → 30%.
            let span = (head - from).abs();
            if f < 1.0 && span > 24.0 {
                for k in 0..3 {
                    let ph = if l.reduce_motion { 0.25 + 0.25 * k as f32 } else { ((time / 0.9) + k as f32 / 3.0).fract() };
                    let x = from + dir * span * ph * 0.92;
                    let a = 0.3 + 0.3 * ph;
                    p.rect_filled(Rect::from_center_size(pos2(x, y), vec2(6.0, 6.0)), CornerRadius::same(2), alpha(t.accent, a));
                }
                if !l.reduce_motion {
                    frame(p);
                }
            }
            let packet = Rect::from_center_size(pos2(head, y), vec2(12.0, 8.0));
            glow_rect(p, t, packet, 3.0, 1.0);
            p.rect_filled(packet, CornerRadius::same(3), t.accent);
        }
    }
}

fn link_bridge(p: &Painter, rect: Rect, t: &Theme, l: &Link<'_>) {
    let block = |c: Option<u8>| c.map_or(t.control_line, |c| t.slot(c).hue);
    let (lc, rc) = (block(l.left), block(l.right));
    let y = rect.center().y;
    let (x0, x1) = (rect.left(), rect.right());
    let len = x1 - x0;
    let h = (rect.height() * 0.6).clamp(6.0, 16.0);
    let bar = |a: f32, b: f32, c: Color32, round_left: bool, round_right: bool| {
        let r = (h / 2.0) as u8;
        let cr = CornerRadius { nw: if round_left { r } else { 0 }, sw: if round_left { r } else { 0 }, ne: if round_right { r } else { 0 }, se: if round_right { r } else { 0 } };
        p.rect_filled(Rect::from_x_y_ranges(a..=b, (y - h / 2.0)..=(y + h / 2.0)), cr, c);
    };
    let time = now(p);
    let dir = if l.toward_right { 1.0 } else { -1.0 };
    match l.state {
        LinkState::Searching => {
            let s = len * 0.22;
            bar(x0, x0 + s, lc, false, true);
            bar(x1 - s, x1, rc, true, false);
        }
        LinkState::Pending => {
            let d = (rect.height() * 1.4).clamp(16.0, 52.0).min(len * 0.5);
            let s = ((len - d) / 2.0 - 6.0).max(0.0);
            bar(x0, x0 + s, lc, false, true);
            bar(x1 - s, x1, rc, true, false);
            let c = pos2(rect.center().x, y);
            p.circle_filled(c + vec2(0.0, 2.0), d / 2.0, t.rule_strong);
            p.circle(c, d / 2.0, t.surface, Stroke::new(1.5, t.rule_strong));
            let w = d * 0.27;
            for dy in [-d * 0.11, d * 0.11] {
                p.line_segment([c + vec2(-w, dy), c + vec2(w, dy)], Stroke::new((d * 0.05).max(1.5), t.ink));
            }
        }
        LinkState::Idle => bar(x0, x1, t.rule, false, false),
        LinkState::Live { .. } | LinkState::Stall => {
            let live = matches!(l.state, LinkState::Live { .. });
            let c = if live { t.accent } else { mix(t.accent, t.control_line, 0.65) };
            bar(x0, x1, c, false, false);
            let r = (h * 0.3).max(2.0);
            let n = ((len / 18.0).floor() as usize).clamp(1, 3);
            // Beads flow toward the controlled device, one every 1.2 s.
            let period = 1.2 * n as f32;
            for i in 0..n {
                let ph = if l.reduce_motion || !live {
                    (i as f32 + 0.5) / n as f32
                } else {
                    ((time / period) + i as f32 / n as f32).fract()
                };
                let pos = if dir > 0.0 { ph } else { 1.0 - ph };
                let x = x0 + r + (len - 2.0 * r) * pos;
                let fade = (ph * 5.0).min(1.0) * ((1.0 - ph) * 5.0).min(1.0);
                p.circle_filled(pos2(x, y), r, alpha(Color32::WHITE, 0.35 + 0.65 * fade));
            }
            if live && !l.reduce_motion {
                // ~30 Hz is plenty for beads.
                p.ctx().request_repaint_after(Duration::from_millis(33));
            }
        }
        LinkState::Transfer(f) => {
            let f = f.clamp(0.0, 1.0);
            let (sender, from) = if l.toward_right { (lc, x0) } else { (rc, x1) };
            let th = h.min(10.0);
            p.rect_filled(Rect::from_x_y_ranges(x0..=x1, (y - th / 2.0)..=(y + th / 2.0)), CornerRadius::same((th / 2.0) as u8), t.rule);
            let head = from + dir * len * f;
            let (a, b) = if dir > 0.0 { (from, head) } else { (head, from) };
            if b - a > 1.0 {
                p.rect_filled(Rect::from_x_y_ranges(a..=b, (y - th / 2.0)..=(y + th / 2.0)), CornerRadius::same((th / 2.0) as u8), sender);
            }
            if f < 1.0 {
                // The file card rides the head in the sender's colour.
                let ch = (rect.height() * 1.1).clamp(14.0, 24.0);
                let card = Rect::from_center_size(pos2(head.clamp(x0 + ch * 0.4, x1 - ch * 0.4), y), vec2(ch * 0.8, ch));
                p.rect(card, CornerRadius::same((ch * 0.27) as u8), t.surface, Stroke::new(2.0, sender), StrokeKind::Inside);
            }
        }
    }
}

// ============================================================ pairing hero

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeroPhase {
    /// Dialing a paired device.
    Searching,
    /// Connected; waiting for Allow on the phone.
    Pending,
    /// Allowed: the link completes, then the session takes over.
    Allowed,
}

pub struct Hero<'a> {
    pub pc_name: &'a str,
    pub pc: Avatar,
    pub phone_name: &'a str,
    pub phone_sub: &'a str,
    pub phone: Avatar,
    pub fingerprint: &'a str,
    pub phase: HeroPhase,
    /// 0..1 entrance progress (phone arriving).
    pub appear: f32,
    /// 0..1 Allow transition progress.
    pub allow: f32,
    /// Seconds since the phone appeared (for the C dip).
    pub reduce_motion: bool,
}

impl Hero<'_> {
    fn fp_groups(&self) -> Vec<&str> {
        self.fingerprint.split('-').filter(|s| !s.is_empty()).collect()
    }
    fn fp_digits(&self) -> Vec<u8> {
        self.fingerprint.chars().filter_map(|c| c.to_digit(16)).map(|d| d as u8).collect()
    }
    /// Whether the session-starting transition is still running.
    pub fn animating(&self) -> bool {
        !self.reduce_motion && (self.appear < 1.0 || (self.phase == HeroPhase::Allowed && self.allow < 1.0))
    }
}

/// The pairing hero for the current theme. Allocates its own space in `ui`.
pub fn pairing_hero(ui: &mut Ui, t: &Theme, h: &Hero<'_>) {
    match t.sig {
        Signature::Line => hero_line(ui, t, h),
        Signature::Channel => hero_channel(ui, t, h),
        Signature::Bridge => hero_bridge(ui, t, h),
    }
    if h.animating() {
        frame(ui.painter());
    }
}

fn galley_at(p: &Painter, pos: Pos2, align: Align2, g: std::sync::Arc<egui::Galley>, c: Color32) -> Rect {
    let r = align.anchor_size(pos, g.size());
    p.galley(r.min, g, c);
    r
}

fn hero_line(ui: &mut Ui, t: &Theme, h: &Hero<'_>) {
    let w = ui.available_width();
    let pad_x = 40.0;
    let inner_w = w - 2.0 * pad_x;
    let side_by_side = inner_w >= 380.0 + 48.0 + 240.0;
    let bottom_h = if side_by_side { 23.0 + 56.0 } else { 23.0 + 56.0 + 32.0 + 23.0 + 56.0 };
    let total_h = 36.0 + 130.0 + 28.0 + 24.0 + bottom_h + 32.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, total_h), Sense::hover());
    let p = ui.painter();
    p.rect(rect, CornerRadius::same(20), t.surface, Stroke::new(1.0, t.rule), StrokeKind::Inside);
    let inner = Rect::from_min_max(rect.min + vec2(pad_x, 36.0), rect.max - vec2(pad_x, 32.0));
    let ctx = ui.ctx();

    // Devices row.
    let col = 140.0;
    let av = 88.0;
    let pc_c = pos2(inner.left() + col / 2.0, inner.top() + av / 2.0);
    let slide = (1.0 - ease_out(h.appear)) * 16.0;
    let ph_c = pos2(inner.right() - col / 2.0 + slide, inner.top() + av / 2.0);
    avatar(p, Rect::from_center_size(pc_c, Vec2::splat(av)), t, &h.pc);
    let fade = if h.reduce_motion { 1.0 } else { h.appear.clamp(0.0, 1.0) };
    let ph_layer = p.clone().with_layer_id(p.layer_id());
    let mut phone = h.phone;
    if h.phase == HeroPhase::Allowed && h.allow > 0.5 {
        phone.presence = Presence::Online;
    }
    // Fade-in: paint at reduced opacity by drawing into a faded painter.
    let mut faded = ph_layer;
    faded.set_opacity(fade);
    avatar(&faded, Rect::from_center_size(ph_c, Vec2::splat(av)), t, &phone);
    for (c, name, sub) in [(pc_c, h.pc_name, "This PC"), (ph_c, h.phone_name, h.phone_sub)] {
        let painter = if c == ph_c { &faded } else { p };
        let g = t.ty.row.sized(15.0).galley_trunc(ctx, name, t.ink, col + 20.0);
        let r = galley_at(painter, pos2(c.x, c.y + av / 2.0 + 10.0), Align2::CENTER_TOP, g, t.ink);
        let g = t.ty.caption.galley_trunc(ctx, sub, t.ink2, col + 20.0);
        galley_at(painter, pos2(c.x, r.bottom() + 2.0), Align2::CENTER_TOP, g, t.ink2);
    }
    // The half-drawn link.
    let lx0 = inner.left() + col + 8.0;
    let lx1 = inner.right() - col - 8.0;
    let ly = inner.top() + 44.0;
    let lrect = Rect::from_x_y_ranges(lx0..=lx1, (ly - 8.0)..=(ly + 8.0));
    match h.phase {
        HeroPhase::Searching => link(p, lrect, t, &Link::new(LinkState::Searching, None, None, t.surface)),
        HeroPhase::Pending => link(p, lrect, t, &Link::new(LinkState::Pending, None, None, t.surface).reduce_motion(h.reduce_motion)),
        HeroPhase::Allowed => {
            // The grey half is drawn in cobalt from the centre outward, then one final pulse.
            let mid = (lx0 + lx1) / 2.0;
            let k = ease_out((h.allow / 0.4).min(1.0));
            p.line_segment([pos2(lx0, ly), pos2(lx1, ly)], Stroke::new(2.0, t.control_line));
            p.line_segment([pos2(lx0, ly), pos2(mid + (lx1 - mid) * k, ly)], Stroke::new(2.0, t.accent));
            for x in [lx0, lx1] {
                p.line_segment([pos2(x, ly - 8.0), pos2(x, ly + 8.0)], Stroke::new(1.0, t.control_line));
            }
            if !h.reduce_motion && h.allow > 0.3 && h.allow < 1.0 {
                let e = ease_in_out((h.allow - 0.3) / 0.7);
                pulse(p, t, pos2(lx0 + (lx1 - lx0) * e, ly), 1.0, 5.0, 64.0, t.accent, 1.0);
            }
        }
    }
    let label = match h.phase {
        HeroPhase::Searching => "looking · local network",
        HeroPhase::Pending => "handshake · direct Wi-Fi",
        HeroPhase::Allowed => "paired · direct Wi-Fi",
    };
    if lx1 - lx0 > 220.0 {
        mono_pill(p, t, pos2((lx0 + lx1) / 2.0, ly), label, t.surface, true);
    }

    // Fingerprint and colour.
    let top = inner.top() + 130.0 + 28.0;
    p.line_segment([pos2(inner.left(), top), pos2(inner.right(), top)], Stroke::new(1.0, t.rule));
    let y0 = top + 24.0;
    let fp_w = if side_by_side { (inner.width() - 48.0 - 240.0).max(380.0) } else { inner.width() };
    let g = t.ty.caption.weight(600).galley(ctx, "Fingerprint · must match the phone", t.ink, None);
    p.galley(pos2(inner.left(), y0), g, t.ink);
    let grid = Rect::from_min_size(pos2(inner.left(), y0 + 23.0), vec2(fp_w, 56.0));
    p.rect(grid, CornerRadius::same(12), Color32::TRANSPARENT, Stroke::new(1.0, t.rule_strong), StrokeKind::Inside);
    let groups = h.fp_groups();
    let n = groups.len().max(1);
    let cw = grid.width() / n as f32;
    for (i, gr) in groups.iter().enumerate() {
        let cx = grid.left() + cw * (i as f32 + 0.5);
        if i > 0 {
            let x = grid.left() + cw * i as f32;
            p.line_segment([pos2(x, grid.top() + 1.0), pos2(x, grid.bottom() - 1.0)], Stroke::new(1.0, t.rule));
        }
        let g = t.ty.fp.galley(ctx, gr, t.ink, None);
        galley_at(p, pos2(cx, grid.center().y), Align2::CENTER_CENTER, g, t.ink);
    }
    let (cx0, cy0) = if side_by_side { (grid.right() + 48.0, y0) } else { (inner.left(), grid.bottom() + 32.0) };
    let g = t.ty.caption.weight(600).galley(ctx, "Colour on both screens", t.ink, None);
    p.galley(pos2(cx0, cy0), g, t.ink);
    let s = t.slot(h.phone.color);
    let sw = pos2(cx0 + 16.0, cy0 + 23.0 + 28.0);
    if h.phone.presence == Presence::Unpaired {
        p.circle_stroke(sw, 15.0, Stroke::new(1.5, t.control_line));
    } else {
        p.circle_filled(sw, 20.0, s.hue);
        p.circle_filled(sw, 18.0, t.surface);
        p.circle_filled(sw, 16.0, s.hue);
    }
    let text = if h.phone.presence == Presence::Unpaired {
        "It gets its colour when it connects".to_string()
    } else {
        format!("{} appears in {} on both screens", h.phone_name, s.name)
    };
    let g = t.ty.caption.galley(ctx, &text, t.ink2, Some((inner.right() - sw.x - 32.0).max(120.0)));
    galley_at(p, pos2(sw.x + 30.0, sw.y), Align2::LEFT_CENTER, g, t.ink2);
}

/// Night Studio's 16-bar keyline: `top` hangs down in the PC tint, `bottom`
/// rises in the phone tint; whatever stays visible between them is the seam.
#[allow(clippy::too_many_arguments)]
fn keyline(p: &Painter, t: &Theme, origin: Pos2, digits: &[u8], pc: Color32, phone: Color32, seam_lit: f32, rise: f32, stagger: bool) -> Vec2 {
    let (bw, gap, ggap, h) = (11.0, 3.0, 10.0, 56.0);
    let mut x = origin.x;
    for (i, &v) in digits.iter().enumerate().take(16) {
        if i > 0 {
            x += if i % 4 == 0 { ggap } else { gap };
        }
        let col = Rect::from_min_size(pos2(x, origin.y), vec2(bw, h));
        let frac = (x - origin.x + bw) / (4.0 * 4.0 * bw + 12.0 * gap + 3.0 * ggap);
        let lit = seam_lit >= frac;
        p.rect_filled(col, CornerRadius::ZERO, if lit { t.accent } else { t.control_line });
        let top_h = 8.0 + v as f32 * 2.4;
        let bot_h = 8.0 + (15 - v) as f32 * 2.4;
        p.rect_filled(Rect::from_min_size(col.min, vec2(bw, top_h)), CornerRadius { nw: 2, ne: 2, sw: 0, se: 0 }, pc);
        // The phone half slides up, bars staggered 15 ms apart.
        let k = if stagger { ease_out(((rise * 0.4 - i as f32 * 0.015) / 0.175).clamp(0.0, 1.0)) } else { 1.0 };
        let dy = (1.0 - k) * 24.0;
        let bot = Rect::from_min_size(pos2(col.left(), col.bottom() - bot_h + dy), vec2(bw, bot_h));
        let bot = bot.intersect(Rect::from_x_y_ranges(col.x_range(), col.top()..=col.bottom() + 24.0));
        p.rect_filled(bot, CornerRadius { nw: 0, ne: 0, sw: 2, se: 2 }, alpha(phone, k));
        x += bw;
    }
    vec2(x - origin.x, h)
}

fn hero_steps(ui: &mut Ui, t: &Theme, h: &Hero<'_>, bridge: bool) {
    let ctx = ui.ctx().clone();
    let allowed = h.phase == HeroPhase::Allowed;
    let searching = h.phase == HeroPhase::Searching;
    // (label, done, current)
    let steps: [(&str, bool, bool); 3] = if bridge {
        [
            (if searching { "Looking" } else { "Scanned" }, !searching, searching),
            ("Allow on phone", allowed, h.phase == HeroPhase::Pending),
            ("Paired", allowed, false),
        ]
    } else {
        [
            (if searching { "01 Looking" } else { "01 Code scanned" }, !searching, searching),
            ("02 Keys exchanged", !searching, false),
            ("03 Allow on the phone", allowed, h.phase == HeroPhase::Pending),
        ]
    };
    let face = if bridge { t.ty.caption.weight(700) } else { t.ty.mono_small };
    let galleys: Vec<_> = steps
        .iter()
        .map(|(s, done, cur)| {
            let c = if *cur { t.ink } else if bridge && *done { t.online_text } else { t.ink2 };
            face.galley(&ctx, s, c, None)
        })
        .collect();
    let chip_h = if bridge { 32.0 } else { 24.0 };
    let widths: Vec<f32> = galleys
        .iter()
        .zip(steps.iter())
        .map(|(g, (_, done, cur))| g.size().x + if *done { 22.0 } else if bridge && *cur { 14.0 } else { 0.0 } + if bridge { 24.0 } else { 20.0 })
        .collect();
    let sep = if bridge { 8.0 } else { 52.0 };
    let total: f32 = widths.iter().sum::<f32>() + sep * 2.0;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), chip_h), Sense::hover());
    let p = ui.painter();
    let mut x = row.center().x - total / 2.0;
    for (i, ((g, (_, done, cur)), w)) in galleys.into_iter().zip(steps.iter()).zip(widths).enumerate() {
        let r = Rect::from_min_size(pos2(x, row.top()), vec2(w, chip_h));
        let (fill, stroke) = if bridge {
            if *done {
                (t.online_bg, Stroke::NONE)
            } else if *cur {
                (t.accent_tint, Stroke::NONE)
            } else {
                (Color32::TRANSPARENT, Stroke::new(1.5, t.rule_strong))
            }
        } else if *cur {
            (t.raised, Stroke::new(1.0, t.rule_strong))
        } else {
            (Color32::TRANSPARENT, Stroke::NONE)
        };
        p.rect(r, CornerRadius::same(255), fill, stroke, StrokeKind::Inside);
        let mut tx = r.left() + if bridge { 12.0 } else { 10.0 };
        let ic = if bridge { t.online_text } else { t.ink2 };
        if *done {
            let c = pos2(tx + 7.0, r.center().y);
            p.add(Shape::line(vec![c + vec2(-5.0, 0.0), c + vec2(-1.5, 3.5), c + vec2(5.0, -3.5)], Stroke::new(2.0, ic)));
            tx += 22.0;
        } else if *cur && bridge {
            p.circle_filled(pos2(tx + 4.0, r.center().y), 4.0, t.accent);
            tx += 14.0;
        }
        let col = if *cur { if bridge { t.accent_ink } else { t.ink } } else if bridge && *done { t.online_text } else { t.ink2 };
        p.galley(pos2(tx, r.center().y - g.size().y / 2.0), g, col);
        x += w;
        if i < 2 {
            if !bridge {
                p.line_segment([pos2(x + 10.0, r.center().y), pos2(x + sep - 10.0, r.center().y)], Stroke::new(1.0, t.rule_strong));
            }
            x += sep;
        }
    }
}

fn hero_channel(ui: &mut Ui, t: &Theme, h: &Hero<'_>) {
    let ctx = ui.ctx().clone();
    hero_steps(ui, t, h, false);
    ui.add_space(28.0);
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 36.0 + 112.0 + 36.0), Sense::hover());
    let p = ui.painter();
    p.rect(rect, CornerRadius::same(24), t.surface, Stroke::new(1.0, t.rule), StrokeKind::Inside);
    let pc_s = t.slot(h.pc.color);
    let ph_s = t.slot(h.phone.color);
    let unpaired = h.phone.presence == Presence::Unpaired;
    let ph_tint = if unpaired { t.control_line } else { ph_s.hue };

    let col = 150.0;
    let center_w = (rect.width() - 80.0 - 2.0 * col - 40.0).min(500.0);
    let total = 2.0 * col + 40.0 + center_w;
    let x0 = rect.center().x - total / 2.0;
    let cy = rect.center().y;
    let tile = 76.0;
    let pc_c = pos2(x0 + col / 2.0, cy - 18.0);
    let ph_c = pos2(x0 + total - col / 2.0, cy - 18.0);
    avatar(p, Rect::from_center_size(pc_c, Vec2::splat(tile)), t, &h.pc);
    let mut faded = p.clone();
    faded.set_opacity(if h.reduce_motion { 1.0 } else { h.appear.clamp(0.0, 1.0) });
    let mut phone = h.phone;
    if h.phase == HeroPhase::Allowed {
        phone.presence = Presence::Online;
    }
    avatar(&faded, Rect::from_center_size(ph_c, Vec2::splat(tile)), t, &phone);
    for (c, name, sub, painter) in [(pc_c, h.pc_name, "this PC", p), (ph_c, h.phone_name, h.phone_sub, &faded)] {
        let g = t.ty.row.sized(16.0).galley_trunc(&ctx, name, t.ink, col);
        let r = galley_at(painter, pos2(c.x, c.y + tile / 2.0 + 10.0), Align2::CENTER_TOP, g, t.ink);
        let g = t.ty.mono_small.galley_trunc(&ctx, sub, t.ink2, col);
        galley_at(painter, pos2(c.x, r.bottom() + 3.0), Align2::CENTER_TOP, g, t.ink2);
    }

    // Keyline between two channel lines.
    let digits = h.fp_digits();
    let key_w = 4.0 * (4.0 * 11.0 + 3.0 * 3.0) + 3.0 * 10.0 + 16.0;
    let cx0 = x0 + col + 20.0;
    let cx1 = cx0 + center_w;
    let key = Rect::from_center_size(pos2((cx0 + cx1) / 2.0, cy), vec2(key_w, 72.0));
    let line_gap = 12.0;
    let lit = match h.phase {
        HeroPhase::Allowed if h.reduce_motion => 1.0,
        HeroPhase::Allowed => ease_out((h.allow / 0.5).min(1.0)),
        _ => 0.0,
    };
    // Channel lines draw outward toward the tiles once the seam is lit.
    let out = if h.phase == HeroPhase::Allowed { if h.reduce_motion { 1.0 } else { ease_out(((h.allow - 0.4) / 0.6).clamp(0.0, 1.0)) } } else { 0.0 };
    let l_end = key.left() - line_gap;
    let r_start = key.right() + line_gap;
    let base = if h.phase == HeroPhase::Searching { t.control_line } else { alpha(t.control_line, 0.6) };
    gradient_line(p, cx0, l_end, cy, 2.0, &[(0.0, pc_s.hue), (1.0, base)]);
    gradient_line(p, r_start, cx1, cy, 2.0, &[(0.0, base), (1.0, ph_tint)]);
    if out > 0.0 {
        gradient_line(p, l_end - (l_end - cx0) * out, l_end, cy, 2.0, &[(0.0, pc_s.hue), (1.0, t.accent)]);
        gradient_line(p, r_start, r_start + (cx1 - r_start) * out, cy, 2.0, &[(0.0, t.accent), (1.0, ph_tint)]);
    }
    if lit > 0.99 {
        glow_rect(p, t, key, 12.0, 1.0);
    }
    p.rect(key, CornerRadius::same(12), t.sunk, Stroke::new(1.0, if lit > 0.99 { alpha(t.accent, 0.25) } else { t.rule }), StrokeKind::Inside);
    let show_phone = h.phase != HeroPhase::Searching;
    let phone_half = if show_phone { ph_tint } else { Color32::TRANSPARENT };
    keyline(p, t, key.min + vec2(8.0, 8.0), &digits, pc_s.hue, phone_half, lit, if h.reduce_motion { 1.0 } else { h.appear }, !h.reduce_motion);
    let g = t.ty.mono_small.sized(11.0).galley(&ctx, &format!("{} HALF", h.pc_name.to_uppercase()), pc_s.hue, None);
    galley_at(p, pos2(key.left(), key.top() - 6.0), Align2::LEFT_BOTTOM, g, pc_s.hue);
    if show_phone {
        let g = t.ty.mono_small.sized(11.0).galley(&ctx, &format!("{} HALF", h.phone_name.to_uppercase()), ph_tint, None);
        galley_at(&faded, pos2(key.right(), key.bottom() + 6.0), Align2::RIGHT_TOP, g, ph_tint);
    }

    // The mono code, in chips.
    ui.add_space(24.0);
    let groups = h.fp_groups();
    let galleys: Vec<_> = groups.iter().map(|g| t.ty.fp.galley(&ctx, g, t.ink, None)).collect();
    let cw: Vec<f32> = galleys.iter().map(|g| g.size().x + 32.0).collect();
    let total: f32 = cw.iter().sum::<f32>() + 8.0 * (cw.len().saturating_sub(1)) as f32;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
    let p = ui.painter();
    let mut x = row.center().x - total / 2.0;
    for (g, w) in galleys.into_iter().zip(cw) {
        let r = Rect::from_min_size(pos2(x, row.top()), vec2(w, 50.0));
        p.rect(r, CornerRadius::same(12), t.raised, Stroke::new(1.0, t.rule_strong), StrokeKind::Inside);
        p.galley(r.center() - g.size() / 2.0, g, t.ink);
        x += w + 8.0;
    }
}

fn hero_bridge(ui: &mut Ui, t: &Theme, h: &Hero<'_>) {
    let ctx = ui.ctx().clone();
    hero_steps(ui, t, h, true);
    ui.add_space(36.0);
    let w = ui.available_width();
    let pc_w = 380.0f32.min((w - 400.0).max(300.0));
    let ph_w = 250.0;
    let ph_h = 300.0;
    let full_bridge = 150.0;
    let allowed = h.phase == HeroPhase::Allowed;
    let close = if allowed { if h.reduce_motion { 1.0 } else { ease_in_out((h.allow / 0.35).min(1.0)) } } else { 0.0 };
    let bridge_w = full_bridge - (full_bridge - 56.0) * close;
    let (rect, _) = ui.allocate_exact_size(vec2(w, ph_h + 10.0), Sense::hover());
    let p = ui.painter();
    let total = pc_w + full_bridge + ph_w;
    let x0 = rect.center().x - total / 2.0;
    // Both blocks dip 3 px onto their lips together as they snap.
    let dip = if allowed && !h.reduce_motion {
        let tt = h.allow - 0.35;
        if (0.0..0.09).contains(&tt) {
            3.0 * tt / 0.09
        } else if (0.09..0.25).contains(&tt) {
            3.0 * (1.0 - (tt - 0.09) / 0.16)
        } else {
            0.0
        }
    } else {
        0.0
    };
    let pc_s = t.slot(h.pc.color);
    let ph_s = t.slot(h.phone.color);
    let unpaired = h.phone.presence == Presence::Unpaired;
    let shift = (full_bridge - bridge_w) / 2.0;
    let lip = 6.0;

    // This PC block.
    let pc_h = 214.0;
    let pc = Rect::from_min_size(pos2(x0 + shift, rect.top() + (ph_h - pc_h) / 2.0 + dip), vec2(pc_w, pc_h));
    p.rect_filled(pc.translate(vec2(0.0, lip - dip)), CornerRadius::same(32), pc_s.lip);
    p.rect_filled(pc, CornerRadius::same(32), pc_s.hue);
    let tile = Rect::from_min_size(pc.min + vec2(24.0, 24.0), Vec2::splat(64.0));
    p.rect_filled(tile, CornerRadius::same(20), pc_s.lip);
    glyph(p, pc_s.glyph, tile.center(), 36.0, Color32::WHITE);
    let g = t.ty.label.galley(&ctx, "This PC", pc_s.tint, None);
    let r = galley_at(p, pos2(tile.right() + 14.0, tile.center().y - 2.0), Align2::LEFT_BOTTOM, g, pc_s.tint);
    let g = t.ty.title.sized(28.0).galley_trunc(&ctx, h.pc_name, Color32::WHITE, pc.right() - r.left() - 20.0);
    galley_at(p, pos2(r.left(), r.bottom() + 2.0), Align2::LEFT_TOP, g, Color32::WHITE);
    let g = t.ty.caption.weight(600).galley(&ctx, "Fingerprint on this PC", pc_s.tint, None);
    let r = galley_at(p, pos2(pc.left() + 24.0, tile.bottom() + 22.0), Align2::LEFT_TOP, g, pc_s.tint);
    let g = t.ty.fp.galley(&ctx, h.fingerprint, Color32::WHITE, None);
    let chip = Rect::from_min_size(pos2(r.left(), r.bottom() + 6.0), g.size() + vec2(28.0, 20.0));
    p.rect_filled(chip, CornerRadius::same(14), pc_s.lip);
    p.galley(chip.center() - g.size() / 2.0, g, Color32::WHITE);

    // The phone block slides in from the right (ease-out-back), ghosts trailing.
    let slide = if h.reduce_motion { 0.0 } else { (1.0 - ease_out_back(h.appear)) * 140.0 };
    let ph = Rect::from_min_size(pos2(x0 + pc_w + full_bridge - shift + slide, rect.top() + dip), vec2(ph_w, ph_h));
    let ghost = if h.reduce_motion { 0.0 } else { (1.0 - (h.appear * 420.0 / 300.0).min(1.0)).max(0.0) };
    if unpaired {
        dashed_round_rect(p, ph.shrink(1.0), 36.0, Stroke::new(2.0, t.control_line), 6.0, 5.0);
        silhouette(p, Kind::Phone, ph.center() - vec2(0.0, 24.0), 56.0, Stroke::new(2.2, t.ink2), true);
        let g = t.ty.title.galley_trunc(&ctx, h.phone_name, t.ink, ph_w - 40.0);
        let r = galley_at(p, ph.center() + vec2(0.0, 26.0), Align2::CENTER_TOP, g, t.ink);
        let g = t.ty.caption.galley(&ctx, h.phone_sub, t.ink2, None);
        galley_at(p, pos2(ph.center().x, r.bottom() + 4.0), Align2::CENTER_TOP, g, t.ink2);
    } else {
        for (dx, a) in [(36.0, 0.16), (18.0, 0.34)] {
            if ghost > 0.0 {
                p.rect_stroke(ph.translate(vec2(dx, 0.0)), CornerRadius::same(36), Stroke::new(2.0, alpha(ph_s.hue, a * ghost)), StrokeKind::Inside);
            }
        }
        p.rect_filled(ph.translate(vec2(0.0, lip - dip)), CornerRadius::same(36), ph_s.lip);
        p.rect_filled(ph, CornerRadius::same(36), ph_s.hue);
        let tile = Rect::from_min_size(ph.min + vec2(22.0, 22.0), Vec2::splat(64.0));
        p.rect_filled(tile, CornerRadius::same(20), ph_s.lip);
        glyph(p, ph_s.glyph, tile.center(), 34.0, Color32::WHITE);
        let g = t.ty.title.galley_trunc(&ctx, h.phone_name, Color32::WHITE, ph_w - 44.0);
        let r = galley_at(p, pos2(ph.left() + 22.0, tile.bottom() + 12.0), Align2::LEFT_TOP, g, Color32::WHITE);
        let g = t.ty.caption.galley_trunc(&ctx, h.phone_sub, ph_s.tint, ph_w - 44.0);
        galley_at(p, pos2(r.left(), r.bottom() + 2.0), Align2::LEFT_TOP, g, ph_s.tint);
        let g = t.ty.fp.sized(15.0).galley(&ctx, h.fingerprint, Color32::WHITE, None);
        let chip = Rect::from_min_max(pos2(ph.left() + 22.0, ph.bottom() - 22.0 - g.size().y - 20.0), pos2(ph.right() - 22.0, ph.bottom() - 22.0));
        p.rect_filled(chip, CornerRadius::same(14), ph_s.lip);
        p.galley(chip.center() - g.size() / 2.0, g, Color32::WHITE);
        let g = t.ty.caption.weight(600).galley(&ctx, "Shown on the phone", ph_s.tint, None);
        galley_at(p, pos2(chip.left(), chip.top() - 6.0), Align2::LEFT_BOTTOM, g, ph_s.tint);
    }

    // The bridge: stubs and the "=" badge, fusing into one ultramarine bar on Allow.
    let bx0 = pc.right();
    let bx1 = ph.left().min(pc.right() + bridge_w.max(0.0));
    let by = rect.top() + ph_h / 2.0 + dip;
    let br = Rect::from_x_y_ranges(bx0..=bx1, (by - 8.0)..=(by + 8.0));
    if bx1 > bx0 {
        let state = match h.phase {
            HeroPhase::Searching => LinkState::Searching,
            HeroPhase::Pending => LinkState::Pending,
            HeroPhase::Allowed if close >= 1.0 => LinkState::Live { rtt_ms: None, fps: 0.0 },
            HeroPhase::Allowed => LinkState::Pending,
        };
        let right = if unpaired { None } else { Some(h.phone.color) };
        let mut big = br;
        if state == LinkState::Pending {
            big = br.expand2(vec2(0.0, 18.0));
        }
        link(p, big, t, &Link::new(state, Some(h.pc.color), right, t.bg).reduce_motion(h.reduce_motion));
    }
}

// ================================================================ smaller bits

/// Theme-specific fingerprint mark under the code on Home. Night Studio draws
/// this PC's half of the keyline ("Your phone draws the other half").
/// Returns the height used (0 if the theme has none).
pub fn fingerprint_mark(ui: &mut Ui, t: &Theme, fingerprint: &str, color: u8) -> f32 {
    if t.sig != Signature::Channel {
        return 0.0;
    }
    let digits: Vec<u8> = fingerprint.chars().filter_map(|c| c.to_digit(16)).map(|d| d as u8).collect();
    if digits.is_empty() {
        return 0.0;
    }
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 23.0), Sense::hover());
    let p = ui.painter();
    p.line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0, t.rule));
    let n = digits.len() as f32;
    let gap = 6.0;
    let bw = (w - gap * (n - 1.0)) / n;
    let c = t.slot(color).hue;
    for (i, v) in digits.iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.left() + i as f32 * (bw + gap), rect.top() + 5.0), vec2(bw, 3.0 + *v as f32));
        p.rect_filled(r, CornerRadius { nw: 0, ne: 0, sw: 2, se: 2 }, c);
    }
    23.0
}

/// The MyDesk mark for this theme.
pub fn logo(p: &Painter, rect: Rect, t: &Theme) {
    match t.sig {
        Signature::Line => {
            // 40-unit grid: PC outline, cobalt link with a node, filled phone.
            let k = rect.width() / 40.0;
            let q = |x: f32, y: f32| rect.min + vec2(x, y) * k;
            let s = Stroke::new(2.4 * k, t.ink);
            p.add(Shape::closed_line(rounded_rect_path(Rect::from_min_max(q(2.0, 9.0), q(19.0, 22.0)), 2.5 * k), s));
            p.line_segment([q(7.5, 27.0), q(13.5, 27.0)], s);
            p.line_segment([q(19.0, 15.5), q(28.0, 15.5)], Stroke::new(2.4 * k, t.accent));
            p.circle_filled(q(23.5, 15.5), 2.4 * k, t.accent);
            p.rect_filled(Rect::from_min_max(q(28.0, 7.0), q(38.0, 26.0)), CornerRadius::same((2.5 * k) as u8), t.accent);
        }
        Signature::Channel => {
            // 32-unit grid: two brackets facing a live dot.
            let k = rect.width() / 32.0;
            let q = |x: f32, y: f32| rect.min + vec2(x, y) * k;
            let s = Stroke::new(2.6 * k, t.ink);
            let bracket = |sx: f32| {
                let mut pts = vec![q(16.0 + sx * 5.0, 6.0), q(16.0 + sx * 9.0, 6.0)];
                for i in 0..=6 {
                    let a = -PI / 2.0 + PI / 2.0 * i as f32 / 6.0;
                    pts.push(q(16.0 + sx * (9.0 + 3.0 * a.cos()), 9.0 + 3.0 * a.sin()));
                }
                pts.push(q(16.0 + sx * 12.0, 23.0));
                for i in 0..=6 {
                    let a = PI / 2.0 * i as f32 / 6.0;
                    pts.push(q(16.0 + sx * (9.0 + 3.0 * a.cos()), 23.0 + 3.0 * a.sin()));
                }
                pts.push(q(16.0 + sx * 5.0, 26.0));
                p.add(Shape::line(pts, s));
            };
            bracket(-1.0);
            bracket(1.0);
            p.circle_filled(q(16.0, 16.0), 3.4 * k, t.accent);
        }
        Signature::Bridge => {
            let k = rect.width() / 36.0;
            let q = |x: f32, y: f32| rect.min + vec2(x, y) * k;
            p.rect_filled(Rect::from_min_max(q(1.0, 10.0), q(19.0, 26.0)), CornerRadius::same((5.0 * k) as u8), t.accent);
            p.rect_filled(Rect::from_min_max(q(23.0, 5.0), q(35.0, 31.0)), CornerRadius::same((4.0 * k) as u8), t.ink);
            p.rect_filled(Rect::from_min_max(q(16.0, 16.0), q(26.0, 20.0)), CornerRadius::same((2.0 * k) as u8), t.accent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_ends() {
        for f in [ease_in_out, ease_out, ease_out_back] {
            assert!(f(0.0).abs() < 1e-5);
            assert!((f(1.0) - 1.0).abs() < 1e-5);
        }
        assert!(ease_out_back(0.7) > 1.0, "overshoots");
    }

    #[test]
    fn signal_meter() {
        assert_eq!(signal_bars(Some(7.0)), 5);
        assert_eq!(signal_bars(Some(150.0)), 2);
        assert_eq!(signal_bars(None), 3);
    }
}
