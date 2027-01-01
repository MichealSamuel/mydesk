//! The live session (`v2/a/PcSession.dc.html`): header with the link in Live
//! (or Stall) state, the stage with the streamed phone framed in its colour,
//! the phone nav bar, the drag-over overlay and the Files panel. A files-only
//! session (`docs/SESSION_MODES.md`) has no stage: the phone, a drop zone and
//! the transfers sit in the middle instead. View only has no nav bar or input.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, Event, Frame, Layout, Margin, Rect, Sense, Shadow, Stroke,
    StrokeKind, TextureOptions, UiBuilder, Vec2,
};
use mydesk_core::proto::{FileAction, Input, Role, SystemAction};
use mydesk_core::FileStatus;

use super::browser::{Browser, Mode};
use super::chrome::files_panel_w;
use super::{MyDeskApp, SessionView, Transfer, TransferState, STALL_AFTER};
use crate::backend::{Cmd, Quality};
use crate::config::{self, Settings};
use crate::icons::{self, Icon};
use crate::input;
use crate::session::XferId;
use crate::sig::{self, Avatar, Link, LinkState, Presence};
use crate::theme::{alpha, mix, DropStyle, Slot, StageFrame, Theme};
use crate::widgets::{self, Btn};

impl MyDeskApp {
    pub(super) fn session_screen(&mut self, ui: &mut egui::Ui, t: &'static Theme) {
        let ctx = ui.ctx().clone();
        let reduce = self.reduce_motion();
        let me = self.me();
        let my_name = self.settings.device_name.clone();
        let Some(s) = &mut self.session else { return };
        let role = s.role;
        let files_only = !role.shares_screen();

        // Upload the newest decoded picture. In files only, a frame still in
        // flight from before the screen stopped is dropped, never shown.
        if let Some(frame) = s.video.latest.lock().unwrap().take() {
            match &mut s.texture {
                _ if files_only => {}
                Some(tex) => tex.set(frame.image, TextureOptions::LINEAR),
                None => s.texture = Some(ctx.load_texture("video", frame.image, TextureOptions::LINEAR)),
            }
        }
        // Frame clock: measured fps once a second, and stall detection.
        let decoded = s.video.stats.decoded.load(Ordering::Relaxed);
        let dt = s.fps_sample.0.elapsed().as_secs_f32();
        if dt >= 1.0 {
            s.fps = (decoded - s.fps_sample.1) as f32 / dt;
            s.fps_sample = (Instant::now(), decoded);
        }
        if decoded != s.last_frame.0 {
            s.last_frame = (decoded, Some(Instant::now()));
        }
        let stalled = s.stalled();
        if let Some(at) = s.last_frame.1 {
            if !stalled {
                // Wake up when the stall would begin, even if no frame arrives.
                ctx.request_repaint_after(STALL_AFTER.saturating_sub(at.elapsed()) + Duration::from_millis(20));
            } else {
                // Tick the "no video for N s" readout.
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
        let rtt_ms = s.rtt.map(|r| r.as_secs_f32() * 1000.0);
        let fps = if files_only {
            0.0
        } else if s.fps > 0.5 {
            s.fps.round()
        } else {
            s.stream.map_or(0.0, |x| x.2 as f32)
        };
        let readout = if stalled {
            let secs = s.last_frame.1.map_or(0, |t| t.elapsed().as_secs());
            format!("no video for {secs} s")
        } else {
            match rtt_ms {
                Some(ms) => {
                    let ms = if ms < 1.0 { "<1 ms".to_string() } else { format!("{ms:.0} ms") };
                    if files_only {
                        format!("{ms} · files only · local network")
                    } else {
                        format!("{ms} · {fps:.0} fps · local network")
                    }
                }
                None => "connecting…".to_string(),
            }
        };
        let state = if stalled { LinkState::Stall } else { LinkState::Live { rtt_ms, fps } };
        let title = match role {
            Role::Control => format!("Controlling {}", s.peer.name),
            Role::ViewOnly => format!("Viewing {}", s.peer.name),
            Role::FilesOnly => format!("Files with {}", s.peer.name),
        };
        let peer = s.peer.clone();
        let peer_av = Self::peer_avatar(&peer, Presence::Online);

        // ------------------------------------------------------------ header
        let mut stop = false;
        let mut quality = None;
        let mut toggle_files = false;
        let header_h = t.header_h + 8.0;
        egui::Panel::top("session-header")
            .exact_size(header_h)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(t.header_fill.unwrap_or(t.bg)).inner_margin(Margin::symmetric(24, 0)))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                if t.header_fill.is_some() {
                    ui.painter().hline(ctx.content_rect().x_range(), rect.bottom() - 0.5, Stroke::new(1.0, t.rule));
                }
                // Controls on the right first, to know how much room the link has.
                let mut right = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)));
                right.spacing_mut().item_spacing.x = 8.0;
                if Btn::new(widgets::Kind::Danger, "Stop").icon(Icon::StopSquare).show(&mut right, t).on_hover_text("End the session").clicked() {
                    stop = true;
                }
                // Full screen, Files and the quality preset are about the video.
                if !files_only {
                    let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                    let fk = if fullscreen { widgets::Kind::Toggled } else { widgets::Kind::Secondary };
                    let fs_label = if t.shape.lip > 0.0 { "Full screen" } else { "" };
                    if Btn::new(fk, fs_label).icon(Icon::Fullscreen).show(&mut right, t).on_hover_text("Full screen").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
                    }
                    let files_kind = if self.files_open { widgets::Kind::Toggled } else { widgets::Kind::Secondary };
                    if Btn::new(files_kind, "Files").icon(Icon::Folder).show(&mut right, t).clicked() {
                        toggle_files = true;
                    }
                    let qbtn = Btn::new(widgets::Kind::Secondary, s.quality.label()).trailing(Icon::ChevronDown).show(&mut right, t).on_hover_text("Stream quality preset");
                    egui::Popup::menu(&qbtn).show(|ui| {
                        ui.set_min_width(200.0);
                        for q in [Quality::BestQuality, Quality::Balanced, Quality::BestPerformance] {
                            let f = if q == s.quality { t.ty.ui.sized(13.0) } else { t.ty.ui.sized(13.0).weight(500) };
                            if ui.selectable_label(q == s.quality, f.rich(q.label(), t.ink)).clicked() {
                                quality = Some(q);
                            }
                        }
                    });
                }
                let right_edge = right.min_rect().left() - 20.0;

                let left_rect = Rect::from_min_max(rect.min, pos2(right_edge, rect.max.y));
                let mut left = ui.new_child(UiBuilder::new().max_rect(left_rect).layout(Layout::left_to_right(Align::Center)));
                left.spacing_mut().item_spacing.x = 16.0;
                let back = Btn::new(widgets::Kind::Secondary, "").icon(Icon::ChevronLeft);
                let back = if t.shape.lip > 0.0 { back.large() } else { back };
                if back.show(&mut left, t).on_hover_text("End session and go back").clicked() {
                    stop = true;
                }
                let link = Link::new(state, Some(me.color), Some(peer_av.color), t.sunk).reduce_motion(reduce).label(&readout);
                if t.readout_in_link {
                    identity_bar(&mut left, t, &me, &my_name, &peer_av, &peer.name, &link, stalled, role);
                } else {
                    compact_link(&mut left, t, &me, &peer_av, &title, &link, stalled);
                }
            });
        if let Some(q) = quality {
            s.quality = q;
            self.backend.send(Cmd::Quality(q));
        }
        if toggle_files {
            self.files_open = !self.files_open;
        }

        // ------------------------------------------------ files only: no stage
        // The phone browser fills the middle; sending and transfers sit on the right.
        if files_only {
            let mut action = None;
            let side = Frame::NONE.fill(t.bg).inner_margin(Margin { left: 0, right: 24, top: 8, bottom: 24 });
            egui::Panel::right("files-side").exact_size(files_panel_w(t)).resizable(false).show_separator_line(false).frame(side).show(ui, |ui| {
                action = files_stage(ui, t, &peer.name, peer_av, me, rtt_ms, &self.transfers, &self.settings, reduce);
            });
            let center = Frame::NONE.fill(t.bg).inner_margin(Margin { left: 24, right: 20, top: 8, bottom: 24 });
            egui::CentralPanel::default().frame(center).show(ui, |ui| {
                browser_card(ui, t, |ui| s.browser.show(ui, t, &peer.name, Mode::Large, true, reduce));
            });
            if let Some((xfer, a)) = action {
                self.backend.send(Cmd::FileControl(xfer, a));
            }
            if stop {
                self.backend.send(Cmd::Stop);
            }
            return;
        }
        let auto_browse = self.settings.browse_peers.contains(&peer.id.to_base32());
        if s.browser.expanded && !self.files_open {
            // The large view needs the panel's transfers next to it.
            self.files_open = true;
        }

        // ------------------------------------------------------- files panel
        if self.files_open {
            let inset = t.stage_inset;
            let frame = if inset {
                Frame::NONE.fill(t.bg).inner_margin(Margin { left: 0, right: 24, top: 4, bottom: 28 })
            } else {
                Frame::NONE.fill(t.surface)
            };
            let mut action = None;
            let browser = &mut s.browser;
            let settings = &self.settings;
            let transfers = &self.transfers;
            egui::Panel::right("files").exact_size(files_panel_w(t)).resizable(false).show_separator_line(false).frame(frame).show(ui, |ui| {
                let full = ui.max_rect();
                let mut panel = |ui: &mut egui::Ui| {
                    let pane = FilesPane { peer: &peer.name, peer_av, me, transfers, settings, reduce, auto_browse };
                    files_panel(ui, t, &pane, browser)
                };
                if inset {
                    t.card_frame().corner_radius(CornerRadius::same(28)).inner_margin(Margin::same(20)).show(ui, |ui| {
                        ui.set_min_height(full.height() - 44.0);
                        ui.set_width(full.width() - 42.0);
                        action = panel(ui);
                    });
                } else {
                    ui.painter().vline(full.left() + 0.5, full.y_range(), Stroke::new(1.0, t.rule));
                    Frame::NONE.inner_margin(Margin { left: 22, right: 22, top: 20, bottom: 20 }).show(ui, |ui| {
                        ui.set_min_height(full.height() - 40.0);
                        action = panel(ui);
                    });
                }
            });
            if let Some((xfer, a)) = action {
                self.backend.send(Cmd::FileControl(xfer, a));
            }
        }

        // ------------------------------------------- the large phone browser
        let s = self.session.as_mut().unwrap();
        if s.browser.expanded {
            let center = Frame::NONE.fill(t.bg).inner_margin(Margin { left: 24, right: if self.files_open { 20 } else { 24 }, top: 4, bottom: 28 });
            egui::CentralPanel::default().frame(center).show(ui, |ui| {
                browser_card(ui, t, |ui| s.browser.show(ui, t, &peer.name, Mode::Large, true, reduce));
            });
            if stop {
                self.backend.send(Cmd::Stop);
            }
            return;
        }

        // ------------------------------------------------------------- stage
        let mut inputs: Vec<Input> = Vec::new();
        let slot = *t.slot(peer.color);
        let stage_frame = if t.stage_inset {
            Frame::NONE.fill(t.bg).inner_margin(Margin { left: 24, right: if self.files_open { 20 } else { 24 }, top: 4, bottom: 28 })
        } else {
            Frame::NONE.fill(t.stage)
        };
        egui::CentralPanel::default().frame(stage_frame).show(ui, |ui| {
            let full = ui.max_rect();
            if t.stage_inset {
                ui.painter().rect_filled(full, CornerRadius::same(28), t.stage);
            }
            let (pad_x, pad_top, pad_bottom) = if t.stage_inset { (20.0, 64.0, 72.0) } else { (24.0, 40.0, 40.0) };
            let area = Rect::from_min_max(full.min + vec2(pad_x, pad_top), full.max - vec2(pad_x, pad_bottom));
            let (btn, bar_pad) = match t.stage_frame {
                StageFrame::Ring => (44.0, 6.0),
                StageFrame::Bezel => (40.0, 6.0),
                StageFrame::Block => (48.0, 6.0),
            };
            // View only: no nav bar, and no input from this PC.
            let control = role.allows_input();
            let bar_w = if control { btn + 2.0 * bar_pad } else { 0.0 };
            let gap = match (control, t.stage_frame) {
                (false, _) => 0.0,
                (true, StageFrame::Ring) => 40.0,
                (true, _) => 28.0,
            };
            let bezel = match t.stage_frame {
                StageFrame::Ring => 2.0,
                StageFrame::Bezel => 5.0,
                StageFrame::Block => 10.0,
            };
            let tag_h = if t.stage_frame == StageFrame::Ring { 26.0 } else { 0.0 };
            let (vw, vh) = s
                .texture
                .as_ref()
                .map(|tex| (tex.size()[0] as u32, tex.size()[1] as u32))
                .or(s.stream.map(|(w, h, _)| (w, h)))
                .unwrap_or((9, 19));
            let video_area = Rect::from_min_max(
                pos2(area.left() + bar_w + gap + bezel, area.top() + tag_h + bezel),
                pos2(area.right() - bezel, area.bottom() - bezel - if t.stage_frame == StageFrame::Block { 6.0 } else { 0.0 }),
            );
            let fit = input::letterbox(video_area, vw, vh);
            let group_w = bar_w + gap + fit.width() + 2.0 * bezel;
            let x0 = (area.center().x - group_w / 2.0).max(area.left());
            let video = Rect::from_min_size(pos2(x0 + bar_w + gap + bezel, fit.min.y), fit.size());
            let video = Rect::from_min_size(video.min.round(), video.size().round());
            let corner = match t.stage_frame {
                StageFrame::Block => (video.width() * 0.117).clamp(10.0, 34.0),
                _ => (video.width() * 0.1).clamp(10.0, 30.0),
            };
            let verb = if role.allows_input() { "is controlling" } else { "is viewing" };
            stage_frame_paint(ui, t, &slot, video, corner, &peer.name, &my_name, me.color, verb);

            let resp = ui.interact(video, ui.scope_id().with("video"), Sense::click_and_drag());
            match &s.texture {
                Some(tex) => {
                    egui::Image::from_texture((tex.id(), tex.size_vec2())).corner_radius(CornerRadius::same(corner as u8)).paint_at(ui, video);
                }
                None => {
                    ui.painter().rect_filled(video, CornerRadius::same(corner as u8), mix(t.stage, Color32::WHITE, 0.06));
                    super::chrome::spinner(&mut ui.new_child(UiBuilder::new().max_rect(Rect::from_center_size(video.center(), Vec2::splat(28.0)))), t, 28.0, reduce);
                    let g = t.ty.caption.galley(&ctx, "Waiting for video…", t.stage_ink, None);
                    ui.painter().galley(video.center() + vec2(-g.size().x / 2.0, 26.0), g, t.stage_ink);
                }
            }
            if stalled {
                let g = t.ty.mono_small.galley(&ctx, &readout, t.stage_ink, None);
                let r = Rect::from_center_size(pos2(video.center().x, video.bottom() - 28.0), g.size() + vec2(20.0, 10.0));
                ui.painter().rect_filled(r, CornerRadius::same(255), Color32::from_black_alpha(170));
                ui.painter().galley(r.center() - g.size() / 2.0, g, t.stage_ink);
            }

            // Phone nav bar, left of the phone.
            let bar_h = 4.0 * btn + 3.0 * 4.0 + 2.0 * bar_pad;
            let bar = Rect::from_min_size(pos2(x0, video.center().y - bar_h / 2.0), vec2(bar_w, bar_h));
            let bar_r = if t.stage_frame == StageFrame::Block { 20 } else { 14 };
            if control && t.shape.lip > 0.0 {
                ui.painter().rect_filled(bar.translate(vec2(0.0, 4.0)), CornerRadius::same(bar_r), t.rule_strong);
            }
            if control {
                ui.painter().rect(bar, CornerRadius::same(bar_r), t.stage_bar, Stroke::new(if t.stage_bar_border == Color32::TRANSPARENT { 0.0 } else { 1.0 }, t.stage_bar_border), StrokeKind::Inside);
            }
            let mut y = bar.top() + bar_pad;
            let nav: &[(Icon, &str, Option<SystemAction>)] = if control {
                &[
                    (Icon::ChevronLeft, "Back", Some(SystemAction::Back)),
                    (Icon::Circle, "Home", Some(SystemAction::Home)),
                    (Icon::Square, "Recent apps", Some(SystemAction::Recents)),
                    (Icon::Keyboard, "Type on the phone", None),
                ]
            } else {
                &[]
            };
            for &(icon, tip, action) in nav {
                let r = Rect::from_min_size(pos2(bar.left() + bar_pad, y), Vec2::splat(btn));
                let on = action.is_none() && s.keyboard_capture;
                if stage_button(ui, t, r, icon, tip, on).clicked() {
                    match action {
                        Some(a) => inputs.push(Input::System(a)),
                        None => s.keyboard_capture = !s.keyboard_capture,
                    }
                }
                y += btn + 4.0;
            }

            if control {
                if resp.hovered() || s.dragging {
                    ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                }
                if resp.clicked() || resp.drag_started() {
                    resp.request_focus();
                }
                let keyboard = s.keyboard_capture || resp.has_focus() || resp.hovered();
                collect_input(ui, s, video, keyboard, &mut inputs);
            }
            let mut hovered: Vec<Option<PathBuf>> = ui.input(|i| i.raw.hovered_files.iter().map(|f| f.path.clone()).collect());
            if hovered.is_empty() && preview_drop() {
                hovered = vec![None, None];
            }
            let k = ctx.animate_bool_with_time(ui.scope_id().with("drop"), !hovered.is_empty(), 0.12);
            if k > 0.0 {
                drop_overlay(ui, t, &slot, video, corner, &peer.name, &hovered, k);
            }
        });

        for ev in inputs {
            self.backend.send(Cmd::Input(ev));
        }
        if stop {
            self.backend.send(Cmd::Stop);
        }
    }
}

/// Screenshots only: while the file named by `$MYDESK_PREVIEW_DROP` exists,
/// draw the drag-over overlay as if two files were hovering (X11 drag and
/// drop cannot be scripted under Xvfb).
fn preview_drop() -> bool {
    static FLAG: std::sync::LazyLock<Option<PathBuf>> = std::sync::LazyLock::new(|| std::env::var_os("MYDESK_PREVIEW_DROP").map(PathBuf::from));
    FLAG.as_ref().is_some_and(|p| p.exists())
}

/// A and C: `[PC]──link──[phone]  Controlling Galaxy S24 / ● 7 ms · 60 fps`
/// (`title` also reads "Viewing …" or "Files with …").
fn compact_link(ui: &mut egui::Ui, t: &Theme, me: &Avatar, peer: &Avatar, title: &str, link: &Link<'_>, stalled: bool) {
    let pill = t.header_fill.is_none();
    let av = 34.0 + if pill { 2.0 } else { 0.0 };
    let lw = t.session_link_w;
    let natural = t.ty.row.sized(15.0).galley(ui.ctx(), title, t.ink, None).size().x.max(t.ty.mono_small.galley(ui.ctx(), link.label.unwrap_or(""), t.ink, None).size().x + 14.0);
    let title_w = natural.min(ui.available_width() - (2.0 * av + lw + 40.0)).max(120.0);
    let w = 2.0 * av + lw + 14.0 + title_w + if pill { 26.0 } else { 0.0 };
    let h = if pill { 52.0 } else { 40.0 };
    let lip = if pill { 3.0 } else { 0.0 };
    let (outer, _) = ui.allocate_exact_size(vec2(w, h + lip), Sense::hover());
    let rect = Rect::from_min_size(outer.min, vec2(w, h));
    let p = ui.painter();
    let mut x = rect.left();
    if pill {
        p.rect_filled(rect.translate(vec2(0.0, lip)), CornerRadius::same(18), t.rule);
        p.rect(rect, CornerRadius::same(18), t.surface, Stroke::new(1.0, t.rule), StrokeKind::Inside);
        x += 8.0;
    }
    let cy = rect.center().y;
    let a = Rect::from_min_size(pos2(x, cy - av / 2.0), Vec2::splat(av));
    let lr = Rect::from_min_size(pos2(a.right(), cy - 6.0), vec2(lw, 12.0));
    let b = Rect::from_min_size(pos2(lr.right(), cy - av / 2.0), Vec2::splat(av));
    sig::avatar(p, a, t, me);
    sig::avatar(p, b, t, peer);
    // In A the link has ticks: give it 4 px of air at each end.
    let lr_draw = if t.shape.lip > 0.0 { lr } else { lr.shrink2(vec2(4.0, 0.0)) };
    let mut quiet = link.clone();
    quiet.label = None;
    sig::link(p, lr_draw, t, &quiet);
    let tx = b.right() + 14.0;
    let g1 = t.ty.row.sized(15.0).galley_trunc(ui.ctx(), title, t.ink, title_w);
    let readout = link.label.unwrap_or("");
    let rc = if stalled { t.caution_text } else if pill { t.online_text } else { t.ink2 };
    let g2 = t.ty.mono_small.galley_trunc(ui.ctx(), readout, rc, title_w - 14.0);
    let top = cy - (g1.size().y + g2.size().y + 2.0) / 2.0;
    let h1 = g1.size().y;
    p.galley(pos2(tx, top), g1, t.ink);
    let y2 = top + h1 + 2.0;
    let dot = if stalled { t.control_line } else { t.online_dot };
    p.circle_filled(pos2(tx + 3.0, y2 + g2.size().y / 2.0), 3.0, dot);
    p.galley(pos2(tx + 12.0, y2), g2, rc);
}

/// B: the split identity bar: this PC, the live channel with meter and
/// readout, then the phone with "You're in control" (or "View only",
/// "Files only").
#[allow(clippy::too_many_arguments)]
fn identity_bar(ui: &mut egui::Ui, t: &Theme, me: &Avatar, my_name: &str, peer: &Avatar, peer_name: &str, link: &Link<'_>, stalled: bool, role: Role) {
    let w = ui.available_width();
    let h = 50.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter();
    p.rect(rect, CornerRadius::same(14), t.sunk, Stroke::new(1.0, t.rule), StrokeKind::Inside);
    let inner = rect.shrink2(vec2(8.0, 6.0));
    let av = 36.0;
    let a = Rect::from_min_size(pos2(inner.left(), inner.center().y - av / 2.0), Vec2::splat(av));
    let b = Rect::from_min_size(pos2(inner.right() - av, inner.center().y - av / 2.0), Vec2::splat(av));
    sig::avatar(p, a, t, me);
    sig::avatar(p, b, t, peer);
    let name_w = 120.0f32.min((w - 2.0 * av - 220.0) / 2.0).max(60.0);
    let ln = t.ty.row.galley_trunc(ui.ctx(), my_name, t.ink, name_w);
    let ls = t.ty.small.galley(ui.ctx(), "this PC", t.ink2, None);
    let top = inner.center().y - (ln.size().y + ls.size().y + 1.0) / 2.0;
    let lx = a.right() + 10.0;
    let ln_w = ln.size().x;
    let ln_h = ln.size().y;
    p.galley(pos2(lx, top), ln, t.ink);
    p.galley(pos2(lx, top + ln_h + 1.0), ls, t.ink2);
    let rn = t.ty.row.galley_trunc(ui.ctx(), peer_name, t.ink, name_w);
    let (status, sc) = match role {
        _ if stalled => ("Waiting for video", t.caution_text),
        Role::Control => ("You're in control", t.accent),
        Role::ViewOnly => ("View only", t.ink2),
        Role::FilesOnly => ("Files only", t.ink2),
    };
    let rs = t.ty.small.galley(ui.ctx(), status, sc, None);
    let rx = b.left() - 10.0;
    let rn_w = rn.size().x;
    let rs_w = rs.size().x;
    p.galley(pos2(rx - rn_w, top), rn, t.ink);
    let sy = top + ln_h + 1.0;
    p.galley(pos2(rx - rs_w, sy), rs, sc);
    let dot = pos2(rx - rs_w - 8.0, sy + 7.0);
    if !stalled && role == Role::Control && t.glow != Color32::TRANSPARENT {
        p.circle_filled(dot, 6.0, alpha(t.accent, 0.12));
    }
    p.circle_filled(dot, 3.0, sc);
    let left_end = lx + ln_w.max(52.0) + 14.0;
    let right_start = rx - rn_w.max(rs_w + 14.0) - 14.0;
    if right_start - left_end > 60.0 {
        let lr = Rect::from_x_y_ranges(left_end..=right_start, inner.top()..=inner.bottom());
        sig::link(p, lr, t, link);
    }
}

/// The frame around the streamed phone, in the device's colour.
#[allow(clippy::too_many_arguments)]
fn stage_frame_paint(ui: &egui::Ui, t: &Theme, s: &Slot, video: Rect, corner: f32, peer: &str, me_name: &str, me_color: u8, verb: &str) {
    let p = ui.painter();
    let cr = |extra: f32| CornerRadius::same((corner + extra).round() as u8);
    match t.stage_frame {
        StageFrame::Ring => {
            p.add(Shadow { offset: [0, 24], blur: 60, spread: 0, color: Color32::from_black_alpha(115) }.as_shape(video, cr(0.0)));
            p.rect_stroke(video, cr(0.0), Stroke::new(2.0, s.on_dark), StrokeKind::Outside);
            // Name tag above the phone.
            let g = t.ty.ui.sized(13.0).galley(ui.ctx(), peer, t.stage_ink, None);
            let y = video.top() - 2.0 - 12.0 - g.size().y / 2.0;
            p.rect_filled(Rect::from_center_size(pos2(video.left() + 4.0, y), Vec2::splat(8.0)), CornerRadius::same(3), s.on_dark);
            p.galley(pos2(video.left() + 16.0, y - g.size().y / 2.0), g, t.stage_ink);
        }
        StageFrame::Bezel => {
            let outer = video.expand(4.0);
            p.add(Shadow { offset: [0, 18], blur: 50, spread: 0, color: Color32::from_black_alpha(140) }.as_shape(outer, cr(4.0)));
            p.rect(outer, cr(4.0), t.raised, Stroke::new(1.0, alpha(s.hue, 0.35)), StrokeKind::Outside);
        }
        StageFrame::Block => {
            let outer = video.expand(10.0);
            p.rect_filled(outer.translate(vec2(0.0, 6.0)), cr(10.0), s.lip);
            p.rect_filled(outer, cr(10.0), s.hue);
            // "Galaxy S24 · live" tag at the stage's top-left, and the
            // "Office PC ━ is controlling Galaxy S24" pill at the bottom.
            let stage = ui.max_rect();
            let g = t.ty.ui.sized(13.0).galley(ui.ctx(), &format!("{peer} · live"), Color32::WHITE, None);
            let tag = Rect::from_min_size(stage.min + vec2(18.0, 18.0), vec2(g.size().x + 44.0, 32.0));
            p.rect_filled(tag, CornerRadius::same(12), s.hue);
            let tile = Rect::from_min_size(tag.min + vec2(5.0, 5.0), Vec2::splat(22.0));
            p.rect_filled(tile, CornerRadius::same(8), s.lip);
            sig::glyph(p, s.glyph, tile.center(), 14.0, Color32::WHITE);
            p.galley(pos2(tile.right() + 8.0, tag.center().y - g.size().y / 2.0), g, Color32::WHITE);

            let me_s = t.slot(me_color);
            let face = t.ty.ui.sized(13.0).weight(600);
            let g1 = face.galley(ui.ctx(), me_name, t.stage_ink, None);
            let g2 = face.galley(ui.ctx(), verb, mix(t.stage_ink, t.stage, 0.35), None);
            let g3 = face.galley(ui.ctx(), peer, t.stage_ink, None);
            let w = 12.0 + 10.0 + g1.size().x + 10.0 + 54.0 + 10.0 + g2.size().x + 10.0 + 12.0 + 10.0 + g3.size().x + 28.0;
            let pill = Rect::from_center_size(pos2(stage.center().x, stage.bottom() - 38.0), vec2(w, 36.0));
            p.rect_filled(pill, CornerRadius::same(255), mix(t.stage, Color32::WHITE, 0.08));
            let mut x = pill.left() + 14.0;
            let cy = pill.center().y;
            p.rect_filled(Rect::from_min_size(pos2(x, cy - 6.0), Vec2::splat(12.0)), CornerRadius::same(4), me_s.on_dark);
            x += 22.0;
            let (w1, w2) = (g1.size().x, g2.size().x);
            p.galley(pos2(x, cy - g1.size().y / 2.0), g1, t.stage_ink);
            x += w1 + 10.0;
            p.rect_filled(Rect::from_min_size(pos2(x, cy - 2.0), vec2(54.0, 4.0)), CornerRadius::same(2), mix(t.accent, Color32::WHITE, 0.45));
            x += 64.0;
            p.galley(pos2(x, cy - g2.size().y / 2.0), g2, t.stage_ink);
            x += w2 + 10.0;
            p.circle_filled(pos2(x + 6.0, cy), 6.0, s.on_dark);
            x += 22.0;
            p.galley(pos2(x, cy - g3.size().y / 2.0), g3, t.stage_ink);
        }
    }
}

/// One button of the phone nav bar.
fn stage_button(ui: &mut egui::Ui, t: &Theme, r: Rect, icon: Icon, tip: &str, on: bool) -> egui::Response {
    let resp = ui.interact(r, ui.scope_id().with(tip), Sense::click()).on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    let hover_bg = mix(t.stage_bar, t.stage_icon, 0.12);
    if on {
        p.rect_filled(r, CornerRadius::same(10), t.accent_tint);
    } else if resp.hovered() {
        p.rect_filled(r, CornerRadius::same(10), hover_bg);
    }
    let fg = if on { t.accent_ink } else { t.stage_icon };
    icons::paint(p, icon, Rect::from_center_size(r.center(), Vec2::splat(18.0)), fg);
    resp
}

/// "Drop to send to <device>", in the theme's style; `k` fades it in.
#[allow(clippy::too_many_arguments)]
pub(super) fn drop_overlay(ui: &egui::Ui, t: &Theme, s: &Slot, video: Rect, corner: f32, peer: &str, files: &[Option<PathBuf>], k: f32) {
    let mut p = ui.painter().clone();
    p.set_opacity(k);
    let n = files.len().max(1);
    let bytes: u64 = files.iter().flatten().filter_map(|f| std::fs::metadata(f).ok()).map(|m| m.len()).sum();
    let plural = if n == 1 { "" } else { "s" };
    let detail = if bytes > 0 { format!("{n} file{plural} · {}", widgets::human_bytes(bytes)) } else { format!("{n} file{plural}") };
    let cr = CornerRadius::same(corner as u8);
    let rise = (1.0 - k) * 4.0;
    let title = format!("Drop to send to {peer}");
    let ctx = ui.ctx();
    match t.drop {
        DropStyle::Card => {
            p.rect_filled(video, cr, alpha(t.accent, 0.16));
            widgets::dashed_rounded_rect(&p, video.shrink(10.0), (corner - 8.0).max(4.0), Stroke::new(2.0, t.drop_outline), 8.0, 5.0);
            let card = Rect::from_center_size(video.center() + vec2(0.0, rise), vec2(236.0f32.min(video.width() - 40.0), 128.0));
            p.add(t.float_shadow().as_shape(card, CornerRadius::same(16)));
            p.rect_filled(card, CornerRadius::same(16), t.surface);
            let tile = Rect::from_center_size(pos2(card.center().x, card.top() + 38.0), Vec2::splat(40.0));
            p.rect_filled(tile, CornerRadius::same(12), t.accent_tint);
            icons::paint(&p, Icon::Download, tile.shrink(10.0), t.accent);
            let g = t.ty.row.sized(15.0).galley_centered(ctx, &title, t.ink, card.width() - 24.0);
            let gr = Align2::CENTER_TOP.anchor_size(pos2(card.center().x, tile.bottom() + 10.0), g.size());
            p.galley(pos2(gr.center().x, gr.min.y), g, t.ink);
            let g = t.ty.caption.galley(ctx, &detail, t.ink2, None);
            p.galley(Align2::CENTER_TOP.anchor_size(pos2(card.center().x, gr.bottom() + 4.0), g.size()).min, g, t.ink2);
        }
        DropStyle::Scrim => {
            p.rect_filled(video, cr, alpha(t.stage, 0.8));
            widgets::dashed_rounded_rect(&p, video.shrink(1.0), corner, Stroke::new(2.0, t.accent), 8.0, 5.0);
            let c = video.center() + vec2(0.0, rise);
            let tile = Rect::from_center_size(c - vec2(0.0, 40.0), Vec2::splat(56.0));
            p.rect_filled(tile, CornerRadius::same(16), alpha(t.accent, 0.15));
            icons::paint(&p, Icon::Download, tile.shrink(15.0), t.accent);
            let g = t.ty.heading.sized(18.0).galley_centered(ctx, &title, t.ink, video.width() - 40.0);
            let gr = Align2::CENTER_TOP.anchor_size(pos2(c.x, tile.bottom() + 12.0), g.size());
            p.galley(pos2(gr.center().x, gr.min.y), g, t.ink);
            let g = t.ty.mono.galley(ctx, &detail, t.ink, None);
            p.galley(Align2::CENTER_TOP.anchor_size(pos2(c.x, gr.bottom() + 6.0), g.size()).min, g, t.ink);
        }
        DropStyle::Flood => {
            p.rect_filled(video, cr, s.hue);
            widgets::dashed_rounded_rect(&p, video.shrink(12.0), (corner - 8.0).max(4.0), Stroke::new(3.0, t.drop_outline), 9.0, 6.0);
            let c = video.center() + vec2(0.0, rise);
            let tile = Rect::from_center_size(c - vec2(0.0, 44.0), Vec2::splat(60.0));
            p.rect_filled(tile.translate(vec2(0.0, 4.0)), CornerRadius::same(20), s.lip);
            p.rect_filled(tile, CornerRadius::same(20), t.surface);
            icons::paint(&p, Icon::Download, tile.shrink(16.0), s.hue);
            let g = t.ty.title.sized(21.0).galley_centered(ctx, &title, Color32::WHITE, video.width() - 60.0);
            let gr = Align2::CENTER_TOP.anchor_size(pos2(c.x, tile.bottom() + 14.0), g.size());
            p.galley(pos2(gr.center().x, gr.min.y), g, Color32::WHITE);
            let g = t.ty.caption.weight(600).galley(ctx, &detail, Color32::WHITE, None);
            p.galley(Align2::CENTER_TOP.anchor_size(pos2(c.x, gr.bottom() + 6.0), g.size()).min, g, Color32::WHITE);
        }
    }
}

/// Returns a Pause / Resume / Cancel click on one of the transfers.
#[allow(clippy::too_many_arguments)]
/// What the Files panel shows besides the browser.
struct FilesPane<'a> {
    peer: &'a str,
    peer_av: Avatar,
    me: Avatar,
    transfers: &'a [Transfer],
    settings: &'a Settings,
    reduce: bool,
    /// Browsed this device before: the browser starts by itself.
    auto_browse: bool,
}

fn files_panel(ui: &mut egui::Ui, t: &Theme, pane: &FilesPane<'_>, browser: &mut Browser) -> Option<(XferId, FileAction)> {
    let FilesPane { peer, peer_av, me, transfers, settings, reduce, auto_browse } = *pane;
    let mut action = None;
    let dl = settings.effective_download_dir();
    ui.spacing_mut().item_spacing.y = 4.0;
    ui.label(t.ty.heading.rich("Files", t.ink));
    ui.label(t.ty.caption.rich(&format!("Between this PC and {peer}"), t.ink2));
    ui.add_space(14.0);

    // The phone's photos, videos, music and shared folders (docs/BROWSE.md).
    if !browser.expanded {
        let height = (ui.available_height() * 0.62).clamp(300.0, 480.0);
        let top = ui.cursor().top();
        browser.show(ui, t, peer, Mode::Panel { height }, auto_browse, reduce);
        let used = ui.cursor().top() - top;
        if used < height && browser.started {
            ui.add_space(height - used);
        }
        ui.add_space(12.0);
    }

    ui.label(t.ty.label.rich("Transfers", t.ink3));
    ui.add_space(6.0);
    let bottom_reserved = 96.0;
    let bottom_reserved = if ui.max_rect().height() < 720.0 && !browser.expanded { 8.0 } else { bottom_reserved };
    egui::ScrollArea::vertical().auto_shrink([false, true]).max_height((ui.available_height() - bottom_reserved).max(80.0)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        if transfers.is_empty() {
            ui.label(t.ty.caption.rich(&format!("Nothing yet. Drop files on the phone to send them; files from it are saved to {}.", short_dir(&dl)), t.ink2));
        }
        for tr in transfers.iter().rev() {
            action = transfer_row(ui, t, tr, peer, peer_av, me, reduce).or(action);
        }
    });
    if transfers.iter().any(Transfer::running) {
        // Speed, time left and the stall timer move without new events.
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }

    // Gesture mode promo pinned to the bottom.
    let panel = ui.max_rect();
    if panel.height() < 720.0 && !browser.expanded {
        return action; // the browser needs the room more
    }
    let promo = Rect::from_min_max(pos2(panel.left(), panel.bottom() - 76.0), panel.max);
    let p = ui.painter();
    p.rect_filled(promo, CornerRadius::same(t.shape.row_r), t.sunk);
    let inner = promo.shrink(14.0);
    icons::paint(p, Icon::Hand, Rect::from_min_size(inner.min + vec2(0.0, 1.0), Vec2::splat(20.0)), t.accent_ink);
    let g = t.ty.row.sized(13.0).galley(ui.ctx(), "Gesture mode is coming soon", t.ink, None);
    let h = g.size().y;
    p.galley(inner.min + vec2(32.0, 0.0), g, t.ink);
    let g = t.ty.small.galley(ui.ctx(), "Grab a file on one screen, open your hand at the other to drop it.", t.ink2, Some(inner.width() - 32.0));
    p.galley(inner.min + vec2(32.0, h + 2.0), g, t.ink2);
    action
}

/// A files-only session (the phone isn't sharing its screen): no video area,
/// but a calm, centred files view: this PC linked to the phone, a drop zone
/// (it lights up while files hover over the window) and this session's
/// transfers. Returns a Pause / Resume / Cancel click on a transfer.
#[allow(clippy::too_many_arguments)]
fn files_stage(
    ui: &mut egui::Ui,
    t: &Theme,
    peer: &str,
    peer_av: Avatar,
    me: Avatar,
    rtt_ms: Option<f32>,
    transfers: &[Transfer],
    settings: &Settings,
    reduce: bool,
) -> Option<(XferId, FileAction)> {
    let mut action = None;
    let ctx = ui.ctx().clone();
    let full = ui.max_rect();
    let w = full.width().min(640.0);
    let col = Rect::from_min_size(pos2(full.center().x - w / 2.0, full.top()), vec2(w, full.height()));
    let mut ui = ui.new_child(UiBuilder::new().max_rect(col).layout(Layout::top_down(Align::Center)));
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.add_space(28.0);

    // [this PC] ── live link ── [phone]
    let av = 56.0;
    let (row, _) = ui.allocate_exact_size(vec2(w, av), Sense::hover());
    let a = Rect::from_center_size(pos2(row.center().x - 120.0, row.center().y), Vec2::splat(av));
    let b = Rect::from_center_size(pos2(row.center().x + 120.0, row.center().y), Vec2::splat(av));
    let p = ui.painter();
    sig::avatar(p, a, t, &me);
    sig::avatar(p, b, t, &peer_av);
    let lr = Rect::from_x_y_ranges((a.right() + 10.0)..=(b.left() - 10.0), (row.center().y - 6.0)..=(row.center().y + 6.0));
    sig::link(p, lr, t, &Link::new(LinkState::Live { rtt_ms, fps: 0.0 }, Some(me.color), Some(peer_av.color), t.bg).reduce_motion(reduce));
    ui.add_space(14.0);
    ui.label(t.ty.heading.rich(&format!("Files with {peer}"), t.ink));
    ui.add(egui::Label::new(t.ty.caption.rich(&format!("{peer} isn't sharing its screen. Files still go both ways."), t.ink2)).wrap());
    ui.add_space(18.0);

    // Drop zone. Files dropped anywhere in the window are sent (handle_drops).
    let mut hovered = ui.input(|i| i.raw.hovered_files.len());
    if hovered == 0 && preview_drop() {
        hovered = 2;
    }
    let k = ctx.animate_bool_with_time(ui.scope_id().with("files-drop"), hovered > 0, 0.12);
    let (zone, _) = ui.allocate_exact_size(vec2(w, 148.0), Sense::hover());
    let p = ui.painter();
    let r = t.shape.row_r as f32;
    p.rect_filled(zone, CornerRadius::same(t.shape.row_r), mix(t.sunk, t.accent_tint, k));
    widgets::dashed_rounded_rect(p, zone.shrink(1.0), r, Stroke::new(if k > 0.0 { 2.0 } else { 1.5 }, mix(t.rule_strong, t.drop_outline, k)), 8.0, 5.0);
    let tile = Rect::from_center_size(pos2(zone.center().x, zone.top() + 44.0), Vec2::splat(44.0));
    p.rect_filled(tile, CornerRadius::same(12), if k > 0.0 { t.surface } else { t.accent_tint });
    icons::paint(p, Icon::Download, tile.shrink(11.0), t.accent);
    let title = if hovered > 0 { format!("Drop to send to {peer}") } else { format!("Drop files here to send them to {peer}") };
    // Centred galleys are laid out around x = 0: paint them at the centre line.
    let g = t.ty.row.sized(15.0).galley_centered(&ctx, &title, t.ink, w - 40.0);
    let gy = tile.bottom() + 12.0;
    let gh = g.size().y;
    p.galley(pos2(zone.center().x, gy), g, t.ink);
    let dl = settings.effective_download_dir();
    let sub = format!("Files from {peer} are saved to {}.", short_dir(&dl));
    let g2 = t.ty.small.galley_centered(&ctx, &sub, t.ink2, w - 40.0);
    p.galley(pos2(zone.center().x, gy + gh + 4.0), g2, t.ink2);
    ui.add_space(22.0);

    // This session's transfers, newest first.
    let mut list = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(pos2(col.left(), ui.cursor().top()), col.max)).layout(Layout::top_down(Align::Min)));
    list.label(t.ty.label.rich("Transfers", t.ink3));
    list.add_space(6.0);
    let footer = 40.0;
    egui::ScrollArea::vertical().auto_shrink([false, true]).max_height((list.available_height() - footer).max(80.0)).show(&mut list, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        if transfers.is_empty() {
            ui.label(t.ty.caption.rich("Nothing yet.", t.ink2));
        }
        for tr in transfers.iter().rev() {
            action = transfer_row(ui, t, tr, peer, peer_av, me, reduce).or(action);
        }
    });
    if transfers.iter().any(Transfer::running) {
        // Speed, time left and the stall timer move without new events.
        ctx.request_repaint_after(Duration::from_millis(500));
    }
    // Only the phone can share its screen again (it needs its own consent).
    let hint = format!("To see {peer}'s screen again, tap Share screen in MyDesk on {peer}.");
    let g = t.ty.small.galley_centered(&ctx, &hint, t.ink3, w);
    ui.painter().galley(pos2(col.center().x, col.bottom() - g.size().y - 4.0), g, t.ink3);
    action
}

/// One transfer card. Running ones carry Pause / Resume and Cancel; the
/// click is returned for the caller to send.
pub(super) fn transfer_row(
    ui: &mut egui::Ui,
    t: &Theme,
    tr: &Transfer,
    peer: &str,
    peer_av: Avatar,
    me: Avatar,
    reduce: bool,
) -> Option<(XferId, FileAction)> {
    let incoming = matches!(tr.xfer, XferId::In(_));
    let (from, to) = if incoming { (peer_av, me) } else { (me, peer_av) };
    let boxed = t.section_cards;
    let mut action = None;
    match &tr.state {
        TransferState::Running => {
            let frame = if boxed {
                Frame::new()
                    .fill(if t.shape.lip > 0.0 { t.bg } else { t.raised })
                    .stroke(Stroke::new(if t.shape.lip > 0.0 { 0.0 } else { 1.0 }, t.rule))
                    .corner_radius(CornerRadius::same(t.shape.row_r))
                    .inner_margin(Margin::same(14))
            } else {
                Frame::NONE.inner_margin(Margin { left: 0, right: 0, top: 4, bottom: 6 })
            };
            let active = tr.status == FileStatus::Active;
            let paused = matches!(tr.status, FileStatus::Paused { .. });
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                let f = if tr.total == 0 { 0.0 } else { tr.done as f32 / tr.total as f32 };
                ui.horizontal(|ui| {
                    let size = format!("{} of {}", widgets::human_bytes(tr.done), widgets::human_bytes(tr.total));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if widgets::icon_button(ui, t, Icon::Close, "Cancel").clicked() {
                            action = Some((tr.xfer, FileAction::Cancel));
                        }
                        let (icon, tip, a) = if paused {
                            (Icon::Play, "Resume", FileAction::Resume)
                        } else {
                            (Icon::Pause, "Pause", FileAction::Pause)
                        };
                        if widgets::icon_button(ui, t, icon, tip).clicked() {
                            action = Some((tr.xfer, a));
                        }
                        ui.add_space(6.0);
                        ui.label(t.ty.mono_small.rich(&size, t.ink2));
                        ui.add_space(6.0);
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(t.ty.row.rich(&tr.name, t.ink)).truncate());
                        });
                    });
                });
                // [sender] ── link (Transfer) ── [receiver]  62%
                let h = 22.0;
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                let p = ui.painter();
                let started = tr.status != FileStatus::Waiting;
                let pct_text = if started { format!("{:.0}%", f * 100.0) } else { String::new() };
                // Moving only while data moves; a waiting, queued or paused file sits still and greyer.
                let pct_color = if active { t.accent_ink } else { t.ink3 };
                let pct = t.ty.mono_small.weight(600).galley(ui.ctx(), &pct_text, pct_color, None);
                let pct_w = 38.0;
                let a = Rect::from_min_size(row.min, Vec2::splat(h));
                let b = Rect::from_min_size(pos2(row.right() - pct_w - h, row.top()), Vec2::splat(h));
                sig::avatar(p, a, t, &from);
                sig::avatar(p, b, t, &to);
                let lr = Rect::from_x_y_ranges((a.right() + 6.0)..=(b.left() - 6.0), row.y_range());
                let ground = if boxed { t.raised } else { t.surface };
                let link = Link::new(LinkState::Transfer(f), Some(from.color), Some(to.color), ground).reduce_motion(reduce || !active);
                sig::link(p, lr, t, &link);
                p.galley(pos2(row.right() - pct.size().x, row.center().y - pct.size().y / 2.0), pct, pct_color);
                let now = std::time::Instant::now();
                let color = if tr.stalled_for(now).is_some() { t.stop_text } else { t.ink2 };
                ui.label(t.ty.small.rich(&tr.status(peer, now), color));
            });
            if !boxed {
                widgets::rule(ui, t);
            }
        }
        TransferState::Done(_) | TransferState::Failed(_) | TransferState::Cancelled { .. } => {
            let failed = matches!(tr.state, TransferState::Failed(_));
            let cancelled = matches!(tr.state, TransferState::Cancelled { .. });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                let p = ui.painter();
                if failed {
                    p.circle_filled(r.center(), 11.0, t.caution_bg);
                    icons::paint(p, Icon::Close, r.shrink(6.0), t.stop_text);
                } else if cancelled {
                    // Grey, not red: a cancel is a choice, not a failure.
                    p.circle_filled(r.center(), 11.0, t.sunk);
                    icons::paint(p, Icon::Close, r.shrink(6.0), t.ink3);
                } else {
                    p.circle_filled(r.center(), 11.0, t.online_bg);
                    icons::paint(p, Icon::Check, r.shrink(5.0), t.online_text);
                }
                let path = if let TransferState::Done(p) = &tr.state { p.clone() } else { None };
                let show_w = if path.is_some() { 44.0 } else { 0.0 };
                ui.allocate_ui_with_layout(vec2(ui.available_width() - show_w, 36.0), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.add(egui::Label::new(t.ty.row.rich(&tr.name, if cancelled { t.ink2 } else { t.ink })).truncate());
                    let way = if incoming { "From" } else { "To" };
                    let sub = match (&tr.state, incoming) {
                        (TransferState::Failed(e), _) => format!("Failed · {e}"),
                        (TransferState::Cancelled { by_peer: true }, _) => format!("{way} {peer} · Cancelled on {peer}"),
                        (TransferState::Cancelled { by_peer: false }, _) => format!("{way} {peer} · Cancelled"),
                        (_, true) => format!("From {peer} · {} · saved", widgets::human_bytes(tr.total)),
                        (_, false) => format!("To {peer} · {} · delivered", widgets::human_bytes(tr.total)),
                    };
                    let color = if failed {
                        t.stop_text
                    } else if cancelled {
                        t.ink3
                    } else {
                        t.ink2
                    };
                    ui.add(egui::Label::new(t.ty.small.rich(&sub, color)).truncate());
                });
                if let Some(path) = path {
                    if widgets::link(ui, t, "Show").on_hover_text("Show in folder").clicked() {
                        config::open_folder(path.parent().unwrap_or(&path));
                    }
                }
            });
        }
    }
    action
}

/// "Downloads" or the last two path components.
fn short_dir(dir: &std::path::Path) -> String {
    let parts: Vec<String> = dir.components().rev().take(2).map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    match parts.as_slice() {
        [last, ..] if last == "Downloads" => "Downloads".into(),
        [last, parent, ..] => format!("{parent}/{last}"),
        [last] => last.clone(),
        [] => dir.display().to_string(),
    }
}

/// Turn this frame's raw egui events into host input.
fn collect_input(ui: &egui::Ui, s: &mut SessionView, video: Rect, keyboard: bool, out: &mut Vec<Input>) {
    let events = ui.input(|i| i.events.clone());
    for ev in events {
        match ev {
            Event::PointerMoved(pos) => {
                if video.contains(pos) || s.dragging {
                    let (x, y) = input::normalise(pos, video);
                    out.push(Input::Pointer { x, y, buttons: s.buttons });
                }
            }
            Event::PointerButton { pos, button, pressed, .. } => {
                let bit = input::button_bit(button);
                if bit == 0 {
                    continue;
                }
                if pressed && video.contains(pos) {
                    s.buttons |= bit;
                    s.dragging = true;
                } else if !pressed && s.buttons & bit != 0 {
                    s.buttons &= !bit;
                    if s.buttons == 0 {
                        s.dragging = false;
                    }
                } else {
                    continue;
                }
                let (x, y) = input::normalise(pos, video);
                out.push(Input::Pointer { x, y, buttons: s.buttons });
            }
            Event::PointerGone => {
                s.buttons = 0;
                s.dragging = false;
            }
            Event::MouseWheel { unit, delta, .. } => {
                let over = ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| video.contains(p));
                if over {
                    if let Some((dx, dy)) = s.wheel.push(unit, delta) {
                        out.push(Input::Wheel { dx, dy });
                    }
                }
            }
            Event::Key { key, physical_key, pressed, modifiers, .. } if keyboard => {
                if input::send_as_key(key, &modifiers) {
                    if let Some(usage) = input::hid_usage(physical_key.unwrap_or(key)) {
                        out.push(Input::Key { usage, down: pressed, mods: input::hid_mods(&modifiers) });
                    }
                }
            }
            Event::Text(text) if keyboard => {
                let mods = ui.input(|i| i.modifiers);
                if !(mods.ctrl || mods.alt || mods.mac_cmd) && !text.is_empty() {
                    out.push(Input::Text(text));
                }
            }
            Event::Paste(text) if keyboard => out.push(Input::Text(text)),
            _ => {}
        }
    }
}

/// The large phone browser sits on a card, like the Files panel.
fn browser_card(ui: &mut egui::Ui, t: &Theme, add: impl FnOnce(&mut egui::Ui)) {
    let full = ui.max_rect();
    t.card_frame().corner_radius(CornerRadius::same(t.shape.card_r.max(16))).inner_margin(Margin::same(20)).show(ui, |ui| {
        ui.set_min_size(full.size() - vec2(42.0, 42.0));
        ui.set_max_size(full.size() - vec2(42.0, 42.0));
        add(ui);
    });
}
