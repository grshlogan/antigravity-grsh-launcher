use gpui_kit::{
    App, Hsla, SharedString,
    component::{ActiveTheme as _, Theme, ThemeConfig, ThemeMode, ThemeSet},
    px, rgb,
};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, rc::Rc};

const PANEL_THEMES_JSON: &str = r##"{
  "name": "Antigravity Control · Quiet Precision",
  "themes": [
    {
      "is_default": true,
      "name": "Antigravity Dark",
      "mode": "dark",
      "radius": 6,
      "radius.lg": 8,
      "shadow": false,
      "colors": {
        "background": "#11151b",
        "foreground": "#ecf2f8",
        "border": "#222a35",
        "input.border": "#2e3948",
        "ring": "#5b9bd5",
        "primary.background": "#e6edf3",
        "primary.hover.background": "#f0f6fc",
        "primary.active.background": "#cbd5e1",
        "primary.foreground": "#0d1014",
        "button.primary.background": "#e6edf3",
        "button.primary.hover.background": "#f0f6fc",
        "button.primary.active.background": "#cbd5e1",
        "button.primary.foreground": "#0d1014",
        "secondary.background": "#1a212b",
        "secondary.hover.background": "#232c38",
        "secondary.active.background": "#2d3746",
        "secondary.foreground": "#ecf2f8",
        "button.secondary.background": "#1a212b",
        "button.secondary.hover.background": "#232c38",
        "button.secondary.active.background": "#2d3746",
        "button.secondary.foreground": "#ecf2f8",
        "switch.background": "#526071",
        "switch.thumb.background": "#0d1014",
        "accent.background": "#1d242e",
        "accent.foreground": "#ecf2f8",
        "muted.background": "#161b22",
        "muted.foreground": "#8b99a8",
        "popover.background": "#161b22",
        "popover.foreground": "#ecf2f8",
        "group_box.background": "#161b22",
        "group_box.foreground": "#ecf2f8",
        "sidebar.background": "#0d1014",
        "sidebar.foreground": "#8b99a8",
        "sidebar.border": "#222a35",
        "sidebar.accent.background": "#1d242e",
        "sidebar.accent.foreground": "#ecf2f8",
        "title_bar.background": "#0d1014",
        "title_bar.border": "#222a35",
        "table.background": "#11151b",
        "table.head.background": "#161b22",
        "table.head.foreground": "#8b99a8",
        "table.even.background": "#11151b",
        "table.hover.background": "#161b22",
        "table.row.border": "#222a35",
        "list.background": "#11151b",
        "list.hover.background": "#161b22",
        "list.active.background": "#1d242e",
        "list.active.border": "#5b9bd5",
        "list.head.background": "#161b22",
        "success.background": "#059669",
        "success.foreground": "#ecf2f8",
        "warning.background": "#d97706",
        "warning.foreground": "#0d1014",
        "danger.background": "#38131e",
        "danger.hover.background": "#4f1a29",
        "danger.active.background": "#642032",
        "danger.foreground": "#fda4af",
        "button.danger.background": "#38131e",
        "button.danger.hover.background": "#4f1a29",
        "button.danger.active.background": "#642032",
        "button.danger.foreground": "#fda4af",
        "info.background": "#172638",
        "info.foreground": "#93c5fd",
        "chart.1": "#5b9bd5",
        "chart.2": "#10b981",
        "chart.grid": "#222a35",
        "caret": "#5b9bd5",
        "selection.background": "#5b9bd54d",
        "scrollbar.background": "#00000000",
        "scrollbar.thumb.background": "#2e3948b3",
        "scrollbar.thumb.hover.background": "#475569"
      }
    },
    {
      "is_default": false,
      "name": "Antigravity Light",
      "mode": "light",
      "radius": 6,
      "radius.lg": 8,
      "shadow": false,
      "colors": {
        "background": "#fafbfc",
        "foreground": "#0f172a",
        "border": "#e5e9f0",
        "input.border": "#cbd5e1",
        "ring": "#2563a6",
        "primary.background": "#0f172a",
        "primary.hover.background": "#1e293b",
        "primary.active.background": "#334155",
        "primary.foreground": "#ffffff",
        "button.primary.background": "#0f172a",
        "button.primary.hover.background": "#1e293b",
        "button.primary.active.background": "#334155",
        "button.primary.foreground": "#ffffff",
        "secondary.background": "#ffffff",
        "secondary.hover.background": "#eef2f6",
        "secondary.active.background": "#e2e8f0",
        "secondary.foreground": "#0f172a",
        "button.secondary.background": "#ffffff",
        "button.secondary.hover.background": "#eef2f6",
        "button.secondary.active.background": "#e2e8f0",
        "button.secondary.foreground": "#0f172a",
        "switch.background": "#cbd5e1",
        "switch.thumb.background": "#ffffff",
        "accent.background": "#eef2f6",
        "accent.foreground": "#0f172a",
        "muted.background": "#f8fafc",
        "muted.foreground": "#526071",
        "popover.background": "#ffffff",
        "popover.foreground": "#0f172a",
        "group_box.background": "#f8fafc",
        "group_box.foreground": "#0f172a",
        "sidebar.background": "#f2f4f7",
        "sidebar.foreground": "#526071",
        "sidebar.border": "#e5e9f0",
        "sidebar.accent.background": "#e7edf5",
        "sidebar.accent.foreground": "#0f172a",
        "title_bar.background": "#f2f4f7",
        "title_bar.border": "#e5e9f0",
        "table.background": "#ffffff",
        "table.head.background": "#f8fafc",
        "table.head.foreground": "#526071",
        "table.even.background": "#ffffff",
        "table.hover.background": "#f8fafc",
        "table.row.border": "#e5eaf0",
        "list.background": "#ffffff",
        "list.hover.background": "#f8fafc",
        "list.active.background": "#eef2f6",
        "list.active.border": "#2563a6",
        "list.head.background": "#f8fafc",
        "success.background": "#059669",
        "success.foreground": "#ffffff",
        "warning.background": "#d97706",
        "warning.foreground": "#ffffff",
        "danger.background": "#ffe4e6",
        "danger.hover.background": "#fecdd3",
        "danger.active.background": "#fda4af",
        "danger.foreground": "#be123c",
        "button.danger.background": "#ffe4e6",
        "button.danger.hover.background": "#fecdd3",
        "button.danger.active.background": "#fda4af",
        "button.danger.foreground": "#be123c",
        "info.background": "#ebf3fc",
        "info.foreground": "#1e4e8c",
        "chart.1": "#2563a6",
        "chart.2": "#059669",
        "chart.grid": "#e5e9f0",
        "caret": "#2563a6",
        "selection.background": "#2563a62e",
        "scrollbar.background": "#00000000",
        "scrollbar.thumb.background": "#cbd5e1cc",
        "scrollbar.thumb.hover.background": "#94a3b8"
      }
    }
  ]
}"##;

/// Semantic palette derived from the Quiet Precision Console Light/Dark token system.
/// All raw color values live exclusively inside this theme module.
#[derive(Clone, Copy, PartialEq)]
pub struct PanelPalette {
    pub is_dark: bool,
    pub window_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub surface: Hsla,
    pub surface_subtle: Hsla,
    pub elevated: Hsla,
    pub hairline: Hsla,
    pub input_bg: Hsla,
    pub nav_active: Hsla,
    pub border_default: Hsla,
    pub border_strong: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub text_disabled: Hsla,
    pub accent: Hsla,
    pub accent_fg: Hsla,
    pub accent_soft: Hsla,
    pub accent_text: Hsla,
    pub primary_bg: Hsla,
    pub primary_hover: Hsla,
    pub primary_fg: Hsla,
    pub primary_disabled_bg: Hsla,
    pub secondary_bg: Hsla,
    pub secondary_hover: Hsla,
    pub success_fg: Hsla,
    pub success_bg: Hsla,
    pub success_border: Hsla,
    pub warning_fg: Hsla,
    pub warning_bg: Hsla,
    pub warning_border: Hsla,
    pub danger_fg: Hsla,
    pub danger_bg: Hsla,
    pub danger_hover: Hsla,
    pub danger_border: Hsla,
    pub info_fg: Hsla,
    pub info_bg: Hsla,
    pub info_border: Hsla,
    pub chart_download: Hsla,
    pub chart_upload: Hsla,
    pub cache_hit_good: Hsla,
    pub chart_series: [Hsla; 11],
}

impl PanelPalette {
    pub fn of(cx: &App) -> Self {
        if cx.theme().mode.is_dark() {
            Self::dark()
        } else {
            Self::light()
        }
    }

    pub fn dark() -> Self {
        Self {
            is_dark: true,
            window_bg: rgb(0x11151b).into(),
            sidebar_bg: rgb(0x0d1014).into(),
            surface: rgb(0x161b22).into(),
            surface_subtle: rgb(0x1a212b).into(),
            elevated: rgb(0x1d242e).into(),
            hairline: rgb(0x222a35).into(),
            input_bg: rgb(0x0d1014).into(),
            nav_active: rgb(0x1d242e).into(),
            border_default: rgb(0x222a35).into(),
            border_strong: rgb(0x2e3948).into(),
            text_primary: rgb(0xecf2f8).into(),
            text_secondary: rgb(0x8b99a8).into(),
            text_muted: rgb(0x5e6c7c).into(),
            text_disabled: rgb(0x526071).into(),
            accent: rgb(0x5b9bd5).into(),
            accent_fg: rgb(0x0d1014).into(),
            accent_soft: rgb(0x172638).into(),
            accent_text: rgb(0x93c5fd).into(),
            primary_bg: rgb(0xe6edf3).into(),
            primary_hover: rgb(0xf0f6fc).into(),
            primary_fg: rgb(0x0d1014).into(),
            primary_disabled_bg: rgb(0x1d242e).into(),
            secondary_bg: rgb(0x1a212b).into(),
            secondary_hover: rgb(0x232c38).into(),
            success_fg: rgb(0x34d399).into(),
            success_bg: rgb(0x0e2920).into(),
            success_border: rgb(0x134e3a).into(),
            warning_fg: rgb(0xfbbf24).into(),
            warning_bg: rgb(0x2d210b).into(),
            warning_border: rgb(0x78450f).into(),
            danger_fg: rgb(0xfda4af).into(),
            danger_bg: rgb(0x38131e).into(),
            danger_hover: rgb(0x4f1a29).into(),
            danger_border: rgb(0x642032).into(),
            info_fg: rgb(0x93c5fd).into(),
            info_bg: rgb(0x172638).into(),
            info_border: rgb(0x284361).into(),
            chart_download: rgb(0x5b9bd5).into(),
            chart_upload: rgb(0x10b981).into(),
            cache_hit_good: rgb(0x10b981).into(),
            chart_series: [
                rgb(0x5b9bd5).into(),
                rgb(0x3d7ab0).into(),
                rgb(0x7c8cc4).into(),
                rgb(0x4e6e94).into(),
                rgb(0x2fa882).into(),
                rgb(0x237e63).into(),
                rgb(0x6b8aa8).into(),
                rgb(0x889ab2).into(),
                rgb(0xd4942a).into(),
                rgb(0xc67158).into(),
                rgb(0x5e6c7c).into(),
            ],
        }
    }

    pub fn light() -> Self {
        Self {
            is_dark: false,
            window_bg: rgb(0xfafbfc).into(),
            sidebar_bg: rgb(0xf2f4f7).into(),
            surface: rgb(0xffffff).into(),
            surface_subtle: rgb(0xf1f4f8).into(),
            elevated: rgb(0xe7edf5).into(),
            hairline: rgb(0xe5e9f0).into(),
            input_bg: rgb(0xffffff).into(),
            nav_active: rgb(0xe7edf5).into(),
            border_default: rgb(0xe5e9f0).into(),
            border_strong: rgb(0xcbd5e1).into(),
            text_primary: rgb(0x0f172a).into(),
            text_secondary: rgb(0x475569).into(),
            text_muted: rgb(0x64748b).into(),
            text_disabled: rgb(0x94a3b8).into(),
            accent: rgb(0x2563a6).into(),
            accent_fg: rgb(0xffffff).into(),
            accent_soft: rgb(0xebf3fc).into(),
            accent_text: rgb(0x1e4e8c).into(),
            primary_bg: rgb(0x0f172a).into(),
            primary_hover: rgb(0x1e293b).into(),
            primary_fg: rgb(0xffffff).into(),
            primary_disabled_bg: rgb(0xe2e8f0).into(),
            secondary_bg: rgb(0xffffff).into(),
            secondary_hover: rgb(0xeef2f6).into(),
            success_fg: rgb(0x047857).into(),
            success_bg: rgb(0xe6f7f0).into(),
            success_border: rgb(0xa7f3d0).into(),
            warning_fg: rgb(0xb45309).into(),
            warning_bg: rgb(0xfef3c7).into(),
            warning_border: rgb(0xfde68a).into(),
            danger_fg: rgb(0xbe123c).into(),
            danger_bg: rgb(0xffe4e6).into(),
            danger_hover: rgb(0xfecdd3).into(),
            danger_border: rgb(0xfda4af).into(),
            info_fg: rgb(0x1e4e8c).into(),
            info_bg: rgb(0xebf3fc).into(),
            info_border: rgb(0xbfdbfe).into(),
            chart_download: rgb(0x2563a6).into(),
            chart_upload: rgb(0x059669).into(),
            cache_hit_good: rgb(0x059669).into(),
            chart_series: [
                rgb(0x2563a6).into(),
                rgb(0x3b78b8).into(),
                rgb(0x5b6fa8).into(),
                rgb(0x456990).into(),
                rgb(0x0f8a68).into(),
                rgb(0x2a9d8f).into(),
                rgb(0x526c8c).into(),
                rgb(0x6c809a).into(),
                rgb(0xc2781a).into(),
                rgb(0xc45d3e).into(),
                rgb(0x8b99a8).into(),
            ],
        }
    }
}

fn parse_panel_themes() -> (Rc<ThemeConfig>, Rc<ThemeConfig>) {
    let set: ThemeSet =
        serde_json::from_str(PANEL_THEMES_JSON).expect("built-in Antigravity theme set is valid");
    let mut dark = None;
    let mut light = None;
    for config in set.themes {
        if config.mode.is_dark() {
            dark = Some(Rc::new(config));
        } else {
            light = Some(Rc::new(config));
        }
    }
    (
        light.expect("Antigravity Light theme exists"),
        dark.expect("Antigravity Dark theme exists"),
    )
}

fn pick_font_family(cx: &App, preferred: &[&str], fallback: &str) -> SharedString {
    let available = cx.text_system().all_font_names();
    for candidate in preferred {
        if available
            .iter()
            .any(|name| name.eq_ignore_ascii_case(candidate))
        {
            return SharedString::from(*candidate);
        }
    }
    SharedString::from(fallback.to_string())
}

pub fn install_panel_theme(mode: ThemeMode, cx: &mut App) {
    crate::assets::register_bundled_fonts(cx);
    let (light, dark) = parse_panel_themes();
    let ui_font = pick_font_family(
        cx,
        &[
            crate::assets::BUNDLED_UI_FONT_FAMILY,
            crate::assets::BUNDLED_UI_FONT_FAMILY_ZH_CN,
            "Noto Sans SC",
            "Microsoft YaHei UI",
            "Segoe UI",
        ],
        ".SystemUIFont",
    );
    let mono_font = pick_font_family(
        cx,
        &["JetBrains Mono", "Cascadia Mono", "Consolas"],
        "Consolas",
    );

    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
        theme.font_family = ui_font;
        theme.mono_font_family = mono_font;
        theme.font_size = px(14.);
        theme.mono_font_size = px(12.);
        theme.radius = px(6.);
        theme.radius_lg = px(8.);
        theme.shadow = false;
    });
    Theme::change(mode, None, cx);
}

pub fn set_panel_theme_mode(mode: ThemeMode, root: Option<&Path>, cx: &mut App) {
    Theme::change(mode, None, cx);
    if let Some(root) = root {
        save_theme_preference(root, mode);
    }
}

#[derive(Serialize, Deserialize)]
struct ThemePreference {
    mode: String,
}

pub fn load_theme_preference(root: &Path) -> ThemeMode {
    let primary = crate::elevation::resolve_state_dir(root).join("panel-theme.json");
    let raw = if primary.is_file() {
        fs::read_to_string(primary)
    } else {
        // One-time read fallback for upgrades from legacy proxy/runtime/state layout.
        fs::read_to_string(root.join("proxy/runtime/state/panel-theme.json"))
    };
    let Ok(raw) = raw else {
        return ThemeMode::Dark;
    };
    let Ok(pref) = serde_json::from_str::<ThemePreference>(&raw) else {
        return ThemeMode::Dark;
    };
    if pref.mode.eq_ignore_ascii_case("light") {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    }
}

fn save_theme_preference(root: &Path, mode: ThemeMode) {
    let path = crate::elevation::resolve_state_dir(root).join("panel-theme.json");
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let pref = ThemePreference {
        mode: if mode.is_dark() { "dark" } else { "light" }.to_string(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&pref) {
        let _ = ag_settings::atomic_write(&path, json.as_bytes());
    }
}

#[cfg(test)]
pub(crate) fn panel_theme_color_hex(theme_name: &str, color_key: &str) -> Option<String> {
    let raw: serde_json::Value = serde_json::from_str(PANEL_THEMES_JSON).ok()?;
    let themes = raw.get("themes")?.as_array()?;
    let theme = themes
        .iter()
        .find(|t| t.get("name").and_then(serde_json::Value::as_str) == Some(theme_name))?;
    theme
        .get("colors")?
        .get(color_key)?
        .as_str()
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_preference_uses_dynamic_state_dir_and_falls_back_once_to_legacy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();

        // Missing file defaults to Dark.
        assert_eq!(load_theme_preference(root), ThemeMode::Dark);

        // One-time read fallback from legacy proxy/runtime/state/panel-theme.json.
        let legacy = root.join("proxy/runtime/state/panel-theme.json");
        fs::create_dir_all(legacy.parent().unwrap()).expect("create legacy dir");
        fs::write(&legacy, r#"{"mode":"light"}"#).expect("write legacy theme");
        assert_eq!(load_theme_preference(root), ThemeMode::Light);

        // Saving writes strictly to data/state/panel-theme.json and overrides legacy read.
        save_theme_preference(root, ThemeMode::Dark);
        assert!(root.join("data/state/panel-theme.json").is_file());
        assert_eq!(load_theme_preference(root), ThemeMode::Dark);

        // Custom [paths].state in config.toml redirects load/save cleanly.
        fs::write(
            root.join("config.toml"),
            "schema_version = 1\n[paths]\nstate = \"data/alt-state\"\n",
        )
        .expect("write config.toml");
        // Falls back to legacy once because data/alt-state/panel-theme.json does not exist yet.
        assert_eq!(load_theme_preference(root), ThemeMode::Light);
        save_theme_preference(root, ThemeMode::Dark);
        assert!(root.join("data/alt-state/panel-theme.json").is_file());
        assert_eq!(load_theme_preference(root), ThemeMode::Dark);
    }
}
