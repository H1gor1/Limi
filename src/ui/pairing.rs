use std::sync::Arc;

use egui::{Color32, RichText};

use super::theme;
use crate::core::{Core, PairStep};

#[derive(Default)]
pub(super) struct Pairing {
    address: String,
}

impl Pairing {
    /// Shows the active pairing flow. The caller starts discovery before opening it.
    pub(super) fn show(&mut self, ctx: &egui::Context, core: &Arc<Core>) -> bool {
        let step = core.pair.lock().unwrap().clone();
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("pairing_modal"))
            .frame(egui::Frame::new().fill(Color32::WHITE).stroke(egui::Stroke::new(1.0, theme::BORDER)).corner_radius(16).inner_margin(24))
            .show(ctx, |ui| {
                ui.set_width(420.0_f32.min((ctx.content_rect().width() - 80.0).max(240.0)));
                ui.heading("Adicionar computador");
                ui.add_space(12.0);
                match &step {
                    PairStep::Idle | PairStep::Searching => {
                        ui.label("Abra Adicionar computador nos dois aparelhos, conectados à mesma rede.");
                        ui.add_space(16.0);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Procurando computadores…").color(theme::MUTED));
                        });
                        let mut found: Vec<_> = core.discovered.lock().unwrap().values().filter(|p| p.pairing).cloned().collect();
                        found.sort_by(|a, b| a.name.cmp(&b.name));
                        for peer in found {
                            if let Some(addr) = peer.addrs.first() {
                                ui.horizontal(|ui| {
                                    ui.label(&peer.name);
                                    if theme::button(ui, "Conectar", false).clicked() { core.dial_address(&addr.to_string()); }
                                });
                            }
                        }
                        ui.add_space(16.0);
                        ui.separator();
                        ui.add_space(12.0);
                        ui.label(RichText::new("Ou conecte pelo endereço IP").strong());
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let field = ui.add(egui::TextEdit::singleline(&mut self.address).hint_text("IP do outro computador").desired_width(245.0));
                            let submit = theme::button(ui, "Conectar", false).clicked()
                                || (field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                            if submit && !self.address.trim().is_empty() { core.dial_address(&self.address); }
                        });
                        let addrs = local_addresses();
                        if !addrs.is_empty() {
                            ui.add_space(8.0);
                            ui.label(RichText::new(format!("Endereço deste computador: {}", addrs.join(", "))).small().color(theme::MUTED));
                        }
                    }
                    PairStep::Found { name, code } => {
                        ui.label(format!("Confira se este código também aparece em {name}:"));
                        ui.add_space(16.0);
                        ui.label(RichText::new(code).size(36.0).strong().color(theme::ACCENT));
                        ui.add_space(12.0);
                        ui.label("Só confirme se os seis dígitos forem iguais nas duas telas.");
                        ui.add_space(20.0);
                        ui.horizontal(|ui| {
                            if theme::button(ui, "Os códigos são iguais", true).clicked() { core.pair_answer(true); }
                            if theme::button(ui, "Não são iguais", false).clicked() { core.pair_answer(false); }
                        });
                    }
                    PairStep::Waiting { name } => {
                        ui.horizontal(|ui| { ui.spinner(); ui.label(format!("Aguardando confirmação em {name}…")); });
                    }
                    PairStep::Done { name } => {
                        ui.label(RichText::new(format!("{name} está pareado.")).strong().color(theme::ACCENT));
                        ui.add_space(8.0);
                        ui.label("Agora você pode organizar os computadores na sua mesa.");
                        ui.add_space(20.0);
                        if theme::button(ui, "Concluir", true).clicked() { close = true; }
                    }
                    PairStep::Failed { reason } => {
                        ui.label(RichText::new("Não foi possível parear").strong().color(theme::ERROR));
                        ui.add_space(8.0);
                        ui.label(reason);
                        ui.add_space(8.0);
                        ui.label("Confira a rede e abra o pareamento nos dois computadores antes de tentar novamente.");
                        ui.add_space(20.0);
                        if theme::button(ui, "Tentar novamente", true).clicked() { core.pair_cancel(); core.pair_start(); }
                    }
                }
                ui.add_space(12.0);
                if !matches!(step, PairStep::Done { .. }) && theme::button(ui, "Cancelar", false).clicked() { close = true; }
            });
        if close || modal.should_close() {
            core.pair_cancel();
            self.address.clear();
            true
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            false
        }
    }
}

fn local_addresses() -> Vec<String> {
    let mut addresses: Vec<String> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|i| i.ip())
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified() && ip.is_ipv4())
        .map(|ip| ip.to_string())
        .collect();
    addresses.sort();
    addresses.dedup();
    addresses
}
