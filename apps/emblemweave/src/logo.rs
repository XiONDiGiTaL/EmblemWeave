//! The EmblemWeave logo: the new EMBLEMWEAVE wordmark in one colourway per
//! scheme, plus the standalone EmblemWeave emblem as the application icon.
//!
//! The supplied master artwork lives under `assets/branding/masters/`
//! (`EmblemWeave2.png` for the wordmark, `EmblemWeaveLogo.png` for the emblem).
//! `assets/branding/icon-source.png` is the emblem master. `tools/recolor_logo.py`
//! trims the wordmark master to an 855x265 transparent PNG and builds every
//! theme derivative from it: `logo-xion.png` keeps the master pixels, and
//! `logo-fe.png`, `logo-ember.png`, `logo-verdant.png`, `logo-frost.png`,
//! `logo-arcade.png` and `logo-recomplauncher.png` recolour the light-metal,
//! accent and outline layers
//! separately. The XiØN and Light schemes both draw `logo-xion.png`.
//! Each is decoded and uploaded to the GPU once, the first time it is
//! drawn, with trilinear mipmaps so the artwork stays readable when it is
//! drawn far smaller than its source resolution (the rail wordmark and the
//! 18 px header emblem), and drawn at its own aspect.

use eframe::egui::{self, Color32, Rect, Vec2};
use std::collections::HashMap;
use std::sync::Mutex;

use crate::theme::Palette;

/// The square application icon, used as the header's brand mark.
pub const ICON: &[u8] = include_bytes!("../../../assets/branding/icon-source.png");

pub const LOGO_XION: &[u8] = include_bytes!("../../../assets/branding/logo-xion.png");
pub const LOGO_ARCADE: &[u8] = include_bytes!("../../../assets/branding/logo-arcade.png");
pub const LOGO_FE: &[u8] = include_bytes!("../../../assets/branding/logo-fe.png");
pub const LOGO_EMBER: &[u8] = include_bytes!("../../../assets/branding/logo-ember.png");
pub const LOGO_VERDANT: &[u8] = include_bytes!("../../../assets/branding/logo-verdant.png");
pub const LOGO_FROST: &[u8] = include_bytes!("../../../assets/branding/logo-frost.png");
pub const LOGO_RECOMPLAUNCHER: &[u8] =
    include_bytes!("../../../assets/branding/logo-recomplauncher.png");

/// Height relative to width of the rendered artwork (FE and XiØN); the
/// fallback when a scheme's texture cannot be loaded.
pub const LOCKUP_ASPECT: f32 = 265.0 / 855.0;

static TEXTURES: Mutex<Option<HashMap<usize, egui::TextureHandle>>> = Mutex::new(None);

/// The logo textures are minified heavily (the 855x265 wordmark is well under a
/// quarter of its source width in the expanded rail, and the 1024 px emblem is
/// 18 px in the header). Plain bilinear filtering skips texels at those scales
/// and breaks up the letters and emblem, so ask for trilinear mipmaps.
const TEXTURE_OPTIONS: egui::TextureOptions =
    egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));

/// The scheme's artwork as a texture, created on first use.
fn texture(ctx: &egui::Context, png: &'static [u8]) -> Option<egui::TextureHandle> {
    let mut guard = TEXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    let key = png.as_ptr() as usize;
    if let Some(t) = map.get(&key) {
        return Some(t.clone());
    }
    // A theme alias can point at XiØN's artwork when no colourway exists. If a
    // theme-specific image ever failed to decode, use the XiØN master artwork
    // so an old logo can never come back and the header is never empty.
    let decode = |bytes: &'static [u8]| {
        image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
            .ok()
            .map(|img| img.to_rgba8())
    };
    let decoded =
        decode(png).or_else(|| (png != LOGO_XION).then(|| decode(LOGO_XION)).flatten())?;
    let size = [decoded.width() as usize, decoded.height() as usize];
    let pixels = egui::ColorImage::from_rgba_unmultiplied(size, decoded.as_raw());
    let handle = ctx.load_texture(format!("logo-{key:x}"), pixels, TEXTURE_OPTIONS);
    map.insert(key, handle.clone());
    Some(handle)
}

/// Draw the logo into `rect`, fitted and centered, with a soft accent glow.
pub fn lockup(painter: &egui::Painter, rect: Rect, palette: &Palette) {
    lockup_tinted(painter, rect, palette, Color32::WHITE);
}

/// The same lockup with a caller-supplied tint, for quiet watermarks. A fully
/// transparent tint draws nothing; a translucent one lets the artwork sit
/// behind content without competing with it.
pub fn lockup_tinted(painter: &egui::Painter, rect: Rect, palette: &Palette, tint: Color32) {
    let Some(tex) = texture(painter.ctx(), palette.logo) else {
        return;
    };
    let [w, h] = tex.size();
    let scale = (rect.width() / w as f32).min(rect.height() / h as f32);
    let size = Vec2::new(w as f32, h as f32) * scale;
    let at = Rect::from_center_size(rect.center(), size);
    if tint.a() > 100 {
        glow(
            painter,
            at.center(),
            Vec2::new(size.x * 0.52, size.y * 0.62),
            palette.electric,
        );
    }
    let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    painter.image(tex.id(), at, uv, tint);
}

/// An elliptical glow from the accent to clear, as one mesh.
fn glow(p: &egui::Painter, center: egui::Pos2, radius: Vec2, color: Color32) {
    let [r, g, b, _] = color.to_array();
    let peak = 34u8;
    let mut mesh = egui::Mesh::default();
    let (rings, segments) = (10u32, 40u32);
    mesh.colored_vertex(center, Color32::from_rgba_unmultiplied(r, g, b, peak));
    for ring in 1..=rings {
        let t = ring as f32 / rings as f32;
        let a = (peak as f32 * (1.0 - t * t).powi(2)) as u8;
        for s in 0..segments {
            let ang = s as f32 / segments as f32 * std::f32::consts::TAU;
            mesh.colored_vertex(
                center + Vec2::new(ang.cos() * radius.x * t, ang.sin() * radius.y * t),
                Color32::from_rgba_unmultiplied(r, g, b, a),
            );
        }
    }
    let idx = |ring: u32, s: u32| 1 + (ring - 1) * segments + (s % segments);
    for s in 0..segments {
        mesh.add_triangle(0, idx(1, s), idx(1, s + 1));
    }
    for ring in 1..rings {
        for s in 0..segments {
            let (a, b, c, d) = (
                idx(ring, s),
                idx(ring, s + 1),
                idx(ring + 1, s),
                idx(ring + 1, s + 1),
            );
            mesh.add_triangle(a, b, c);
            mesh.add_triangle(b, d, c);
        }
    }
    p.add(egui::Shape::mesh(mesh));
}

/// Draw the square application icon into `rect`, fitted and centered.
pub fn icon(painter: &egui::Painter, rect: Rect, tint: Color32) {
    let Some(tex) = texture(painter.ctx(), ICON) else {
        return;
    };
    let [w, h] = tex.size();
    let scale = (rect.width() / w as f32).min(rect.height() / h as f32);
    let size = Vec2::new(w as f32, h as f32) * scale;
    let at = Rect::from_center_size(rect.center(), size);
    let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    painter.image(tex.id(), at, uv, tint);
}

/// The logo inline in a layout, sized by width.
pub fn show_lockup(ui: &mut egui::Ui, palette: &Palette, width: f32) -> egui::Response {
    let aspect = texture(ui.ctx(), palette.logo)
        .map(|t| t.size()[1] as f32 / t.size()[0] as f32)
        .unwrap_or(LOCKUP_ASPECT);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, width * aspect), egui::Sense::hover());
    lockup(ui.painter(), rect, palette);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rendered_colourways_share_a_size() {
        for png in [
            LOGO_XION,
            LOGO_FE,
            LOGO_EMBER,
            LOGO_VERDANT,
            LOGO_FROST,
            LOGO_ARCADE,
            LOGO_RECOMPLAUNCHER,
        ] {
            let img = image::load_from_memory(png).unwrap();
            assert_eq!((img.width(), img.height()), (855, 265));
            assert!(img.color().has_alpha());
            let rgba = img.to_rgba8();
            for (x, y) in [
                (0, 0),
                (rgba.width() - 1, 0),
                (0, rgba.height() - 1),
                (rgba.width() - 1, rgba.height() - 1),
            ] {
                assert_eq!(rgba.get_pixel(x, y)[3], 0, "corner ({x}, {y})");
            }
            assert!(
                rgba.pixels().any(|p| p[3] == 255),
                "the colourway has visible artwork"
            );
        }
    }

    #[test]
    fn every_colourway_is_recoloured_from_the_master_and_remains_distinct() {
        let all = [
            LOGO_XION,
            LOGO_FE,
            LOGO_EMBER,
            LOGO_VERDANT,
            LOGO_FROST,
            LOGO_ARCADE,
            LOGO_RECOMPLAUNCHER,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in all.iter().skip(i + 1) {
                assert_ne!(a, b, "two themes carried the same wordmark bytes");
            }
        }
        // The master supplies the alpha silhouette: every theme keeps the
        // same transparent shape, so no variant is stretched or re-cropped.
        let master = image::load_from_memory(LOGO_XION).unwrap().to_rgba8();
        for png in all.iter().skip(1) {
            let img = image::load_from_memory(png).unwrap().to_rgba8();
            assert_eq!(img.dimensions(), master.dimensions());
            let alpha_diff = img
                .pixels()
                .zip(master.pixels())
                .filter(|(a, b)| a[3] != b[3])
                .count();
            assert_eq!(alpha_diff, 0, "recolouring must preserve the master alpha");
        }
    }

    #[test]
    fn logo_textures_use_trilinear_mipmaps_for_small_draws() {
        assert_eq!(TEXTURE_OPTIONS.magnification, egui::TextureFilter::Linear);
        assert_eq!(TEXTURE_OPTIONS.minification, egui::TextureFilter::Linear);
        assert_eq!(
            TEXTURE_OPTIONS.mipmap_mode,
            Some(egui::TextureFilter::Linear),
            "minified logo draws need mipmaps to keep their lettering legible"
        );
    }

    #[test]
    fn the_emblem_master_is_the_square_transparent_icon() {
        let img = image::load_from_memory(ICON).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (1024, 1024));
        assert_eq!(img.get_pixel(0, 0)[3], 0, "the corners are transparent");
        assert_eq!(img.get_pixel(img.width() - 1, img.height() - 1)[3], 0);
        let opaque = img.pixels().filter(|p| p[3] > 200).count();
        assert!(
            opaque > (img.width() * img.height() / 3) as usize,
            "the emblem artwork fills the square icon"
        );
    }
}
