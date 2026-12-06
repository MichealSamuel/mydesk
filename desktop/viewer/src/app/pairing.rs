//! Pairing: a full screen from the moment a phone connects until its
//! SessionDecision (`v2/a/PcPairing.dc.html`), with the theme's pairing hero.

use eframe::egui::{self, vec2, Align, CornerRadius, Frame, Layout, Margin, Stroke};

use super::chrome::spinner;
use super::MyDeskApp;
use crate::backend::Cmd;
use crate::icons::{self, Icon};
use crate::sig::{self, Hero, HeroPhase, Presence};
use crate::theme::Theme;
use crate::widgets::{self, Btn};

impl MyDeskApp {
    pub(super) fn pairing_screen(&mut self, ui: &mut egui::Ui, t: &'static Theme) {
        self.header(ui, t, Some(if t.numbered_sections { "Pairing" } else { "Pairing a new device" }));
        let Some(pv) = &self.pairing else { return };
        let reduce = self.reduce_motion();
        let phase = pv.phase;
        let peer = pv.peer.clone();
        let appear_dur = t.appear_secs;
        let appear = if reduce { 1.0 } else { (pv.since.elapsed().as_secs_f32() / appear_dur).min(1.0) };
        let allow = pv.allowed_at.map_or(0.0, |a| (a.elapsed().as_secs_f32() / super::ALLOW_HOLD.as_secs_f32()).min(1.0));
        let phone_presence = match phase {
            HeroPhase::Searching => Presence::Offline,
            HeroPhase::Pending if peer.newly_paired => Presence::Pending,
            HeroPhase::Pending => Presence::Online,
            HeroPhase::Allowed => Presence::Online,
        };
        let platform = match peer.platform {
            mydesk_core::proto::Platform::Android => "Android",
            mydesk_core::proto::Platform::Ios => "iOS",
            _ => "Device",
        };
        let phone_sub = match phase {
            HeroPhase::Searching => "Paired · looking for it".to_string(),
            _ if peer.newly_paired => format!("New · {platform}"),
            _ => format!("Paired · {platform}"),
        };
        let mut cancel = false;

        egui::CentralPanel::default().frame(Frame::NONE.fill(t.bg)).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let avail = ui.available_width();
                let max = t.pairing_max_w;
                let content = (avail - 80.0).min(max - 80.0);
                let side = ((avail - content) / 2.0).max(0.0);
                ui.add_space(if t.pairing_centered { 32.0 } else { 44.0 });
                ui.horizontal_top(|ui| {
                    ui.add_space(side - ui.spacing().item_spacing.x);
                    ui.vertical(|ui| {
                        ui.set_width(content);
                        ui.spacing_mut().item_spacing.y = 10.0;
                        let layout = if t.pairing_centered { Layout::top_down(Align::Center) } else { Layout::top_down(Align::Min) };
                        ui.with_layout(layout, |ui| {
                            let eyebrow = match phase {
                                HeroPhase::Searching => "Paired device · reconnecting".to_string(),
                                _ if peer.newly_paired => "New device · scanned your code just now".to_string(),
                                _ => "Paired device · connected just now".to_string(),
                            };
                            ui.label(t.ty.label.rich(&eyebrow, t.ink3));
                            let title = match phase {
                                HeroPhase::Searching => format!("Connecting to {}…", peer.name),
                                HeroPhase::Pending => format!("{} is asking to connect", peer.name),
                                HeroPhase::Allowed => format!("{} is connected", peer.name),
                            };
                            ui.add(egui::Label::new(t.ty.display.rich(&title, t.ink)).wrap());
                            let body = match phase {
                                HeroPhase::Searching => "Looking for it on your local network. If it doesn't appear, open MyDesk on it.",
                                HeroPhase::Allowed => "Allowed on the phone. The two devices are linked; the session starts now.",
                                _ => "Check that the fingerprint matches on both screens. Nothing is shared until you tap Allow on the phone.",
                            };
                            ui.allocate_ui_with_layout(vec2(620.0f32.min(content), 0.0), layout, |ui| {
                                ui.add(egui::Label::new(t.ty.body.sized(16.0).rich(body, t.ink2)).wrap());
                            });
                        });
                        ui.add_space(18.0);

                        let me = self.me();
                        let hero = Hero {
                            pc_name: &self.settings.device_name,
                            pc: me,
                            phone_name: &peer.name,
                            phone_sub: &phone_sub,
                            phone: Self::peer_avatar(&peer, phone_presence),
                            fingerprint: &self.fingerprint,
                            phase,
                            appear,
                            allow,
                            reduce_motion: reduce,
                        };
                        sig::pairing_hero(ui, t, &hero);
                        ui.add_space(18.0);

                        // Status and Cancel.
                        let (text, sub) = match phase {
                            HeroPhase::Searching => (format!("Looking for {}…", peer.name), "Both devices need to be on the same network."),
                            HeroPhase::Pending => ("Waiting for you to tap Allow on the phone…".to_string(), "Nothing is shared until you do. Not your phone? Cancel."),
                            HeroPhase::Allowed => ("Allowed on the phone. Starting the session…".to_string(), "Encrypted end to end, on this network only."),
                        };
                        let boxed = t.section_cards;
                        let frame = if boxed {
                            Frame::new()
                                .fill(t.raised)
                                .stroke(Stroke::new(1.0, t.rule))
                                .corner_radius(CornerRadius::same(t.shape.row_r + 2))
                                .shadow(t.card_shadow())
                                .inner_margin(Margin { left: 18, right: 14, top: 12, bottom: 12 })
                        } else {
                            Frame::NONE
                        };
                        let w = if boxed { content.min(640.0) } else { content };
                        let layout = if t.pairing_centered { Layout::top_down(Align::Center) } else { Layout::top_down(Align::Min) };
                        ui.with_layout(layout, |ui| {
                            frame.show(ui, |ui| {
                                ui.set_width(w - if boxed { 34.0 } else { 0.0 });
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                    if phase == HeroPhase::Allowed {
                                        let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(22.0), egui::Sense::hover());
                                        ui.painter().circle_filled(r.center(), 11.0, t.online_bg);
                                        icons::paint(ui.painter(), Icon::Check, r.shrink(5.0), t.online_text);
                                    } else {
                                        spinner(ui, t, 22.0, reduce);
                                    }
                                    let btn_w = 110.0;
                                    ui.allocate_ui_with_layout(vec2(ui.available_width() - btn_w - 12.0, 40.0), Layout::top_down(Align::Min), |ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        if !boxed {
                                            ui.add_space(9.0);
                                        }
                                        ui.label(t.ty.row.sized(15.0).weight(if boxed { 600 } else { 500 }).rich(&text, t.ink));
                                        if boxed {
                                            ui.label(t.ty.caption.rich(sub, t.ink2));
                                        }
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let enabled = phase != HeroPhase::Allowed;
                                        if Btn::new(widgets::Kind::Secondary, "Cancel").large().width(96.0).enabled(enabled).show(ui, t).clicked() {
                                            cancel = true;
                                        }
                                    });
                                });
                            });
                            if phase == HeroPhase::Pending {
                                ui.add_space(6.0);
                                ui.label(t.ty.caption.rich(
                                    "Fingerprints don't match? Cancel. Someone else on this network may be trying to pair.",
                                    t.ink3,
                                ));
                            }
                        });
                    });
                });
                ui.add_space(40.0);
            });
        });
        if cancel {
            self.backend.send(Cmd::Cancel);
            self.pairing = None;
        }
    }
}
