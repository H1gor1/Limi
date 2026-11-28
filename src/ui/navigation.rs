use super::{details::Page, theme::*, App};
use egui::{Align, Button, Frame, Layout, Margin, RichText, Stroke, Ui};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Destination {
    Overview,
    Desk,
    Sharing,
    Settings,
}

impl Destination {
    const ALL: [Self; 4] = [Self::Overview, Self::Desk, Self::Sharing, Self::Settings];

    fn label(self) -> &'static str {
        match self {
            Self::Overview => "Visão geral",
            Self::Desk => "Minha mesa",
            Self::Sharing => "Compartilhar",
            Self::Settings => "Preferências",
        }
    }

    fn tabs(self) -> &'static [Page] {
        match self {
            Self::Overview => &[Page::Home],
            Self::Desk => &[Page::Screens, Page::Devices],
            Self::Sharing => &[Page::Clipboard, Page::Audio, Page::Files],
            Self::Settings => &[Page::Input, Page::General],
        }
    }

    fn containing(page: Page) -> Self {
        Self::ALL
            .into_iter()
            .find(|section| section.tabs().contains(&page))
            .unwrap_or(Self::Overview)
    }
}

impl App {
    pub(super) fn top_bar(&mut self, ui: &mut Ui) {
        let desktop = ui.available_width() >= 780.0;
        ui.horizontal(|ui| {
            ui.add(egui::Image::new((self.brand.id(), egui::vec2(36.0, 36.0))).corner_radius(12));
            ui.label(RichText::new("Limi").font(semibold(28.0)));
            if desktop {
                ui.add_space(36.0);
                self.destinations(ui);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button("Ações", |ui| {
                    if ui.button("Adicionar computador").clicked() {
                        ui.close();
                        self.add_computer();
                    }
                    let label = if self.core.active() {
                        "Pausar compartilhamento"
                    } else {
                        "Retomar compartilhamento"
                    };
                    if ui.button(label).clicked() {
                        ui.close();
                        self.toggle_pause();
                    }
                    if ui
                        .add_enabled(
                            self.core.input_focus().is_some(),
                            Button::new("Recuperar mouse e teclado"),
                        )
                        .clicked()
                    {
                        self.take_back();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Sair do Limi").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        });
        if !desktop {
            ui.add_space(8.0);
            self.destinations(ui);
        }
    }

    fn destinations(&mut self, ui: &mut Ui) {
        let current = Destination::containing(self.page);
        Frame::new()
            .fill(NAV)
            .corner_radius(15)
            .inner_margin(Margin::same(4))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for section in Destination::ALL {
                        let active = current == section;
                        let item = Button::new(
                            RichText::new(section.label())
                                .font(semibold(15.0))
                                .color(if active { SURFACE } else { INK }),
                        )
                        .min_size(egui::vec2(0.0, 35.0))
                        .corner_radius(11)
                        .fill(if active { INK } else { NAV })
                        .stroke(Stroke::NONE);
                        let response = ui.add(item);
                        focus(ui, &response);
                        if response.clicked() && !active {
                            self.page = section.tabs()[0];
                        }
                    }
                });
            });
    }

    pub(super) fn local_tabs(&mut self, ui: &mut Ui) {
        let section = Destination::containing(self.page);
        if section == Destination::Overview {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for page in section.tabs() {
                let active = self.page == *page;
                let response = ui.add(
                    Button::new(
                        RichText::new(page.label())
                            .font(semibold(14.0))
                            .color(if active { ACCENT } else { MUTED }),
                    )
                    .fill(if active { SELECTION } else { CANVAS })
                    .stroke(Stroke::NONE)
                    .corner_radius(16),
                );
                focus(ui, &response);
                if response.clicked() {
                    self.page = *page;
                }
            }
        });
        ui.add_space(18.0);
    }

    pub(super) fn toggle_pause(&mut self) {
        self.enqueue(|core| core.update_settings(|settings| settings.paused = !settings.paused));
    }
}
