use super::{button, caption, focus, Work, WARNING};
use crate::config::default_downloads;
use crate::core::Core;
use crossbeam_channel::Sender;
use egui::{Context, Modal, TextEdit, Ui};

pub(super) enum Edit {
    Name,
    Screen,
    Downloads,
    Permissions,
    Remove { id: String, name: String },
}

pub(super) struct Draft {
    edit: Edit,
    first: String,
    second: String,
    notice: Option<String>,
    granting: Option<crossbeam_channel::Receiver<String>>,
}

impl Draft {
    pub(super) fn new(core: &Core, edit: Edit) -> Self {
        let (first, second) = match &edit {
            Edit::Name => (core.my_name(), String::new()),
            Edit::Screen => {
                let config = core.settings();
                if config.screen_w == 0 {
                    (String::new(), String::new())
                } else {
                    (config.screen_w.to_string(), config.screen_h.to_string())
                }
            }
            Edit::Downloads => (core.settings().downloads, String::new()),
            _ => (String::new(), String::new()),
        };
        Self {
            edit,
            first,
            second,
            notice: None,
            granting: None,
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, core: &Core, work: &Sender<Work>) -> bool {
        if let Some(result) = self.granting.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.notice = Some(result);
            self.granting = None;
        }
        let popup = Modal::new(egui::Id::new("settings")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 80.0).clamp(280.0, 430.0));
            let title = match &self.edit {
                Edit::Name => "Nome deste computador",
                Edit::Screen => "Dimensões da tela",
                Edit::Downloads => "Pasta de arquivos recebidos",
                Edit::Permissions => "Permissões de mouse e teclado",
                Edit::Remove { .. } => "Remover computador",
            };
            ui.heading(title);
            match &self.edit {
                Edit::Name => { field(ui, "Nome", &mut self.first, 360.0); }
                Edit::Screen => {
                    caption(ui, "Deixe os dois campos vazios para usar a detecção automática.");
                    ui.horizontal_wrapped(|ui| {
                        field(ui, "Largura (px)", &mut self.first, 100.0);
                        field(ui, "Altura (px)", &mut self.second, 100.0);
                    });
                }
                Edit::Downloads => { field(ui, "Caminho da pasta", &mut self.first, 360.0); }
                Edit::Permissions => {
                    let status = core.input_status.lock().unwrap().clone();
                    ui.label(status);
                    if !core.input_ok.load(std::sync::atomic::Ordering::Relaxed) {
                        caption(ui, "A liberação dá à sessão local acesso aos dispositivos de entrada do Linux.");
                        if ui.add_enabled_ui(self.granting.is_none(), |ui| button(ui, "Liberar mouse e teclado", true)).inner.clicked() {
                            let (tx, rx) = crossbeam_channel::bounded(1);
                            self.granting = Some(rx);
                            std::thread::spawn(move || { let _ = tx.send(crate::input::grant_permissions()); });
                        }
                    }
                }
                Edit::Remove { name, .. } => {
                    ui.label(format!("{name} precisará ser pareado novamente para compartilhar."));
                }
            }
            if let Some(notice) = &self.notice {
                ui.colored_label(WARNING, notice);
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if matches!(self.edit, Edit::Permissions) {
                    return button(ui, "Fechar", false).clicked();
                }
                let cancel = button(ui, "Cancelar", false).clicked();
                let label = if matches!(self.edit, Edit::Remove { .. }) { "Remover pareamento" } else { "Salvar" };
                cancel || (button(ui, label, true).clicked() && self.save(work))
            }).inner
        });
        popup.inner || popup.should_close()
    }

    fn save(&mut self, work: &Sender<Work>) -> bool {
        let action: Work = match &self.edit {
            Edit::Name => {
                let name = self.first.trim().to_owned();
                if name.is_empty() || name.chars().count() > 80 {
                    self.notice = Some("Informe um nome de 1 a 80 caracteres.".into());
                    return false;
                }
                Box::new(move |core| core.rename(name))
            }
            Edit::Screen => {
                let dimensions = match (self.first.trim(), self.second.trim()) {
                    ("", "") => Some((0, 0)),
                    (width, height) => width
                        .parse::<u32>()
                        .ok()
                        .zip(height.parse::<u32>().ok())
                        .filter(|(w, h)| (320..=32768).contains(w) && (240..=32768).contains(h)),
                };
                let Some((width, height)) = dimensions else {
                    self.notice = Some("Informe dimensões entre 320 × 240 e 32768 × 32768 px ou deixe os campos vazios.".into());
                    return false;
                };
                Box::new(move |core| {
                    core.update_settings(|settings| {
                        settings.screen_w = width;
                        settings.screen_h = height;
                    });
                    if width > 0 {
                        core.set_my_screen(width, height);
                    } else {
                        let monitors = crate::detect_monitors();
                        if monitors.is_empty() {
                            core.toast(
                                "A detecção automática de tela está indisponível nesta sessão.",
                            );
                        } else {
                            core.set_my_monitors(monitors);
                        }
                    }
                })
            }
            Edit::Downloads => {
                let path = self.first.trim();
                let path = if path.is_empty() {
                    default_downloads()
                } else {
                    path.to_owned()
                };
                Box::new(move |core| core.update_settings(|settings| settings.downloads = path))
            }
            Edit::Remove { id, .. } => {
                let id = id.clone();
                Box::new(move |core| core.forget(&id))
            }
            Edit::Permissions => return true,
        };
        if work.try_send(action).is_err() {
            self.notice = Some("O Limi está ocupado. Tente mais uma vez.".into());
            return false;
        }
        true
    }
}

fn field(ui: &mut Ui, label: &str, value: &mut String, width: f32) {
    ui.vertical(|ui| {
        let label = ui.label(label);
        let response = ui
            .add(TextEdit::singleline(value).desired_width(width))
            .labelled_by(label.id);
        focus(ui, &response);
    });
}
