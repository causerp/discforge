//! Theme application and registry integration.

use eframe::egui;
use egui_kit::theme::{ThemeEntry, ThemePalette};

/// Apply a registry entry and tint the app-owned icons for it.
pub fn apply_entry(ctx: &egui::Context, entry: &ThemeEntry) -> ThemePalette {
    egui_kit::theme::apply_palette(ctx, entry.palette())
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kit::theme::ThemeRegistry;

    #[test]
    fn applied_global_and_weak_text_have_panel_contrast() {
        let ctx = egui::Context::default();
        let registry = ThemeRegistry::default();
        for entry in registry.iter() {
            let palette = apply_entry(&ctx, entry);
            let style = ctx.style_of(egui::Theme::Dark);
            let text = style
                .visuals
                .override_text_color
                .expect("theme sets a global text color");
            assert!(
                egui_kit::theme::contrast_ratio(palette.bg, text) >= 4.5,
                "{} has low panel text contrast",
                entry.label()
            );
            let weak = style
                .visuals
                .weak_text_color
                .expect("theme sets a weak text color");
            assert!(
                egui_kit::theme::contrast_ratio(palette.bg, weak) >= 4.5,
                "{} has low weak text contrast",
                entry.label()
            );
        }
    }
}
