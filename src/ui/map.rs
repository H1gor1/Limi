use crate::config::{Edge, Placement};
use crate::core::PeerView;
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use super::theme::{self, ACCENT, BORDER, INK, MUTED};

pub(super) enum MapAction {
    None,
    Add,
    Place(Placement),
}

/// The diagram is paired with ordinary buttons so every placement is accessible.
pub(super) fn show(ui: &mut egui::Ui, local: &str, peer: Option<&PeerView>) -> MapAction {
    let mut action = MapAction::None;
    let width = ui.available_width().max(1.0);
    let height = 250.0;
    let (map, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter_at(map);
    let paper = Color32::from_rgb(239, 239, 223);
    let contour = Color32::from_rgb(210, 220, 200);
    painter.rect_filled(map, 16, paper);
    painter.rect_stroke(map, 16, Stroke::new(1.0, BORDER), StrokeKind::Inside);
    // Broad, clipped contours give the devices a shared surface without a grid.
    let landscape = painter.with_clip_rect(map.shrink(1.0));
    let island = map.center() + Vec2::new(width * 0.23, 56.0);
    landscape.circle_filled(island, 122.0, Color32::from_rgb(224, 231, 210));
    for radius in [135.0, 151.0, 167.0] {
        landscape.circle_stroke(island, radius, Stroke::new(1.0, contour));
    }
    landscape.circle_filled(
        map.min + Vec2::new(39.0, 43.0),
        28.0,
        Color32::from_rgb(231, 229, 207),
    );

    // Leave space for both labels even when the window is narrow or stacked.
    let card_w = ((width - 42.0) / 2.0).clamp(1.0, 175.0);
    let card_h = 66.0;
    let step_x = (card_w + 22.0).min((width - card_w - 12.0).max(0.0));
    let step_y = 112.0;
    let placement = peer.and_then(|p| p.placement).unwrap_or(Placement {
        edge: Edge::Right,
        offset: 0.5,
    });
    let displacement = match placement.edge {
        Edge::Left => Vec2::new(-step_x, 0.0),
        Edge::Right => Vec2::new(step_x, 0.0),
        Edge::Top => Vec2::new(0.0, -step_y),
        Edge::Bottom => Vec2::new(0.0, step_y),
    };
    let local_rect =
        Rect::from_center_size(map.center() - displacement * 0.5, Vec2::new(card_w, card_h));
    let remote_rect =
        Rect::from_center_size(map.center() + displacement * 0.5, Vec2::new(card_w, card_h));

    if let Some(peer) = peer {
        let response = ui.interact(remote_rect, ui.id().with("remote_computer"), Sense::drag());
        let remote = if response.dragged() {
            let frame = map.shrink2(remote_rect.size() / 2.0 + Vec2::splat(6.0));
            Rect::from_center_size(
                (remote_rect.center() + response.total_drag_delta().unwrap_or_default())
                    .clamp(frame.min, frame.max),
                remote_rect.size(),
            )
        } else {
            remote_rect
        };
        connection(&painter, local_rect.center(), remote.center(), ACCENT);
        computer(&painter, local_rect, local, "Este computador", true, true);
        computer(
            &painter,
            remote,
            &peer.name,
            if peer.connected {
                "Conectado"
            } else {
                "Desconectado"
            },
            false,
            peer.connected,
        );
        if response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if response.drag_stopped() {
            if let Some(pos) = response.interact_pointer_pos() {
                let delta = pos - local_rect.center();
                let edge = if delta.x.abs() / step_x.max(1.0) > delta.y.abs() / step_y {
                    if delta.x < 0.0 {
                        Edge::Left
                    } else {
                        Edge::Right
                    }
                } else if delta.y < 0.0 {
                    Edge::Top
                } else {
                    Edge::Bottom
                };
                action = MapAction::Place(Placement { edge, offset: 0.5 });
            }
        }
    } else {
        connection(
            &painter,
            local_rect.center(),
            remote_rect.center(),
            Color32::from_rgb(163, 180, 158),
        );
        computer(&painter, local_rect, local, "Este computador", true, true);
        painter.rect_filled(remote_rect, 12, Color32::from_rgb(250, 249, 239));
        painter.rect_stroke(
            remote_rect,
            12,
            Stroke::new(1.0, Color32::from_rgb(159, 179, 158)),
            StrokeKind::Inside,
        );
        let clipped = painter.with_clip_rect(remote_rect);
        clipped.text(
            remote_rect.center() + Vec2::new(0.0, -9.0),
            Align2::CENTER_CENTER,
            "+",
            FontId::proportional(25.0),
            ACCENT,
        );
        clipped.text(
            remote_rect.center() + Vec2::new(0.0, 15.0),
            Align2::CENTER_CENTER,
            "Adicionar",
            FontId::proportional(13.0),
            ACCENT,
        );
        if ui
            .interact(
                remote_rect,
                ui.id().with("add_computer_map"),
                Sense::click(),
            )
            .on_hover_text("Adicionar computador")
            .clicked()
        {
            action = MapAction::Add;
        }
    }

    ui.add_space(12.0);
    if peer.is_some() {
        ui.label(
            egui::RichText::new("Posição do outro computador")
                .size(13.0)
                .color(MUTED),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (label, edge) in [
                ("Esquerda", Edge::Left),
                ("Direita", Edge::Right),
                ("Acima", Edge::Top),
                ("Abaixo", Edge::Bottom),
            ] {
                let selected = peer
                    .and_then(|peer| peer.placement)
                    .is_some_and(|p| p.edge == edge);
                let response = ui.selectable_label(selected, label);
                theme::focus(ui, &response);
                if response.clicked() {
                    action = MapAction::Place(Placement { edge, offset: 0.5 });
                }
            }
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Nenhum computador conectado").color(MUTED));
            if theme::button(ui, "Adicionar computador", true).clicked() {
                action = MapAction::Add;
            }
        });
    }
    action
}

fn connection(painter: &egui::Painter, start: Pos2, end: Pos2, color: Color32) {
    let delta = end - start;
    let bend = if delta.x.abs() > delta.y.abs() {
        Vec2::new(0.0, -23.0)
    } else {
        Vec2::new(23.0, 0.0)
    };
    painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
        [
            start,
            start + delta * 0.33 + bend,
            start + delta * 0.67 + bend,
            end,
        ],
        false,
        Color32::TRANSPARENT,
        Stroke::new(2.0, color),
    ));
}

fn computer(
    painter: &egui::Painter,
    rect: Rect,
    name: &str,
    status: &str,
    local: bool,
    connected: bool,
) {
    // A small index marker and a label read as objects placed on the surface.
    painter.rect_filled(
        rect.translate(Vec2::new(0.0, 3.0)),
        12,
        Color32::from_rgba_unmultiplied(40, 70, 50, 20),
    );
    painter.rect_filled(
        rect,
        12,
        if local {
            Color32::from_rgb(31, 74, 60)
        } else {
            Color32::from_rgb(255, 254, 245)
        },
    );
    let clipped = painter.with_clip_rect(rect.shrink(3.0));
    let foreground = if local {
        Color32::from_rgb(250, 250, 237)
    } else {
        INK
    };
    let secondary = if local {
        Color32::from_rgb(193, 215, 195)
    } else {
        MUTED
    };
    let dot = Pos2::new(rect.left() + 14.0, rect.top() + 18.0);
    clipped.circle_filled(
        dot,
        4.0,
        if connected {
            Color32::from_rgb(145, 193, 139)
        } else {
            Color32::from_rgb(167, 154, 136)
        },
    );
    clipped.text(
        Pos2::new(rect.left() + 25.0, rect.top() + 17.0),
        Align2::LEFT_CENTER,
        name,
        theme::semibold(14.0),
        foreground,
    );
    clipped.text(
        Pos2::new(rect.left() + 14.0, rect.top() + 43.0),
        Align2::LEFT_CENTER,
        status,
        FontId::proportional(12.0),
        secondary,
    );
}
