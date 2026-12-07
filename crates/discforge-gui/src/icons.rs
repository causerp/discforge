//! Theme-tinted Lucide SVG images.
//!
//! `lucide-static-svg` provides the SVG document without any egui dependency.
//! We bake the active palette color and stroke width into the SVG before
//! handing it to egui's SVG image loader; the URI includes both values so the
//! texture cache does not reuse an icon from the previous theme.

use std::borrow::Cow;

use eframe::egui;
use eframe::egui::load::Bytes;
use eframe::egui::{Color32, Image, ImageSource};
use lucide_static_svg::Icon;

pub fn button_icon(icon: Icon, color: Color32, size: f32) -> Image<'static> {
    let uri = format!(
        "bytes://lucide/{}.c={:08x}.svg",
        icon.name(),
        u32::from_be_bytes([color.r(), color.g(), color.b(), color.a()])
    );
    let svg = styled_svg(icon, color);
    Image::new(ImageSource::Bytes {
        uri: Cow::Owned(uri),
        bytes: Bytes::from(svg.into_bytes()),
    })
    .fit_to_exact_size(egui::vec2(size, size))
    .alt_text(icon.name())
}

fn styled_svg(icon: Icon, color: Color32) -> String {
    let color = if color.a() == 255 {
        format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())
    } else {
        format!(
            "rgba({},{},{},{:.4})",
            color.r(),
            color.g(),
            color.b(),
            f32::from(color.a()) / 255.0
        )
    };
    icon.svg_str()
        .replace("stroke=\"currentColor\"", &format!("stroke=\"{color}\""))
        .replace("stroke-width=\"2\"", "stroke-width=\"1.75\"")
}
