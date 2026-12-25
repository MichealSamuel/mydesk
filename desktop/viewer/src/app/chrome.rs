//! Window chrome: the header (logo, nav, status), toasts and the drop hint.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, Frame, Margin, Rect, Sense, Stroke, StrokeKind, Vec2,
};

use super::{MyDeskApp, Page, ToastAction};
use crate::backend::{Cmd, NoticeKind};
use crate::config;
use crate::icons::{self, Icon};
use crate::sig::{self, Link, LinkState};
use crate::theme::{NavStyle, Theme};
use crate::widgets::{Btn, Kind};

impl MyDeskApp {
    /// The top bar. `crumb` replaces the nav on the pairing screen.
    pub(super) fn header(&mut self, ui: &mut egui::Ui, t: &'static Theme, crumb: Option<&str>) {
        let fill = t.header_fill.unwrap_or(t.bg);
        let pad = if t.header_fill.is_some() { 32 } else { 28 };
        egui::Panel::top("header")
            .exact_size(t.header_h)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(fill).inner_margin(Margin::symmetric(pad, 0)))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                if t.header_fill.is_some() {
                    let full = ui.ctx().content_rect();
                    ui.painter().hline(full.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, t.rule));
                }
                // Logo + wordmark.
                let logo_side = match t.nav {
                    NavStyle::Underline => 30.0,
                    NavStyle::Pill => 26.0,
                    NavStyle::Segmented => 36.0,
                };
                let lr = Rect::from_min_size(pos2(rect.left(), rect.center().y - logo_side / 2.0), Vec2::splat(logo_side));
                sig::logo(ui.painter(), lr, t);
                let g = t.ty.wordmark.galley(ui.ctx(), "MyDesk", t.ink, None);
                let wx = lr.right() + 10.0;
                let wr = Rect::from_min_size(pos2(wx, rect.center().y - g.size().y / 2.0), g.size());
                ui.painter().galley(wr.min, g, t.ink);

                if let Some(crumb) = crumb {
                    let x = wr.right() + 14.0;
                    match t.nav {
                        NavStyle::Underline => {
                            ui.painter().vline(x, (rect.center().y - 9.0)..=(rect.center().y + 9.0), Stroke::new(1.0, t.rule));
                            let g = t.ty.label.galley(ui.ctx(), crumb, t.ink3, None);
                            ui.painter().galley(pos2(x + 14.0, rect.center().y - g.size().y / 2.0), g, t.ink3);
                        }
                        _ => {
                            let g = t.ty.caption.sized(14.0).galley(ui.ctx(), &format!("/  {crumb}"), t.ink2, None);
                            ui.painter().galley(pos2(x - 6.0, rect.center().y - g.size().y / 2.0), g, t.ink2);
                        }
                    }
                    let mut right = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::right_to_left(egui::Align::Center)));
                    status(&mut right, t, "End-to-end encrypted · stays on this network", Icon::Lock);
                    return;
                }

                let mut right = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::right_to_left(egui::Align::Center)));
                status(&mut right, t, "Local network · no internet or account", Icon::Wifi);

                // Nav, centred.
                let items = [(Page::Home, "Devices"), (Page::Transfers, "Transfers"), (Page::Settings, "Settings")];
                let (pad_x, gap, h) = match t.nav {
                    NavStyle::Underline => (0.0, 28.0, rect.height()),
                    NavStyle::Pill => (14.0, 4.0, 32.0),
                    NavStyle::Segmented => (18.0, 4.0, 36.0),
                };
                let galleys: Vec<_> = items
                    .iter()
                    .map(|(pg, label)| {
                        let active = *pg == self.page;
                        let f = if active || t.nav == NavStyle::Segmented { t.ty.ui } else { t.ty.ui.weight(500) };
                        f.galley(ui.ctx(), label, if active { t.ink } else { t.ink2 }, None)
                    })
                    .collect();
                let widths: Vec<f32> = galleys.iter().map(|g| g.size().x + 2.0 * pad_x).collect();
                let total = widths.iter().sum::<f32>() + gap * (items.len() - 1) as f32;
                let mut x = rect.center().x - total / 2.0;
                if t.nav == NavStyle::Segmented {
                    let track = Rect::from_center_size(pos2(rect.center().x, rect.center().y), vec2(total + 8.0, h + 8.0));
                    ui.painter().rect_filled(track, CornerRadius::same(16), t.sunk);
                }
                for (((pg, label), g), w) in items.iter().zip(galleys).zip(widths) {
                    let r = Rect::from_min_size(pos2(x, rect.center().y - h / 2.0), vec2(w, h));
                    let resp = ui.interact(r, ui.scope_id().with(label), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    let active = *pg == self.page;
                    let p = ui.painter();
                    match t.nav {
                        NavStyle::Underline => {
                            if active {
                                p.rect_filled(Rect::from_min_max(pos2(r.left(), r.bottom() - 2.0), r.max), CornerRadius::ZERO, t.accent);
                            }
                        }
                        NavStyle::Pill => {
                            if active || resp.hovered() {
                                p.rect_filled(r, CornerRadius::same(8), if active { t.overlay } else { t.raised });
                            }
                        }
                        NavStyle::Segmented => {
                            if active {
                                p.rect_filled(r.translate(vec2(0.0, 2.0)), CornerRadius::same(12), t.rule_strong);
                                p.rect_filled(r, CornerRadius::same(12), t.surface);
                            } else if resp.hovered() {
                                p.rect_filled(r, CornerRadius::same(12), t.rule);
                            }
                        }
                    }
                    let col = if active || resp.hovered() { t.ink } else { t.ink2 };
                    p.galley(r.center() - g.size() / 2.0, g, col);
                    if resp.clicked() {
                        self.page = *pg;
                        self.renaming = false;
                    }
                    x += w + gap;
                }
            });
    }

    pub(super) fn drop_hint(&self, ctx: &egui::Context, t: &Theme) {
        if self.session.is_some() || !ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            return;
        }
        let screen = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop-hint")));
        painter.rect_filled(screen, CornerRadius::ZERO, theme_alpha(t.bg, 0.92));
        let g = t.ty.heading.galley(ctx, "Connect to a device to send files", t.ink, None);
        painter.galley(screen.center() - g.size() / 2.0, g, t.ink);
    }

    pub(super) fn toasts_ui(&mut self, ctx: &egui::Context, t: &'static Theme) {
        if self.toasts.is_empty() {
            return;
        }
        let mut actions: Vec<(u64, ToastAction)> = Vec::new();
        let mut dismiss: Vec<u64> = Vec::new();
        // Files only has no side panel: its transfers are in the middle.
        let right_inset = if self.session.is_some() && self.pairing.is_none() && self.files_open && !self.files_only() { files_panel_w(t) } else { 0.0 };
        let me = self.me();
        let peer = self.session.as_ref().map(|s| Self::peer_avatar(&s.peer, sig::Presence::Online));
        let reduce = self.reduce_motion();
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-24.0 - right_inset, -24.0))
            .order(egui::Order::Foreground)
            .interactable(true)
            .show(ctx, |ui| {
                let w = 344.0;
                ui.set_width(w);
                let start = self.toasts.len().saturating_sub(4);
                for toast in &self.toasts[start..] {
                    let dot = match toast.kind {
                        NoticeKind::Info => t.primary_fill,
                        NoticeKind::Success => t.online_dot,
                        NoticeKind::Error => t.stop_text,
                    };
                    Frame::new()
                        .fill(t.raised)
                        .stroke(Stroke::new(1.0, t.rule))
                        .corner_radius(CornerRadius::same(t.shape.row_r))
                        .shadow(t.float_shadow())
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(w - 32.0);
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                ui.painter().circle_filled(r.center(), 4.0, dot);
                                let closable = toast.progress.is_none() && !toast.actions.iter().any(|a| matches!(a, ToastAction::AcceptFile(_)));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if closable {
                                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
                                        let c = if resp.hovered() { t.ink } else { t.ink3 };
                                        icons::paint(ui.painter(), Icon::Close, r.shrink(3.0), c);
                                        if resp.clicked() {
                                            dismiss.push(toast.id);
                                        }
                                    }
                                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                        ui.add(egui::Label::new(t.ty.row.rich(&toast.title, t.ink)).truncate());
                                    });
                                });
                            });
                            if !toast.body.is_empty() {
                                ui.label(t.ty.caption.rich(&toast.body, t.ink2));
                            }
                            if let (Some(f), Some(x)) = (toast.progress, toast.xfer) {
                                ui.add_space(6.0);
                                let incoming = matches!(x, crate::session::XferId::In(_));
                                let (a, b) = match (&peer, incoming) {
                                    (Some(pa), true) => (*pa, me),
                                    (Some(pa), false) => (me, *pa),
                                    (None, _) => (me, me),
                                };
                                transfer_route(ui, t, a, b, f, reduce);
                            }
                            if !toast.actions.is_empty() {
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    for a in &toast.actions {
                                        let b = match a {
                                            ToastAction::AcceptFile(_) => Btn::new(Kind::Primary, "Accept").icon(Icon::Download),
                                            ToastAction::DeclineFile(_) => Btn::new(Kind::Secondary, "Decline"),
                                            ToastAction::OpenFolder(_) => Btn::new(Kind::Secondary, "Open folder").icon(Icon::Folder),
                                        };
                                        if b.show(ui, t).clicked() {
                                            actions.push((toast.id, a.clone()));
                                        }
                                    }
                                });
                            }
                        });
                    ui.add_space(8.0);
                }
            });
        for (id, a) in actions {
            match a {
                ToastAction::AcceptFile(f) => {
                    self.backend.send(Cmd::AcceptFile(f));
                    if self.files_visible() {
                        dismiss.push(id);
                    } else if let Some(t) = self.toasts.iter_mut().find(|t| t.id == id) {
                        t.actions.clear();
                        t.progress = Some(0.0);
                    }
                }
                ToastAction::DeclineFile(f) => {
                    self.backend.send(Cmd::RejectFile(f));
                    dismiss.push(id);
                }
                ToastAction::OpenFolder(dir) => config::open_folder(&dir),
            }
        }
        self.toasts.retain(|t| !dismiss.contains(&t.id));
        // Wake up for the next expiry only.
        if let Some(next) = self.toasts.iter().filter_map(|t| t.expires).min() {
            ctx.request_repaint_after(next.saturating_duration_since(Instant::now()) + Duration::from_millis(10));
        }
    }
}

pub(super) fn theme_alpha(c: Color32, a: f32) -> Color32 {
    crate::theme::alpha(c, a)
}

pub(super) fn files_panel_w(t: &Theme) -> f32 {
    if t.stage_inset {
        344.0 + 24.0
    } else {
        360.0
    }
}

/// Status note at the right of the header.
fn status(ui: &mut egui::Ui, t: &Theme, text: &str, icon: Icon) {
    let (face, fg) = match t.nav {
        NavStyle::Segmented => (t.ty.caption.weight(600), t.online_text),
        _ => (t.ty.caption, t.ink2),
    };
    let g = face.galley(ui.ctx(), text, fg, None);
    let (pad, h) = match t.nav {
        NavStyle::Underline => (0.0, 20.0),
        _ => (14.0, 34.0),
    };
    let lead = if t.nav == NavStyle::Segmented { 16.0 } else { 22.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(g.size().x + lead + 2.0 * pad, h), Sense::hover());
    let p = ui.painter();
    match t.nav {
        NavStyle::Underline => {}
        NavStyle::Pill => {
            p.rect(rect, CornerRadius::same(255), Color32::TRANSPARENT, Stroke::new(1.0, t.rule), StrokeKind::Inside);
        }
        NavStyle::Segmented => {
            p.rect_filled(rect, CornerRadius::same(255), t.online_bg);
        }
    }
    let ix = rect.left() + pad;
    if t.nav == NavStyle::Segmented {
        p.circle_filled(pos2(ix + 4.0, rect.center().y), 4.0, t.online_dot);
    } else {
        let ic = if t.nav == NavStyle::Underline { t.online_text } else { t.ink2 };
        icons::paint(p, icon, Rect::from_center_size(pos2(ix + 7.0, rect.center().y), Vec2::splat(14.0)), ic);
    }
    p.galley(pos2(ix + lead, rect.center().y - g.size().y / 2.0), g, fg);
}

/// `[sender] ── link (Transfer) ── [receiver]`, full width.
pub(super) fn transfer_route(ui: &mut egui::Ui, t: &Theme, from: sig::Avatar, to: sig::Avatar, f: f32, reduce: bool) {
    let h = 22.0;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let p = ui.painter();
    let a = Rect::from_min_size(row.min, Vec2::splat(h));
    let b = Rect::from_min_size(pos2(row.right() - h, row.top()), Vec2::splat(h));
    sig::avatar(p, a, t, &from);
    sig::avatar(p, b, t, &to);
    let lr = Rect::from_x_y_ranges((a.right() + 6.0)..=(b.left() - 6.0), row.y_range());
    let left = (from.presence != sig::Presence::Unpaired).then_some(from.color);
    let right = (to.presence != sig::Presence::Unpaired).then_some(to.color);
    sig::link(p, lr, t, &Link::new(LinkState::Transfer(f), left, right, t.raised).reduce_motion(reduce));
}

/// Busy indicator: a ring with an accent arc (static under Reduce motion).
pub(super) fn spinner(ui: &mut egui::Ui, t: &Theme, side: f32, reduce: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    let r = side * 0.38;
    let w = side * 0.11;
    p.circle_stroke(c, r, Stroke::new(w, t.rule_strong));
    let start = if reduce {
        -std::f32::consts::FRAC_PI_2
    } else {
        ui.ctx().request_repaint_after(Duration::from_millis(16));
        (ui.input(|i| i.time) as f32) * std::f32::consts::TAU / 1.1
    };
    let pts: Vec<_> = (0..=16).map(|i| {
        let a = start + std::f32::consts::FRAC_PI_2 * i as f32 / 16.0;
        c + vec2(a.cos(), a.sin()) * r
    }).collect();
    p.add(egui::Shape::line(pts, Stroke::new(w, t.accent)));
}
