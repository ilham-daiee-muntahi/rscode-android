//! Android font discovery for `gpui_wgpu::CosmicTextSystem`.

use gpui::PlatformTextSystem;
use gpui_wgpu::CosmicTextSystem;
use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;

/// Builds a `CosmicTextSystem` pre-populated with Android's `/system/fonts` faces.
///
/// Uses `new_without_system_fonts` and explicitly reads `/system/fonts` so we avoid
/// fontconfig (absent on Android) and keep startup fast by prioritizing UI, monospace,
/// and emoji fonts while gracefully ignoring unreadable OEM files.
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

        // Sort so core Roboto/Droid/NotoMono/Emoji fonts load first and deterministically.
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
            // Skip huge CJK mega-collections only if there are dozens of other faces? No: load up to 64
            // fonts total or under 32 MB aggregate if needed; keep core Latin/Mono/Symbols/Emoji guaranteed.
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
    log::info!(
        "Android text system loaded {} font files ({} families)",
        loaded_count,
        text_system.all_font_names().len()
    );

    Arc::new(text_system)
}
