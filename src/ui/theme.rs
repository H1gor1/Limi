use egui::{
    Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin, RichText,
    Stroke, TextStyle, Ui,
};

pub(super) const CANVAS: Color32 = Color32::from_rgb(255, 252, 250);
pub(super) const SURFACE: Color32 = Color32::WHITE;
pub(super) const SOFT: Color32 = Color32::from_rgb(245, 248, 244);
pub(super) const INK: Color32 = Color32::from_rgb(32, 59, 54);
pub(super) const MUTED: Color32 = Color32::from_rgb(82, 105, 99);
pub(super) const ACCENT: Color32 = Color32::from_rgb(23, 103, 88);
const ACCENT_HOVER: Color32 = Color32::from_rgb(16, 83, 69);
pub(super) const SELECTION: Color32 = Color32::from_rgb(220, 237, 229);
pub(super) const BORDER: Color32 = Color32::from_rgb(211, 226, 219);
pub(super) const PEACH: Color32 = Color32::from_rgb(251, 233, 226);
pub(super) const ERROR: Color32 = Color32::from_rgb(168, 49, 54);
pub(super) const WARNING: Color32 = Color32::from_rgb(134, 87, 0);

pub(super) const FOREST: Color32 = Color32::from_rgb(28, 61, 52);
pub(super) const LIME: Color32 = Color32::from_rgb(226, 239, 151);
pub(super) const LAVENDER: Color32 = Color32::from_rgb(225, 212, 247);
pub(super) const LAVENDER_WASH: Color32 = Color32::from_rgb(241, 233, 249);
pub(super) const NAV: Color32 = Color32::from_rgb(243, 241, 236);

pub(super) fn setup(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "source-sans".into(),
        FontData::from_static(include_bytes!("../../assets/SourceSans3-Regular.ttf")).into(),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "source-sans".into());
    fonts.font_data.insert(
        "source-sans-semibold".into(),
        FontData::from_static(include_bytes!("../../assets/SourceSans3-Semibold.ttf")).into(),
    );
    let mut weight = fonts.families[&FontFamily::Proportional].clone();
    weight.insert(0, "source-sans-semibold".into());
    fonts
        .families
        .insert(FontFamily::Name("semibold".into()), weight);
    ctx.set_fonts(fonts);
    let mut style = (*ctx.style()).clone();
    for (text, size) in [
        (TextStyle::Heading, 24.0),
        (TextStyle::Body, 16.0),
        (TextStyle::Button, 15.0),
        (TextStyle::Small, 14.0),
    ] {
        style.text_styles.insert(
            text.clone(),
            if text == TextStyle::Heading {
                semibold(size)
            } else {
                FontId::proportional(size)
            },
        );
    }
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.interact_size.y = 36.0;
    style.spacing.button_padding = egui::vec2(11.0, 5.0);
    style.visuals = egui::Visuals::light();
    style.visuals.override_text_color = Some(INK);
    style.visuals.panel_fill = CANVAS;
    style.visuals.window_fill = SURFACE;
    style.visuals.extreme_bg_color = SURFACE;
    style.visuals.faint_bg_color = SOFT;
    style.visuals.hyperlink_color = ACCENT;
    style.visuals.disabled_alpha = 1.0;
    style.visuals.selection.bg_fill = SELECTION;
    style.visuals.selection.stroke = Stroke::new(2.0, ACCENT);
    for (widget, fill) in [
        (&mut style.visuals.widgets.inactive, SURFACE),
        (&mut style.visuals.widgets.hovered, SOFT),
        (&mut style.visuals.widgets.active, SELECTION),
        (&mut style.visuals.widgets.open, SOFT),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, MUTED);
        widget.fg_stroke = Stroke::new(1.0, INK);
        widget.corner_radius = 8.into();
        widget.expansion = 0.0;
    }
    ctx.set_style(style);
}

pub(super) fn card(fill: Color32) -> Frame {
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, BORDER))
        .inner_margin(Margin::same(16))
        .corner_radius(16)
}

pub(super) fn button(ui: &mut Ui, label: &str, primary: bool) -> egui::Response {
    let response = if primary && ui.is_enabled() {
        ui.scope(|ui| {
            let visuals = ui.visuals_mut();
            visuals.override_text_color = Some(SURFACE);
            for (widget, fill) in [
                (&mut visuals.widgets.inactive, ACCENT),
                (&mut visuals.widgets.hovered, ACCENT_HOVER),
                (&mut visuals.widgets.active, ACCENT_HOVER),
            ] {
                widget.weak_bg_fill = fill;
                widget.bg_stroke = Stroke::new(1.0, fill);
                widget.fg_stroke = Stroke::new(1.0, SURFACE);
            }
            ui.button(label)
        })
        .inner
    } else if ui.is_enabled() {
        ui.button(label)
    } else {
        ui.button(RichText::new(label).color(MUTED))
    };
    focus(ui, &response);
    response
}

pub(super) fn focus(ui: &Ui, response: &egui::Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(3.0),
            8,
            Stroke::new(2.0, ACCENT),
            egui::StrokeKind::Middle,
        );
    }
}

pub(super) fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub(super) fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(semibold(18.0)));
}

pub(super) fn caption(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).small().color(MUTED));
}
