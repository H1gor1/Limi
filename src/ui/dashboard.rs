use super::{details::Page, theme::*, App};
use crate::config::Settings;
use crate::core::PeerView;
use egui::{Align, Color32, Frame, Layout, Margin, RichText, Sense, Stroke, Ui};
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuickAction {
    Pause,
    Clipboard,
    Audio,
    File,
}

impl App {
    pub(super) fn overview(&mut self, ui: &mut Ui, settings: &Settings, peer: Option<&PeerView>) {
        let compact = ui.available_width() < 560.0;
        Frame::new()
            .fill(FOREST)
            .corner_radius(30)
            .inner_margin(if compact {
                Margin::symmetric(20, 15)
            } else {
                Margin::symmetric(28, 24)
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let show_art = ui.available_width() >= 540.0;
                ui.horizontal_top(|ui| {
                    let width = ui.available_width() - if show_art { 226.0 } else { 0.0 };
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(width);
                            self.connection(ui, settings, peer, compact);
                        },
                    );
                    if show_art {
                        self.hero_art(ui);
                    }
                });
            });

        ui.add_space(if compact { 12.0 } else { 20.0 });
        heading(ui, "Quick actions");
        ui.add_space(4.0);
        ui.push_id("quick-actions", |ui| {
            let tile_count = if ui.available_width() >= 726.0 { 4 } else { 2 };
            for row in [
                QuickAction::Pause,
                QuickAction::Clipboard,
                QuickAction::Audio,
                QuickAction::File,
            ]
            .chunks(tile_count)
            {
                ui.columns(tile_count, |columns| {
                    for (column, &action) in columns.iter_mut().zip(row) {
                        self.quick_action(column, action, settings, peer, compact);
                    }
                });
                ui.add_space(if compact { 2.0 } else { 6.0 });
            }
        });

        if let Some(progress) = peer.and_then(|computer| self.core.transfer_status(&computer.id)) {
            card(SURFACE).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(progress.name).truncate());
                ui.add(egui::ProgressBar::new(progress.ratio).text(progress.description));
            });
        } else if settings.input
            && !settings.paused
            && crate::input::supported()
            && !self.core.input_ok.load(Ordering::Relaxed)
        {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(WARNING, "Grant input permissions to move between screens.");
                if button(ui, "View permissions", false).clicked() {
                    self.page = Page::Input;
                }
            });
        }
    }

    fn connection(
        &mut self,
        ui: &mut Ui,
        settings: &Settings,
        peer: Option<&PeerView>,
        compact: bool,
    ) {
        let (status, tone) = if settings.paused {
            ("Sharing paused", PEACH)
        } else if peer.is_some_and(|computer| computer.connected) {
            ("Computers connected", LIME)
        } else if peer.is_some() {
            ("Connection lost", PEACH)
        } else {
            ("No computer connected", LAVENDER)
        };
        ui.colored_label(tone, status);
        ui.label(
            RichText::new("Your connection")
                .font(semibold(if compact { 32.0 } else { 39.0 }))
                .color(SURFACE),
        );
        ui.add_space(if compact { 3.0 } else { 7.0 });
        let local = self.core.my_name();
        ui.horizontal_wrapped(|ui| {
            endpoint(ui, "This computer", &local);
            ui.add_space(8.0);
            let (line, _) = ui.allocate_exact_size(egui::vec2(30.0, 24.0), Sense::hover());
            ui.painter()
                .hline(line.x_range(), line.center().y, Stroke::new(1.3, tone));
            ui.add_space(8.0);
            endpoint(
                ui,
                "Other computer",
                peer.map_or("Waiting to pair", |computer| computer.name.as_str()),
            );
        });
        ui.add_space(if compact { 7.0 } else { 12.0 });
        ui.horizontal_wrapped(|ui| {
            if let Some(computer) = peer {
                if hero_button(ui, "Arrange screens", true) {
                    self.page = Page::Screens;
                }
                if hero_button(
                    ui,
                    if computer.connected {
                        "Add computer"
                    } else {
                        "View computers"
                    },
                    false,
                ) {
                    if computer.connected {
                        self.add_computer();
                    } else {
                        self.page = Page::Devices;
                    }
                }
            } else if hero_button(ui, "Add computer", true) {
                self.add_computer();
            }
        });
    }

    fn hero_art(&self, ui: &mut Ui) {
        ui.add_space(10.0);
        let (box_rect, _) = ui.allocate_exact_size(egui::vec2(202.0, 204.0), Sense::hover());
        let center = box_rect.center();
        let painter = ui.painter_at(box_rect);
        let line = Stroke::new(1.0, Color32::from_rgb(82, 116, 103));
        painter.circle_stroke(center, 91.0, line);
        painter.circle_stroke(center, 99.0, line);
        painter.circle_filled(center + egui::vec2(73.0, -61.0), 5.0, LIME);
        painter.circle_filled(center + egui::vec2(-81.0, 50.0), 3.5, LAVENDER);
        let mark = egui::Rect::from_center_size(center, egui::vec2(152.0, 152.0));
        egui::Image::new((self.brand.id(), mark.size()))
            .corner_radius(42)
            .paint_at(ui, mark);
    }

    fn quick_action(
        &mut self,
        ui: &mut Ui,
        tile: QuickAction,
        settings: &Settings,
        peer: Option<&PeerView>,
        compact: bool,
    ) {
        let available = peer.is_some_and(|computer| computer.connected) && !settings.paused;
        let clipboard = peer.is_some_and(|computer| self.core.peer_clipboard(&computer.id));
        let audio = crate::audio::supported()
            && peer.is_some_and(|computer| self.core.peer_audio(&computer.id));
        let (title, state, action, enabled, fill) = match tile {
            QuickAction::Pause => (
                "Sharing",
                if settings.paused {
                    "Paused"
                } else if available {
                    "Active"
                } else {
                    "Ready"
                },
                if settings.paused { "Resume" } else { "Pause" },
                true,
                LAVENDER_WASH,
            ),
            QuickAction::Clipboard => (
                "Clipboard",
                share_state(available, clipboard),
                if clipboard { "Disable" } else { "Enable" },
                available,
                SOFT,
            ),
            QuickAction::Audio => (
                "Audio",
                share_state(available && crate::audio::supported(), audio),
                if audio { "Disable" } else { "Enable" },
                available && crate::audio::supported(),
                SOFT,
            ),
            QuickAction::File => (
                "Files",
                if self.choosing {
                    "File picker open"
                } else if available {
                    "Ready to send"
                } else {
                    "Unavailable"
                },
                "Send file",
                available && !self.choosing,
                PEACH,
            ),
        };
        card(fill)
            .inner_margin(Margin::same(if compact { 10 } else { 14 }))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let header = ui.label(RichText::new(title).font(semibold(16.0)));
                caption(ui, state);
                let response = ui
                    .add_enabled_ui(enabled, |ui| button(ui, action, tile == QuickAction::Pause))
                    .inner
                    .labelled_by(header.id);
                if !response.clicked() {
                    return;
                }
                let id = peer.map(|computer| computer.id.clone());
                match (tile, id) {
                    (QuickAction::Pause, _) => self.toggle_pause(),
                    (QuickAction::Clipboard, Some(id)) => {
                        self.enqueue(move |core| core.set_peer_clipboard(&id, !clipboard))
                    }
                    (QuickAction::Audio, Some(id)) => {
                        self.enqueue(move |core| core.set_peer_audio(&id, !audio))
                    }
                    (QuickAction::File, Some(id)) => self.pick_file(id, ui.ctx().clone()),
                    _ => {}
                }
            });
    }
}

fn share_state(available: bool, on: bool) -> &'static str {
    if !available {
        "Unavailable"
    } else if on {
        "Enabled"
    } else {
        "Disabled"
    }
}

fn endpoint(ui: &mut Ui, label: &str, name: &str) {
    ui.vertical(|ui| {
        ui.colored_label(LIME, RichText::new(label).small());
        ui.label(RichText::new(name).font(semibold(17.0)).color(SURFACE));
    });
}

fn hero_button(ui: &mut Ui, label: &str, primary: bool) -> bool {
    let response = ui.add(
        egui::Button::new(RichText::new(label).font(semibold(15.0)).color(if primary {
            INK
        } else {
            SURFACE
        }))
        .fill(if primary { LIME } else { FOREST })
        .stroke(Stroke::new(1.0, LIME))
        .corner_radius(10),
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(3.0),
            10,
            Stroke::new(2.0, LIME),
            egui::StrokeKind::Middle,
        );
    }
    response.clicked()
}
