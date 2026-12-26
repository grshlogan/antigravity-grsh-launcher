//! Isolated child Entity views for the tri-axis session curve hover readout bar and vertical
//! crosshair overlays. Pointer hover moves notify only these lightweight entities rather than
//! re-rendering the entire `ControlPanelView`.
use crate::{
    model::{StepSeriesPoint, UsageAccountSummary, fmt_opt_pct},
    theme::PanelPalette,
    usage_charts::{CacheHitBucket, format_step_hover_readout, paint_hover_crosshair},
};
use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, TestSupportExt as _, Window, canvas, div, px,
};
use std::sync::Arc;

#[derive(Clone)]
pub struct CurveHoverSnapshot {
    pub hover_idx: Option<usize>,
    pub v_start: usize,
    pub v_end: usize,
    pub is_bucket_merged: bool,
    pub step_series: Arc<[StepSeriesPoint]>,
    pub accounts: Arc<[UsageAccountSummary]>,
    pub(crate) cache_buckets: Arc<[CacheHitBucket]>,
    pub default_readout: String,
    pub is_decode: bool,
    pub palette: PanelPalette,
    pub mono: SharedString,
}

impl Default for CurveHoverSnapshot {
    fn default() -> Self {
        Self {
            hover_idx: None,
            v_start: 0,
            v_end: 0,
            is_bucket_merged: false,
            step_series: Arc::from([]),
            accounts: Arc::from([]),
            cache_buckets: Arc::from([]),
            default_readout: String::new(),
            is_decode: false,
            palette: PanelPalette::dark(),
            mono: SharedString::from("Consolas"),
        }
    }
}

pub struct CurveReadoutView {
    snapshot: CurveHoverSnapshot,
}

impl Default for CurveReadoutView {
    fn default() -> Self {
        Self::new()
    }
}

impl CurveReadoutView {
    pub fn new() -> Self {
        Self {
            snapshot: CurveHoverSnapshot::default(),
        }
    }

    pub fn sync_data(&mut self, snapshot: CurveHoverSnapshot, cx: &mut Context<Self>) {
        self.snapshot = snapshot;
        cx.notify();
    }

    pub fn set_hover(&mut self, hover_idx: Option<usize>, cx: &mut Context<Self>) {
        if self.snapshot.hover_idx != hover_idx {
            self.snapshot.hover_idx = hover_idx;
            cx.notify();
        }
    }
}

impl Render for CurveReadoutView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.snapshot;
        let hover_abs_idx = s.hover_idx.filter(|i| *i < s.step_series.len());
        let hover_local_idx =
            hover_abs_idx.and_then(|i| (i >= s.v_start && i < s.v_end).then_some(i - s.v_start));
        let readout_text = match hover_abs_idx.and_then(|i| s.step_series.get(i)) {
            Some(pt) => {
                let mut text = format_step_hover_readout(pt, &s.accounts, s.is_decode);
                if s.is_bucket_merged
                    && let Some(local) = hover_local_idx
                    && let Some(b) = s
                        .cache_buckets
                        .iter()
                        .find(|b| local >= b.start_idx && local <= b.end_idx)
                    && b.step_count > 1
                {
                    let min_s = fmt_opt_pct(b.min_rate);
                    let max_s = fmt_opt_pct(b.max_rate);
                    let bust_s = if b.bust_count > 0 {
                        format!(" · 突变 {} 次", b.bust_count)
                    } else {
                        String::new()
                    };
                    text.push_str(&format!(
                        "  [分桶 #{}-#{}: {}–{}{}]",
                        b.start_step_idx, b.end_step_idx, min_s, max_s, bust_s
                    ));
                }
                text
            }
            None => s.default_readout.clone(),
        };

        div()
            .id("usage-curve-readout-bar")
            .test_support()
            .w_full()
            .px(px(9.))
            .py(px(5.))
            .rounded(px(5.))
            .bg(s.palette.surface_subtle)
            .border_1()
            .border_color(s.palette.hairline)
            .font_family(s.mono.clone())
            .text_size(px(11.5))
            .text_color(if hover_abs_idx.is_some() {
                s.palette.text_primary
            } else {
                s.palette.text_secondary
            })
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(readout_text)
    }
}

pub struct CurveCrosshairView {
    hover_local_idx: Option<usize>,
    visible_len: usize,
    palette: PanelPalette,
}

impl Default for CurveCrosshairView {
    fn default() -> Self {
        Self::new()
    }
}

impl CurveCrosshairView {
    pub fn new() -> Self {
        Self {
            hover_local_idx: None,
            visible_len: 0,
            palette: PanelPalette::dark(),
        }
    }

    pub fn sync_data(
        &mut self,
        hover_local_idx: Option<usize>,
        visible_len: usize,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) {
        if self.hover_local_idx != hover_local_idx
            || self.visible_len != visible_len
            || self.palette != palette
        {
            self.hover_local_idx = hover_local_idx;
            self.visible_len = visible_len;
            self.palette = palette;
            cx.notify();
        }
    }

    pub fn set_hover_local(&mut self, hover_local_idx: Option<usize>, cx: &mut Context<Self>) {
        if self.hover_local_idx != hover_local_idx {
            self.hover_local_idx = hover_local_idx;
            cx.notify();
        }
    }
}

impl Render for CurveCrosshairView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let hover_local_idx = self.hover_local_idx;
        let visible_len = self.visible_len;
        let palette = self.palette;
        div().absolute().inset_0().child(
            canvas(
                move |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    paint_hover_crosshair(bounds, hover_local_idx, visible_len, palette, window);
                },
            )
            .w_full()
            .h_full(),
        )
    }
}
