//! Android font discovery and desktop-family aliasing for `gpui_wgpu::CosmicTextSystem`.

use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, Hsla, LineLayout,
    MissingGlyphSink, Pixels, PlatformTextSystem, RenderGlyphParams, Result, Size,
    TextRenderingMode,
};
use gpui_wgpu::CosmicTextSystem;
use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;

struct AndroidTextSystem {
    inner: CosmicTextSystem,
    default_ui: &'static str,
    default_mono: &'static str,
}

impl AndroidTextSystem {
    fn map_family(&self, family: &str) -> Option<&'static str> {
        match family {
            "Menlo" | "SF Mono" | "Monaco" | "Consolas" | "Courier New" | "Courier"
            | "Liberation Mono" | "DejaVu Sans Mono" | "Ubuntu Mono" | "monospace" => {
                Some(self.default_mono)
            }
            ".SystemUIFont" | "Segoe UI" | "San Francisco" | "-apple-system"
            | "BlinkMacSystemFont" | "system-ui" | "sans-serif" | "Helvetica Neue" | "Arial" => {
                Some(self.default_ui)
            }
            _ => None,
        }
    }
}

impl PlatformTextSystem for AndroidTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.inner.add_fonts(fonts)
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.inner.set_missing_glyph_sink(sink);
    }

    fn all_font_names(&self) -> Vec<String> {
        self.inner.all_font_names()
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        if let Some(mapped) = self.map_family(descriptor.family.as_ref()) {
            let mut aliased = descriptor.clone();
            aliased.family = mapped.into();
            if let Ok(id) = self.inner.font_id(&aliased) {
                return Ok(id);
            }
        }
        if let Ok(id) = self.inner.font_id(descriptor) {
            return Ok(id);
        }
        let mut fallback = descriptor.clone();
        fallback.family = self.default_ui.into();
        self.inner.font_id(&fallback)
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        self.inner.prewarm_fonts(font_ids);
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.inner.font_metrics(font_id)
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        self.inner.typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.inner.advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.inner.glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.inner.glyph_raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        self.inner.rasterize_glyph(params, raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.inner.layout_line(text, font_size, runs)
    }

    fn recommended_rendering_mode(
        &self,
        font_id: FontId,
        font_size: Pixels,
    ) -> TextRenderingMode {
        self.inner.recommended_rendering_mode(font_id, font_size)
    }

    fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
        self.inner.glyph_dilation_for_color(color)
    }
}

/// Builds an `AndroidTextSystem` wrapping `CosmicTextSystem` pre-populated with Android's
/// `/system/fonts` faces.
pub(crate) fn build_android_text_system() -> Arc<dyn PlatformTextSystem> {
    let text_system = CosmicTextSystem::new_without_system_fonts("Roboto");
    let fonts_dir = Path::new("/system/fonts");
    let mut loaded_fonts: Vec<Cow<'static, [u8]>> = Vec::new();

    if let Ok(entries) = std::fs::read_dir(fonts_dir) {
        let mut paths: Vec<_> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("ttf") || ext.eq_ignore_ascii_case("otf")
                    })
            })
            .collect();

        paths.sort_by_key(|path| {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            let priority = if name.starts_with("Roboto-") || name == "Roboto.ttf" {
                0
            } else if name.contains("Mono") {
                1
            } else if name.contains("NotoSans-") || name.contains("NotoColorEmoji") {
                2
            } else {
                3
            };
            (priority, name.to_owned())
        });

        for path in paths {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            let is_core = name.starts_with("Roboto")
                || name.contains("Mono")
                || name.starts_with("NotoSans-")
                || name.starts_with("NotoSerif-")
                || name == "NotoColorEmoji.ttf"
                || name == "NotoSansSymbols-Regular-Subsetted.ttf"
                || name == "NotoSansSymbols-Regular-Subsetted2.ttf";
            if !is_core && loaded_fonts.len() >= 48 {
                continue;
            }
            if let Ok(bytes) = std::fs::read(&path) {
                loaded_fonts.push(Cow::Owned(bytes));
            }
        }
    }

    let loaded_count = loaded_fonts.len();
    if !loaded_fonts.is_empty()
        && let Err(error) = text_system.add_fonts(loaded_fonts)
    {
        log::warn!("failed to register Android system fonts: {error:#}");
    }
    let names = text_system.all_font_names();
    let default_mono = if names.iter().any(|n| n == "Droid Sans Mono") {
        "Droid Sans Mono"
    } else if names.iter().any(|n| n == "Roboto Mono") {
        "Roboto Mono"
    } else if names.iter().any(|n| n == "Cutive Mono") {
        "Cutive Mono"
    } else {
        "Roboto"
    };
    log::info!(
        "Android text system loaded {} font files ({} families, mono={})",
        loaded_count,
        names.len(),
        default_mono
    );

    Arc::new(AndroidTextSystem {
        inner: text_system,
        default_ui: "Roboto",
        default_mono,
    })
}
