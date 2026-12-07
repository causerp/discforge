//! App-owned fonts: Inter body + bold, embedded in the GUI binary.

use eframe::egui;
use egui_kit::Fonts;

pub fn install(ctx: &egui::Context) {
    Fonts::new(egui::FontData::from_static(include_bytes!(
        "../assets/Inter.ttf"
    )))
    .bold(egui::FontData::from_static(include_bytes!(
        "../assets/Inter-Bold.ttf"
    )))
    .install(ctx);
}
