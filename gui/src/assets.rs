use gpui_kit::{App, AssetSource, Result, SharedString};
use std::borrow::Cow;
#[cfg(feature = "bundled-fonts")]
use std::io::Read as _;

pub const BRAND_ICON_PATH: &str = "brand/panel.png";
const BRAND_ICON_PNG: &[u8] = include_bytes!("../assets/panel.png");

pub const BUNDLED_UI_FONT_FAMILY: &str = "Sarasa UI SC";
pub const BUNDLED_UI_FONT_FAMILY_ZH_CN: &str = "更纱黑体 UI SC";
pub const BUNDLED_UI_FONT_FAMILIES: &[&str] =
    &[BUNDLED_UI_FONT_FAMILY, BUNDLED_UI_FONT_FAMILY_ZH_CN];

#[cfg(feature = "bundled-fonts")]
const BUNDLED_SARASA_WEIGHTS: [(&str, &[u8]); 3] = [
    (
        "SarasaUiSC-Regular.ttf",
        include_bytes!("../assets/fonts/SarasaUiSC-Regular.ttf.gz"),
    ),
    (
        "SarasaUiSC-SemiBold.ttf",
        include_bytes!("../assets/fonts/SarasaUiSC-SemiBold.ttf.gz"),
    ),
    (
        "SarasaUiSC-Bold.ttf",
        include_bytes!("../assets/fonts/SarasaUiSC-Bold.ttf.gz"),
    ),
];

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
/// on demand into owned buffers without pinning a permanent duplicate copy in a static cache.
#[cfg(feature = "bundled-fonts")]
pub fn bundled_ui_fonts() -> std::result::Result<Vec<Cow<'static, [u8]>>, String> {
    let mut out = Vec::with_capacity(BUNDLED_SARASA_WEIGHTS.len());
    for (label, gz) in BUNDLED_SARASA_WEIGHTS {
        out.push(Cow::Owned(decompress_gzip(gz, label)?));
    }
    Ok(out)
}

/// Registers bundled UI fonts into GPUI's `TextSystem` one weight at a time so each temporary
/// ~24 MiB buffer is dropped immediately after DirectWrite copies it internally.
/// Returns `true` when all weights register cleanly; failures fall back to system UI fonts.
pub fn register_bundled_fonts(cx: &App) -> bool {
    #[cfg(feature = "bundled-fonts")]
    {
        for (label, gz) in BUNDLED_SARASA_WEIGHTS {
            let Ok(buf) = decompress_gzip(gz, label) else {
                return false;
            };
            if cx.text_system().add_fonts(vec![Cow::Owned(buf)]).is_err() {
                return false;
            }
        }
        true
    }
    #[cfg(not(feature = "bundled-fonts"))]
    {
        let _ = cx;
        false
    }
}

// Subsetted Lucide icons: 29 icons referenced directly in `gui/src/` plus 27 icons referenced
// internally by the `gpui-component` widgets we render (TitleBar, Select, Input, DataTable,
// Button, Checkbox, Switch).
gpui_kit::assets::icon_assets!(
    PanelIconAssets,
    [
        Activity,
        AppWindow,
        ArrowDown,
        ArrowLeftRight,
        ArrowUp,
        Asterisk,
        CaseSensitive,
        ChartColumn,
        Check,
        ChevronDown,
        ChevronLeft,
        ChevronRight,
        ChevronUp,
        ChevronsUpDown,
        CircleAlert,
        CircleCheck,
        CircleX,
        Close,
        Compass,
        Copy,
        Cpu,
        Delete,
        Ellipsis,
        Eye,
        EyeOff,
        File,
        FileText,
        Folder,
        Inbox,
        Info,
        Languages,
        Layers,
        LayoutGrid,
        Loader,
        MessageSquare,
        Minus,
        Moon,
        Plus,
        Replace,
        Search,
        Settings,
        Settings2,
        ShieldAlert,
        ShieldCheck,
        SlidersHorizontal,
        SortAscending,
        SortDescending,
        Sun,
        Terminal,
        TriangleAlert,
        Wallet,
        Wifi,
        WindowClose,
        WindowMaximize,
        WindowMinimize,
        WindowRestore,
    ]
);

/// Combines the subsetted Lucide icon bundle with the workspace brand icon.
pub struct PanelAssets;

impl AssetSource for PanelAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == BRAND_ICON_PATH {
            return Ok(Some(Cow::Borrowed(BRAND_ICON_PNG)));
        }
        PanelIconAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = PanelIconAssets.list(path)?;
        if BRAND_ICON_PATH.starts_with(path) {
            items.push(SharedString::from(BRAND_ICON_PATH));
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconName;

    #[cfg(feature = "bundled-fonts")]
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

    #[test]
    fn panel_assets_resolves_all_referenced_icons_and_omits_unused_catalog() {
        assert!(PanelAssets.load(BRAND_ICON_PATH).unwrap().is_some());

        let required = [
            // Direct gui/src/ icons (29)
            IconName::Activity,
            IconName::AppWindow,
            IconName::ArrowLeftRight,
            IconName::ArrowUp,
            IconName::ChartColumn,
            IconName::ChevronDown,
            IconName::ChevronRight,
            IconName::CircleAlert,
            IconName::Compass,
            IconName::Cpu,
            IconName::FileText,
            IconName::Folder,
            IconName::Info,
            IconName::Languages,
            IconName::Layers,
            IconName::LayoutGrid,
            IconName::MessageSquare,
            IconName::Moon,
            IconName::Search,
            IconName::Settings,
            IconName::Settings2,
            IconName::ShieldAlert,
            IconName::ShieldCheck,
            IconName::SlidersHorizontal,
            IconName::Sun,
            IconName::Terminal,
            IconName::TriangleAlert,
            IconName::Wallet,
            IconName::Wifi,
            // Key gpui-component chrome/widget icons
            IconName::WindowClose,
            IconName::WindowMinimize,
            IconName::WindowMaximize,
            IconName::WindowRestore,
            IconName::Check,
            IconName::ChevronsUpDown,
            IconName::Close,
            IconName::Eye,
            IconName::EyeOff,
            IconName::Inbox,
            IconName::Loader,
            IconName::Minus,
            IconName::Plus,
            IconName::SortAscending,
            IconName::SortDescending,
        ];
        for icon in required {
            assert!(
                PanelAssets.load(&icon.path()).unwrap().is_some(),
                "missing bundled icon: {:?}",
                icon
            );
        }

        assert!(
            PanelAssets
                .load(&IconName::Accessibility.path())
                .unwrap()
                .is_none(),
            "unreferenced icons must not be embedded"
        );
    }
}
