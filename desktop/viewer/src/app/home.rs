//! Home: "01 — This PC" (identity, QR, code, fingerprint), Nearby, Your
//! devices and Recent transfers. Layout from `v2/a/PcHome.dc.html`.

use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, Frame, Layout, Margin, Rect, Sense, Stroke, StrokeKind, UiBuilder,
    Vec2,
};
use mydesk_core::TrustedDevice;

use super::{MyDeskApp, OFFER_TTL};

/// A phone counts as nearby this long after its last discovery probe (its
/// Home screen probes every 5 s while it is open).
const NEARBY_FOR: std::time::Duration = std::time::Duration::from_secs(15);
use crate::backend::{Cmd, NoticeKind};
use crate::config::{self, RecentTransfer};
use crate::icons::{self, Icon};
use crate::sig::{self, Avatar, Kind, Link, LinkState, Presence};
use crate::theme::{alpha, mix, QrFrame, Theme};
use crate::update::{self, Download};
use crate::widgets::{self, Btn, ChipStyle};

impl MyDeskApp {
    pub(super) fn home(&mut self, ui: &mut egui::Ui, t: &'static Theme, content: f32) {
        let gap = t.home_gap;
        if self.update_available().is_some() && !self.update.later && self.session.is_none() {
            self.update_banner(ui, t, content);
            ui.add_space(gap.min(24.0));
        }
        let left_w = (content * 0.36).clamp(320.0, if t.section_cards { 400.0 } else { 392.0 });
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.vertical(|ui| {
                ui.set_width(left_w);
                self.this_pc(ui, t, left_w);
            });
            ui.vertical(|ui| {
                let w = content - left_w - gap;
                ui.set_width(w);
                ui.spacing_mut().item_spacing.y = t.section_gap;
                section(ui, t, 2, "Nearby", |ui| {
                    widgets::secondary_caption(ui, t, "Scan the code to pair");
                }, |ui| self.nearby(ui, t));
                section(ui, t, 3, "Your devices", |ui| {
                    widgets::secondary_caption(ui, t, "Paired devices reconnect without a code");
                }, |ui| self.your_devices(ui, t));
                let dl = self.settings.effective_download_dir();
                section(ui, t, 4, "Recent transfers", |ui| {
                    if widgets::link(ui, t, "Open downloads folder").clicked() {
                        config::open_folder(&dl);
                    }
                }, |ui| self.recent_transfers(ui, t, 5));
            });
        });
    }

    /// "MyDesk build N is ready": a calm card above Home, never during a session.
    fn update_banner(&mut self, ui: &mut egui::Ui, t: &'static Theme, content: f32) {
        let Some(r) = self.update_available().cloned() else { return };
        let installed = self.update.installed && cfg!(windows) && r.setup.is_some();
        let (lines, more) = update::whats_new(&r.notes, 6);
        let mut act = None;
        t.card_frame().inner_margin(Margin::symmetric(22, 18)).show(ui, |ui| {
            ui.set_width(content - 46.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                let (r_icon, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                let p = ui.painter();
                p.circle_filled(r_icon.center(), 20.0, t.accent_tint);
                icons::paint(p, Icon::Download, Rect::from_center_size(r_icon.center(), Vec2::splat(18.0)), t.accent_ink);
                let buttons_w = 230.0;
                let text_w = (ui.available_width() - buttons_w - 16.0).max(200.0);
                ui.allocate_ui_with_layout(vec2(text_w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.add_space(1.0);
                    ui.label(t.ty.item.rich(&format!("MyDesk build {} is ready", r.build), t.ink));
                    match &self.update.download {
                        Download::Running { done, total } => {
                            let f = if *total > 0 { (*done as f32 / *total as f32).clamp(0.0, 1.0) } else { 0.0 };
                            ui.add_space(4.0);
                            progress_bar(ui, t, text_w.min(420.0), f);
                            let of = if *total > 0 { format!(" of {}", widgets::human_bytes(*total)) } else { String::new() };
                            ui.label(t.ty.caption.rich(&format!("Downloading {}{of}\u{2026}", widgets::human_bytes(*done)), t.ink2));
                        }
                        Download::Ready(_) => {
                            ui.label(t.ty.caption.rich("Starting the installer. MyDesk closes and opens again by itself.", t.ink2));
                        }
                        Download::Failed(e) => {
                            ui.label(t.ty.caption.rich(e, t.caution_text));
                        }
                        Download::Idle => {
                            let how = if installed {
                                "Update installs it in a few seconds and opens MyDesk again. Paired devices and settings stay."
                            } else {
                                "This copy isn't installed, so Download opens the release page. Get MyDesk-Setup.exe there to update by yourself next time."
                            };
                            ui.label(t.ty.caption.rich(how, t.ink2));
                        }
                    }
                    if !lines.is_empty() {
                        ui.add_space(2.0);
                        let label = if self.update.expanded { "Hide what's new" } else { "What's new" };
                        if widgets::link(ui, t, label).clicked() {
                            self.update.expanded = !self.update.expanded;
                        }
                        if self.update.expanded {
                            Frame::NONE.inner_margin(Margin { left: 2, right: 0, top: 2, bottom: 0 }).show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                for l in &lines {
                                    ui.label(t.ty.small.rich(l, t.ink2));
                                }
                                if more {
                                    ui.label(t.ty.small.rich("\u{2026}", t.ink3));
                                }
                            });
                        }
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    match &self.update.download {
                        Download::Running { .. } | Download::Ready(_) => {}
                        Download::Failed(_) => {
                            if Btn::new(widgets::Kind::Ghost, "Later").show(ui, t).clicked() {
                                act = Some(false);
                            }
                            if Btn::new(widgets::Kind::Primary, "Try again").icon(Icon::Refresh).show(ui, t).clicked() {
                                act = Some(true);
                            }
                        }
                        Download::Idle => {
                            if Btn::new(widgets::Kind::Ghost, "Later").show(ui, t).clicked() {
                                act = Some(false);
                            }
                            let label = if installed { "Update" } else { "Download" };
                            if Btn::new(widgets::Kind::Primary, label).icon(Icon::Download).show(ui, t).clicked() {
                                act = Some(true);
                            }
                        }
                    }
                });
            });
        });
        match act {
            Some(true) => self.start_update(),
            Some(false) => self.update.later = true,
            None => {}
        }
    }

    fn this_pc(&mut self, ui: &mut egui::Ui, t: &'static Theme, w: f32) {
        let band = t.identity_band;
        let pad: i8 = if t.section_cards { 22 } else { 24 };
        let frame = t.card_frame().inner_margin(if band { Margin::ZERO } else { Margin::same(pad) });
        let frame = if band { frame.corner_radius(CornerRadius::same(28)) } else { frame };
        frame.show(ui, |ui| {
            ui.set_width(w - if band { 2.0 } else { 2.0 * pad as f32 + 2.0 });
            ui.spacing_mut().item_spacing.y = if t.section_cards { 16.0 } else { 20.0 };
            if band {
                self.identity_band(ui, t);
                Frame::NONE.inner_margin(Margin { left: 24, right: 24, top: 6, bottom: 24 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 16.0;
                    self.this_pc_body(ui, t);
                });
            } else {
                widgets::section_label(ui, t, 1, "This PC");
                self.identity_row(ui, t);
                self.this_pc_body(ui, t);
            }
        });
    }

    fn rename_control(&mut self, ui: &mut egui::Ui, t: &'static Theme, kind: widgets::Kind) {
        let icon = if self.renaming { Icon::Check } else { Icon::Pencil };
        let tip = if self.renaming { "Save name" } else { "Rename this PC" };
        if Btn::new(kind, "").icon(icon).show(ui, t).on_hover_text(tip).clicked() {
            if self.renaming {
                self.rename();
            } else {
                self.name_edit = self.settings.device_name.clone();
            }
            self.renaming = !self.renaming;
        }
    }

    fn name_or_editor(&mut self, ui: &mut egui::Ui, t: &'static Theme, color: Color32) {
        if self.renaming {
            let r = widgets::text_field(ui, t, &mut self.name_edit, ui.available_width());
            if r.lost_focus() {
                self.renaming = false;
                self.rename();
            } else if !r.has_focus() {
                r.request_focus();
            }
        } else {
            ui.add(egui::Label::new(t.ty.title.rich(&self.settings.device_name, color)).truncate());
        }
    }

    /// Avatar, name, "Visible on this Wi-Fi", rename.
    fn identity_row(&mut self, ui: &mut egui::Ui, t: &'static Theme) {
        let av = if t.section_cards { 48.0 } else { 52.0 };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            sig::avatar_ui(ui, t, av, &self.me());
            let btn = t.shape.button_h;
            ui.allocate_ui_with_layout(vec2(ui.available_width() - btn - 14.0, av), Layout::top_down(Align::Min), |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(((av - 52.0) / 2.0).max(0.0));
                self.name_or_editor(ui, t, t.ink);
                let sub = if self.startup_error.is_some() { "Not visible: networking failed" } else { "Visible on this network" };
                ui.label(t.ty.caption.rich(sub, t.ink2));
            });
            self.rename_control(ui, t, widgets::Kind::Secondary);
        });
    }

    /// Warm Tactile: the card opens with a band in this PC's colour.
    fn identity_band(&mut self, ui: &mut egui::Ui, t: &'static Theme) {
        let s = *t.slot(self.my_color);
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(w, 96.0), Sense::hover());
        let cr = CornerRadius { nw: 28, ne: 28, sw: 0, se: 0 };
        ui.painter().rect_filled(rect, cr, s.hue);
        let tile = Rect::from_min_size(rect.min + vec2(22.0, 20.0), Vec2::splat(56.0));
        ui.painter().rect_filled(tile, CornerRadius::same(18), s.lip);
        sig::glyph(ui.painter(), s.glyph, tile.center(), 32.0, Color32::WHITE);
        let inner = Rect::from_min_max(pos2(tile.right() + 14.0, rect.top() + 18.0), pos2(rect.right() - 20.0, rect.bottom() - 18.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
        child.spacing_mut().item_spacing.x = 10.0;
        let btn = 40.0;
        child.allocate_ui_with_layout(vec2(inner.width() - btn - 10.0, inner.height()), Layout::top_down(Align::Min), |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(4.0);
            ui.label(t.ty.label.rich(&format!("This PC · {}", s.name), s.tint));
            self.name_or_editor(ui, t, Color32::WHITE);
        });
        let kind = widgets::Kind::Custom { fill: s.lip, text: Color32::WHITE, border: Color32::TRANSPARENT, lip: Color32::TRANSPARENT };
        self.rename_control(&mut child, t, kind);
    }

    fn this_pc_body(&mut self, ui: &mut egui::Ui, t: &'static Theme) {
        // QR.
        ui.vertical_centered(|ui| self.qr_block(ui, t));

        // Scan prompt and countdown.
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(t.ty.row.sized(15.0).rich("Scan with MyDesk on your phone", t.ink));
            match (&self.startup_error, self.offer_born) {
                (Some(_), _) => {
                    ui.label(t.ty.caption.rich("Pairing is unavailable", t.stop_text));
                }
                (None, Some(born)) => {
                    let left = OFFER_TTL.saturating_sub(born.elapsed());
                    let secs = left.as_secs();
                    // Repaint once a second, on the second.
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis((left.as_millis() % 1000) as u64 + 5));
                    let mut job = egui::text::LayoutJob::default();
                    job.append("Code refreshes in ", 0.0, t.ty.caption.format(t.ink2));
                    job.append(&format!("{}:{:02}", secs / 60, secs % 60), 0.0, t.ty.mono.format(t.ink2));
                    job.append(" · works once", 0.0, t.ty.caption.format(t.ink2));
                    ui.label(job);
                    // 2 px TTL bar.
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width() - 48.0, 2.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(1), t.rule);
                    let f = left.as_secs_f32() / OFFER_TTL.as_secs_f32();
                    let mut fill = r;
                    fill.set_width(r.width() * f.clamp(0.0, 1.0));
                    ui.painter().rect_filled(fill, CornerRadius::same(1), t.accent);
                }
                (None, None) => {
                    ui.label(t.ty.caption.rich("Preparing a code…", t.ink2));
                }
            }
        });

        // Code and fingerprint.
        let fp = if self.fingerprint.is_empty() { "—".to_string() } else { self.fingerprint.clone() };
        let rows = |ui: &mut egui::Ui, boxed: bool| {
            let row = |ui: &mut egui::Ui, label: &str, right: &mut dyn FnMut(&mut egui::Ui)| {
                ui.horizontal(|ui| {
                    ui.set_min_height(if boxed { 26.0 } else { 30.0 });
                    ui.label(t.ty.caption.rich(label, t.ink2));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| right(ui));
                });
            };
            row(ui, "Or type this code", &mut |ui| {
                widgets::chip(ui, t, "Coming soon", ChipStyle::Neutral)
                    .on_hover_text("Typed pairing codes arrive with the next protocol update. Scan the QR for now.");
            });
            if !boxed {
                widgets::rule(ui, t);
            }
            row(ui, "Fingerprint", &mut |ui| {
                ui.label(t.ty.mono.rich(&fp, t.ink)).on_hover_text("Check it matches the one shown on your phone");
            });
        };
        if t.section_cards {
            let frame = Frame::new()
                .fill(if t.shape.lip > 0.0 { t.bg } else { t.sunk })
                .stroke(Stroke::new(if t.shape.lip > 0.0 { 0.0 } else { 1.0 }, t.rule))
                .corner_radius(CornerRadius::same(if t.shape.lip > 0.0 { 18 } else { 14 }))
                .inner_margin(Margin::symmetric(16, 14));
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                rows(ui, true);
                if sig::fingerprint_mark(ui, t, &self.fingerprint, self.my_color) > 0.0 {
                    ui.label(t.ty.small.rich("Your phone draws the other half. They lock only if this code matches.", t.ink2));
                }
            });
        } else {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                widgets::rule(ui, t);
                rows(ui, false);
                widgets::rule(ui, t);
            });
        }

        if let Some(err) = &self.startup_error {
            ui.label(t.ty.row.rich("MyDesk couldn't start networking", t.stop_text));
            ui.label(t.ty.small.rich(err, t.ink2));
        }
        let w = ui.available_width();
        if Btn::new(widgets::Kind::Secondary, "New code").icon(Icon::Refresh).large().width(w).show(ui, t).clicked() {
            self.backend.send(Cmd::NewCode);
        }
    }

    fn qr_block(&self, ui: &mut egui::Ui, t: &Theme) {
        let qr_target = 200.0;
        let (n, modules) = match &self.qr {
            Some((_, m)) => (m.n as f32, Some(m)),
            None => (25.0, None),
        };
        let module = (qr_target / n).floor().max(2.0);
        let side = n * module;
        let (outer, inner_pad) = match t.qr {
            QrFrame::CropMarks => (side + 36.0, 18.0),
            QrFrame::Tile => (side + 32.0, 16.0),
            QrFrame::Seat => (side + 32.0 + 28.0, 30.0),
        };
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(outer), Sense::hover());
        let rect = Rect::from_min_size(rect.min.round(), rect.size());
        let p = ui.painter();
        match t.qr {
            QrFrame::CropMarks => {
                let s = Stroke::new(2.0, t.accent);
                let l = 20.0;
                let r = rect.shrink(1.0);
                for (c, dx, dy) in [(r.left_top(), 1.0, 1.0), (r.right_top(), -1.0, 1.0), (r.right_bottom(), -1.0, -1.0), (r.left_bottom(), 1.0, -1.0)] {
                    p.add(egui::Shape::line(vec![c + vec2(0.0, dy * l), c, c + vec2(dx * l, 0.0)], s));
                }
            }
            QrFrame::Tile => {
                p.rect_filled(rect, CornerRadius::same(16), Color32::WHITE);
            }
            QrFrame::Seat => {
                widgets::dashed_rounded_rect(p, rect.shrink(1.0), 26.0, Stroke::new(2.0, t.control_line), 6.0, 5.0);
                let tile = rect.shrink(14.0);
                p.rect_filled(tile.translate(vec2(0.0, 3.0)), CornerRadius::same(16), t.rule);
                p.rect_filled(tile, CornerRadius::same(16), Color32::WHITE);
            }
        }
        let origin = (rect.min + Vec2::splat(inner_pad)).round();
        let ink = if t.dark { Color32::from_rgb(0x0B, 0x0D, 0x12) } else { t.ink };
        match (modules, &self.startup_error) {
            (_, Some(_)) => {
                icons::paint(p, Icon::Close, Rect::from_center_size(rect.center(), Vec2::splat(28.0)), t.stop_text);
            }
            (Some(m), None) => {
                if t.shape.lip > 0.0 {
                    // Soft modules (2 px corners), one by one.
                    let cr = CornerRadius::same((module * 0.22).floor().max(1.0) as u8);
                    for y in 0..m.n {
                        for x in 0..m.n {
                            if m.is_dark(x, y) {
                                let r = Rect::from_min_size(origin + vec2(x as f32, y as f32) * module, Vec2::splat(module));
                                p.rect_filled(r, cr, ink);
                            }
                        }
                    }
                } else {
                    for (y, x, len) in m.runs() {
                        let r = Rect::from_min_size(origin + vec2(x as f32, y as f32) * module, vec2(len as f32 * module, module));
                        p.rect_filled(r, CornerRadius::ZERO, ink);
                    }
                }
            }
            (None, None) => {
                let g = t.ty.caption.galley(ui.ctx(), "Preparing…", t.ink3, None);
                p.galley(rect.center() - g.size() / 2.0, g, t.ink3);
            }
        }
        if !self.addrs.is_empty() {
            let list: Vec<String> = self.addrs.iter().map(|a| a.to_string()).collect();
            resp.on_hover_text(format!("Reachable at {}", list.join(", ")));
        }
    }

    /// No discovery yet (docs/requests/desktop.md #4): the row shows the
    /// Searching link between an unpaired placeholder and this PC.
    fn nearby(&mut self, ui: &mut egui::Ui, t: &'static Theme) {
        let boxed = !t.section_cards;
        let frame = if boxed {
            Frame::new().fill(t.surface).stroke(Stroke::new(1.0, t.rule)).corner_radius(CornerRadius::same(t.shape.row_r)).inner_margin(Margin::symmetric(16, 14))
        } else {
            Frame::NONE
        };
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let h = 44.0;
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            let p = ui.painter();
            let av = Rect::from_min_size(row.min, Vec2::splat(h));
            sig::avatar(p, av, t, &Avatar::new(Kind::Phone, 0, Presence::Unpaired));
            let text_x = av.right() + 14.0;
            let max_w = (row.width() * 0.5).min(300.0);
            let g1 = t.ty.row.sized(15.0).galley_trunc(ui.ctx(), "Your phone", t.ink, max_w);
            let g2 = t.ty.caption.galley_trunc(ui.ctx(), "Open MyDesk on it and scan the code", t.ink2, max_w);
            let text_w = g1.size().x.max(g2.size().x);
            let y = row.center().y - (g1.size().y + g2.size().y + 2.0) / 2.0;
            let h1 = g1.size().y;
            p.galley(pos2(text_x, y), g1, t.ink);
            p.galley(pos2(text_x, y + h1 + 2.0), g2, t.ink2);
            let me = Rect::from_min_size(pos2(row.right() - 28.0, row.center().y - 14.0), Vec2::splat(28.0));
            sig::avatar(p, me, t, &self.me());
            let lx0 = text_x + text_w + 14.0;
            let lx1 = me.left() - 12.0;
            if lx1 - lx0 > 30.0 {
                let lr = Rect::from_x_y_ranges(lx0..=lx1, (row.center().y - 6.0)..=(row.center().y + 6.0));
                sig::link(p, lr, t, &Link::new(LinkState::Searching, None, Some(self.my_color), t.surface));
            }
        });
    }

    fn your_devices(&mut self, ui: &mut egui::Ui, t: &'static Theme) {
        let mut devices: Vec<TrustedDevice> = self.trusted();
        devices.sort_by_key(|d| std::cmp::Reverse(d.last_seen_unix.unwrap_or(d.added_unix)));
        let gap = 16.0;
        let w = ui.available_width();
        let min = if t.device_blocks { 220.0 } else { 260.0 };
        let cols = (((w + gap) / (min + gap)).floor() as usize).max(1);
        let tile_w = (w - gap * (cols - 1) as f32) / cols as f32;
        let count = devices.len().max(1);
        let connected = self.connected_id();
        let busy = self.session.is_some() || self.pairing.is_some();
        let now = config::now_unix();
        let rows = count.div_ceil(cols);
        for row in 0..rows {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for col in 0..cols {
                    let idx = row * cols + col;
                    if idx >= count {
                        break;
                    }
                    ui.vertical(|ui| {
                        ui.set_width(tile_w);
                        match devices.get(idx) {
                            Some(d) => self.device_card(ui, t, d, connected == Some(d.id), idx == 0, now, busy, tile_w),
                            None => {
                                if add_tile(ui, t, tile_w).clicked() {
                                    self.backend.send(Cmd::NewCode);
                                    self.toast(NoticeKind::Info, "New pairing code", "Scan it with MyDesk on your phone to add it.");
                                }
                            }
                        }
                    });
                }
            });
            if row + 1 < rows {
                ui.add_space(gap - ui.spacing().item_spacing.y);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn device_card(&mut self, ui: &mut egui::Ui, t: &'static Theme, d: &TrustedDevice, online: bool, first: bool, now: u64, busy: bool, w: f32) {
        let s = *t.slot(d.color);
        let block = t.device_blocks;
        let nearby = !online && self.nearby.get(&d.id).is_some_and(|at| at.elapsed() < NEARBY_FOR);
        if nearby {
            // Repaint once it expires, so the chip goes back to Away by itself.
            ui.ctx().request_repaint_after(NEARBY_FOR);
        }
        let (fill, border, lip, ink, sub_ink) = if block && online {
            (s.hue, Color32::TRANSPARENT, s.lip, Color32::WHITE, s.tint)
        } else if block {
            let dark = mix(s.lip, Color32::BLACK, 0.3);
            (s.tint, Color32::TRANSPARENT, mix(s.tint, s.hue, 0.15), dark, s.ink)
        } else {
            (if t.section_cards { t.raised } else { t.surface }, t.rule, Color32::TRANSPARENT, t.ink, t.ink2)
        };
        let shadow = if lip != Color32::TRANSPARENT {
            egui::Shadow { offset: [0, 4], blur: 0, spread: 0, color: lip }
        } else {
            egui::Shadow::NONE
        };
        let r = if block { 24 } else if t.section_cards { t.shape.row_r } else { t.shape.card_r };
        Frame::new()
            .fill(fill)
            .stroke(Stroke::new(if border == Color32::TRANSPARENT { 0.0 } else { 1.0 }, border))
            .corner_radius(CornerRadius::same(r))
            .shadow(shadow)
            .inner_margin(Margin::same(18))
            .show(ui, |ui| {
                ui.set_width(w - 36.0 - if block { 0.0 } else { 2.0 });
                ui.spacing_mut().item_spacing.y = 14.0;
                ui.horizontal(|ui| {
                    let presence = if online { Presence::Online } else { Presence::Offline };
                    let kind = Kind::of_opt(d.platform);
                    if block {
                        // Glyph tile in the lip colour (online) or the block colour (offline).
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
                        ui.painter().rect_filled(rect, CornerRadius::same(16), if online { s.lip } else { s.hue });
                        sig::glyph(ui.painter(), s.glyph, rect.center(), 26.0, Color32::WHITE);
                    } else {
                        sig::avatar_ui(ui, t, 48.0, &Avatar::new(kind, d.color, presence));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if online {
                            if block {
                                widgets::chip_colored(ui, t, "Online", s.lip, Color32::WHITE, Color32::TRANSPARENT, Some(Color32::from_rgb(0x8F, 0xE3, 0xB8)));
                            } else {
                                widgets::chip(ui, t, "Online", ChipStyle::Online);
                            }
                        } else if nearby && block {
                            widgets::chip_colored(ui, t, "Nearby", t.surface, s.ink, Color32::TRANSPARENT, Some(t.online_dot));
                        } else if nearby {
                            widgets::chip_colored(ui, t, "Nearby", Color32::TRANSPARENT, t.ink2, t.rule, Some(t.online_dot));
                        } else if block {
                            widgets::chip_colored(ui, t, "Away", t.surface, s.ink, Color32::TRANSPARENT, None);
                        } else {
                            widgets::chip(ui, t, "Away", ChipStyle::Neutral);
                        }
                    });
                });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(egui::Label::new(t.ty.item.rich(&d.name, ink)).truncate());
                    // Phones never listen for connections (they always dial the PC),
                    // so for them the PC can only explain what to do.
                    let is_phone = matches!(d.platform, Some(mydesk_core::proto::Platform::Android | mydesk_core::proto::Platform::Ios));
                    let sub = if online {
                        "In a session now · full control".to_string()
                    } else if is_phone && nearby {
                        "On this network \u{b7} tap Connect on the phone".to_string()
                    } else if is_phone {
                        "Open MyDesk on the phone and tap Connect".to_string()
                    } else {
                        match d.last_seen_unix {
                            Some(ts) => format!("Last seen {}", widgets::ago(ts, now)),
                            None => "Paired · not connected yet".into(),
                        }
                    };
                    ui.add(egui::Label::new(t.ty.caption.rich(&sub, sub_ink)).truncate());
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let more_w = t.shape.button_h;
                    let bw = ui.available_width() - more_w - 8.0;
                    // The most recently seen device gets the primary Connect.
                    let recent = online || (first && d.last_seen_unix.is_some_and(|ts| now.saturating_sub(ts) < 600));
                    let connect = if block {
                        let edge = if online { Color32::TRANSPARENT } else { mix(s.tint, s.hue, 0.3) };
                        widgets::Kind::Custom { fill: t.surface, text: if online { s.hue } else { ink }, border: edge, lip: if online { s.lip } else { edge } }
                    } else if recent {
                        widgets::Kind::Primary
                    } else {
                        widgets::Kind::Secondary
                    };
                    let is_phone = matches!(d.platform, Some(mydesk_core::proto::Platform::Android | mydesk_core::proto::Platform::Ios));
                    let label = if online {
                        "Connected"
                    } else if is_phone {
                        "Connect from the phone"
                    } else {
                        "Connect"
                    };
                    if Btn::new(connect, label).width(bw).enabled(!busy && !(is_phone && !online)).show(ui, t).clicked() {
                        self.backend.send(Cmd::Connect(d.id));
                    }
                    let more_kind = if block {
                        let edge = if online { s.tint } else { mix(s.tint, s.hue, 0.3) };
                        widgets::Kind::Custom { fill: if online { Color32::TRANSPARENT } else { t.surface }, text: if online { Color32::WHITE } else { ink }, border: edge, lip: Color32::TRANSPARENT }
                    } else {
                        widgets::Kind::Secondary
                    };
                    let more = Btn::new(more_kind, "").icon(Icon::More).show(ui, t).on_hover_text(format!("More options for {}", d.name));
                    egui::Popup::menu(&more).show(|ui| {
                        ui.set_min_width(220.0);
                        ui.label(t.ty.small.rich(&format!("{} · {}", d.name, d.id.fingerprint()), t.ink2));
                        ui.label(t.ty.small.rich(&format!("Colour: {}", s.name), t.ink2));
                        if ui.button(t.ty.ui.sized(13.0).rich("Forget this device", t.stop_text)).clicked() {
                            self.backend.send(Cmd::Forget(d.id));
                        }
                    });
                });
            });
    }

    pub(super) fn recent_transfers(&mut self, ui: &mut egui::Ui, t: &'static Theme, limit: usize) {
        if self.settings.recent.is_empty() {
            ui.add_space(6.0);
            ui.label(t.ty.caption.rich("Files you send or receive appear here.", t.ink2));
            return;
        }
        let now = config::now_unix();
        let trusted = self.trusted();
        let rows: Vec<RecentTransfer> = self.settings.recent.iter().take(limit).cloned().collect();
        let me = self.me();
        let n = rows.len();
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, r) in rows.into_iter().enumerate() {
            let peer = self.recent_peer_avatar(&r, &trusted);
            let (from, to) = if r.incoming { (peer, me) } else { (me, peer) };
            let h = 48.0;
            let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
            let p = ui.painter();
            if resp.hovered() && r.path.is_some() {
                p.rect_filled(row.expand2(vec2(6.0, -2.0)), CornerRadius::same(8), alpha(t.sunk, 0.7));
            }
            // Route: sender ─▶ receiver, 96 px.
            let route = Rect::from_min_size(pos2(row.left(), row.center().y - 12.0), vec2(96.0, 24.0));
            let a = Rect::from_min_size(route.min, Vec2::splat(24.0));
            let b = Rect::from_min_size(pos2(route.right() - 24.0, route.top()), Vec2::splat(24.0));
            sig::avatar(p, a, t, &from);
            sig::avatar(p, b, t, &to);
            let left = (from.presence != Presence::Unpaired).then_some(from.color);
            let right = (to.presence != Presence::Unpaired).then_some(to.color);
            let lr = Rect::from_x_y_ranges((a.right() + 1.0)..=(b.left() - 3.0), (route.center().y - 5.0)..=(route.center().y + 5.0));
            // A cancelled one never arrived: a still grey line instead of the full route.
            let state = if r.cancelled { LinkState::Idle } else { LinkState::Transfer(1.0) };
            sig::link(p, lr, t, &Link::new(state, left, right, t.surface).reduce_motion(r.cancelled || self.settings.reduce_motion));
            // When, right aligned.
            let when = t.ty.mono_small.galley(ui.ctx(), &widgets::ago(r.unix, now), t.ink3, None);
            let when_r = Align2::RIGHT_CENTER.anchor_size(pos2(row.right(), row.center().y), when.size());
            p.galley(when_r.min, when, t.ink3);
            let dir = if r.incoming { "From" } else { "To" };
            let (meta, meta_color) = if r.cancelled {
                (format!("{dir} {} · Cancelled", r.peer), t.ink3)
            } else {
                (format!("{dir} {} · {}", r.peer, widgets::human_bytes(r.bytes)), t.ink2)
            };
            let meta = t.ty.caption.galley(ui.ctx(), &meta, meta_color, None);
            let meta_r = Align2::RIGHT_CENTER.anchor_size(pos2(when_r.left() - 16.0 - (76.0 - when_r.width()).max(0.0), row.center().y), meta.size());
            p.galley(meta_r.min, meta, meta_color);
            let name_x = route.right() + 16.0;
            let name_color = if r.cancelled { t.ink2 } else { t.ink };
            let name = t.ty.row.galley_trunc(ui.ctx(), &r.name, name_color, (meta_r.left() - 16.0 - name_x).max(40.0));
            p.galley(pos2(name_x, row.center().y - name.size().y / 2.0), name, name_color);
            if i + 1 < n || !t.section_cards {
                p.hline(row.x_range(), row.bottom() - 0.5, Stroke::new(1.0, t.rule));
            }
            if let Some(path) = &r.path {
                let resp = resp.on_hover_text("Show in folder").on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    config::open_folder(path.parent().unwrap_or(path));
                }
            }
        }
    }
}

/// A Home section: label row (`02 — Nearby` + aside), then the body; wrapped
/// in a card where the theme does that.
pub(super) fn section(
    ui: &mut egui::Ui,
    t: &Theme,
    n: usize,
    title: &str,
    aside: impl FnOnce(&mut egui::Ui),
    body: impl FnOnce(&mut egui::Ui),
) {
    let inner = |ui: &mut egui::Ui| {
        ui.set_width(ui.available_width());
        let resp = widgets::section_label(ui, t, n, title);
        let row = Rect::from_x_y_ranges(ui.max_rect().x_range(), resp.rect.y_range().expand(4.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(row).layout(Layout::right_to_left(Align::Center)));
        aside(&mut child);
        ui.add_space(4.0);
        body(ui);
    };
    if t.section_cards {
        t.card_frame().inner_margin(Margin { left: 22, right: 22, top: 20, bottom: 18 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            inner(ui)
        });
    } else {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            inner(ui)
        });
    }
}

fn add_tile(ui: &mut egui::Ui, t: &Theme, w: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 168.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = resp.hovered();
    let p = ui.painter();
    let r = rect.shrink(1.0);
    let radius = t.shape.card_r as f32;
    if hovered {
        p.rect_filled(r, CornerRadius::same(t.shape.card_r), t.accent_tint);
    }
    widgets::dashed_rounded_rect(p, r, radius, Stroke::new(if t.shape.lip > 0.0 { 2.0 } else { 1.5 }, if hovered { t.accent } else { t.control_line }), 6.0, 5.0);
    let tile = Rect::from_center_size(rect.center() - vec2(0.0, 26.0), Vec2::splat(44.0));
    p.rect_filled(tile, CornerRadius::same(14), t.sunk);
    icons::paint(p, Icon::Plus, tile.shrink(12.0), t.ink);
    let g = t.ty.ui.sized(15.0).galley(ui.ctx(), "Add a device", t.ink, None);
    let gr = Align2::CENTER_TOP.anchor_size(pos2(rect.center().x, tile.bottom() + 10.0), g.size());
    p.galley(gr.min, g, t.ink);
    let g = t.ty.caption.galley(ui.ctx(), "Scan the code · it gets its own colour", t.ink2, None);
    let gr2 = Align2::CENTER_TOP.anchor_size(pos2(rect.center().x, gr.bottom() + 4.0), g.size());
    p.galley(gr2.min, g, t.ink2);
    let _ = StrokeKind::Inside;
    resp
}

/// A thin determinate bar (update download).
pub(super) fn progress_bar(ui: &mut egui::Ui, t: &Theme, w: f32, f: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(w, 6.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(3), t.sunk);
    if f > 0.0 {
        let fill = Rect::from_min_size(rect.min, vec2((w * f).max(6.0), rect.height()));
        p.rect_filled(fill, CornerRadius::same(3), t.accent);
    }
}
