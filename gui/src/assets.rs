use gpui_kit::{App, AssetSource, Result, SharedString};
use std::borrow::Cow;
#[cfg(feature = "bundled-fonts")]
use std::{io::Read as _, sync::OnceLock};

pub const BRAND_ICON_PATH: &str = "brand/panel.png";
const BRAND_ICON_PNG: &[u8] = include_bytes!("../assets/panel.png");

pub const BUNDLED_UI_FONT_FAMILY: &str = "Sarasa UI SC";
pub const BUNDLED_UI_FONT_FAMILY_ZH_CN: &str = "更纱黑体 UI SC";
pub const BUNDLED_UI_FONT_FAMILIES: &[&str] =
    &[BUNDLED_UI_FONT_FAMILY, BUNDLED_UI_FONT_FAMILY_ZH_CN];

#[cfg(feature = "bundled-fonts")]
const SARASA_REGULAR_GZ: &[u8] = include_bytes!("../assets/fonts/SarasaUiSC-Regular.ttf.gz");
#[cfg(feature = "bundled-fonts")]
const SARASA_SEMIBOLD_GZ: &[u8] = include_bytes!("../assets/fonts/SarasaUiSC-SemiBold.ttf.gz");
#[cfg(feature = "bundled-fonts")]
const SARASA_BOLD_GZ: &[u8] = include_bytes!("../assets/fonts/SarasaUiSC-Bold.ttf.gz");

#[cfg(feature = "bundled-fonts")]
static DECOMPRESSED_UI_FONTS: OnceLock<std::result::Result<Vec<Vec<u8>>, String>> = OnceLock::new();

#[cfg(feature = "bundled-fonts")]
fn decompress_gzip(bytes: &[u8], label: &str) -> std::result::Result<Vec<u8>, String> {
    let mut decoder = flate2::read::GzDecoder::new(bytes);
    let mut out = Vec::with_capacity(24 * 1024 * 1024);
    decoder
        .read_to_end(&mut out)
        .map_err(|err| format!("无法解压内嵌字体 {label}：{err}"))?;
    Ok(out)
}

/// Decompresses the bundled unmodified Sarasa UI SC (Regular/SemiBold/Bold, SIL OFL 1.1) TTFs
/// once per process and returns `'static` borrowed slices ready for `TextSystem::add_fonts`.
#[cfg(feature = "bundled-fonts")]
pub fn bundled_ui_fonts() -> std::result::Result<Vec<Cow<'static, [u8]>>, String> {
    let cached = DECOMPRESSED_UI_FONTS.get_or_init(|| {
        Ok(vec![
            decompress_gzip(SARASA_REGULAR_GZ, "SarasaUiSC-Regular.ttf")?,
            decompress_gzip(SARASA_SEMIBOLD_GZ, "SarasaUiSC-SemiBold.ttf")?,
            decompress_gzip(SARASA_BOLD_GZ, "SarasaUiSC-Bold.ttf")?,
        ])
    });
    match cached {
        Ok(fonts) => Ok(fonts
            .iter()
            .map(|buf| Cow::Borrowed(buf.as_slice()))
            .collect()),
        Err(err) => Err(err.clone()),
    }
}

/// Registers bundled UI fonts into GPUI's `TextSystem`.
/// Returns `true` when fonts are registered cleanly; failures fall back to system UI fonts.
pub fn register_bundled_fonts(cx: &App) -> bool {
    #[cfg(feature = "bundled-fonts")]
    {
        match bundled_ui_fonts() {
            Ok(fonts) => cx.text_system().add_fonts(fonts).is_ok(),
            Err(_) => false,
        }
    }
    #[cfg(not(feature = "bundled-fonts"))]
    {
        let _ = cx;
        false
    }
}

/// Combines GPUI Kit's embedded Lucide icon catalog with the workspace brand icon.
pub struct PanelAssets;

impl AssetSource for PanelAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == BRAND_ICON_PATH {
            return Ok(Some(Cow::Borrowed(BRAND_ICON_PNG)));
        }
        gpui_kit::assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = gpui_kit::assets::AllAssets.list(path)?;
        if BRAND_ICON_PATH.starts_with(path) {
            items.push(SharedString::from(BRAND_ICON_PATH));
        }
        Ok(items)
    }
}

#[cfg(all(test, feature = "bundled-fonts"))]
mod tests {
    use super::*;

    #[test]
    fn bundled_ui_fonts_decompress_to_valid_unmodified_ttf_weights() {
        let fonts = bundled_ui_fonts().expect("decompress bundled Sarasa UI SC fonts");
        assert_eq!(fonts.len(), 3);
        let expected_sizes = [24_049_996usize, 23_978_372usize, 23_896_256usize];
        for (font, expected_len) in fonts.iter().zip(expected_sizes) {
            assert_eq!(font.len(), expected_len);
            assert_eq!(
                &font[..4],
                &[0x00, 0x01, 0x00, 0x00],
                "restored font must preserve TrueType sfnt header"
            );
        }
    }
}
