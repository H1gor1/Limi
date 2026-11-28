use super::{
    button, caption, card, feature, format_bytes_progress, heading, semibold, settings, App, SOFT,
    SURFACE, WARNING,
};
use crate::config::{PassMode, Settings};
use crate::core::PeerView;
use crate::updater::UpdateState;
use egui::{RichText, Ui};
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    Home,
    Screens,
    Devices,
    Clipboard,
    Input,
    Audio,
    Files,
    General,
}

impl Page {
    pub(super) fn uses_peer_selector(self) -> bool {
        matches!(
            self,
            Self::Home | Self::Screens | Self::Clipboard | Self::Audio | Self::Files
        )
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Home => "Overview",
            Self::Screens => "Screen layout",
            Self::Devices => "Computers",
            Self::Clipboard => "Clipboard",
            Self::Input => "Mouse and keyboard",
            Self::Audio => "Audio",
            Self::Files => "Files",
            Self::General => "System",
        }
    }
}

impl App {
    pub(super) fn detail(
        &mut self,
        ui: &mut Ui,
        page: Page,
        settings: &Settings,
        peers: &[PeerView],
        selected_peer: Option<&PeerView>,
    ) {
        match page {
            Page::Home => {}
            Page::Screens => {
                ui.heading("Screen layout");
                caption(ui, "Arrange your computers to match your desk so you can move the pointer between them.");
                ui.add_space(12.0);
                let local = self.core.my_name();
                self.computers(ui, &local, selected_peer);
                ui.add_space(16.0);
                card(SURFACE).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    heading(ui, "Screen dimensions");
                    let monitors = self.core.my_monitors.lock().unwrap();
                    caption(
                        ui,
                        format!("Detected monitors on this computer: {}", monitors.len()),
                    );
                    drop(monitors);
                    if settings.screen_w > 0 {
                        caption(
                            ui,
                            format!(
                                "Configured dimensions: {} × {} px",
                                settings.screen_w, settings.screen_h
                            ),
                        );
                    } else {
                        caption(ui, "Screen dimensions detected automatically");
                    }
                    if button(ui, "Adjust dimensions", false).clicked() {
                        self.settings =
                            Some(settings::Draft::new(&self.core, settings::Edit::Screen));
                    }
                });
            }
            Page::Devices => {
                ui.heading("Computers");
                caption(
                    ui,
                    "View paired computers and choose which one to share with.",
                );
                ui.add_space(12.0);
                card(SURFACE).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    heading(ui, &self.core.my_name());
                    caption(ui, "This computer");
                    if peers.is_empty() {
                        ui.separator();
                        caption(ui, "No computer connected");
                    }
                    for peer in peers {
                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            let selected = selected_peer.is_some_and(|p| p.id == peer.id);
                            let response = ui.selectable_label(selected, &peer.name);
                            super::focus(ui, &response);
                            if response.clicked() {
                                self.selected = Some(peer.id.clone());
                            }
                            caption(
                                ui,
                                if peer.connected {
                                    "Connected"
                                } else {
                                    "Disconnected"
                                },
                            );
                            if button(ui, "Remove", false).clicked() {
                                self.settings = Some(settings::Draft::new(
                                    &self.core,
                                    settings::Edit::Remove {
                                        id: peer.id.clone(),
                                        name: peer.name.clone(),
                                    },
                                ));
                            }
                        });
                        if let Some((w, h)) = peer.screen {
                            caption(ui, format!("Screen: {w} × {h} px"));
                        }
                    }
                    ui.add_space(8.0);
                    if button(ui, "Add computer", true).clicked() {
                        self.add_computer();
                    }
                });
            }
            Page::Clipboard | Page::Audio => {
                let audio = page == Page::Audio;
                ui.heading(if audio { "Audio" } else { "Clipboard" });
                caption(
                    ui,
                    if audio {
                        "Play audio from the selected computer on this computer."
                    } else {
                        "Share copied content between your computers."
                    },
                );
                ui.add_space(12.0);
                card(SURFACE).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let Some(peer) = selected_peer else {
                        caption(ui, "Add a computer to start sharing.");
                        if button(ui, "Add computer", true).clicked() {
                            self.add_computer();
                        }
                        return;
                    };
                    heading(ui, &peer.name);
                    caption(
                        ui,
                        if peer.connected {
                            "Connected"
                        } else {
                            "Disconnected"
                        },
                    );
                    ui.separator();
                    if audio && !crate::audio::supported() {
                        caption(ui, "Audio sharing is unavailable on this system.");
                        return;
                    }
                    let on = if audio {
                        self.core.peer_audio(&peer.id)
                    } else {
                        self.core.peer_clipboard(&peer.id)
                    };
                    if feature(
                        ui,
                        if audio {
                            "Share audio"
                        } else {
                            "Sync clipboard"
                        },
                        on,
                        peer.connected && !settings.paused && (!audio || crate::audio::supported()),
                    ) {
                        let id = peer.id.clone();
                        self.enqueue(move |core| {
                            if audio {
                                core.set_peer_audio(&id, !on)
                            } else {
                                core.set_peer_clipboard(&id, !on)
                            }
                        });
                    }
                    if settings.paused {
                        caption(ui, "Resume sharing to change this setting.");
                    }
                    if audio {
                        let incoming = self.core.audio_from.lock().unwrap().clone();
                        let outgoing = self.core.audio_to.lock().unwrap().clone();
                        if let Some((name, _)) = incoming.filter(|(_, received)| {
                            received.elapsed() < std::time::Duration::from_secs(2)
                        }) {
                            caption(ui, format!("Playing audio from {name}"));
                        } else if !outgoing.is_empty() {
                            caption(ui, format!("Sending audio to {}", outgoing.join(", ")));
                        }
                        let mut volume = settings.audio_volume;
                        if ui
                            .add(egui::Slider::new(&mut volume, 0.0..=1.5).text("Volume"))
                            .changed()
                        {
                            self.enqueue(move |core| {
                                core.update_settings(|s| s.audio_volume = volume)
                            });
                        }
                    } else if let Some(info) = self.core.last_clip.lock().unwrap().clone() {
                        let content = if info.kind == "text" {
                            "Text"
                        } else {
                            &info.summary
                        };
                        caption(
                            ui,
                            format!(
                                "Last sync: {content} · {} · {} s ago",
                                info.from,
                                info.at.elapsed().as_secs()
                            ),
                        );
                    }
                });
            }
            Page::Input => {
                ui.heading("Mouse and keyboard");
                caption(ui, "Choose how the pointer moves between screens.");
                ui.add_space(12.0);
                card(SURFACE).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if !crate::input::supported() {
                        caption(ui, crate::input::permission_report().1);
                        return;
                    }
                    if feature(ui, "Share mouse and keyboard", settings.input, true) {
                        let value = !settings.input;
                        self.enqueue(move |core| core.update_settings(|s| s.input = value));
                    }
                    ui.separator();
                    ui.label("Switching mode");
                    let mut mode = settings.mode;
                    egui::ComboBox::from_id_salt("detail-pass-mode")
                        .selected_text(mode_label(mode))
                        .show_ui(ui, |ui| {
                            for value in [PassMode::Push, PassMode::Touch, PassMode::Ctrl] {
                                ui.selectable_value(&mut mode, value, mode_label(value));
                            }
                        });
                    if mode != settings.mode {
                        self.enqueue(move |core| core.update_settings(|s| s.mode = mode));
                    }
                    let mut corners = settings.corners;
                    if ui
                        .checkbox(&mut corners, "Prevent switching at screen corners")
                        .changed()
                    {
                        self.enqueue(move |core| core.update_settings(|s| s.corners = corners));
                    }
                    let mut speed = settings.mouse_speed;
                    if ui
                        .add(egui::Slider::new(&mut speed, 0.3..=3.0).text("Pointer speed"))
                        .changed()
                    {
                        self.enqueue(move |core| core.update_settings(|s| s.mouse_speed = speed));
                    }
                    if !self.core.input_ok.load(Ordering::Relaxed) {
                        ui.separator();
                        ui.colored_label(WARNING, self.core.input_status.lock().unwrap().clone());
                        if button(ui, "View permissions", false).clicked() {
                            self.settings = Some(settings::Draft::new(
                                &self.core,
                                settings::Edit::Permissions,
                            ));
                        }
                    }
                    let shortcut = if cfg!(target_os = "macos") {
                        "Press Control + Option + F12 to regain local control."
                    } else {
                        "Press Ctrl + Alt + F12 to regain local control."
                    };
                    caption(ui, shortcut);
                });
            }
            Page::Files => {
                ui.heading("Files");
                caption(ui, "Send files and track transfer progress.");
                ui.add_space(12.0);
                card(SURFACE).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if let Some(peer) = selected_peer {
                        heading(ui, &peer.name);
                        caption(
                            ui,
                            if peer.connected {
                                "Connected"
                            } else {
                                "Disconnected"
                            },
                        );
                        let response = ui
                            .add_enabled_ui(
                                peer.connected && !settings.paused && !self.choosing,
                                |ui| {
                                    button(
                                        ui,
                                        if self.choosing {
                                            "Choosing a file…"
                                        } else {
                                            "Send file"
                                        },
                                        true,
                                    )
                                },
                            )
                            .inner;
                        if response.clicked() {
                            self.pick_file(peer.id.clone(), ui.ctx().clone());
                        }
                        if let Some(progress) = self.core.transfer_status(&peer.id) {
                            ui.label(progress.name);
                            ui.add(
                                egui::ProgressBar::new(progress.ratio).text(progress.description),
                            );
                        } else {
                            caption(ui, "You can also drop a file into this window.");
                        }
                    } else {
                        caption(ui, "Add a computer to send files.");
                    }
                    ui.separator();
                    heading(ui, "Received files");
                    caption(ui, &settings.downloads);
                    if button(ui, "Open folder", false).clicked() {
                        self.open_downloads(settings);
                    }
                    if button(ui, "Change folder", false).clicked() {
                        self.settings =
                            Some(settings::Draft::new(&self.core, settings::Edit::Downloads));
                    }
                });
            }
            Page::General => {
                ui.heading("General");
                ui.add_space(12.0);
                card(SOFT).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    heading(ui, &self.core.my_name());
                    caption(ui, "Name shown to paired computers");
                    if button(ui, "Edit name", false).clicked() {
                        self.settings =
                            Some(settings::Draft::new(&self.core, settings::Edit::Name));
                    }
                    ui.separator();
                    heading(ui, "Diagnostics");
                    caption(
                        ui,
                        format!(
                            "Limi {} · {}",
                            env!("CARGO_PKG_VERSION"),
                            std::env::consts::OS
                        ),
                    );
                    caption(ui, format!("TCP port: {}", *self.core.port.lock().unwrap()));
                    ui.collapsing("Session log", |ui| {
                        let entries = self
                            .core
                            .log
                            .lock()
                            .unwrap()
                            .iter()
                            .rev()
                            .take(12)
                            .cloned()
                            .collect::<Vec<_>>();
                        for entry in entries {
                            caption(ui, entry);
                        }
                    });
                });
                ui.add_space(16.0);
                card(SURFACE).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    heading(ui, "Updates");
                    caption(
                        ui,
                        format!("Current version: {}", env!("CARGO_PKG_VERSION")),
                    );
                    let mut auto_check = settings.auto_check_updates;
                    if ui
                        .checkbox(&mut auto_check, "Check for updates automatically")
                        .changed()
                    {
                        self.enqueue(move |core| {
                            core.update_settings(|s| s.auto_check_updates = auto_check);
                        });
                    }
                    ui.separator();
                    match self.updater.state() {
                        UpdateState::Idle => {
                            if button(ui, "Check for updates", false).clicked() {
                                self.updater.check_in_background(ui.ctx().clone());
                            }
                        }
                        UpdateState::Checking => {
                            ui.add_enabled_ui(false, |ui| {
                                button(ui, "Checking for updates…", false)
                            });
                        }
                        UpdateState::UpToDate => {
                            caption(ui, "Limi is up to date.");
                            if button(ui, "Check again", false).clicked() {
                                self.updater.check_in_background(ui.ctx().clone());
                            }
                        }
                        UpdateState::Available(release) => {
                            ui.label(
                                RichText::new(format!("Limi {} is available.", release.version))
                                    .font(semibold(16.0)),
                            );
                            if !release.notes.trim().is_empty() {
                                caption(ui, truncate_notes(&release.notes, 220));
                            }
                            ui.horizontal_wrapped(|ui| {
                                if release.can_self_update
                                    && button(ui, "Download update", true).clicked()
                                {
                                    self.updater.download_in_background(ui.ctx().clone());
                                }
                                if button(ui, "Open download page", !release.can_self_update)
                                    .clicked()
                                {
                                    self.open_release_page(&release.release_url);
                                }
                            });
                            if let Some(reason) = &release.unsupported_reason {
                                caption(ui, reason);
                            }
                        }
                        UpdateState::Downloading {
                            version,
                            downloaded,
                            total,
                        } => {
                            let ratio = total
                                .filter(|t| *t > 0)
                                .map_or(0.0, |t| (downloaded as f32 / t as f32).clamp(0.0, 1.0));
                            ui.label(format!("Downloading Limi {version}…"));
                            ui.add(
                                egui::ProgressBar::new(ratio)
                                    .text(format_bytes_progress(downloaded, total)),
                            );
                        }
                        UpdateState::Ready { version } => {
                            ui.label(
                                RichText::new(format!(
                                    "Limi {version} is downloaded and ready."
                                ))
                                .font(semibold(16.0)),
                            );
                            if button(ui, "Restart to update", true).clicked() {
                                self.restart_to_update(ui.ctx());
                            }
                            caption(
                                ui,
                                "Closing and reopening Limi will also apply this update.",
                            );
                        }
                        UpdateState::Failed(error) => {
                            ui.colored_label(WARNING, error);
                            if button(ui, "Try again", false).clicked() {
                                self.updater.check_in_background(ui.ctx().clone());
                            }
                        }
                    }
                });
            }
        }
    }
}

fn truncate_notes(notes: &str, max_chars: usize) -> String {
    let clean = notes.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = clean.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn mode_label(mode: PassMode) -> &'static str {
    match mode {
        PassMode::Push => "Push against the edge",
        PassMode::Touch => "Touch the edge",
        PassMode::Ctrl => "Hold Ctrl and touch the edge",
    }
}
