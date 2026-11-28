use super::{button, caption, card, feature, heading, settings, App, SOFT, SURFACE, WARNING};
use crate::config::{PassMode, Settings};
use crate::core::PeerView;
use egui::Ui;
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
            Self::Home => "Visão geral",
            Self::Screens => "Posição das telas",
            Self::Devices => "Computadores",
            Self::Clipboard => "Copiar e colar",
            Self::Input => "Mouse e teclado",
            Self::Audio => "Áudio",
            Self::Files => "Arquivos",
            Self::General => "Sistema",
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
                ui.heading("Posição das telas");
                caption(ui, "Posicione os computadores como estão na sua mesa para mover o cursor entre eles.");
                ui.add_space(12.0);
                let local = self.core.my_name();
                self.computers(ui, &local, selected_peer);
                ui.add_space(16.0);
                card(SURFACE).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    heading(ui, "Dimensões da tela");
                    let monitors = self.core.my_monitors.lock().unwrap();
                    caption(
                        ui,
                        format!(
                            "{} monitor(es) detectado(s) neste computador",
                            monitors.len()
                        ),
                    );
                    drop(monitors);
                    if settings.screen_w > 0 {
                        caption(
                            ui,
                            format!(
                                "Dimensões configuradas: {} × {} px",
                                settings.screen_w, settings.screen_h
                            ),
                        );
                    } else {
                        caption(ui, "Dimensões detectadas automaticamente");
                    }
                    if button(ui, "Ajustar dimensões", false).clicked() {
                        self.settings =
                            Some(settings::Draft::new(&self.core, settings::Edit::Screen));
                    }
                });
            }
            Page::Devices => {
                ui.heading("Computadores");
                caption(
                    ui,
                    "Veja seus computadores pareados e escolha com qual compartilhar.",
                );
                ui.add_space(12.0);
                card(SURFACE).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    heading(ui, &self.core.my_name());
                    caption(ui, "Este computador");
                    if peers.is_empty() {
                        ui.separator();
                        caption(ui, "Nenhum computador conectado");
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
                                    "Conectado"
                                } else {
                                    "Desconectado"
                                },
                            );
                            if button(ui, "Remover", false).clicked() {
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
                            caption(ui, format!("Tela: {w} × {h} px"));
                        }
                    }
                    ui.add_space(8.0);
                    if button(ui, "Adicionar computador", true).clicked() {
                        self.add_computer();
                    }
                });
            }
            Page::Clipboard | Page::Audio => {
                let audio = page == Page::Audio;
                ui.heading(if audio {
                    "Áudio"
                } else {
                    "Área de transferência"
                });
                caption(
                    ui,
                    if audio {
                        "Ouça neste computador o áudio do computador selecionado."
                    } else {
                        "Compartilhe conteúdo copiado entre seus computadores."
                    },
                );
                ui.add_space(12.0);
                card(SURFACE).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let Some(peer) = selected_peer else {
                        caption(ui, "Adicione um computador para começar a compartilhar.");
                        if button(ui, "Adicionar computador", true).clicked() {
                            self.add_computer();
                        }
                        return;
                    };
                    heading(ui, &peer.name);
                    caption(
                        ui,
                        if peer.connected {
                            "Conectado"
                        } else {
                            "Desconectado"
                        },
                    );
                    ui.separator();
                    if audio && !crate::audio::supported() {
                        caption(
                            ui,
                            "O compartilhamento de áudio está disponível na versão para Linux.",
                        );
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
                            "Compartilhar áudio"
                        } else {
                            "Sincronizar área de transferência"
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
                        caption(ui, "Retome o compartilhamento para alterar esta opção.");
                    }
                    if audio {
                        let incoming = self.core.audio_from.lock().unwrap().clone();
                        let outgoing = self.core.audio_to.lock().unwrap().clone();
                        if let Some((name, _)) = incoming.filter(|(_, received)| {
                            received.elapsed() < std::time::Duration::from_secs(2)
                        }) {
                            caption(ui, format!("Reproduzindo áudio de {name}"));
                        } else if !outgoing.is_empty() {
                            caption(ui, format!("Enviando áudio para {}", outgoing.join(", ")));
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
                            "Texto"
                        } else {
                            &info.summary
                        };
                        caption(
                            ui,
                            format!(
                                "Última sincronização: {content} · {} · há {} s",
                                info.from,
                                info.at.elapsed().as_secs()
                            ),
                        );
                    }
                });
            }
            Page::Input => {
                ui.heading("Mouse e teclado");
                caption(ui, "Escolha como o ponteiro passa de uma tela para outra.");
                ui.add_space(12.0);
                card(SURFACE).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if !crate::input::supported() {
                        caption(ui, crate::input::permission_report().1);
                        return;
                    }
                    if feature(ui, "Compartilhar mouse e teclado", settings.input, true) {
                        let value = !settings.input;
                        self.enqueue(move |core| core.update_settings(|s| s.input = value));
                    }
                    ui.separator();
                    ui.label("Modo de passagem");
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
                        .checkbox(&mut corners, "Evitar passagem nos cantos")
                        .changed()
                    {
                        self.enqueue(move |core| core.update_settings(|s| s.corners = corners));
                    }
                    let mut speed = settings.mouse_speed;
                    if ui
                        .add(
                            egui::Slider::new(&mut speed, 0.3..=3.0).text("Velocidade do ponteiro"),
                        )
                        .changed()
                    {
                        self.enqueue(move |core| core.update_settings(|s| s.mouse_speed = speed));
                    }
                    if !self.core.input_ok.load(Ordering::Relaxed) {
                        ui.separator();
                        ui.colored_label(WARNING, self.core.input_status.lock().unwrap().clone());
                        if button(ui, "Ver permissões", false).clicked() {
                            self.settings = Some(settings::Draft::new(
                                &self.core,
                                settings::Edit::Permissions,
                            ));
                        }
                    }
                    caption(ui, "Ctrl + Alt + F12 traz o mouse e teclado de volta.");
                });
            }
            Page::Files => {
                ui.heading("Arquivos");
                caption(ui, "Envie arquivos e acompanhe a transferência.");
                ui.add_space(12.0);
                card(SURFACE).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if let Some(peer) = selected_peer {
                        heading(ui, &peer.name);
                        caption(
                            ui,
                            if peer.connected {
                                "Conectado"
                            } else {
                                "Desconectado"
                            },
                        );
                        let response = ui
                            .add_enabled_ui(
                                peer.connected && !settings.paused && !self.choosing,
                                |ui| {
                                    button(
                                        ui,
                                        if self.choosing {
                                            "Escolhendo arquivo…"
                                        } else {
                                            "Enviar arquivo"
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
                            caption(ui, "Você também pode soltar um arquivo na janela.");
                        }
                    } else {
                        caption(ui, "Adicione um computador para enviar arquivos.");
                    }
                    ui.separator();
                    heading(ui, "Arquivos recebidos");
                    caption(ui, &settings.downloads);
                    if button(ui, "Abrir pasta de arquivos", false).clicked() {
                        self.open_downloads(settings);
                    }
                    if button(ui, "Alterar pasta", false).clicked() {
                        self.settings =
                            Some(settings::Draft::new(&self.core, settings::Edit::Downloads));
                    }
                });
            }
            Page::General => {
                ui.heading("Geral");
                ui.add_space(12.0);
                card(SOFT).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    heading(ui, &self.core.my_name());
                    caption(ui, "Nome exibido aos computadores pareados");
                    if button(ui, "Editar nome", false).clicked() {
                        self.settings =
                            Some(settings::Draft::new(&self.core, settings::Edit::Name));
                    }
                    ui.separator();
                    heading(ui, "Diagnóstico");
                    caption(
                        ui,
                        format!(
                            "Limi {} · {}",
                            env!("CARGO_PKG_VERSION"),
                            std::env::consts::OS
                        ),
                    );
                    caption(
                        ui,
                        format!("Porta TCP: {}", *self.core.port.lock().unwrap()),
                    );
                    ui.collapsing("Registro da sessão", |ui| {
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
            }
        }
    }
}

fn mode_label(mode: PassMode) -> &'static str {
    match mode {
        PassMode::Push => "Ao empurrar a borda",
        PassMode::Touch => "Ao encostar na borda",
        PassMode::Ctrl => "Ao encostar segurando Ctrl",
    }
}
