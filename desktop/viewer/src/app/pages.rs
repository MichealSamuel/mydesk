//! Page frame (header + scrolling body) and the Transfers and Settings pages.

use std::path::PathBuf;

use eframe::egui::{self, pos2, vec2, Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Vec2};

use super::{MyDeskApp, Page};
use crate::backend::{Cmd, NoticeKind};
use crate::config::{self, ThemePref};
use crate::icons::{self, Icon};
use crate::sig::{self, Avatar, Kind, Link, LinkState, Presence};
use crate::theme::{Theme, ThemeId, NIGHT_STUDIO, PRECISION_LIGHT};
use crate::update::{self, Download};
use crate::widgets::{self, Btn};

impl MyDeskApp {
    pub(super) fn page_body(&mut self, ui: &mut egui::Ui, t: &'static Theme) {
        egui::CentralPanel::default().frame(Frame::NONE.fill(t.bg)).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let avail = ui.available_width();
                let pad = t.home_pad;
                let side_pad = pad.left as f32;
                let content = (avail - 2.0 * side_pad).min(1240.0 - 2.0 * side_pad);
                let side = ((avail - content) / 2.0).max(0.0);
                ui.add_space(pad.top as f32);
                ui.horizontal_top(|ui| {
                    ui.add_space(side - ui.spacing().item_spacing.x);
                    ui.vertical(|ui| {
                        ui.set_width(content);
                        match self.page {
                            Page::Home => self.home(ui, t, content),
                            Page::Transfers => self.transfers_page(ui, t, content),
                            Page::Settings => self.settings_page(ui, t, content),
                        }
                    });
                });
                ui.add_space(pad.bottom as f32);
            });
        });
    }

    fn page_title(ui: &mut egui::Ui, t: &Theme, title: &str, sub: &str) {
        ui.label(t.ty.title.rich(title, t.ink));
        ui.add_space(2.0);
        ui.label(t.ty.body.rich(sub, t.ink2));
        ui.add_space(20.0);
    }

    fn transfers_page(&mut self, ui: &mut egui::Ui, t: &'static Theme, content: f32) {
        let w = content.min(880.0);
        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(w);
            Self::page_title(ui, t, "Transfers", "Everything sent or received on this PC, newest first.");
            let dl = self.settings.effective_download_dir();
            // Transfers of the live session that haven't finished yet.
            let running = self.transfers.iter().any(super::Transfer::running);
            if let (true, Some(sv)) = (running, &self.session) {
                let (peer, peer_av, me) = (sv.peer.name.clone(), Self::peer_avatar(&sv.peer, Presence::Online), self.me());
                let reduce = self.settings.reduce_motion;
                let transfers = &self.transfers;
                let mut action = None;
                super::home::section(ui, t, 1, "In progress", |_| {}, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    for tr in transfers.iter().rev().filter(|tr| tr.running()) {
                        action = super::session_ui::transfer_row(ui, t, tr, &peer, peer_av, me, reduce).or(action);
                    }
                });
                if let Some((xfer, a)) = action {
                    self.backend.send(Cmd::FileControl(xfer, a));
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                ui.add_space(16.0);
            }
            super::home::section(ui, t, if running && self.session.is_some() { 2 } else { 1 }, "All transfers", |ui| {
                if widgets::link(ui, t, "Open downloads folder").clicked() {
                    config::open_folder(&dl);
                }
            }, |ui| self.recent_transfers(ui, t, config::RECENT_MAX));
        });
    }

    fn settings_page(&mut self, ui: &mut egui::Ui, t: &'static Theme, content: f32) {
        let w = content.min(760.0);
        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(w);
            ui.spacing_mut().item_spacing.y = 8.0;
            Self::page_title(ui, t, "Settings", "This PC's name, colour, look and updates. Stored on this PC only.");
            t.card_frame().inner_margin(Margin::same(28)).show(ui, |ui| {
                ui.set_width(w - 58.0);
                let inner = ui.available_width();
                ui.spacing_mut().item_spacing.y = 10.0;

                widgets::section_label(ui, t, 1, "Device name");
                let r = widgets::text_field(ui, t, &mut self.name_edit, inner.min(420.0));
                if r.lost_focus() {
                    self.rename();
                }
                widgets::secondary_caption(ui, t, "Shown on your phone when pairing and connecting.");
                ui.add_space(18.0);
                widgets::rule(ui, t);
                ui.add_space(18.0);

                widgets::section_label(ui, t, 2, "This device's colour");
                self.colour_picker(ui, t);
                widgets::secondary_caption(
                    ui,
                    t,
                    "Every paired device shows this PC in this colour, in every theme. Phones that connect see a change after MyDesk restarts.",
                );
                ui.add_space(18.0);
                widgets::rule(ui, t);
                ui.add_space(18.0);

                widgets::section_label(ui, t, 3, "Appearance");
                self.theme_picker(ui, t, inner);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let mut rm = self.settings.reduce_motion;
                    if widgets::switch(ui, t, &mut rm).changed() {
                        self.settings.reduce_motion = rm;
                        self.save_settings();
                    }
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(t.ty.row.rich("Reduce motion", t.ink));
                        ui.label(t.ty.caption.rich("Pulses, packets and beads become static marks. Progress still fills.", t.ink2));
                    });
                });
                ui.add_space(18.0);
                widgets::rule(ui, t);
                ui.add_space(18.0);

                widgets::section_label(ui, t, 4, "Download folder");
                ui.horizontal(|ui| {
                    let r = widgets::text_field(ui, t, &mut self.dl_edit, (inner - 200.0).max(200.0));
                    if r.lost_focus() && !self.dl_edit.trim().is_empty() {
                        let dir = PathBuf::from(self.dl_edit.trim());
                        self.settings.download_dir = Some(dir.clone());
                        self.save_settings();
                        self.backend.send(Cmd::SetDownloadDir(dir));
                    }
                    if Btn::new(widgets::Kind::Secondary, "Open").icon(Icon::Folder).show(ui, t).clicked() {
                        config::open_folder(&self.settings.effective_download_dir());
                    }
                    if Btn::new(widgets::Kind::Ghost, "Reset").show(ui, t).clicked() {
                        self.settings.download_dir = None;
                        let d = self.settings.effective_download_dir();
                        self.dl_edit = d.display().to_string();
                        self.save_settings();
                        self.backend.send(Cmd::SetDownloadDir(d));
                    }
                });
                widgets::secondary_caption(ui, t, "Files from your phone are saved here.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let mut on = self.settings.auto_accept_files;
                    if widgets::switch(ui, t, &mut on).changed() {
                        self.settings.auto_accept_files = on;
                        self.save_settings();
                        self.backend.send(Cmd::SetAutoAccept(on));
                    }
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(t.ty.row.rich("Automatically accept files from your devices", t.ink));
                        ui.label(t.ty.caption.rich(
                            "Files from paired devices go straight to the download folder. Turn off to approve each file.",
                            t.ink2,
                        ));
                    });
                });
                ui.add_space(18.0);
                widgets::rule(ui, t);
                ui.add_space(18.0);

                widgets::section_label(ui, t, 5, "Updates");
                self.updates_settings(ui, t, inner);
                ui.add_space(18.0);
                widgets::rule(ui, t);
                ui.add_space(18.0);

                widgets::section_label(ui, t, 6, "Logs");
                self.logs_settings(ui, t);
                ui.add_space(18.0);
                widgets::rule(ui, t);
                ui.add_space(12.0);
                ui.label(t.ty.mono_small.rich(&format!("Fingerprint {}  ·  UDP port {}", self.fingerprint, self.port), t.ink3));
                ui.label(t.ty.small.rich(&format!("Identity, paired devices and settings live in {}", self.paths.dir.display()), t.ink3));
            });
        });
    }

    /// Build number, Check for updates, the available build, Start with Windows.
    fn updates_settings(&mut self, ui: &mut egui::Ui, t: &'static Theme, inner: f32) {
        let enabled = update::enabled();
        let available = self.update_available().cloned();
        let now = config::now_unix();
        let mut check = false;
        let mut get = false;
        ui.horizontal(|ui| {
            let left = (inner - 200.0).max(200.0);
            ui.allocate_ui_with_layout(vec2(left, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(left);
                ui.spacing_mut().item_spacing.y = 1.0;
                let title = if update::build() > 0 { format!("MyDesk build {}", update::build()) } else { "MyDesk development build".to_string() };
                ui.label(t.ty.row.rich(&title, t.ink));
                let status = if !enabled {
                    "Built on this PC, not by GitHub: updates are off.".to_string()
                } else if let Some(r) = &available {
                    format!("Build {} is available", r.build)
                } else if self.update.no_release {
                    "No release found on GitHub".to_string()
                } else if self.settings.update_checked_unix > 0 {
                    format!("Up to date \u{b7} checked {}", widgets::ago(self.settings.update_checked_unix, now))
                } else {
                    "Not checked yet".to_string()
                };
                let col = if available.is_some() { t.online_text } else { t.ink2 };
                ui.label(t.ty.caption.rich(&status, col));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if enabled {
                    if self.update.checking {
                        ui.label(t.ty.caption.rich("Checking\u{2026}", t.ink2));
                        super::chrome::spinner(ui, t, 18.0, self.settings.reduce_motion);
                    } else if Btn::new(widgets::Kind::Secondary, "Check for updates").icon(Icon::Refresh).show(ui, t).clicked() {
                        check = true;
                    }
                }
            });
        });
        // A manual check's problem (its good news is in the status line).
        if let Some((true, note)) = &self.update.note {
            ui.label(t.ty.caption.rich(note, t.caution_text));
        }
        if let Some(r) = &available {
            let installed = self.update.installed && cfg!(windows) && r.setup.is_some();
            ui.add_space(4.0);
            let (lines, more) = update::whats_new(&r.notes, 6);
            if !lines.is_empty() {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(t.ty.label.rich("What's new", t.ink3));
                    ui.add_space(2.0);
                    for l in &lines {
                        ui.label(t.ty.small.rich(l, t.ink2));
                    }
                    if more {
                        ui.label(t.ty.small.rich("\u{2026}", t.ink3));
                    }
                });
            }
            ui.add_space(4.0);
            match &self.update.download {
                Download::Running { done, total } => {
                    let f = if *total > 0 { (*done as f32 / *total as f32).clamp(0.0, 1.0) } else { 0.0 };
                    super::home::progress_bar(ui, t, inner.min(420.0), f);
                    ui.label(t.ty.caption.rich(&format!("Downloading {} of {}\u{2026}", widgets::human_bytes(*done), widgets::human_bytes(*total)), t.ink2));
                }
                Download::Ready(_) => {
                    ui.label(t.ty.caption.rich("Starting the installer\u{2026}", t.ink2));
                }
                d => {
                    if let Download::Failed(e) = d {
                        ui.label(t.ty.caption.rich(e, t.caution_text));
                    }
                    let label = if installed { format!("Update to build {}", r.build) } else { format!("Download build {}", r.build) };
                    if self.session.is_some() {
                        ui.label(t.ty.caption.rich("Finish the session first.", t.ink2));
                    } else if Btn::new(widgets::Kind::Primary, &label).icon(Icon::Download).show(ui, t).clicked() {
                        get = true;
                    }
                    if !installed {
                        widgets::secondary_caption(ui, t, "This copy isn't installed: the release page opens in your browser.");
                    }
                }
            }
        }
        widgets::secondary_caption(
            ui,
            t,
            "MyDesk asks GitHub for a new build at most twice a day, only when this PC is online. Nothing else goes online.",
        );
        if cfg!(windows) {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let mut on = self.autostart;
                if widgets::switch(ui, t, &mut on).changed() {
                    self.set_autostart(on);
                }
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(t.ty.row.rich("Start MyDesk when Windows starts", t.ink));
                    ui.label(t.ty.caption.rich("Opens minimized, ready for your phone to connect.", t.ink2));
                });
            });
        }
        if check {
            self.update.check_now();
        }
        if get {
            self.start_update();
        }
    }

    /// Open logs folder / Copy log, for reporting problems.
    fn logs_settings(&mut self, ui: &mut egui::Ui, t: &'static Theme) {
        let dir = self.paths.logs();
        ui.horizontal(|ui| {
            if Btn::new(widgets::Kind::Secondary, "Open logs folder").icon(Icon::Folder).show(ui, t).clicked() {
                let _ = std::fs::create_dir_all(&dir);
                config::open_folder(&dir);
            }
            if Btn::new(widgets::Kind::Secondary, "Copy log").show(ui, t).clicked() {
                let text = crate::system::log_tail(&dir, crate::system::COPY_LINES);
                let n = text.lines().count();
                ui.ctx().copy_text(text);
                self.toast(NoticeKind::Success, "Log copied", format!("The last {n} lines are on the clipboard. Paste them to the developer."));
            }
        });
        widgets::secondary_caption(ui, t, "If something goes wrong, Copy log and paste it to the developer. Logs stay on this PC.");
        ui.label(t.ty.small.rich(&dir.display().to_string(), t.ink3));
    }

    fn colour_picker(&mut self, ui: &mut egui::Ui, t: &'static Theme) {
        let mut pick = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            sig::avatar_ui(ui, t, 52.0, &self.me());
            ui.add_space(4.0);
            for i in 0..6u8 {
                let s = t.slot(i);
                let (rect, resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
                let resp = resp.on_hover_text(s.name).on_hover_cursor(egui::CursorIcon::PointingHand);
                let p = ui.painter();
                let c = rect.center();
                let on = i == self.my_color;
                if on {
                    p.circle_filled(c, 18.0, s.hue);
                    p.circle_filled(c, 15.5, t.surface);
                } else if resp.hovered() {
                    p.circle_stroke(c, 17.0, Stroke::new(1.0, t.rule_strong));
                }
                if t.shape.lip > 0.0 {
                    p.circle_filled(c + vec2(0.0, 2.0), 13.0, s.lip);
                }
                p.circle_filled(c, 13.0, s.hue);
                if resp.clicked() {
                    pick = Some(i);
                }
            }
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(t.ty.row.rich(t.slot(self.my_color).name, t.ink));
                ui.label(t.ty.caption.rich(&format!("{} in {}", self.settings.device_name, t.name), t.ink2));
            });
        });
        if let Some(c) = pick {
            self.set_color(c);
        }
    }

    fn theme_picker(&mut self, ui: &mut egui::Ui, t: &'static Theme, inner: f32) {
        let options = [
            (ThemePref::Automatic, "Automatic", "Follows your system: light or dark"),
            (ThemePref::PrecisionLight, PRECISION_LIGHT.name, PRECISION_LIGHT.blurb),
            (ThemePref::NightStudio, NIGHT_STUDIO.name, NIGHT_STUDIO.blurb),
            (ThemePref::WarmTactile, crate::theme::WARM_TACTILE.name, crate::theme::WARM_TACTILE.blurb),
        ];
        let gap = 12.0;
        let cw = ((inner - 3.0 * gap) / 4.0).floor();
        let mut chosen = None;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (pref, name, blurb) in options {
                let (rect, resp) = ui.allocate_exact_size(vec2(cw, 166.0), Sense::click());
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                let on = self.settings.theme == pref;
                let p = ui.painter();
                let cr = CornerRadius::same(t.shape.row_r);
                let border = if on { Stroke::new(2.0, t.accent) } else if resp.hovered() { Stroke::new(1.0, t.control_line) } else { Stroke::new(1.0, t.rule) };
                p.rect(rect, cr, t.surface, border, StrokeKind::Inside);
                let prev = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(cw - 16.0, 84.0));
                match pref {
                    ThemePref::Automatic => {
                        let half = Rect::from_min_max(prev.min, pos2(prev.center().x, prev.bottom()));
                        preview(ui, ThemeId::PrecisionLight.theme(), prev, Some(half));
                        let half = Rect::from_min_max(pos2(prev.center().x, prev.top()), prev.max);
                        preview(ui, ThemeId::NightStudio.theme(), prev, Some(half));
                    }
                    _ => preview(ui, ThemeId::resolve(pref, false).theme(), prev, None),
                }
                let p = ui.painter();
                let g = t.ty.row.galley_trunc(ui.ctx(), name, t.ink, cw - 40.0);
                p.galley(pos2(rect.left() + 12.0, prev.bottom() + 12.0), g, t.ink);
                let g = t.ty.small.galley(ui.ctx(), blurb, t.ink2, Some(cw - 24.0));
                p.galley(pos2(rect.left() + 12.0, prev.bottom() + 32.0), g, t.ink2);
                if on {
                    let c = pos2(rect.right() - 18.0, prev.bottom() + 20.0);
                    p.circle_filled(c, 9.0, t.primary_fill);
                    icons::paint(p, Icon::Check, Rect::from_center_size(c, Vec2::splat(12.0)), t.primary_text);
                }
                if resp.clicked() {
                    chosen = Some(pref);
                }
            }
        });
        if let Some(pref) = chosen {
            if pref != self.settings.theme {
                self.settings.theme = pref;
                self.save_settings();
                ui.ctx().request_repaint();
            }
        }
    }
}

/// A miniature of a theme: window, card, two avatars on a live link, a button.
fn preview(ui: &egui::Ui, pt: &Theme, rect: Rect, clip: Option<Rect>) {
    let mut p = ui.painter().clone();
    if let Some(c) = clip {
        p.set_clip_rect(c.intersect(p.clip_rect()));
    }
    let cr = CornerRadius::same(10);
    p.rect_filled(rect, cr, pt.bg);
    let card = Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(rect.width() - 20.0, rect.height() - 20.0));
    if pt.shape.card_lip > 0.0 {
        p.rect_filled(card.translate(vec2(0.0, 3.0)), CornerRadius::same(8), pt.rule);
    }
    p.rect(card, CornerRadius::same(8), pt.surface, Stroke::new(1.0, pt.rule), StrokeKind::Inside);
    let y = card.top() + 22.0;
    let a = Rect::from_center_size(pos2(card.left() + 20.0, y), Vec2::splat(22.0));
    let b = Rect::from_center_size(pos2(card.right() - 20.0, y), Vec2::splat(22.0));
    sig::avatar(&p, a, pt, &Avatar::new(Kind::Desktop, 1, Presence::Online));
    sig::avatar(&p, b, pt, &Avatar::new(Kind::Phone, 0, Presence::Online));
    let lr = Rect::from_x_y_ranges((a.right() + 4.0)..=(b.left() - 4.0), (y - 5.0)..=(y + 5.0));
    // Static: previews never animate.
    sig::link(&p, lr, pt, &Link::new(LinkState::Live { rtt_ms: Some(7.0), fps: 60.0 }, Some(1), Some(0), pt.surface).reduce_motion(true));
    let btn = Rect::from_min_size(pos2(card.left() + 10.0, card.bottom() - 22.0), vec2(card.width() * 0.45, 14.0));
    if pt.primary_lip != Color32::TRANSPARENT {
        p.rect_filled(btn.translate(vec2(0.0, 2.0)), CornerRadius::same(5), pt.primary_lip);
    }
    p.rect_filled(btn, CornerRadius::same(5), pt.primary_fill);
    let line = Rect::from_min_size(pos2(btn.right() + 8.0, btn.top() + 2.0), vec2(card.right() - btn.right() - 18.0, 4.0));
    p.rect_filled(line, CornerRadius::same(2), pt.rule_strong);
    p.rect_filled(line.translate(vec2(0.0, 7.0)), CornerRadius::same(2), pt.rule);
    let _ = icons::paint;
}
