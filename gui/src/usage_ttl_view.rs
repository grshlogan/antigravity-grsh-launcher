//! Isolated child Entity view for the 1-second TTL countdown pills so ticking every second
//! repaints only the pill instead of notifying the root `ControlPanelView`.
use crate::{
    theme::PanelPalette,
    usage_charts::{fmt_ttl_countdown, is_ttl_warning, translate_ttl_source},
};
use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    TestSupportExt as _, Window, div, px,
};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TtlPillStyle {
    OverviewCompact,
    CacheDiagSoftPill,
}

pub struct UsageTtlPillView {
    style: TtlPillStyle,
    ttl_remaining_sec: Option<u64>,
    loaded_at: Option<Instant>,
    ttl_source: String,
    ttl_warn_sec: u64,
    palette: PanelPalette,
}

impl UsageTtlPillView {
    pub fn new(style: TtlPillStyle, palette: PanelPalette) -> Self {
        Self {
            style,
            ttl_remaining_sec: None,
            loaded_at: None,
            ttl_source: String::new(),
            ttl_warn_sec: 300,
            palette,
        }
    }

    pub fn sync(
        &mut self,
        ttl_remaining_sec: Option<u64>,
        loaded_at: Option<Instant>,
        ttl_source: &str,
        ttl_warn_sec: u64,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) {
        let changed = self.ttl_remaining_sec != ttl_remaining_sec
            || self.loaded_at != loaded_at
            || self.ttl_source != ttl_source
            || self.ttl_warn_sec != ttl_warn_sec
            || self.palette != palette;
        if changed {
            self.ttl_remaining_sec = ttl_remaining_sec;
            self.loaded_at = loaded_at;
            self.ttl_source.clear();
            self.ttl_source.push_str(ttl_source);
            self.ttl_warn_sec = ttl_warn_sec;
            self.palette = palette;
            cx.notify();
        }
    }

    pub fn tick(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    fn effective_ttl(&self) -> Option<u64> {
        let base = self.ttl_remaining_sec?;
        let elapsed = self
            .loaded_at
            .map(|loaded| Instant::now().saturating_duration_since(loaded).as_secs())
            .unwrap_or(0);
        Some(base.saturating_sub(elapsed))
    }
}

impl Render for UsageTtlPillView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let eff_ttl = self.effective_ttl();
        let src = translate_ttl_source(&self.ttl_source);
        let warn = is_ttl_warning(eff_ttl, self.ttl_warn_sec);
        let palette = self.palette;

        match self.style {
            TtlPillStyle::OverviewCompact => {
                let label = if let Some(sec) = eff_ttl {
                    let mins = sec / 60;
                    let rem = sec % 60;
                    format!("TTL {mins}m {rem:02}s · {src}")
                } else {
                    format!("TTL — · {src}")
                };
                div()
                    .id("usage-overview-ttl-pill")
                    .test_support()
                    .text_size(px(12.))
                    .text_color(if warn {
                        palette.warning_fg
                    } else {
                        palette.text_muted
                    })
                    .child(label)
                    .into_any_element()
            }
            TtlPillStyle::CacheDiagSoftPill => {
                let ttl_text = fmt_ttl_countdown(eff_ttl);
                let (bg, fg) = match eff_ttl {
                    None => (palette.surface_subtle, palette.text_muted),
                    Some(_) if warn => (palette.warning_bg, palette.warning_fg),
                    Some(_) => (palette.success_bg, palette.success_fg),
                };
                let label = if eff_ttl.is_some() {
                    format!("缓存余量 {ttl_text} · {src}")
                } else {
                    "缓存余量 —".to_string()
                };
                div()
                    .id("usage-cache-diag-ttl-pill")
                    .test_support()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(5.))
                    .bg(bg)
                    .text_size(px(11.5))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(label)
                    .into_any_element()
            }
        }
    }
}
