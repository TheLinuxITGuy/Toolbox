//! The few building blocks every page uses.

use eframe::egui::{self, Button, Color32, Frame, Margin, RichText, Stroke, Ui, vec2};

use crate::theme::Palette;

pub fn card<R>(ui: &mut Ui, p: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.line))
        .corner_radius(10)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// The one main action on a page.
pub fn primary(ui: &mut Ui, p: &Palette, enabled: bool, text: &str) -> bool {
    let button = Button::new(RichText::new(text).strong().color(p.bg))
        .fill(p.accent)
        .corner_radius(8)
        .min_size(vec2(180.0, 36.0));
    ui.add_enabled(enabled, button).clicked()
}

pub fn pill(ui: &mut Ui, text: &str, color: Color32) {
    Frame::new()
        .stroke(Stroke::new(1.0_f32, color))
        .corner_radius(20)
        .inner_margin(Margin::symmetric(8, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(color));
        });
}

pub fn title(ui: &mut Ui, p: &Palette, text: &str, help: &str) {
    ui.heading(RichText::new(text).strong());
    ui.label(RichText::new(help).color(p.dim));
    ui.add_space(6.0);
}

/// A labelled multi-line box as wide as its card.
pub fn text_box(ui: &mut Ui, label: &str, text: &mut String, rows: usize) {
    let label = ui.label(RichText::new(label).strong());
    ui.add(
        egui::TextEdit::multiline(text)
            .desired_rows(rows)
            .margin(Margin::same(8))
            .desired_width(f32::INFINITY),
    )
    .labelled_by(label.id);
}
