use crate::{
    model::{
        AccountSegment, StepSeriesPoint, UsageAccountSummary, UsageActiveContext,
        UsageCacheDiagnostics, UsageCongestionCell, UsageHeatmapDay, UsageModelRow,
        UsageSeriesBucket, fmt_account_display, fmt_opt_ms_sec, fmt_opt_pct, fmt_opt_tokens,
        fmt_opt_tps, fmt_tokens_compact, precision_badge_text,
    },
    panel::{ControlPanelView, PanelBtnStyle},
    theme::PanelPalette,
    usage_state::{CachedCurvePrepared, CurveCacheStats, MinimapDragMode, SessionCurveViewport},
};
use gpui_kit::{
    AnyElement, Bounds, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, PathBuilder, Pixels, Role, ScrollDelta, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, canvas,
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    div, fill, point,
    prelude::FluentBuilder as _,
    px, relative, size,
};
use std::{cell::Cell, rc::Rc, sync::Arc, time::Instant};

const CONGESTION_BUCKET_LABELS: [&str; 6] = ["00-04", "04-08", "08-12", "12-16", "16-20", "20-24"];
const HEATMAP_MAX_DAYS: usize = 364;
const WEEKDAY_LABELS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
const SESSION_ACCOUNT_COLOR_SLOTS: [usize; 7] = [0, 4, 6, 8, 2, 9, 1];
pub(crate) const CACHE_HIT_MAX_BARS: usize = 120;
pub(crate) const CACHE_HIT_MIN_PITCH_PX: f32 = 4.0;

/// Computes width-driven bar count cap so bars never collapse into sub-4px mush or turn into bricks.
pub(crate) fn compute_cache_hit_max_bars(canvas_width_px: f32) -> usize {
    if !canvas_width_px.is_finite() || canvas_width_px <= 0.0 {
        return CACHE_HIT_MAX_BARS;
    }
    ((canvas_width_px / CACHE_HIT_MIN_PITCH_PX).floor() as usize).clamp(48, 360)
}

/// Returns the dedicated emerald color for healthy cache hit bars (>= 70%).
/// Explicitly decoupled from `palette.chart_series[0]` (slate-blue) in both themes.
pub(crate) fn cache_hit_good_color(palette: PanelPalette) -> Hsla {
    palette.cache_hit_good
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CacheHitBucket {
    pub start_step_idx: i64,
    pub end_step_idx: i64,
    pub start_idx: usize,
    pub end_idx: usize,
    pub step_count: usize,
    /// Minimum valid `cache_hit_rate` across all points in the bucket (`None` if all missing).
    pub min_rate: Option<f64>,
    /// Maximum valid `cache_hit_rate` across all points in the bucket (`None` if all missing).
    pub max_rate: Option<f64>,
    pub cache_bust: bool,
    pub bust_count: usize,
    pub compacted: bool,
}

/// Partitions `slice` into at most `max_bars` buckets, preserving `min_rate`, `max_rate`,
/// `bust_count`, and `compacted` so zoomed-out views never smooth away cache-hit valleys or mutations.
pub(crate) fn bucket_cache_hit_min(
    slice: &[StepSeriesPoint],
    max_bars: usize,
) -> Vec<CacheHitBucket> {
    if slice.is_empty() {
        return Vec::new();
    }
    let cap = max_bars.max(1);
    if slice.len() <= cap {
        return slice
            .iter()
            .enumerate()
            .map(|(i, pt)| {
                let rate = pt
                    .cache_hit_rate
                    .filter(|v| v.is_finite())
                    .map(|v| v.clamp(0.0, 100.0));
                CacheHitBucket {
                    start_step_idx: pt.step_idx,
                    end_step_idx: pt.step_idx,
                    start_idx: i,
                    end_idx: i,
                    step_count: 1,
                    min_rate: rate,
                    max_rate: rate,
                    cache_bust: pt.cache_bust,
                    bust_count: usize::from(pt.cache_bust),
                    compacted: pt.compacted,
                }
            })
            .collect();
    }
    let n = slice.len();
    let mut out = Vec::with_capacity(cap);
    for b in 0..cap {
        let lo = b * n / cap;
        let hi = ((b + 1) * n / cap).max(lo + 1).min(n);
        let group = &slice[lo..hi];
        let mut min_rate: Option<f64> = None;
        let mut max_rate: Option<f64> = None;
        let mut cache_bust = false;
        let mut bust_count = 0usize;
        let mut compacted = false;
        for pt in group {
            if let Some(rate) = pt.cache_hit_rate.filter(|v| v.is_finite()) {
                let clamped = rate.clamp(0.0, 100.0);
                min_rate = Some(min_rate.map_or(clamped, |m| m.min(clamped)));
                max_rate = Some(max_rate.map_or(clamped, |m| m.max(clamped)));
            }
            if pt.cache_bust {
                cache_bust = true;
                bust_count += 1;
            }
            compacted |= pt.compacted;
        }
        out.push(CacheHitBucket {
            start_step_idx: group[0].step_idx,
            end_step_idx: group[group.len() - 1].step_idx,
            start_idx: lo,
            end_idx: hi - 1,
            step_count: group.len(),
            min_rate,
            max_rate,
            cache_bust,
            bust_count,
            compacted,
        });
    }
    out
}

/// Computes a P95-based soft-cap ceiling in O(N) average time using `select_nth_unstable_by`
/// so rare extreme TTFT outliers do not flatten normal curves.
/// Returns `(scale_max, raw_max, is_clipped)`.
pub(crate) fn compute_soft_cap_max(values: &[Option<f64>], floor: f64) -> (f64, f64, bool) {
    let mut samples: Vec<f64> = Vec::new();
    let mut raw_max = 0.0_f64;
    for raw in values.iter().filter_map(|v| *v) {
        if raw.is_finite() && raw > 0.0 {
            if raw > raw_max {
                raw_max = raw;
            }
            samples.push(raw);
        }
    }
    if samples.is_empty() {
        return (floor, floor, false);
    }
    if samples.len() >= 10 {
        let p95_idx = (((samples.len() - 1) as f64 * 0.95).round() as usize).min(samples.len() - 1);
        let (_, &mut p95, _) = samples.select_nth_unstable_by(p95_idx, |a, b| a.total_cmp(b));
        if raw_max > p95 * 1.4 {
            let cap = (p95 * 1.2).max(floor);
            if raw_max > cap {
                return (cap, raw_max, true);
            }
        }
    }
    (raw_max.max(floor), raw_max.max(floor), false)
}

/// Per-pixel Min-Max decimation preserving every peak and trough while bounding vertices to `<= 2 * max_columns`.
pub(crate) fn decimate_polyline_minmax(
    values: &[Option<f64>],
    max_columns: usize,
) -> Vec<(usize, f64)> {
    let n = values.len();
    if n == 0 {
        return Vec::new();
    }
    let cols = max_columns.max(1);
    if n <= cols {
        return values
            .iter()
            .enumerate()
            .filter_map(|(i, raw)| raw.filter(|v| v.is_finite() && *v >= 0.0).map(|v| (i, v)))
            .collect();
    }
    let mut out = Vec::with_capacity(cols * 2);
    for col in 0..cols {
        let lo = col * n / cols;
        let hi = ((col + 1) * n / cols).max(lo + 1).min(n);
        let mut min_pt: Option<(usize, f64)> = None;
        let mut max_pt: Option<(usize, f64)> = None;
        for (i, raw) in values[lo..hi].iter().enumerate() {
            if let Some(v) = raw.filter(|v| v.is_finite() && *v >= 0.0) {
                let abs_i = lo + i;
                if min_pt.is_none_or(|(_, mv)| v < mv) {
                    min_pt = Some((abs_i, v));
                }
                if max_pt.is_none_or(|(_, mv)| v > mv) {
                    max_pt = Some((abs_i, v));
                }
            }
        }
        match (min_pt, max_pt) {
            (Some(a), Some(b)) if a.0 == b.0 => out.push(a),
            (Some(a), Some(b)) if a.0 < b.0 => {
                out.push(a);
                out.push(b);
            }
            (Some(a), Some(b)) => {
                out.push(b);
                out.push(a);
            }
            _ => {}
        }
    }
    out
}

/// Per-pixel Min-Max decimation that also records real breakpoints.
///
/// Emits `(index, value, gap)` where `gap == true` marks the first vertex of a run, i.e. there is
/// a `None`/non-finite/negative sample earlier in the source that breaks it. The first vertex of
/// the whole series never carries `gap`.
///
/// `None`/invalid samples start a new run both across buckets and *inside* a bucket: each bucket
/// is split into its maximal valid runs and each run gets its own in-order min/max. A run of one
/// sample contributes that single vertex; a flat multi-sample run still emits distinct min/max
/// indices (a genuinely single sample emits one vertex). Output stays `O(cols + runs)` and
/// `<= 2 * cols` for contiguous data.
pub(crate) fn decimate_polyline_minmax_with_gaps(
    values: &[Option<f64>],
    max_columns: usize,
) -> Vec<(usize, f64, bool)> {
    let n = values.len();
    if n == 0 {
        return Vec::new();
    }
    let cols = max_columns.max(1);
    if n <= cols {
        // Small series are emitted verbatim; a real `None`/invalid sample still starts a new run
        // so the painter never bridges a genuine breakpoint.
        let mut out: Vec<(usize, f64, bool)> = Vec::with_capacity(n);
        let mut broke = false;
        for (i, raw) in values.iter().enumerate() {
            if let Some(v) = raw.filter(|v| v.is_finite() && *v >= 0.0) {
                out.push((i, v, broke));
                broke = false;
            } else {
                broke = true;
            }
        }
        return out;
    }
    let mut out: Vec<(usize, f64, bool)> = Vec::with_capacity(cols * 2);
    // True once an invalid sample has been seen since the last emitted vertex, i.e. the next run
    // starts a new sub-path. The very first vertex of the series never carries a gap.
    let mut need_gap = false;
    for col in 0..cols {
        let lo = col * n / cols;
        let hi = ((col + 1) * n / cols).max(lo + 1).min(n);
        let mut i = lo;
        while i < hi {
            let Some(v) = values[i].filter(|v| v.is_finite() && *v >= 0.0) else {
                // An invalid sample closes the run; the next valid sample starts a new one.
                need_gap = true;
                i += 1;
                continue;
            };
            // Collect this contiguous valid run [run_lo, run_hi) and its in-order min/max.
            let run_lo = i;
            let mut run_hi = i;
            let mut min_pt: (usize, f64) = (i, v);
            let mut max_pt: (usize, f64) = (i, v);
            while run_hi < hi {
                match values[run_hi].filter(|v| v.is_finite() && *v >= 0.0) {
                    Some(rv) => {
                        if rv < min_pt.1 {
                            min_pt = (run_hi, rv);
                        }
                        if rv > max_pt.1 {
                            max_pt = (run_hi, rv);
                        }
                        run_hi += 1;
                    }
                    None => break,
                }
            }
            let starts_new_run = need_gap;
            // Emit the run's min and max in source order, with the gap flag only on the first
            // emitted vertex of the run. A flat run (all values equal, so min == max index) with
            // more than one sample is still a multi-point run: emit its first and last vertex so
            // it stays a line instead of collapsing into an isolated single-point Dot.
            if min_pt.0 == max_pt.0 {
                if run_hi - run_lo >= 2 {
                    out.push((run_lo, v, starts_new_run));
                    out.push((run_hi - 1, v, false));
                } else {
                    out.push((min_pt.0, min_pt.1, starts_new_run));
                }
            } else if min_pt.0 < max_pt.0 {
                out.push((min_pt.0, min_pt.1, starts_new_run));
                out.push((max_pt.0, max_pt.1, false));
            } else {
                out.push((max_pt.0, max_pt.1, starts_new_run));
                out.push((min_pt.0, min_pt.1, false));
            }
            need_gap = false;
            i = run_hi;
        }
    }
    out
}

/// One rendered polyline primitive produced by [`decimated_polyline_geometry`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DecimatedPolylineOp {
    /// Start a new sub-path at the given vertex.
    Move(usize, f64),
    /// Extend the current sub-path to the given vertex.
    Line(usize, f64),
    /// Paint an isolated single-vertex run as a 4px dot.
    Dot(usize, f64),
}

/// Pure geometry for [`paint_decimated_polyline`]: turns downsampled vertices plus an explicit
/// `gap` flag per vertex into `Move`/`Line`/`Dot` operations without depending on `Window`.
///
/// A vertex with `gap == true` always starts a fresh sub-path (a real `None` breakpoint from the
/// source series). A vertex with `gap == false` continues the current sub-path even when its
/// index jumps by more than 1, because min/max downsampling of one contiguous run emits sparse
/// source indices that must still be connected. Every run holding a single vertex is emitted as
/// a `Dot` so isolated points are never dropped, independent of source length.
pub(crate) fn decimated_polyline_geometry(
    pts: &[(usize, f64, bool)],
    total_len: usize,
) -> Vec<DecimatedPolylineOp> {
    if total_len == 0 || pts.is_empty() {
        return Vec::new();
    }
    let mut ops: Vec<DecimatedPolylineOp> = Vec::with_capacity(pts.len());
    let mut run: Vec<(usize, f64)> = Vec::new();
    fn flush(ops: &mut Vec<DecimatedPolylineOp>, run: &mut Vec<(usize, f64)>) {
        if run.is_empty() {
            return;
        }
        if run.len() == 1 {
            ops.push(DecimatedPolylineOp::Dot(run[0].0, run[0].1));
        } else {
            ops.push(DecimatedPolylineOp::Move(run[0].0, run[0].1));
            for &(i, v) in run.iter().skip(1) {
                ops.push(DecimatedPolylineOp::Line(i, v));
            }
        }
        run.clear();
    }
    for &(i, v, gap) in pts {
        if gap {
            flush(&mut ops, &mut run);
        }
        run.push((i, v));
    }
    flush(&mut ops, &mut run);
    ops
}

/// Formats epoch milliseconds as `YYYY-MM-DD HH:mm:ss` (UTC) without external crates.
pub(crate) fn format_utc_timestamp(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return "—".to_string();
    }
    let total_secs = ts_ms.div_euclid(1000);
    let days = total_secs.div_euclid(86_400);
    let sod = total_secs.rem_euclid(86_400);
    let hour = sod / 3_600;
    let minute = (sod % 3_600) / 60;
    let second = sod % 60;
    // Howard Hinnant's civil_from_days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02}:{second:02}")
}

/// Formats the single-line fixed readout bar above the synchronized 3-curve session timeline.
pub(crate) fn format_step_hover_readout(
    point: &StepSeriesPoint,
    accounts: &[UsageAccountSummary],
    is_decode: bool,
) -> String {
    let ts = format_utc_timestamp(point.ts_ms);
    let acct = fmt_account_display(&point.account_id, accounts);
    let ctx = fmt_opt_tokens(point.context_tokens);
    let cache = fmt_opt_pct(point.cache_hit_rate);
    let event_label = match (point.compacted, point.cache_bust) {
        (true, true) => "压缩 · 缓存突变",
        (true, false) => "上下文压缩",
        (false, true) => "缓存突变",
        (false, false) => "常规",
    };
    let ttft = fmt_opt_ms_sec(point.ttft_ms);
    let tps = fmt_opt_tps(if is_decode {
        point.tps_decode
    } else {
        point.tps_e2e
    });
    format!(
        "步 #{} · {} · {} · 上下文 {} · 缓存命中 {}（{}）· 首字 {} · {}",
        point.step_idx, ts, acct, ctx, cache, event_label, ttft, tps
    )
}

fn norm_curve_account_id(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unattributed") {
        "unattributed"
    } else {
        trimmed
    }
}

fn collect_ordered_curve_accounts(
    step_series: &[StepSeriesPoint],
    segments: &[AccountSegment],
) -> Arc<[String]> {
    let mut ordered: Vec<String> = Vec::new();
    for seg in segments {
        let aid = norm_curve_account_id(&seg.account_id);
        if !ordered.iter().any(|existing| existing.as_str() == aid) {
            ordered.push(aid.to_string());
        }
    }
    for pt in step_series {
        let aid = norm_curve_account_id(&pt.account_id);
        if !ordered.iter().any(|existing| existing.as_str() == aid) {
            ordered.push(aid.to_string());
        }
    }
    Arc::from(ordered)
}

fn resolve_curve_account_color(
    account_id: &str,
    ordered_accounts: &[String],
    palette: PanelPalette,
) -> Hsla {
    let norm = norm_curve_account_id(account_id);
    if norm == "unattributed" {
        return palette.chart_series[10];
    }
    let non_unattr_pos = ordered_accounts
        .iter()
        .filter(|id| id.as_str() != "unattributed")
        .position(|id| id.as_str() == norm)
        .unwrap_or(0);
    let slot = SESSION_ACCOUNT_COLOR_SLOTS[non_unattr_pos % SESSION_ACCOUNT_COLOR_SLOTS.len()];
    palette.chart_series[slot]
}

fn fnv1a_byte(hash: &mut u64, b: u8) {
    *hash ^= u64::from(b);
    *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
}

fn fnv1a_str(hash: &mut u64, s: &str) {
    for &b in s.as_bytes() {
        fnv1a_byte(hash, b);
    }
    fnv1a_byte(hash, 0xff);
}

fn fnv1a_i64(hash: &mut u64, v: i64) {
    for b in v.to_le_bytes() {
        fnv1a_byte(hash, b);
    }
}

fn compute_curve_attribution_signature(
    step_series: &[StepSeriesPoint],
    segments: &[AccountSegment],
) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    fnv1a_i64(&mut hash, segments.len() as i64);
    for seg in segments {
        fnv1a_i64(&mut hash, seg.segment_index as i64);
        fnv1a_str(&mut hash, norm_curve_account_id(&seg.account_id));
        fnv1a_i64(&mut hash, seg.start_step_idx);
        fnv1a_i64(&mut hash, seg.end_step_idx);
        fnv1a_i64(&mut hash, seg.steps_count as i64);
    }
    fnv1a_byte(&mut hash, 0xfe);
    fnv1a_i64(&mut hash, step_series.len() as i64);
    for pt in step_series {
        fnv1a_i64(&mut hash, pt.step_idx);
        fnv1a_str(&mut hash, norm_curve_account_id(&pt.account_id));
    }
    hash
}

fn build_prepared_curve_cache(
    session_id: &str,
    step_series: &[StepSeriesPoint],
    segments: &[AccountSegment],
    is_decode: bool,
) -> CachedCurvePrepared {
    let attribution_signature = compute_curve_attribution_signature(step_series, segments);
    let ordered_accounts = collect_ordered_curve_accounts(step_series, segments);
    let mut peak_context: Option<u64> = None;
    let mut cache_sum = 0.0_f64;
    let mut cache_count = 0usize;
    let mut peak_ttft_ms: Option<f64> = None;
    let mut peak_tps: Option<f64> = None;
    let mut compaction_count = 0usize;
    let mut cache_bust_count = 0usize;

    let mut ctx_vals = Vec::with_capacity(step_series.len());
    let mut ttft_vals = Vec::with_capacity(step_series.len());
    let mut tps_vals = Vec::with_capacity(step_series.len());
    let mut compaction_indices = Vec::new();
    let mut stage_runs: Vec<(usize, usize, String)> = Vec::new();

    for (i, pt) in step_series.iter().enumerate() {
        if let Some(c) = pt.context_tokens {
            peak_context = Some(peak_context.map_or(c, |m| m.max(c)));
        }
        ctx_vals.push(pt.context_tokens.map(|v| v as f64));

        if let Some(rate) = pt.cache_hit_rate.filter(|v| v.is_finite()) {
            cache_sum += rate.clamp(0.0, 100.0);
            cache_count += 1;
        }
        if let Some(ms) = pt.ttft_ms.filter(|v| v.is_finite() && *v >= 0.0) {
            peak_ttft_ms = Some(peak_ttft_ms.map_or(ms, |m| m.max(ms)));
        }
        ttft_vals.push(pt.ttft_ms.filter(|v| v.is_finite() && *v >= 0.0));

        let raw_tps = if is_decode { pt.tps_decode } else { pt.tps_e2e };
        let valid_tps = raw_tps.filter(|v| v.is_finite() && *v >= 0.0);
        if let Some(tps) = valid_tps {
            peak_tps = Some(peak_tps.map_or(tps, |m| m.max(tps)));
        }
        tps_vals.push(valid_tps);

        if pt.compacted {
            compaction_count += 1;
            compaction_indices.push(i);
        }
        if pt.cache_bust {
            cache_bust_count += 1;
        }
        let norm_acct = norm_curve_account_id(&pt.account_id);
        if let Some(last_run) = stage_runs.last_mut()
            && last_run.2.as_str() == norm_acct
        {
            last_run.1 = i + 1;
        } else {
            stage_runs.push((i, i + 1, norm_acct.to_string()));
        }
    }

    let first_step_idx = step_series.first().map(|p| p.step_idx).unwrap_or(0);
    let last_step_idx = step_series.last().map(|p| p.step_idx).unwrap_or(0);
    let full_ctx_peak = peak_context.unwrap_or(0) as f64;
    let distinct_accounts = ordered_accounts.len();
    let minimap_ctx_decimated = Arc::from(decimate_polyline_minmax_with_gaps(&ctx_vals, 720));

    CachedCurvePrepared {
        session_id: session_id.to_string(),
        step_len: step_series.len(),
        first_step_idx,
        last_step_idx,
        is_decode,
        attribution_signature,
        ordered_accounts,
        stats: CurveCacheStats {
            step_count: step_series.len(),
            peak_context,
            avg_cache_hit: (cache_count > 0).then_some(cache_sum / cache_count as f64),
            peak_ttft_ms,
            peak_tps,
            compaction_count,
            cache_bust_count,
            distinct_accounts,
        },
        ctx_vals: Arc::from(ctx_vals),
        ttft_vals: Arc::from(ttft_vals),
        tps_vals: Arc::from(tps_vals),
        compaction_indices: Arc::from(compaction_indices),
        stage_runs: Arc::from(stage_runs),
        minimap_ctx_decimated,
        full_ctx_peak,
    }
}

fn build_session_tri_axis_aria_label(stats: &CurveCacheStats, is_decode: bool) -> String {
    let mode_label = speed_mode_display(is_decode);
    if stats.step_count == 0 {
        return format!("单对话三同轴时序曲线（{mode_label}）：暂无单步时序曲线数据");
    }
    format!(
        "单对话三同轴时序曲线（精确，{}）：共 {} 步，峰值上下文 {}，平均缓存命中 {}，峰值首字延迟 {}，峰值吞吐 {}，上下文压缩 {} 次，涉及 {} 个账号",
        mode_label,
        stats.step_count,
        fmt_opt_tokens(stats.peak_context),
        fmt_opt_pct(stats.avg_cache_hit),
        fmt_opt_ms_sec(stats.peak_ttft_ms),
        fmt_opt_tps(stats.peak_tps),
        stats.compaction_count,
        stats.distinct_accounts,
    )
}

#[allow(clippy::too_many_arguments)]
fn paint_account_bands_from_runs(
    bounds: Bounds<Pixels>,
    stage_runs: &[(usize, usize, String)],
    v_start: usize,
    v_end: usize,
    ordered_accounts: &[String],
    palette: PanelPalette,
    window: &mut Window,
    alpha_scale: f32,
) {
    let span = v_end.saturating_sub(v_start);
    if span == 0 || bounds.size.width <= px(1.) {
        return;
    }
    let w = f32::from(bounds.size.width);
    let h = bounds.size.height;
    let x0 = f32::from(bounds.origin.x);
    let y0 = bounds.origin.y;
    let band_alpha = (if palette.is_dark { 0.14 } else { 0.11 }) * alpha_scale;

    for (r_start, r_end, acct) in stage_runs {
        if *r_end <= v_start {
            continue;
        }
        if *r_start >= v_end {
            break;
        }
        let lo = (*r_start).max(v_start) - v_start;
        let hi = (*r_end).min(v_end) - v_start;
        let lx = x0 + (lo as f32 / span as f32) * w;
        let rx = x0 + (hi as f32 / span as f32) * w;
        let color =
            resolve_curve_account_color(acct, ordered_accounts, palette).opacity(band_alpha);
        window.paint_quad(fill(
            Bounds::new(point(px(lx), y0), size(px((rx - lx).max(1.0)), h)),
            color,
        ));
    }
}

fn paint_horizontal_grid(bounds: Bounds<Pixels>, palette: PanelPalette, window: &mut Window) {
    let x = bounds.origin.x;
    let w = bounds.size.width;
    let h = f32::from(bounds.size.height);
    let y0 = f32::from(bounds.origin.y);
    for frac in [0.25_f32, 0.5_f32, 0.75_f32] {
        window.paint_quad(fill(
            Bounds::new(point(x, px(y0 + h * frac)), size(w, px(1.))),
            palette.hairline.opacity(0.65),
        ));
    }
}

pub(crate) fn paint_hover_crosshair(
    bounds: Bounds<Pixels>,
    hover_local_idx: Option<usize>,
    total: usize,
    palette: PanelPalette,
    window: &mut Window,
) {
    let Some(idx) = hover_local_idx else {
        return;
    };
    if total == 0 || idx >= total || bounds.size.width <= px(1.) {
        return;
    }
    let w = f32::from(bounds.size.width);
    let x0 = f32::from(bounds.origin.x);
    let ratio = if total == 1 {
        0.5
    } else {
        (idx as f32 + 0.5) / total as f32
    };
    let cx = x0 + ratio * w;
    window.paint_quad(fill(
        Bounds::new(
            point(px(cx - 0.5), bounds.origin.y),
            size(px(1.2), bounds.size.height),
        ),
        palette.accent.opacity(0.85),
    ));
}

/// Paints a pre-decimated polyline. Each vertex carries an explicit `gap` flag from
/// [`decimate_polyline_minmax_with_gaps`]: `true` marks a real `None` breakpoint in the source
/// series (start a fresh sub-path, never bridge it), `false` means the vertex continues the
/// current run even when its source index jumps more than 1 because min/max downsampling emits
/// sparse indices within one contiguous run. Single-vertex runs are painted as 4px dots so
/// isolated points are preserved at any source length.
fn paint_decimated_polyline(
    bounds: Bounds<Pixels>,
    pts: &[(usize, f64, bool)],
    total_len: usize,
    max_val: f64,
    stroke_width: f32,
    color: Hsla,
    window: &mut Window,
) {
    if total_len == 0
        || pts.is_empty()
        || max_val <= 0.0
        || bounds.size.width <= px(1.)
        || bounds.size.height <= px(2.)
    {
        return;
    }
    let pad_y = 6.0_f32;
    let x0 = f32::from(bounds.origin.x);
    let y0 = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let plot_h = (f32::from(bounds.size.height) - pad_y * 2.0).max(2.0);

    let x_at = |i: usize| -> f32 {
        if total_len == 1 {
            x0 + w * 0.5
        } else {
            x0 + ((i as f32 + 0.5) / total_len as f32) * w
        }
    };
    let y_at = |v: f64| -> f32 {
        let ratio = (v / max_val).clamp(0.0, 1.0) as f32;
        y0 + pad_y + (1.0 - ratio) * plot_h
    };

    let ops = decimated_polyline_geometry(pts, total_len);
    if ops.is_empty() {
        return;
    }
    let mut stroke = PathBuilder::stroke(px(stroke_width));
    let mut stroke_segments = 0usize;
    for op in &ops {
        match *op {
            DecimatedPolylineOp::Move(i, v) => {
                stroke.move_to(point(px(x_at(i)), px(y_at(v))));
            }
            DecimatedPolylineOp::Line(i, v) => {
                stroke.line_to(point(px(x_at(i)), px(y_at(v))));
                stroke_segments += 1;
            }
            DecimatedPolylineOp::Dot(i, v) => {
                window.paint_quad(fill(
                    Bounds::new(
                        point(px(x_at(i) - 2.0), px(y_at(v) - 2.0)),
                        size(px(4.), px(4.)),
                    ),
                    color,
                ));
            }
        }
    }
    if stroke_segments > 0
        && let Ok(path) = stroke.build()
    {
        window.paint_path(path, color);
    }
}

/// Renders a pre-decimated possibly sparse time series with batched contiguous solid strokes,
/// translucent gap bridges, optional sparse vertex markers, and optional soft-cap clip dots.
#[allow(clippy::too_many_arguments)]
fn paint_bridged_polyline_series(
    bounds: Bounds<Pixels>,
    pts: &[(usize, f64)],
    n: usize,
    max_cols: usize,
    scale_max: f64,
    is_clipped: bool,
    stroke_width: f32,
    color: Hsla,
    clip_dot_color: Hsla,
    window: &mut Window,
) {
    if n == 0 || scale_max <= 0.0 || bounds.size.width <= px(1.) || bounds.size.height <= px(2.) {
        return;
    }
    if pts.is_empty() {
        return;
    }
    let pad_y = 6.0_f32;
    let x0 = f32::from(bounds.origin.x);
    let y0 = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let plot_h = (f32::from(bounds.size.height) - pad_y * 2.0).max(2.0);

    let x_at = |i: usize| -> f32 {
        if n == 1 {
            x0 + w * 0.5
        } else {
            x0 + ((i as f32 + 0.5) / n as f32) * w
        }
    };
    let y_at = |v: f64| -> f32 {
        let ratio = (v / scale_max).clamp(0.0, 1.0) as f32;
        y0 + pad_y + (1.0 - ratio) * plot_h
    };

    if pts.len() == 1 {
        let (i, v) = pts[0];
        window.paint_quad(fill(
            Bounds::new(
                point(px(x_at(i) - 2.0), px(y_at(v) - 2.0)),
                size(px(4.), px(4.)),
            ),
            color,
        ));
        return;
    }

    let is_sparse = n <= max_cols && pts.len() * 3 < n;
    let mut solid = PathBuilder::stroke(px(stroke_width));
    let mut solid_segs = 0usize;
    let mut solid_in_run = false;
    let mut bridge = PathBuilder::stroke(px((stroke_width - 0.5).max(1.0)));
    let mut bridge_segs = 0usize;

    let mut prev = pts[0];
    for &cur in pts.iter().skip(1) {
        let p0 = point(px(x_at(prev.0)), px(y_at(prev.1)));
        let p1 = point(px(x_at(cur.0)), px(y_at(cur.1)));
        if n > max_cols || cur.0.saturating_sub(prev.0) <= 1 {
            if !solid_in_run {
                solid.move_to(p0);
                solid_in_run = true;
            }
            solid.line_to(p1);
            solid_segs += 1;
        } else {
            solid_in_run = false;
            bridge.move_to(p0);
            bridge.line_to(p1);
            bridge_segs += 1;
        }
        prev = cur;
    }
    if bridge_segs > 0
        && let Ok(path) = bridge.build()
    {
        window.paint_path(path, color.opacity(0.38));
    }
    if solid_segs > 0
        && let Ok(path) = solid.build()
    {
        window.paint_path(path, color);
    }

    if is_sparse {
        for &(i, v) in pts {
            window.paint_quad(fill(
                Bounds::new(
                    point(px(x_at(i) - 1.5), px(y_at(v) - 1.5)),
                    size(px(3.), px(3.)),
                ),
                color,
            ));
        }
    }
    if is_clipped {
        for &(i, v) in pts {
            if v > scale_max {
                window.paint_quad(fill(
                    Bounds::new(
                        point(px(x_at(i) - 1.8), px(y0 + pad_y - 1.8)),
                        size(px(3.6), px(3.6)),
                    ),
                    clip_dot_color,
                ));
            }
        }
    }
}

fn paint_compaction_markers_from_indices(
    bounds: Bounds<Pixels>,
    compaction_indices: &[usize],
    v_start: usize,
    v_end: usize,
    color: Hsla,
    window: &mut Window,
) {
    let span = v_end.saturating_sub(v_start);
    if span == 0 || bounds.size.width <= px(1.) {
        return;
    }
    let w = f32::from(bounds.size.width);
    let x0 = f32::from(bounds.origin.x);
    let y0 = f32::from(bounds.origin.y);
    let h = bounds.size.height;
    let mut diamonds = PathBuilder::fill();
    let mut diamond_count = 0usize;

    for &abs_i in compaction_indices {
        if abs_i < v_start {
            continue;
        }
        if abs_i >= v_end {
            break;
        }
        let local_i = abs_i - v_start;
        let cx = if span == 1 {
            x0 + w * 0.5
        } else {
            x0 + ((local_i as f32 + 0.5) / span as f32) * w
        };
        window.paint_quad(fill(
            Bounds::new(point(px(cx - 0.6), bounds.origin.y), size(px(1.2), h)),
            color.opacity(0.85),
        ));
        diamonds.add_polygon(
            &[
                point(px(cx), px(y0 + 1.0)),
                point(px(cx + 3.5), px(y0 + 4.5)),
                point(px(cx), px(y0 + 8.0)),
                point(px(cx - 3.5), px(y0 + 4.5)),
            ],
            true,
        );
        diamond_count += 1;
    }
    if diamond_count > 0
        && let Ok(path) = diamonds.build()
    {
        window.paint_path(path, color);
    }
}

/// Interactive wrapper for the 3 upper telemetry tracks: drag-pan and synchronized hover ONLY.
/// Intentionally has NO `on_scroll` handler so plain wheel scrolls the outer detail pane naturally.
fn wrap_curve_interactions(
    id: &'static str,
    bounds_ref: Rc<Cell<(f32, f32)>>,
    inner: AnyElement,
    cx: &mut Context<ControlPanelView>,
) -> AnyElement {
    let b_down = bounds_ref.clone();
    let b_move = bounds_ref;
    div()
        .id(id)
        .w_full()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                let (_ox, w) = b_down.get();
                this.usage.curve_viewport.last_canvas_width = w.max(1.0);
                this.usage.curve_viewport.dragging = true;
                this.usage.curve_viewport.drag_start_x = f32::from(ev.position.x);
                this.usage.curve_viewport.drag_start_view_start = this.usage.curve_viewport.start;
                this.usage.curve_viewport.drag_start_view_end = this.usage.curve_viewport.end;
                cx.notify();
            }),
        )
        .on_mouse_move(
            cx.listener(move |this, ev: &gpui_kit::MouseMoveEvent, _, cx| {
                let (ox, w) = b_move.get();
                if w <= 1.0 {
                    return;
                }
                let x = f32::from(ev.position.x);
                this.usage.curve_viewport.last_canvas_width = w;
                let mut changed = false;
                if this.usage.curve_viewport.dragging {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        let prev_s = this.usage.curve_viewport.start;
                        let prev_e = this.usage.curve_viewport.end;
                        let dx = x - this.usage.curve_viewport.drag_start_x;
                        let s0 = this.usage.curve_viewport.drag_start_view_start;
                        let e0 = this.usage.curve_viewport.drag_start_view_end;
                        this.usage.curve_viewport.pan_by_delta_px(s0, e0, dx);
                        changed |= this.usage.curve_viewport.start != prev_s
                            || this.usage.curve_viewport.end != prev_e;
                    } else {
                        this.usage.curve_viewport.dragging = false;
                        changed = true;
                    }
                }
                let total = this.usage.curve_viewport.total;
                let prev_hover = this.usage.curve_viewport.hover_idx;
                let next_hover = if x >= ox && x <= ox + w {
                    let ratio = ((x - ox) / w).clamp(0.0, 1.0) as f64;
                    this.usage.curve_viewport.step_index_at_ratio(ratio, total)
                } else {
                    None
                };
                if next_hover != prev_hover {
                    this.usage.curve_viewport.hover_idx = next_hover;
                    if !changed {
                        // Hover-only change: update isolated child readout & crosshair entities
                        // without notifying the root `ControlPanelView`.
                        this.update_curve_hover_views(cx);
                        return;
                    }
                }
                if changed {
                    this.update_curve_hover_views(cx);
                    cx.notify();
                }
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                if this.usage.curve_viewport.dragging {
                    this.usage.curve_viewport.dragging = false;
                    cx.notify();
                }
            }),
        )
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            if !*hovered
                && !this.usage.curve_viewport.dragging
                && this.usage.curve_viewport.hover_idx.is_some()
            {
                this.usage.curve_viewport.hover_idx = None;
                this.update_curve_hover_views(cx);
            }
        }))
        .child(inner)
        .into_any_element()
}

impl ControlPanelView {
    pub(crate) fn update_curve_hover_views(&self, cx: &mut Context<Self>) {
        let hover_abs = self.usage.curve_viewport.hover_idx;
        let (v_start, v_end) = self
            .usage
            .curve_viewport
            .clamped_range(self.usage.curve_viewport.total);
        let hover_local =
            hover_abs.and_then(|i| (i >= v_start && i < v_end).then_some(i - v_start));
        self.curve_readout_view.update(cx, |v, cx| {
            v.set_hover(hover_abs, cx);
        });
        self.curve_crosshair_ctx.update(cx, |v, cx| {
            v.set_hover_local(hover_local, cx);
        });
        self.curve_crosshair_cache.update(cx, |v, cx| {
            v.set_hover_local(hover_local, cx);
        });
        self.curve_crosshair_speed.update(cx, |v, cx| {
            v.set_hover_local(hover_local, cx);
        });
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_interactive_session_tri_axis_curves(
        &mut self,
        session_id: &str,
        step_series: &[StepSeriesPoint],
        segments: &[AccountSegment],
        accounts: &[UsageAccountSummary],
        is_decode: bool,
        palette: PanelPalette,
        mono: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.usage.curve_session_id.as_deref() != Some(session_id) {
            self.usage.curve_session_id = Some(session_id.to_string());
            self.usage.curve_viewport = SessionCurveViewport::full(step_series.len());
        } else {
            self.usage.curve_viewport.sync_total(step_series.len());
        }

        let first_step = step_series.first().map(|p| p.step_idx).unwrap_or(0);
        let last_step = step_series.last().map(|p| p.step_idx).unwrap_or(0);
        let attribution_signature = compute_curve_attribution_signature(step_series, segments);
        let cache_hit = self.usage.curve_cache.as_ref().is_some_and(|c| {
            c.session_id == session_id
                && c.step_len == step_series.len()
                && c.first_step_idx == first_step
                && c.last_step_idx == last_step
                && c.is_decode == is_decode
                && c.attribution_signature == attribution_signature
        });
        if !cache_hit {
            self.usage.curve_cache = Some(build_prepared_curve_cache(
                session_id,
                step_series,
                segments,
                is_decode,
            ));
        }
        let prepared = self.usage.curve_cache.as_ref().unwrap();
        let ordered_accounts = prepared.ordered_accounts.clone();
        let stats = &prepared.stats;
        let aria_summary = build_session_tri_axis_aria_label(stats, is_decode);
        let speed_title = speed_mode_display(is_decode);
        let (v_start, v_end) = self.usage.curve_viewport.clamped_range(step_series.len());
        let visible_slice = if step_series.is_empty() {
            &[][..]
        } else {
            &step_series[v_start..v_end]
        };
        let visible_len = visible_slice.len();
        let hover_abs_idx = self
            .usage
            .curve_viewport
            .hover_idx
            .filter(|i| *i < step_series.len());
        let hover_local_idx =
            hover_abs_idx.and_then(|i| (i >= v_start && i < v_end).then_some(i - v_start));
        let zoom_pct = self.usage.curve_viewport.zoom_percent();
        let can_zoom_in = step_series.len() > 1 && visible_len > 1;
        let can_zoom_out = step_series.len() > 1 && visible_len < step_series.len();

        let adaptive_max_bars =
            compute_cache_hit_max_bars(self.usage.curve_viewport.last_canvas_width);
        let decimate_max_cols =
            (self.usage.curve_viewport.last_canvas_width.max(64.0) as usize).min(1400);
        let vp_cache_hit = self
            .usage
            .viewport_curves_cache
            .borrow()
            .as_ref()
            .is_some_and(|c| {
                c.session_id == session_id
                    && c.attribution_signature == attribution_signature
                    && c.is_decode == is_decode
                    && c.v_start == v_start
                    && c.v_end == v_end
                    && c.adaptive_max_bars == adaptive_max_bars
                    && c.decimate_max_cols == decimate_max_cols
            });
        if !vp_cache_hit {
            let is_bucket_merged = visible_len > adaptive_max_bars;
            let cache_buckets = Arc::from(bucket_cache_hit_min(visible_slice, adaptive_max_bars));
            let ctx_peak = prepared.ctx_vals[v_start..v_end]
                .iter()
                .filter_map(|v| *v)
                .fold(0.0_f64, f64::max);
            let ctx_scale_max = crate::usage_chart_cache::compute_context_y_ceiling(
                ctx_peak,
                self.usage.context_chart_cap_tokens,
            );
            let (ttft_scale_max, ttft_raw_max, ttft_clipped) =
                compute_soft_cap_max(&prepared.ttft_vals[v_start..v_end], 100.0);
            let max_tps = prepared.tps_vals[v_start..v_end]
                .iter()
                .filter_map(|v| *v)
                .fold(10.0_f64, f64::max);
            let ctx_decimated = Arc::from(decimate_polyline_minmax_with_gaps(
                &prepared.ctx_vals[v_start..v_end],
                decimate_max_cols,
            ));
            let ttft_decimated = Arc::from(decimate_polyline_minmax(
                &prepared.ttft_vals[v_start..v_end],
                decimate_max_cols,
            ));
            let tps_decimated = Arc::from(decimate_polyline_minmax(
                &prepared.tps_vals[v_start..v_end],
                decimate_max_cols,
            ));
            *self.usage.viewport_curves_cache.borrow_mut() =
                Some(crate::usage_chart_cache::CachedViewportCurves {
                    session_id: session_id.to_string(),
                    attribution_signature,
                    is_decode,
                    v_start,
                    v_end,
                    adaptive_max_bars,
                    decimate_max_cols,
                    is_bucket_merged,
                    cache_buckets,
                    ctx_peak,
                    ctx_scale_max,
                    ttft_scale_max,
                    ttft_raw_max,
                    ttft_clipped,
                    max_tps,
                    ctx_decimated,
                    ttft_decimated,
                    tps_decimated,
                });
        }
        let vp_cache = self
            .usage
            .viewport_curves_cache
            .borrow()
            .as_ref()
            .unwrap()
            .clone();
        let is_bucket_merged = vp_cache.is_bucket_merged;
        let cache_buckets = vp_cache.cache_buckets;
        let ctx_peak = vp_cache.ctx_peak;
        let ctx_scale_max = vp_cache.ctx_scale_max;
        let ttft_scale_max = vp_cache.ttft_scale_max;
        let ttft_raw_max = vp_cache.ttft_raw_max;
        let ttft_clipped = vp_cache.ttft_clipped;
        let max_tps = vp_cache.max_tps;

        let first_visible_step = visible_slice.first().map(|p| p.step_idx).unwrap_or(0);
        let last_visible_step = visible_slice.last().map(|p| p.step_idx).unwrap_or(0);
        let range_badge = if step_series.is_empty() {
            "暂无调用".to_string()
        } else {
            format!("轨迹 #{first_visible_step}–#{last_visible_step} · {zoom_pct}%")
        };

        let default_readout = format!(
            "共 {} 次调用 · 峰值 {} · 步均命中 {} · 压缩 {} · 突变 {} · 底部概览窗滚轮缩放/拖拽",
            stats.step_count,
            fmt_opt_tokens(stats.peak_context),
            fmt_opt_pct(stats.avg_cache_hit),
            stats.compaction_count,
            stats.cache_bust_count
        );
        self.curve_readout_view.update(cx, |v, cx| {
            v.sync_data(
                crate::usage_curve_view::CurveHoverSnapshot {
                    hover_idx: hover_abs_idx,
                    v_start,
                    v_end,
                    is_bucket_merged,
                    step_series: Arc::from(step_series),
                    accounts: Arc::from(accounts),
                    cache_buckets: Arc::clone(&cache_buckets),
                    default_readout,
                    is_decode,
                    palette,
                    mono: mono.clone(),
                },
                cx,
            );
        });
        self.curve_crosshair_ctx.update(cx, |v, cx| {
            v.sync_data(hover_local_idx, visible_len, palette, cx);
        });
        self.curve_crosshair_cache.update(cx, |v, cx| {
            v.sync_data(hover_local_idx, visible_len, palette, cx);
        });
        self.curve_crosshair_speed.update(cx, |v, cx| {
            v.sync_data(hover_local_idx, visible_len, palette, cx);
        });

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .flex_wrap()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_wrap()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .child("交互式三同轴时序"),
                    )
                    .child(render_precision_pill("exact", None, palette))
                    .child(render_soft_pill(
                        speed_title,
                        palette.accent_soft,
                        palette.accent_text,
                    )),
            )
            .when(stats.step_count > 0, |row| {
                row.child(
                    h_flex()
                        .items_center()
                        .gap(px(4.))
                        .flex_wrap()
                        .child(
                            div()
                                .id("usage-curve-range-label")
                                .test_support()
                                .px(px(6.))
                                .font_family(mono.clone())
                                .text_size(px(11.5))
                                .text_color(palette.text_secondary)
                                .child(range_badge),
                        )
                        .child(
                            Self::build_button(
                                "btn-usage-curve-zoom-in",
                                "放大",
                                PanelBtnStyle::Secondary,
                                can_zoom_in,
                                palette,
                                cx,
                                cx.listener(|this, _, _, cx| {
                                    this.usage.curve_viewport.zoom_at(0.65, 0.5);
                                    cx.notify();
                                }),
                            )
                            .h(px(23.))
                            .px(px(8.)),
                        )
                        .child(
                            Self::build_button(
                                "btn-usage-curve-zoom-out",
                                "缩小",
                                PanelBtnStyle::Secondary,
                                can_zoom_out,
                                palette,
                                cx,
                                cx.listener(|this, _, _, cx| {
                                    this.usage.curve_viewport.zoom_at(1.54, 0.5);
                                    cx.notify();
                                }),
                            )
                            .h(px(23.))
                            .px(px(8.)),
                        )
                        .child(
                            Self::build_button(
                                "btn-usage-curve-reset",
                                "重置",
                                PanelBtnStyle::Ghost,
                                can_zoom_out,
                                palette,
                                cx,
                                cx.listener(|this, _, _, cx| {
                                    this.usage.curve_viewport.reset();
                                    cx.notify();
                                }),
                            )
                            .h(px(23.))
                            .px(px(8.)),
                        ),
                )
            });

        let body: AnyElement = if step_series.is_empty() {
            render_empty_placeholder(
                "暂无单步时序曲线数据",
                "采集到单步上下文、缓存命中与耗时采样后，将按步骤序号同轴对齐展示 3 张图表。",
                palette,
            )
            .into_any_element()
        } else {
            let readout_bar = self.curve_readout_view.clone();

            let stage_legend = h_flex()
                .w_full()
                .flex_wrap()
                .gap_x(px(12.))
                .gap_y(px(3.))
                .children(
                    if !segments.is_empty() {
                        segments
                            .iter()
                            .map(|seg| {
                                let color = resolve_curve_account_color(
                                    &seg.account_id,
                                    &ordered_accounts,
                                    palette,
                                );
                                let label = if !seg.account_label.trim().is_empty() {
                                    seg.account_label.trim().to_string()
                                } else {
                                    fmt_account_display(&seg.account_id, accounts)
                                };
                                (
                                    color,
                                    label,
                                    format!("第 {}–{} 步", seg.start_step_idx, seg.end_step_idx),
                                )
                            })
                            .collect::<Vec<_>>()
                    } else {
                        ordered_accounts
                            .iter()
                            .map(|aid| {
                                let color =
                                    resolve_curve_account_color(aid, &ordered_accounts, palette);
                                (
                                    color,
                                    fmt_account_display(aid, accounts),
                                    "阶段".to_string(),
                                )
                            })
                            .collect::<Vec<_>>()
                    }
                    .into_iter()
                    .map(|(color, label, range)| {
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(div().size(px(7.)).rounded(px(2.)).bg(color).flex_shrink_0())
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_secondary)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(palette.text_muted)
                                    .child(range),
                            )
                    }),
                );

            let ctx_bounds = Rc::new(Cell::new((0.0_f32, 600.0_f32)));
            let cache_bounds = Rc::new(Cell::new((0.0_f32, 600.0_f32)));
            let speed_bounds = Rc::new(Cell::new((0.0_f32, 600.0_f32)));
            let minimap_bounds = Rc::new(Cell::new((0.0_f32, 600.0_f32)));

            let runs_arc = prepared.stage_runs.clone();
            let comp_arc = prepared.compaction_indices.clone();
            let minimap_ctx_pts = prepared.minimap_ctx_decimated.clone();
            let full_ctx_max = crate::usage_chart_cache::compute_context_y_ceiling(
                prepared.full_ctx_peak,
                self.usage.context_chart_cap_tokens,
            );
            let total_steps = prepared.step_len;

            // ---- Plot ①: Context occupancy polyline (550K default baseline + 512K ref line) ----
            let ctx_dec_paint = vp_cache.ctx_decimated;
            let ctx_runs = runs_arc.clone();
            let ctx_comp = comp_arc.clone();
            let ctx_accts = ordered_accounts.clone();
            let ctx_b_pre = ctx_bounds.clone();
            let ctx_canvas = canvas(
                move |bounds, _, _| {
                    ctx_b_pre.set((f32::from(bounds.origin.x), f32::from(bounds.size.width)));
                    bounds
                },
                move |bounds, _, window, _| {
                    paint_account_bands_from_runs(
                        bounds, &ctx_runs, v_start, v_end, &ctx_accts, palette, window, 1.0,
                    );
                    paint_horizontal_grid(bounds, palette, window);
                    // 512K auto-compaction reference line
                    let pad_y = 6.0_f32;
                    let plot_h = (f32::from(bounds.size.height) - pad_y * 2.0).max(2.0);
                    if ctx_scale_max >= crate::usage_chart_cache::CONTEXT_AUTO_COMPACT_TOKENS {
                        let ref_ratio = (crate::usage_chart_cache::CONTEXT_AUTO_COMPACT_TOKENS
                            / ctx_scale_max)
                            .clamp(0.0, 1.0) as f32;
                        let ref_y = f32::from(bounds.origin.y) + pad_y + (1.0 - ref_ratio) * plot_h;
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.origin.x, px(ref_y)),
                                size(bounds.size.width, px(1.0)),
                            ),
                            palette.warning_fg.opacity(0.45),
                        ));
                    }
                    paint_decimated_polyline(
                        bounds,
                        &ctx_dec_paint,
                        visible_len,
                        ctx_scale_max,
                        1.85,
                        palette.accent,
                        window,
                    );
                    paint_compaction_markers_from_indices(
                        bounds,
                        &ctx_comp,
                        v_start,
                        v_end,
                        palette.warning_fg,
                        window,
                    );
                },
            )
            .w_full()
            .h(px(74.));
            let ctx_pct = (ctx_peak / ctx_scale_max * 100.0).clamp(0.0, 999.0);
            let ctx_ceiling_text = format!(
                "峰值 {} / {} ({:.0}%)",
                fmt_tokens_compact(ctx_peak as u64),
                fmt_tokens_compact(ctx_scale_max as u64),
                ctx_pct
            );
            let base = self.usage.context_chart_cap_tokens;
            let next_base = match base {
                550_000 => 1_000_000,
                1_000_000 => 256_000,
                _ => 550_000,
            };
            let ctx_plot = v_flex()
                .w_full()
                .gap(px(3.))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_secondary)
                                .child("① 上下文占用"),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(10.))
                                .font_family(mono.clone())
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child(
                                    div()
                                        .id("usage-curve-ctx-ceiling")
                                        .role(Role::Status)
                                        .aria_label(ctx_ceiling_text.clone())
                                        .test_support()
                                        .child(ctx_ceiling_text),
                                )
                                .child(
                                    Button::new("usage-curve-ctx-baseline")
                                        .accessibility_id("usage.sessions.context.baseline")
                                        .accessibility_label(format!(
                                            "上下文图表纵轴基准 {}，点击切换至 {}",
                                            fmt_tokens_compact(base),
                                            fmt_tokens_compact(next_base),
                                        ))
                                        .label(format!("基准 {}", fmt_tokens_compact(base)))
                                        .secondary()
                                        .xsmall()
                                        .compact()
                                        .on_click(cx.listener(move |panel, _, _, cx| {
                                            panel.change_context_chart_cap(next_base, cx);
                                        })),
                                )
                                .when(
                                    ctx_scale_max
                                        >= crate::usage_chart_cache::CONTEXT_AUTO_COMPACT_TOKENS,
                                    |row| {
                                        row.child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(4.))
                                                .child(
                                                    div()
                                                        .w(px(8.))
                                                        .h(px(1.5))
                                                        .bg(palette.warning_fg.opacity(0.65)),
                                                )
                                                .child("512K 压缩线"),
                                        )
                                    },
                                )
                                .when(stats.compaction_count > 0, |r| {
                                    r.child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .child(
                                                div()
                                                    .size(px(6.))
                                                    .rounded(px(999.))
                                                    .bg(palette.warning_fg),
                                            )
                                            .child(
                                                div().text_color(palette.warning_fg).child("压缩"),
                                            ),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(74.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(palette.hairline)
                        .overflow_hidden()
                        .child(wrap_curve_interactions(
                            "usage-curve-hit-ctx",
                            ctx_bounds,
                            div()
                                .relative()
                                .w_full()
                                .h_full()
                                .child(ctx_canvas)
                                .child(self.curve_crosshair_ctx.clone())
                                .into_any_element(),
                            cx,
                        )),
                );

            // ---- Plot ②: Adaptive width-driven cache hit bars ----
            let good_color = cache_hit_good_color(palette);
            let cache_buckets_paint = cache_buckets;
            let cache_b_pre = cache_bounds.clone();
            let cache_canvas = canvas(
                move |bounds, _, _| {
                    cache_b_pre.set((f32::from(bounds.origin.x), f32::from(bounds.size.width)));
                    bounds
                },
                move |bounds, _, window, _| {
                    paint_horizontal_grid(bounds, palette, window);
                    let m = cache_buckets_paint.len();
                    if m > 0 && bounds.size.width > px(1.) {
                        let w = f32::from(bounds.size.width);
                        let x0 = f32::from(bounds.origin.x);
                        let y0 = f32::from(bounds.origin.y);
                        let h = f32::from(bounds.size.height);
                        let cell_w = w / m as f32;
                        let usable_h = (h - 10.0).max(4.0);
                        let bar_w = if is_bucket_merged {
                            (cell_w * 0.72).clamp(2.0, 6.0)
                        } else {
                            (cell_w * 0.68).clamp(2.0, 8.0)
                        };
                        for (i, b) in cache_buckets_paint.iter().enumerate() {
                            let cx_col = x0 + (i as f32 + 0.5) * cell_w;
                            let bx = cx_col - bar_w * 0.5;
                            if is_bucket_merged
                                && let (Some(min_r), Some(max_r)) = (b.min_rate, b.max_rate)
                                && max_r > min_r + 0.5
                            {
                                let max_h =
                                    ((max_r as f32 / 100.0) * usable_h).clamp(2.0, usable_h);
                                let min_h =
                                    ((min_r as f32 / 100.0) * usable_h).clamp(2.0, usable_h);
                                let cap_h = (max_h - min_h).max(1.0);
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(px(bx), px(y0 + h - max_h - 2.0)),
                                        size(px(bar_w), px(cap_h)),
                                    ),
                                    good_color.opacity(0.28),
                                ));
                            }
                            if let Some(rate) = b.min_rate {
                                let bh = ((rate as f32 / 100.0) * usable_h).clamp(2.0, usable_h);
                                let col = if rate >= 70.0 {
                                    good_color
                                } else {
                                    palette.warning_fg
                                };
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(px(bx), px(y0 + h - bh - 2.0)),
                                        size(px(bar_w), px(bh)),
                                    ),
                                    col,
                                ));
                            }
                            if b.cache_bust {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(px(cx_col - 1.5), px(y0 + 2.0)),
                                        size(px(3.0), px(3.0)),
                                    ),
                                    palette.danger_fg.opacity(0.92),
                                ));
                            }
                        }
                    }
                },
            )
            .w_full()
            .h(px(62.));
            let cache_plot = v_flex()
                .w_full()
                .gap(px(3.))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .flex_wrap()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_secondary)
                                .child(if is_bucket_merged {
                                    "② 单步缓存命中率（分桶 min 主柱 · max 浅帽）"
                                } else {
                                    "② 单步缓存命中率（逐点细柱）"
                                }),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(10.))
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .child(div().size(px(6.)).rounded(px(2.)).bg(good_color))
                                        .child("≥70%"),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .child(
                                            div()
                                                .size(px(6.))
                                                .rounded(px(2.))
                                                .bg(palette.warning_fg),
                                        )
                                        .child("<70%"),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .child(
                                            div()
                                                .size(px(5.))
                                                .rounded(px(999.))
                                                .bg(palette.danger_fg),
                                        )
                                        .child("突变"),
                                ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(62.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(palette.hairline)
                        .overflow_hidden()
                        .child(wrap_curve_interactions(
                            "usage-curve-hit-cache",
                            cache_bounds,
                            div()
                                .relative()
                                .w_full()
                                .h_full()
                                .child(cache_canvas)
                                .child(self.curve_crosshair_cache.clone())
                                .into_any_element(),
                            cx,
                        )),
                );

            // ---- Plot ③: Bridged speed polylines + TTFT P95 soft-cap ----
            let ttft_color = palette.chart_series[8];
            let tps_color = palette.chart_series[4];
            let speed_runs = runs_arc.clone();
            let speed_comp = comp_arc;
            let speed_accts = ordered_accounts.clone();
            let ttft_dec_paint = vp_cache.ttft_decimated;
            let tps_dec_paint = vp_cache.tps_decimated;
            let speed_b_pre = speed_bounds.clone();
            let speed_canvas = canvas(
                move |bounds, _, _| {
                    speed_b_pre.set((f32::from(bounds.origin.x), f32::from(bounds.size.width)));
                    bounds
                },
                move |bounds, _, window, _| {
                    paint_account_bands_from_runs(
                        bounds,
                        &speed_runs,
                        v_start,
                        v_end,
                        &speed_accts,
                        palette,
                        window,
                        1.0,
                    );
                    paint_horizontal_grid(bounds, palette, window);
                    paint_bridged_polyline_series(
                        bounds,
                        &ttft_dec_paint,
                        visible_len,
                        decimate_max_cols,
                        ttft_scale_max,
                        ttft_clipped,
                        1.45,
                        ttft_color,
                        palette.warning_fg,
                        window,
                    );
                    paint_bridged_polyline_series(
                        bounds,
                        &tps_dec_paint,
                        visible_len,
                        decimate_max_cols,
                        max_tps,
                        false,
                        1.8,
                        tps_color,
                        palette.warning_fg,
                        window,
                    );
                    paint_compaction_markers_from_indices(
                        bounds,
                        &speed_comp,
                        v_start,
                        v_end,
                        palette.warning_fg,
                        window,
                    );
                },
            )
            .w_full()
            .h(px(72.));
            let ttft_legend = if ttft_clipped {
                format!(
                    "TTFT ≤{} (峰值 {})",
                    fmt_opt_ms_sec(Some(ttft_scale_max)),
                    fmt_opt_ms_sec(Some(ttft_raw_max))
                )
            } else {
                format!("TTFT ≤{}", fmt_opt_ms_sec(Some(ttft_scale_max)))
            };
            let speed_plot = v_flex()
                .w_full()
                .gap(px(3.))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .flex_wrap()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_secondary)
                                .child(format!("③ Token 速度（TTFT + {speed_title}）")),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(10.))
                                .font_family(mono.clone())
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .child(div().size(px(6.)).rounded(px(2.)).bg(ttft_color))
                                        .child(ttft_legend),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .child(div().size(px(6.)).rounded(px(2.)).bg(tps_color))
                                        .child(format!("TPS ≤{}", fmt_opt_tps(Some(max_tps)))),
                                ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(72.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(palette.hairline)
                        .overflow_hidden()
                        .child(wrap_curve_interactions(
                            "usage-curve-hit-speed",
                            speed_bounds,
                            div()
                                .relative()
                                .w_full()
                                .h_full()
                                .child(speed_canvas)
                                .child(self.curve_crosshair_speed.clone())
                                .into_any_element(),
                            cx,
                        )),
                );

            // ---- Bottom Overview Minimap (THE ONLY scroll-wheel zoom capture zone) ----
            let mm_ctx = minimap_ctx_pts;
            let mm_runs = runs_arc;
            let mm_accts = ordered_accounts;
            let mm_b_pre = minimap_bounds.clone();
            let mm_b_wheel = minimap_bounds.clone();
            let mm_b_down = minimap_bounds.clone();
            let mm_b_move = minimap_bounds;

            let minimap_canvas = canvas(
                move |bounds, _, _| {
                    mm_b_pre.set((f32::from(bounds.origin.x), f32::from(bounds.size.width)));
                    bounds
                },
                move |bounds, _, window, _| {
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    let x0 = f32::from(bounds.origin.x);
                    let y0 = f32::from(bounds.origin.y);
                    if w <= 1.0 || total_steps == 0 {
                        return;
                    }
                    paint_account_bands_from_runs(
                        bounds,
                        &mm_runs,
                        0,
                        total_steps,
                        &mm_accts,
                        palette,
                        window,
                        0.65,
                    );
                    paint_decimated_polyline(
                        bounds,
                        &mm_ctx,
                        total_steps,
                        full_ctx_max,
                        1.25,
                        palette.text_secondary.opacity(0.65),
                        window,
                    );
                    let l_ratio = (v_start as f32 / total_steps as f32).clamp(0.0, 1.0);
                    let r_ratio = (v_end as f32 / total_steps as f32).clamp(0.0, 1.0);
                    let wl = x0 + l_ratio * w;
                    let wr = (x0 + r_ratio * w).max(wl + 6.0).min(x0 + w);
                    let scrim =
                        palette
                            .window_bg
                            .opacity(if palette.is_dark { 0.62 } else { 0.56 });
                    if wl > x0 {
                        window.paint_quad(fill(
                            Bounds::new(point(px(x0), px(y0)), size(px(wl - x0), px(h))),
                            scrim,
                        ));
                    }
                    if wr < x0 + w {
                        window.paint_quad(fill(
                            Bounds::new(point(px(wr), px(y0)), size(px(x0 + w - wr), px(h))),
                            scrim,
                        ));
                    }
                    // Active brush window overlay + borders + left/right grab handles
                    window.paint_quad(fill(
                        Bounds::new(point(px(wl), px(y0)), size(px(wr - wl), px(h))),
                        palette.accent.opacity(0.14),
                    ));
                    window.paint_quad(fill(
                        Bounds::new(point(px(wl), px(y0)), size(px(wr - wl), px(1.5))),
                        palette.accent,
                    ));
                    window.paint_quad(fill(
                        Bounds::new(point(px(wl), px(y0 + h - 1.5)), size(px(wr - wl), px(1.5))),
                        palette.accent,
                    ));
                    let handle_w = 5.0_f32;
                    window.paint_quad(fill(
                        Bounds::new(point(px(wl), px(y0)), size(px(handle_w), px(h))),
                        palette.accent.opacity(0.9),
                    ));
                    window.paint_quad(fill(
                        Bounds::new(
                            point(px((wr - handle_w).max(wl)), px(y0)),
                            size(px(handle_w), px(h)),
                        ),
                        palette.accent.opacity(0.9),
                    ));
                },
            )
            .w_full()
            .h(px(34.));

            let minimap_box = v_flex()
                .w_full()
                .gap(px(3.))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(palette.text_muted)
                                .child(
                                    "总时间概览（拖拽窗口平移 · 拖两侧手柄缩放 · 悬停滚轮缩放）",
                                ),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child(format!("全量 {} 步", total_steps)),
                        ),
                )
                .child(
                    div()
                        .id("usage-curve-minimap")
                        .accessibility_id("usage.sessions.minimap")
                        .role(Role::Group)
                        .aria_label("总时间概览窗口，支持拖拽与滚轮缩放")
                        .test_support()
                        .w_full()
                        .h(px(34.))
                        .rounded(px(6.))
                        .bg(palette.surface_subtle)
                        .border_1()
                        .border_color(palette.hairline)
                        .overflow_hidden()
                        .on_scroll(cx.listener(move |this, ev: &gpui_kit::ScrollEvent, _, cx| {
                            if !this
                                .usage
                                .curve_viewport
                                .should_minimap_capture_wheel(Instant::now())
                            {
                                return;
                            }
                            let (ox, w) = mm_b_wheel.get();
                            if w <= 1.0 {
                                return;
                            }
                            let delta_y = match ev.delta {
                                ScrollDelta::Lines(p) => p.y,
                                ScrollDelta::Pixels(p) => f32::from(p.y) / 36.0,
                            };
                            if delta_y.abs() < f32::EPSILON {
                                return;
                            }
                            let ratio =
                                ((f32::from(ev.position.x) - ox) / w).clamp(0.0, 1.0) as f64;
                            let factor = if delta_y > 0.0 { 0.78 } else { 1.28 };
                            this.usage.curve_viewport.minimap_width = w;
                            this.usage.curve_viewport.zoom_at(factor, ratio);
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                                let (ox, w) = mm_b_down.get();
                                if w <= 1.0 || this.usage.curve_viewport.total == 0 {
                                    return;
                                }
                                let x = f32::from(ev.position.x);
                                let vp = &mut this.usage.curve_viewport;
                                vp.minimap_width = w;
                                let wl = ox + (vp.start as f32 / vp.total as f32) * w;
                                let wr = (ox + (vp.end as f32 / vp.total as f32) * w).max(wl + 6.0);
                                let tol = 8.0_f32;
                                if (x - wl).abs() <= tol {
                                    vp.minimap_drag_mode = MinimapDragMode::ResizeLeft;
                                } else if (x - wr).abs() <= tol {
                                    vp.minimap_drag_mode = MinimapDragMode::ResizeRight;
                                } else if x >= wl && x <= wr {
                                    vp.minimap_drag_mode = MinimapDragMode::PanWindow;
                                } else {
                                    let ratio = ((x - ox) / w).clamp(0.0, 1.0) as f64;
                                    vp.minimap_jump_to_ratio(ratio);
                                    vp.minimap_drag_mode = MinimapDragMode::PanWindow;
                                }
                                vp.drag_start_x = x;
                                vp.drag_start_view_start = vp.start;
                                vp.drag_start_view_end = vp.end;
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .on_mouse_move(cx.listener(
                            move |this, ev: &gpui_kit::MouseMoveEvent, _, cx| {
                                let (_ox, w) = mm_b_move.get();
                                if w <= 1.0 {
                                    return;
                                }
                                let mode = this.usage.curve_viewport.minimap_drag_mode;
                                if mode == MinimapDragMode::None {
                                    return;
                                }
                                if ev.pressed_button != Some(MouseButton::Left) {
                                    this.usage.curve_viewport.minimap_drag_mode =
                                        MinimapDragMode::None;
                                    cx.notify();
                                    return;
                                }
                                this.usage.curve_viewport.minimap_width = w;
                                let dx = f32::from(ev.position.x)
                                    - this.usage.curve_viewport.drag_start_x;
                                let s0 = this.usage.curve_viewport.drag_start_view_start;
                                let e0 = this.usage.curve_viewport.drag_start_view_end;
                                let changed = match mode {
                                    MinimapDragMode::PanWindow => this
                                        .usage
                                        .curve_viewport
                                        .minimap_pan_by_delta_px(s0, e0, dx),
                                    MinimapDragMode::ResizeLeft => {
                                        this.usage.curve_viewport.minimap_resize_left_px(s0, e0, dx)
                                    }
                                    MinimapDragMode::ResizeRight => this
                                        .usage
                                        .curve_viewport
                                        .minimap_resize_right_px(s0, e0, dx),
                                    MinimapDragMode::None => false,
                                };
                                if changed {
                                    cx.notify();
                                }
                            },
                        ))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if this.usage.curve_viewport.minimap_drag_mode
                                    != MinimapDragMode::None
                                {
                                    this.usage.curve_viewport.minimap_drag_mode =
                                        MinimapDragMode::None;
                                    cx.notify();
                                }
                            }),
                        )
                        .on_hover(cx.listener(|this, hovered: &bool, _, _cx| {
                            if !*hovered {
                                this.usage.curve_viewport.disarm_minimap_wheel();
                            }
                        }))
                        .child(minimap_canvas),
                );

            let mid_visible_step = visible_slice
                .get(visible_len / 2)
                .map(|p| format!("#{}", p.step_idx))
                .unwrap_or_else(|| "—".to_string());
            let x_axis = h_flex()
                .w_full()
                .px(px(2.))
                .pb(px(2.))
                .justify_between()
                .font_family(mono.clone())
                .text_size(px(11.))
                .line_height(px(15.))
                .text_color(palette.text_muted)
                .child(format!("步 #{first_visible_step}"))
                .when(visible_len >= 3, |row| row.child(mid_visible_step))
                .when(visible_len >= 2, |row| {
                    row.child(format!("步 #{last_visible_step}"))
                });

            v_flex()
                .w_full()
                .gap(px(7.))
                .child(readout_bar)
                .child(stage_legend)
                .child(ctx_plot)
                .child(cache_plot)
                .child(speed_plot)
                .child(minimap_box)
                .child(x_axis)
                .into_any_element()
        };

        v_flex()
            .id("usage-session-tri-curves")
            .accessibility_id("usage.sessions.curves")
            .role(Role::Region)
            .aria_label(aria_summary)
            .test_support()
            .w_full()
            .flex_shrink_0()
            .p(px(12.))
            .gap(px(10.))
            .rounded(px(8.))
            .bg(palette.window_bg)
            .border_1()
            .border_color(palette.hairline)
            .child(header)
            .child(body)
            .into_any_element()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum CongestionSeverity {
    #[default]
    Empty,
    Normal,
    Elevated,
    Congested,
}

impl CongestionSeverity {
    fn from_level_str(level: &str) -> Self {
        if level.eq_ignore_ascii_case("congested") {
            Self::Congested
        } else if level.eq_ignore_ascii_case("elevated") {
            Self::Elevated
        } else {
            Self::Normal
        }
    }

    fn status_label(self) -> &'static str {
        match self {
            Self::Empty => "—",
            Self::Normal => "畅通",
            Self::Elevated => "偏慢",
            Self::Congested => "拥堵",
        }
    }
}

#[derive(Clone, Debug, Default)]
struct CongestionBucketAgg {
    severity: CongestionSeverity,
    samples: u64,
    ttft_p50_ms: Option<f64>,
    tps_e2e: Option<f64>,
}

#[derive(Clone, Debug)]
pub(crate) struct CongestionModelRow {
    model_key: String,
    model_display: String,
    buckets: [CongestionBucketAgg; 6],
}

fn is_decode_speed_mode(speed_mode: &str) -> bool {
    speed_mode.trim().eq_ignore_ascii_case("decode")
}

fn speed_mode_display(is_decode: bool) -> &'static str {
    if is_decode {
        "纯解码速度"
    } else {
        "端到端速度"
    }
}

fn translate_limit_source(source: &str) -> &'static str {
    match source.trim() {
        "auto_calibrated" | "learned" | "calibrated" => "历史校准",
        "config" | "override" | "manual" => "手动阈值",
        _ => "默认基线",
    }
}

pub(crate) fn translate_ttl_source(source: &str) -> &'static str {
    match source.trim().to_ascii_lowercase().as_str() {
        "manual" | "override" | "config" => "自定义 TTL",
        "learned" | "map" | "empirical" | "calibrated" => "安全估算",
        _ => "默认先验",
    }
}

pub(crate) fn is_ttl_warning(effective_ttl: Option<u64>, ttl_warn_sec: u64) -> bool {
    matches!(effective_ttl, Some(sec) if sec == 0 || sec <= ttl_warn_sec)
}

fn translate_category_label(raw: &str) -> &'static str {
    match raw.trim() {
        "systemPrompt" | "system_prompt" | "系统指令" => "系统指令",
        "mcpTools" | "mcp_tools" | "mcp" | "MCP 定义" | "MCP 返回" => "MCP 工具",
        "skills" | "skill" | "技能注入" => "技能注入",
        "userMessages" | "user_messages" | "user" | "用户消息" => "用户消息",
        "assistant" | "模型回复" => "模型回复",
        "thinking" | "思维链" => "思维链",
        "files" | "file_read" | "read_file" | "文件读取" => "文件读取",
        "terminal" | "command" | "run_command" | "终端输出" | "命令输出" => "终端输出",
        "web" | "search" | "search_web" | "检索结果" | "检索搜索" => "检索结果",
        "summary" | "checkpoint" | "历史摘要" => "历史摘要",
        "unexposedBaseline" | "unexposed_baseline" | "未暴露基线" => "未暴露基线",
        _ => "上下文项",
    }
}

fn sanitize_hog_title(label: &str, detail: &str, category: &str) -> String {
    let candidate = if !label.trim().is_empty() {
        label.trim()
    } else if !detail.trim().is_empty() {
        detail.trim()
    } else {
        return translate_category_label(category).to_string();
    };
    // Avoid exposing raw camelCase/snake_case internal category identifiers if passed verbatim.
    match candidate {
        "systemPrompt" | "system_prompt" | "mcpTools" | "mcp_tools" | "mcp" | "skills"
        | "userMessages" | "user_messages" | "assistant" | "thinking" | "files" | "file_read"
        | "terminal" | "command" | "web" | "search" | "summary" | "unexposedBaseline"
        | "unexposed_baseline" => translate_category_label(candidate).to_string(),
        other => other.to_string(),
    }
}

pub(crate) fn fmt_ttl_countdown(ttl_remaining_sec: Option<u64>) -> String {
    match ttl_remaining_sec {
        None => "—".to_string(),
        Some(0) => "已过期".to_string(),
        Some(sec) if sec >= 3600 => {
            let h = sec / 3600;
            let m = (sec % 3600) / 60;
            format!("{h}h {m:02}m")
        }
        Some(sec) if sec >= 60 => {
            let m = sec / 60;
            let s = sec % 60;
            format!("{m}m {s:02}s")
        }
        Some(sec) => format!("{sec}s"),
    }
}

fn fmt_usd_est(cost_usd: f64, has_activity: bool) -> String {
    if !cost_usd.is_finite() || (cost_usd <= 0.0 && !has_activity) {
        return "—".to_string();
    }
    let clamped = cost_usd.max(0.0);
    if clamped > 0.0 && clamped < 0.01 {
        format!("${clamped:.4}")
    } else {
        format!("${clamped:.2}")
    }
}

fn fmt_pct_ratio(numerator: u64, denominator: u64) -> String {
    if denominator == 0 {
        "—".to_string()
    } else {
        let pct = (numerator as f64 / denominator as f64 * 100.0).clamp(0.0, 100.0);
        format!("{pct:.1}%")
    }
}

fn parse_iso_weekday_mon0(date_str: &str) -> Option<usize> {
    let trimmed = date_str.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() != 10 || !bytes.is_ascii() || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: i32 = trimmed[0..4].parse().ok()?;
    let month: u32 = trimmed[5..7].parse().ok()?;
    let day: u32 = trimmed[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || year < 1970 {
        return None;
    }
    // Howard Hinnant civil-from-days weekday calculation (Monday = 0 .. Sunday = 6).
    let y = year - i32::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let m_adj = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * m_adj + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days_since_epoch = era * 146_097 + (doe as i32) - 719_468;
    // 1970-01-01 was Thursday (Monday=0 -> 3).
    Some((days_since_epoch + 3).rem_euclid(7) as usize)
}

fn build_heatmap_columns(days: &[UsageHeatmapDay]) -> Vec<[Option<&UsageHeatmapDay>; 7]> {
    if days.is_empty() {
        return Vec::new();
    }
    let start = days.len().saturating_sub(HEATMAP_MAX_DAYS);
    let slice = &days[start..];
    let leading_offset = parse_iso_weekday_mon0(&slice[0].date).unwrap_or(0);
    let total_slots = leading_offset + slice.len();
    let col_count = total_slots.div_ceil(7);
    let mut cols = vec![[None; 7]; col_count];
    for (idx, day) in slice.iter().enumerate() {
        let pos = leading_offset + idx;
        let col = pos / 7;
        let row = pos % 7;
        cols[col][row] = Some(day);
    }
    cols
}

fn heatmap_cell_color(level: u8, palette: PanelPalette) -> Hsla {
    match level {
        0 => palette.elevated,
        1 => {
            if palette.is_dark {
                palette.accent_soft
            } else {
                palette.accent.opacity(0.24)
            }
        }
        2 => palette.accent.opacity(0.52),
        3 => palette.accent.opacity(0.84),
        _ => palette.success_fg,
    }
}

fn resolve_model_display(model_id: &str, models: &[UsageModelRow]) -> String {
    let trimmed = model_id.trim();
    if trimmed.is_empty() {
        return "未知模型".to_string();
    }
    if let Some(found) = models.iter().find(|m| m.model_id == trimmed)
        && !found.model_display.trim().is_empty()
    {
        return found.model_display.clone();
    }
    trimmed.to_string()
}

fn aggregate_congestion_matrix(
    cells: &[UsageCongestionCell],
    models: &[UsageModelRow],
) -> Vec<CongestionModelRow> {
    if cells.is_empty() {
        return Vec::new();
    }

    let mut ordered_keys: Vec<String> = Vec::new();
    for m in models {
        let key = m.model_id.trim();
        if !key.is_empty()
            && cells.iter().any(|c| c.model_id.trim() == key)
            && !ordered_keys.iter().any(|k| k == key)
        {
            ordered_keys.push(key.to_string());
        }
    }
    for cell in cells {
        let key = if cell.model_id.trim().is_empty() {
            "unknown"
        } else {
            cell.model_id.trim()
        };
        if !ordered_keys.iter().any(|k| k == key) {
            ordered_keys.push(key.to_string());
        }
    }

    let mut rows = Vec::with_capacity(ordered_keys.len());
    for key in ordered_keys {
        let display = if key == "unknown" {
            "未知模型".to_string()
        } else {
            resolve_model_display(&key, models)
        };
        let mut buckets: [CongestionBucketAgg; 6] = Default::default();

        for (b_idx, bucket_out) in buckets.iter_mut().enumerate() {
            let mut worst = CongestionSeverity::Empty;
            let mut samples_sum = 0u64;
            let mut ttft_weighted_sum = 0.0_f64;
            let mut ttft_weight = 0.0_f64;
            let mut tps_weighted_sum = 0.0_f64;
            let mut tps_weight = 0.0_f64;

            for cell in cells {
                let cell_key = if cell.model_id.trim().is_empty() {
                    "unknown"
                } else {
                    cell.model_id.trim()
                };
                if cell_key != key {
                    continue;
                }
                let cell_bucket = (cell.hour.min(23) / 4) as usize;
                if cell_bucket != b_idx {
                    continue;
                }
                let valid_ttft = cell.ttft_p50_ms.filter(|v| v.is_finite() && *v >= 0.0);
                let valid_tps = cell.tps_e2e.filter(|v| v.is_finite() && *v >= 0.0);
                let has_data = cell.samples > 0 || valid_ttft.is_some() || valid_tps.is_some();
                if !has_data {
                    continue;
                }
                let eff_samples = cell.samples.max(1);
                samples_sum = samples_sum.saturating_add(eff_samples);
                let sev = CongestionSeverity::from_level_str(&cell.level);
                if sev > worst {
                    worst = sev;
                }
                let w = eff_samples as f64;
                if let Some(ms) = valid_ttft {
                    ttft_weighted_sum += ms * w;
                    ttft_weight += w;
                }
                if let Some(tps) = valid_tps {
                    tps_weighted_sum += tps * w;
                    tps_weight += w;
                }
            }

            if worst != CongestionSeverity::Empty {
                *bucket_out = CongestionBucketAgg {
                    severity: worst,
                    samples: samples_sum,
                    ttft_p50_ms: (ttft_weight > 0.0).then_some(ttft_weighted_sum / ttft_weight),
                    tps_e2e: (tps_weight > 0.0).then_some(tps_weighted_sum / tps_weight),
                };
            }
        }

        rows.push(CongestionModelRow {
            model_key: key,
            model_display: display,
            buckets,
        });
    }

    rows
}

// ============================================================================
// Pure Dynamic UIA Aria-Label Builders
// ============================================================================

fn build_section_aria_label(
    ctx: &UsageActiveContext,
    series: &[UsageSeriesBucket],
    models: &[UsageModelRow],
    is_decode: bool,
) -> String {
    let ctx_summary = if ctx.current_tokens == 0 {
        "暂无活跃上下文快照".to_string()
    } else {
        format!(
            "当前上下文 {} / {} ({:.1}%)",
            fmt_tokens_compact(ctx.current_tokens),
            fmt_tokens_compact(ctx.effective_limit),
            ctx.fill_pct
        )
    };
    format!(
        "用量图表分析区：{}，趋势分桶 {} 个，统计模型 {} 个，速度口径 {}",
        ctx_summary,
        series.len(),
        models.len(),
        speed_mode_display(is_decode)
    )
}

fn build_context_aria_label(ctx: &UsageActiveContext) -> String {
    let total_badge = precision_badge_text(&ctx.precision_total);
    let breakdown_badge = precision_badge_text(&ctx.precision_breakdown);
    if ctx.current_tokens == 0 {
        return format!(
            "活跃上下文构成：暂无活跃上下文快照，有效窗口上限 {}，总窗口{}，组分拆分{}",
            fmt_tokens_compact(ctx.effective_limit),
            total_badge,
            breakdown_badge
        );
    }
    let model_name = if !ctx.model_display.trim().is_empty() {
        ctx.model_display.trim()
    } else if !ctx.model_id.trim().is_empty() {
        ctx.model_id.trim()
    } else {
        "当前会话"
    };
    let sub = &ctx.tool_output_subsplit;
    let tool_total = sub
        .command
        .saturating_add(sub.file_read)
        .saturating_add(sub.search)
        .saturating_add(sub.mcp)
        .saturating_add(sub.other);
    let top_hog_summary = ctx.top_hogs.first().map_or_else(
        || "无高占用单步".to_string(),
        |hog| {
            let title = sanitize_hog_title(&hog.label, &hog.detail, &hog.category);
            format!(
                "最高占用 {} 第 {} 回合 ~{}",
                title,
                hog.turn,
                fmt_tokens_compact(hog.tokens_est)
            )
        },
    );
    format!(
        "活跃上下文构成：模型 {}，当前 {} / {}（{:.1}%，总窗口{}，组分拆分{}），未暴露基线 {}，工具返回细拆合计 {}，{}",
        model_name,
        fmt_tokens_compact(ctx.current_tokens),
        fmt_tokens_compact(ctx.effective_limit),
        ctx.fill_pct,
        total_badge,
        breakdown_badge,
        fmt_tokens_compact(ctx.categories.unexposed_baseline),
        fmt_tokens_compact(tool_total),
        top_hog_summary
    )
}

fn build_trend_aria_label(series: &[UsageSeriesBucket], is_decode: bool) -> String {
    let mode_label = speed_mode_display(is_decode);
    if series.is_empty() {
        return format!("用量与速度趋势（精确，{mode_label}）：暂无趋势分桶数据");
    }
    let total_tokens = series
        .iter()
        .fold(0u64, |acc, b| acc.saturating_add(b.total_tokens));
    let total_requests = series
        .iter()
        .fold(0u64, |acc, b| acc.saturating_add(b.requests));
    let latest_with_req = series
        .iter()
        .rev()
        .find(|b| b.requests > 0)
        .or_else(|| series.last());
    let (latest_ttft, latest_tps) = match latest_with_req {
        Some(b) => (
            fmt_opt_ms_sec(b.ttft_p50_ms),
            fmt_opt_tps(if is_decode { b.tps_decode } else { b.tps_e2e }),
        ),
        None => ("—".to_string(), "—".to_string()),
    };
    format!(
        "用量与速度趋势（精确，{}）：共 {} 个时间分桶，累计 {} 次请求、{} Token，近期分桶首字延迟 P50 {}，吞吐 {}",
        mode_label,
        series.len(),
        total_requests,
        fmt_tokens_compact(total_tokens),
        latest_ttft,
        latest_tps
    )
}

fn build_congestion_aria_label(matrix: &[CongestionModelRow]) -> String {
    if matrix.is_empty() {
        return "24 小时模型拥堵雷达：暂无分时段模型延迟样本".to_string();
    }
    let mut normal_cnt = 0usize;
    let mut elevated_cnt = 0usize;
    let mut congested_cnt = 0usize;
    for row in matrix {
        for b in &row.buckets {
            match b.severity {
                CongestionSeverity::Empty => {}
                CongestionSeverity::Normal => normal_cnt += 1,
                CongestionSeverity::Elevated => elevated_cnt += 1,
                CongestionSeverity::Congested => congested_cnt += 1,
            }
        }
    }
    format!(
        "24 小时模型拥堵雷达（精确）：覆盖 {} 个模型 × 6 个时段，畅通 {} 格，偏慢 {} 格，拥堵 {} 格",
        matrix.len(),
        normal_cnt,
        elevated_cnt,
        congested_cnt
    )
}

fn build_heatmap_aria_label(days: &[UsageHeatmapDay]) -> String {
    if days.is_empty() {
        return "52 周活跃热力图（精确）：暂无历史活跃记录".to_string();
    }
    let active_days = days
        .iter()
        .filter(|d| d.total_tokens > 0 || d.requests > 0 || d.level > 0)
        .count();
    let total_requests = days
        .iter()
        .fold(0u64, |acc, d| acc.saturating_add(d.requests));
    let total_tokens = days
        .iter()
        .fold(0u64, |acc, d| acc.saturating_add(d.total_tokens));
    format!(
        "52 周活跃热力图（精确）：统计 {} 天，活跃 {} 天，累计 {} 次请求，总计 {} Token",
        days.len(),
        active_days,
        total_requests,
        fmt_tokens_compact(total_tokens)
    )
}

fn build_cache_aria_label(diag: &UsageCacheDiagnostics, ttl_remaining_sec: Option<u64>) -> String {
    let total_breaks = diag
        .ttl_expired
        .saturating_add(diag.likely_ttl_expired)
        .saturating_add(diag.evicted)
        .saturating_add(diag.prefix_mutated)
        .saturating_add(diag.unknown);
    let first_bin_summary = diag
        .survival_curve
        .iter()
        .find(|b| b.samples > 0)
        .map_or_else(
            || "存活曲线 —".to_string(),
            |b| format!("区间 {} 命中率 {:.1}%", b.bin, b.hit_rate),
        );
    format!(
        "缓存失效归因与存活曲线：缓存余量 {}，共 {} 次失效（闲置超时 {}、疑似超时 {}、容量驱逐 {}、前缀变更 {}、未知原因 {}），估算浪费 {} Token，{}",
        fmt_ttl_countdown(ttl_remaining_sec),
        total_breaks,
        diag.ttl_expired,
        diag.likely_ttl_expired,
        diag.evicted,
        diag.prefix_mutated,
        diag.unknown,
        fmt_tokens_compact(diag.wasted_tokens_est),
        first_bin_summary
    )
}

fn build_compaction_aria_label(ctx: &UsageActiveContext) -> String {
    let roi = &ctx.compact_roi;
    let avg_freed = if roi.events_count > 0 {
        format!("{:.1}%", roi.avg_freed_pct)
    } else {
        "—".to_string()
    };
    let growth = if roi.growth_per_turn > 0.0 && roi.growth_per_turn.is_finite() {
        format!(
            "+{}/回合",
            fmt_tokens_compact(roi.growth_per_turn.round() as u64)
        )
    } else {
        "—".to_string()
    };
    let turns_left = match roi.est_turns_left {
        Some(n) => format!("{n} 回合"),
        None => "—".to_string(),
    };
    let advice = if roi.recommend_compact {
        "建议执行压缩"
    } else {
        "暂无需压缩"
    };
    format!(
        "上下文压缩收益评估（估算）：历史压缩 {} 次，平均释放 {}，单回合增长 {}，预计剩余 {}，状态 {}",
        roi.events_count, avg_freed, growth, turns_left, advice
    )
}

fn build_models_aria_label(models: &[UsageModelRow], is_decode: bool) -> String {
    let mode_label = speed_mode_display(is_decode);
    if models.is_empty() {
        return format!("模型维度明细（{}）：暂无模型调用记录", mode_label);
    }
    let total_tokens = models
        .iter()
        .fold(0u64, |acc, m| acc.saturating_add(m.total_tokens));
    let total_cost = models
        .iter()
        .map(|m| {
            if m.cost_usd_est.is_finite() {
                m.cost_usd_est.max(0.0)
            } else {
                0.0
            }
        })
        .sum::<f64>();
    let top_name = models
        .first()
        .map(|m| {
            if !m.model_display.trim().is_empty() {
                m.model_display.as_str()
            } else {
                m.model_id.as_str()
            }
        })
        .unwrap_or("—");
    format!(
        "模型维度明细（{}）：共 {} 个模型，累计 {} Token（精确），估算总费用 {}（估算），首位模型 {}",
        mode_label,
        models.len(),
        fmt_tokens_compact(total_tokens),
        fmt_usd_est(total_cost, total_tokens > 0),
        top_name
    )
}

// ============================================================================
// Shared Quiet Precision Visual Atoms (Soft Borderless Pills & Hairlines)
// ============================================================================

fn render_soft_pill(label: impl Into<SharedString>, bg: Hsla, fg: Hsla) -> impl IntoElement {
    h_flex()
        .px(px(8.))
        .py(px(2.))
        .rounded(px(999.))
        .bg(bg)
        .items_center()
        .flex_shrink_0()
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .whitespace_nowrap()
                .child(label.into()),
        )
}

fn render_precision_pill(
    precision: &str,
    scope_prefix: Option<&str>,
    palette: PanelPalette,
) -> impl IntoElement {
    let badge = precision_badge_text(precision);
    let is_exact = badge == "精确";
    let (bg, fg) = if is_exact {
        (palette.success_bg, palette.success_fg)
    } else {
        (palette.accent_soft, palette.accent_text)
    };
    let text = match scope_prefix {
        Some(prefix) => format!("{prefix} · {badge}"),
        None => badge.to_string(),
    };
    render_soft_pill(text, bg, fg)
}

fn render_empty_placeholder(
    title: &'static str,
    detail: &'static str,
    palette: PanelPalette,
) -> impl IntoElement {
    v_flex()
        .w_full()
        .px(px(14.))
        .py(px(16.))
        .gap(px(4.))
        .rounded(px(8.))
        .bg(palette.surface_subtle)
        .items_center()
        .justify_center()
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_secondary)
                .child(title),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(palette.text_muted)
                .child(detail),
        )
}

// ============================================================================
// Frozen ControlPanelView Entrypoint & 7 Visual Analytics Modules
// ============================================================================

impl ControlPanelView {
    pub(crate) fn render_usage_trend_section(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        let is_decode = is_decode_speed_mode(&self.usage.speed_mode);
        self.render_trend_chart_card(palette, &mono, is_decode)
            .into_any_element()
    }

    pub(crate) fn render_usage_context_disclosure_body(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        self.render_context_composition_card(palette, &mono, cx)
            .into_any_element()
    }

    pub(crate) fn render_usage_cache_disclosure_body(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        v_flex()
            .w_full()
            .gap(px(12.))
            .child(self.render_cache_diagnostics_card(palette, &mono))
            .child(self.render_compaction_roi_card(palette, &mono))
            .into_any_element()
    }

    pub(crate) fn render_usage_models_disclosure_body(
        &self,
        palette: PanelPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        let is_decode = is_decode_speed_mode(&self.usage.speed_mode);
        v_flex()
            .w_full()
            .gap(px(12.))
            .child(self.render_models_breakdown_card(palette, &mono, is_decode))
            .child(self.render_congestion_radar_card(palette, &mono))
            .child(self.render_heatmap_52w_card(palette, &mono))
            .into_any_element()
    }

    #[allow(dead_code)]
    pub(crate) fn render_usage_charts_section(
        &mut self,
        palette: PanelPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = window;
        let mono = cx.theme().mono_font_family.clone();
        let is_decode = is_decode_speed_mode(&self.usage.speed_mode);
        let section_aria = build_section_aria_label(
            &self.usage.dashboard.active_context,
            &self.usage.dashboard.series,
            &self.usage.dashboard.models,
            is_decode,
        );

        let context_card = self.render_context_composition_card(palette, &mono, cx);
        let trend_card = self.render_trend_chart_card(palette, &mono, is_decode);
        let congestion_card = self.render_congestion_radar_card(palette, &mono);
        let heatmap_card = self.render_heatmap_52w_card(palette, &mono);
        let cache_card = self.render_cache_diagnostics_card(palette, &mono);
        let compaction_card = self.render_compaction_roi_card(palette, &mono);
        let models_card = self.render_models_breakdown_card(palette, &mono, is_decode);

        v_flex()
            .id("usage-charts-section")
            .accessibility_id("usage.charts.section")
            .role(Role::Region)
            .aria_label(section_aria)
            .test_support()
            .w_full()
            .gap(px(14.))
            .child(context_card)
            .child(trend_card)
            .child(congestion_card)
            .child(heatmap_card)
            .child(cache_card)
            .child(compaction_card)
            .child(models_card)
            .into_any_element()
    }

    fn render_context_composition_card(
        &self,
        palette: PanelPalette,
        mono: &SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ctx = &self.usage.dashboard.active_context;
        let aria_summary = build_context_aria_label(ctx);
        let model_tag = if !ctx.model_display.trim().is_empty() {
            ctx.model_display.trim().to_string()
        } else if !ctx.model_id.trim().is_empty() {
            ctx.model_id.trim().to_string()
        } else {
            "活跃会话".to_string()
        };

        let window_fill_tone = if ctx.fill_pct >= 85.0 {
            (palette.danger_bg, palette.danger_fg)
        } else if ctx.fill_pct >= 70.0 {
            (palette.warning_bg, palette.warning_fg)
        } else {
            (palette.surface_subtle, palette.text_primary)
        };

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .flex_wrap()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .child("活跃上下文构成"),
                    )
                    .child(render_soft_pill(
                        model_tag,
                        palette.surface_subtle,
                        palette.text_secondary,
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_wrap()
                    .child(render_precision_pill(
                        &ctx.precision_total,
                        Some("总窗口"),
                        palette,
                    ))
                    .child(render_precision_pill(
                        &ctx.precision_breakdown,
                        Some("组分拆分"),
                        palette,
                    ))
                    .child(render_soft_pill(
                        format!(
                            "{} / {} · {:.1}%",
                            fmt_tokens_compact(ctx.current_tokens),
                            fmt_tokens_compact(ctx.effective_limit),
                            ctx.fill_pct.clamp(0.0, 999.9)
                        ),
                        window_fill_tone.0,
                        window_fill_tone.1,
                    )),
            );

        let body: AnyElement = if ctx.current_tokens == 0 {
            render_empty_placeholder(
                "暂无活跃上下文快照",
                "当本地会话产生步骤采样后，此处将按比例展示 10 类上下文构成、未暴露基线、工具返回 5 项细拆与高占用定位。",
                palette,
            )
            .into_any_element()
        } else {
            let mut segments = ctx.categories.ordered_segments();
            let raw_sum = ctx.categories.sum();
            if raw_sum == 0 {
                segments[10].1 = ctx.current_tokens;
            }
            let denom = segments
                .iter()
                .fold(0u64, |acc, (_, v, _)| acc.saturating_add(*v))
                .max(1);

            let stacked_bar = h_flex()
                .w_full()
                .h(px(16.))
                .rounded(px(6.))
                .overflow_hidden()
                .bg(palette.elevated)
                .gap(px(1.))
                .children(
                    segments
                        .iter()
                        .enumerate()
                        .filter(|(_, (_, tokens, _))| *tokens > 0)
                        .map(|(idx, (_, tokens, _))| {
                            let weight = ((*tokens as f64 / denom as f64) * 1000.0).max(1.0) as f32;
                            div()
                                .h_full()
                                .flex_basis(px(0.))
                                .flex_grow(weight)
                                .flex_shrink_1()
                                .min_w(px(3.))
                                .bg(palette.chart_series[idx % palette.chart_series.len()])
                        }),
                );

            let legend_grid = h_flex()
                .w_full()
                .flex_wrap()
                .gap_x(px(14.))
                .gap_y(px(6.))
                .children(segments.iter().enumerate().map(
                    |(idx, (name, tokens, _is_baseline))| {
                        let swatch = palette.chart_series[idx % palette.chart_series.len()];
                        let active = *tokens > 0;
                        let name_color = if active {
                            palette.text_primary
                        } else {
                            palette.text_muted
                        };
                        let val_color = if active {
                            palette.text_secondary
                        } else {
                            palette.text_muted
                        };
                        h_flex()
                            .py(px(2.))
                            .gap(px(6.))
                            .items_center()
                            .child(
                                div()
                                    .size(px(8.))
                                    .rounded(px(2.))
                                    .bg(if active { swatch } else { palette.hairline })
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(name_color)
                                    .whitespace_nowrap()
                                    .child(*name),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(12.))
                                    .text_color(val_color)
                                    .whitespace_nowrap()
                                    .child(format!(
                                        "{} ({})",
                                        fmt_tokens_compact(*tokens),
                                        fmt_pct_ratio(*tokens, denom)
                                    )),
                            )
                    },
                ));

            // 5-way tool output subsplit hairline sub-section (de-boxed, zero card-in-card)
            let sub = &ctx.tool_output_subsplit;
            let subsplits: [(&str, u64, Hsla); 5] = [
                ("命令输出", sub.command, palette.chart_series[7]),
                ("文件读取", sub.file_read, palette.chart_series[6]),
                ("检索搜索", sub.search, palette.chart_series[8]),
                ("MCP 返回", sub.mcp, palette.chart_series[1]),
                ("其他返回", sub.other, palette.chart_series[10]),
            ];
            let tool_total = subsplits
                .iter()
                .fold(0u64, |acc, (_, v, _)| acc.saturating_add(*v));

            let tool_strip = v_flex()
                .w_full()
                .pt(px(10.))
                .border_t_1()
                .border_color(palette.hairline)
                .gap(px(8.))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("工具返回 5 项细拆"),
                                )
                                .child(render_precision_pill("estimated", None, palette)),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(12.))
                                .text_color(palette.text_secondary)
                                .child(format!("合计 {}", fmt_tokens_compact(tool_total))),
                        ),
                )
                .when(tool_total > 0, |this| {
                    this.child(
                        h_flex()
                            .w_full()
                            .h(px(8.))
                            .rounded(px(4.))
                            .overflow_hidden()
                            .bg(palette.elevated)
                            .gap(px(1.))
                            .children(subsplits.iter().filter(|(_, v, _)| *v > 0).map(
                                |(_, v, color)| {
                                    let w =
                                        ((*v as f64 / tool_total as f64) * 1000.0).max(1.0) as f32;
                                    div()
                                        .h_full()
                                        .flex_basis(px(0.))
                                        .flex_grow(w)
                                        .flex_shrink_1()
                                        .min_w(px(3.))
                                        .bg(*color)
                                },
                            )),
                    )
                })
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap_x(px(14.))
                        .gap_y(px(5.))
                        .children(subsplits.iter().map(|(label, val, color)| {
                            h_flex()
                                .py(px(2.))
                                .gap(px(6.))
                                .items_center()
                                .child(
                                    div()
                                        .size(px(7.))
                                        .rounded(px(999.))
                                        .bg(if *val > 0 { *color } else { palette.hairline })
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(palette.text_secondary)
                                        .child(*label),
                                )
                                .child(
                                    div()
                                        .font_family(mono.clone())
                                        .text_size(px(12.))
                                        .text_color(palette.text_primary)
                                        .child(format!(
                                            "{} · {}",
                                            fmt_tokens_compact(*val),
                                            fmt_pct_ratio(*val, tool_total)
                                        )),
                                )
                        })),
                );

            // Top 3 Context Hogs real Button quick-jump chips
            let session_target =
                (!ctx.session_id.trim().is_empty()).then(|| ctx.session_id.trim().to_string());
            let mut hog_buttons: Vec<AnyElement> = Vec::new();
            for (idx, hog) in ctx.top_hogs.iter().take(3).enumerate() {
                let rank = idx + 1;
                let title = sanitize_hog_title(&hog.label, &hog.detail, &hog.category);
                let cat_cjk = translate_category_label(if !hog.category.trim().is_empty() {
                    &hog.category
                } else {
                    &hog.tool
                });
                let turn = hog.turn;
                let est_str = fmt_tokens_compact(hog.tokens_est);
                let visible_label =
                    format!("#{rank} {title} · {cat_cjk} · 第 {turn} 回合 · ~{est_str}");
                let a11y_label = format!(
                    "定位高占用上下文第 {rank} 项：{title}，分类 {cat_cjk}，第 {turn} 回合，估算占用 {est_str} Token"
                );
                let target_session = session_target.clone();
                let btn = Button::new(SharedString::from(format!("usage-hog-jump-{rank}")))
                    .accessibility_id(format!("usage.chart.hog_jump.{rank}"))
                    .accessibility_label(a11y_label)
                    .label(visible_label)
                    .secondary()
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(palette.border_strong)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.jump_to_context_hog(target_session.clone(), turn, cx);
                    }));
                hog_buttons.push(btn.into_any_element());
            }

            let hogs_strip = v_flex()
                .w_full()
                .pt(px(8.))
                .border_t_1()
                .border_color(palette.hairline)
                .gap(px(8.))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("高占用上下文定位（前 3 项）"),
                                )
                                .child(render_precision_pill("estimated", None, palette)),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(palette.text_muted)
                                .child(format!(
                                    "窗口基线：{} · 自动压缩 {} · 模型物理上限 {}",
                                    translate_limit_source(&ctx.limit_source),
                                    fmt_tokens_compact(ctx.auto_compact_limit),
                                    fmt_tokens_compact(ctx.model_window_limit)
                                )),
                        ),
                )
                .child(if hog_buttons.is_empty() {
                    div()
                        .text_size(px(12.))
                        .text_color(palette.text_muted)
                        .child("当前会话暂无高占用单步记录")
                        .into_any_element()
                } else {
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap(px(8.))
                        .children(hog_buttons)
                        .into_any_element()
                });

            v_flex()
                .w_full()
                .gap(px(10.))
                .child(stacked_bar)
                .child(legend_grid)
                .child(tool_strip)
                .child(hogs_strip)
                .into_any_element()
        };

        v_flex()
            .id("usage-chart-context-composition")
            .accessibility_id("usage.chart.context_composition")
            .role(Role::Region)
            .aria_label(aria_summary)
            .test_support()
            .w_full()
            .p(px(14.))
            .gap(px(10.))
            .rounded(px(10.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.border_default)
            .child(header)
            .child(body)
    }

    fn render_trend_chart_card(
        &self,
        palette: PanelPalette,
        mono: &SharedString,
        is_decode: bool,
    ) -> impl IntoElement {
        let series = &self.usage.dashboard.series;
        let aria_summary = build_trend_aria_label(series, is_decode);
        let speed_title = speed_mode_display(is_decode);

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .flex_wrap()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .child("Token · 首字延迟 · 吞吐趋势"),
                    )
                    .child(render_precision_pill("exact", None, palette)),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .flex_wrap()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                div()
                                    .size(px(8.))
                                    .rounded(px(2.))
                                    .bg(palette.chart_series[0]),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_secondary)
                                    .child("Token 总量"),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                div()
                                    .size(px(8.))
                                    .rounded(px(2.))
                                    .bg(palette.chart_series[8]),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_secondary)
                                    .child("首字延迟 P50"),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                div()
                                    .size(px(8.))
                                    .rounded(px(2.))
                                    .bg(palette.chart_series[4]),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.text_secondary)
                                    .child(speed_title),
                            ),
                    )
                    .child(render_soft_pill(
                        format!("口径 · {speed_title}"),
                        palette.accent_soft,
                        palette.accent_text,
                    )),
            );

        let body: AnyElement = if series.is_empty() {
            render_empty_placeholder(
                "当前时间范围暂无趋势分桶",
                "切换时间范围或产生新的模型步骤后，此处将展示按时间聚合的 Token 总量、首字延迟 P50 与输出速度。",
                palette,
            )
            .into_any_element()
        } else {
            let max_tokens = series.iter().map(|b| b.total_tokens).max().unwrap_or(0);
            let max_ttft = series
                .iter()
                .filter_map(|b| b.ttft_p50_ms)
                .filter(|v| v.is_finite() && *v > 0.0)
                .fold(0.0_f64, f64::max);
            let max_tps = series
                .iter()
                .filter_map(|b| if is_decode { b.tps_decode } else { b.tps_e2e })
                .filter(|v| v.is_finite() && *v > 0.0)
                .fold(0.0_f64, f64::max);

            let scale_caption = format!(
                "上限 Token {} · 首字 P50 {} · 吞吐 {}",
                fmt_tokens_compact(max_tokens),
                if max_ttft > 0.0 {
                    fmt_opt_ms_sec(Some(max_ttft))
                } else {
                    "—".to_string()
                },
                if max_tps > 0.0 {
                    fmt_opt_tps(Some(max_tps))
                } else {
                    "—".to_string()
                }
            );
            let mid_scale_caption = format!(
                "50% {} · {}",
                fmt_tokens_compact(max_tokens / 2),
                if max_tps > 0.0 {
                    fmt_opt_tps(Some(max_tps / 2.0))
                } else {
                    "—".to_string()
                }
            );

            let first_label = series
                .first()
                .map(|b| b.label.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("—")
                .to_string();
            let mid_label = series
                .get(series.len() / 2)
                .map(|b| b.label.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("—")
                .to_string();
            let last_label = series
                .last()
                .map(|b| b.label.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("—")
                .to_string();

            let bar_items: Vec<(f32, Hsla, f32, Hsla, f32, Hsla)> = series
                .iter()
                .map(|b| {
                    let tok_h = if max_tokens > 0 && b.total_tokens > 0 {
                        ((b.total_tokens as f64 / max_tokens as f64) * 96.0).clamp(5.0, 96.0) as f32
                    } else {
                        2.0
                    };
                    let tok_color = if b.total_tokens > 0 {
                        palette.chart_series[0]
                    } else {
                        palette.elevated
                    };
                    let raw_ttft = b.ttft_p50_ms.filter(|v| v.is_finite() && *v >= 0.0);
                    let (ttft_h, ttft_color) = match raw_ttft {
                        Some(v) if max_ttft > 0.0 && v > 0.0 => (
                            ((v / max_ttft) * 96.0).clamp(5.0, 96.0) as f32,
                            palette.chart_series[8],
                        ),
                        Some(_) => (3.0, palette.chart_series[8].opacity(0.45)),
                        None => (2.0, palette.hairline),
                    };
                    let raw_tps = (if is_decode { b.tps_decode } else { b.tps_e2e })
                        .filter(|v| v.is_finite() && *v >= 0.0);
                    let (tps_h, tps_color) = match raw_tps {
                        Some(v) if max_tps > 0.0 && v > 0.0 => (
                            ((v / max_tps) * 96.0).clamp(5.0, 96.0) as f32,
                            palette.chart_series[4],
                        ),
                        Some(_) => (3.0, palette.chart_series[4].opacity(0.45)),
                        None => (2.0, palette.hairline),
                    };
                    (tok_h, tok_color, ttft_h, ttft_color, tps_h, tps_color)
                })
                .collect();

            let trend_canvas = canvas(
                move |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    let x0 = f32::from(bounds.origin.x);
                    let y0 = f32::from(bounds.origin.y);
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    if w <= 1.0 || h <= 2.0 {
                        return;
                    }
                    // 50% midline
                    window.paint_quad(fill(
                        Bounds::new(point(px(x0), px(y0 + 53.0)), size(px(w), px(1.0))),
                        palette.hairline.opacity(0.65),
                    ));
                    let n = bar_items.len();
                    if n == 0 {
                        return;
                    }
                    let inner_x = x0 + 8.0;
                    let inner_w = (w - 16.0).max(1.0);
                    let gap_group = 6.0_f32;
                    let slot_w =
                        ((inner_w - gap_group * n.saturating_sub(1) as f32) / n as f32).max(6.0);
                    let bar_gap = 2.0_f32;
                    let bar_w = ((slot_w - bar_gap * 2.0) / 3.0).clamp(2.0, 11.0);
                    let group_content_w = bar_w * 3.0 + bar_gap * 2.0;
                    let baseline_y = y0 + h;
                    for (i, &(tok_h, tok_c, ttft_h, ttft_c, tps_h, tps_c)) in
                        bar_items.iter().enumerate()
                    {
                        let gx = inner_x
                            + i as f32 * (slot_w + gap_group)
                            + (slot_w - group_content_w) * 0.5;
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(gx), px(baseline_y - tok_h)),
                                size(px(bar_w), px(tok_h)),
                            ),
                            tok_c,
                        ));
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(gx + bar_w + bar_gap), px(baseline_y - ttft_h)),
                                size(px(bar_w), px(ttft_h)),
                            ),
                            ttft_c,
                        ));
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(gx + (bar_w + bar_gap) * 2.0), px(baseline_y - tps_h)),
                                size(px(bar_w), px(tps_h)),
                            ),
                            tps_c,
                        ));
                    }
                },
            )
            .w_full()
            .h(px(108.));

            let bars_strip = v_flex()
                .w_full()
                .pt(px(4.))
                .gap(px(6.))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .font_family(mono.clone())
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child(scale_caption)
                        .child(mid_scale_caption),
                )
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(108.))
                        .border_t_1()
                        .border_b_1()
                        .border_color(palette.hairline)
                        .child(trend_canvas),
                )
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .font_family(mono.clone())
                        .text_size(px(12.))
                        .text_color(palette.text_muted)
                        .child(first_label)
                        .when(series.len() >= 3, |this| this.child(mid_label))
                        .when(series.len() >= 2, |this| this.child(last_label)),
                );

            let total_requests = series
                .iter()
                .fold(0u64, |acc, b| acc.saturating_add(b.requests));
            let total_tokens = series
                .iter()
                .fold(0u64, |acc, b| acc.saturating_add(b.total_tokens));
            let total_cache_read = series
                .iter()
                .fold(0u64, |acc, b| acc.saturating_add(b.cache_read));
            let latest_bucket = series
                .iter()
                .rev()
                .find(|b| b.requests > 0 || b.total_tokens > 0)
                .or_else(|| series.last());
            let (latest_label, latest_ttft, latest_tps) = match latest_bucket {
                Some(b) => (
                    if b.label.trim().is_empty() {
                        "—"
                    } else {
                        b.label.trim()
                    },
                    fmt_opt_ms_sec(b.ttft_p50_ms),
                    fmt_opt_tps(if is_decode { b.tps_decode } else { b.tps_e2e }),
                ),
                None => ("—", "—".to_string(), "—".to_string()),
            };

            let summary_footer = h_flex()
                .w_full()
                .pt(px(8.))
                .border_t_1()
                .border_color(palette.hairline)
                .items_center()
                .justify_between()
                .gap(px(12.))
                .flex_wrap()
                .font_family(mono.clone())
                .text_size(px(12.))
                .text_color(palette.text_secondary)
                .child(format!(
                    "{total_requests} 次请求 · 累计 {} · 缓存读取 {}",
                    fmt_tokens_compact(total_tokens),
                    fmt_tokens_compact(total_cache_read)
                ))
                .child(div().text_color(palette.text_muted).child(format!(
                    "近期 {latest_label} · 首字 {latest_ttft} · {speed_title} {latest_tps}"
                )));

            v_flex()
                .w_full()
                .gap(px(10.))
                .child(bars_strip)
                .child(summary_footer)
                .into_any_element()
        };

        v_flex()
            .id("usage-chart-trend")
            .accessibility_id("usage.chart.trend")
            .role(Role::Region)
            .aria_label(aria_summary)
            .test_support()
            .w_full()
            .p(px(14.))
            .gap(px(10.))
            .rounded(px(10.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.border_default)
            .child(header)
            .child(body)
    }

    fn render_congestion_radar_card(
        &self,
        palette: PanelPalette,
        mono: &SharedString,
    ) -> impl IntoElement {
        let cong_sig = crate::usage_chart_cache::congestion_signature(
            &self.usage.dashboard.congestion_radar,
            &self.usage.dashboard.models,
        );
        let matrix: Arc<[CongestionModelRow]> = {
            let mut cache = self.usage.overview_charts_cache.borrow_mut();
            if cache.congestion_sig != cong_sig {
                cache.congestion_matrix = Arc::from(aggregate_congestion_matrix(
                    &self.usage.dashboard.congestion_radar,
                    &self.usage.dashboard.models,
                ));
                cache.congestion_sig = cong_sig;
            }
            Arc::clone(&cache.congestion_matrix)
        };
        let aria_summary = build_congestion_aria_label(&matrix);

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .flex_wrap()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .child("24 小时 × 模型拥堵雷达"),
                    )
                    .child(render_precision_pill("exact", None, palette)),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_wrap()
                    .child(render_soft_pill(
                        "畅通",
                        palette.success_bg,
                        palette.success_fg,
                    ))
                    .child(render_soft_pill(
                        "偏慢",
                        palette.warning_bg,
                        palette.warning_fg,
                    ))
                    .child(render_soft_pill(
                        "拥堵",
                        palette.danger_bg,
                        palette.danger_fg,
                    ))
                    .child(render_soft_pill(
                        "无样本 —",
                        palette.surface_subtle,
                        palette.text_muted,
                    )),
            );

        let body: AnyElement = if matrix.is_empty() {
            render_empty_placeholder(
                "暂无分时段模型延迟样本",
                "累积不同时段的有效首字延迟与吞吐样本后，此处将按 6 个 4 小时窗口呈现各模型拥堵热力矩阵。",
                palette,
            )
            .into_any_element()
        } else {
            let bucket_head = h_flex()
                .w_full()
                .items_center()
                .gap(px(6.))
                .pb(px(4.))
                .border_b_1()
                .border_color(palette.hairline)
                .child(
                    div()
                        .w(px(164.))
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("模型 / 时段 (本地)"),
                )
                .children(CONGESTION_BUCKET_LABELS.iter().map(|slot| {
                    div()
                        .flex_1()
                        .min_w(px(72.))
                        .text_center()
                        .font_family(mono.clone())
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child(*slot)
                }));

            let rows = v_flex()
                .w_full()
                .gap(px(6.))
                .children(matrix.iter().map(|row| {
                    h_flex()
                        .id(SharedString::from(format!(
                            "usage-congestion-model-{}",
                            row.model_key
                        )))
                        .w_full()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .w(px(164.))
                                .flex_shrink_0()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .truncate()
                                .child(row.model_display.clone()),
                        )
                        .children(row.buckets.iter().map(|cell| {
                            let (bg, fg, sub_fg) = match cell.severity {
                                CongestionSeverity::Empty => (
                                    palette.surface_subtle,
                                    palette.text_muted,
                                    palette.text_muted,
                                ),
                                CongestionSeverity::Normal => (
                                    palette.success_bg,
                                    palette.success_fg,
                                    palette.text_secondary,
                                ),
                                CongestionSeverity::Elevated => {
                                    (palette.warning_bg, palette.warning_fg, palette.warning_fg)
                                }
                                CongestionSeverity::Congested => {
                                    (palette.danger_bg, palette.danger_fg, palette.danger_fg)
                                }
                            };
                            let primary_metric = if cell.severity == CongestionSeverity::Empty {
                                "—".to_string()
                            } else {
                                fmt_opt_ms_sec(cell.ttft_p50_ms)
                            };
                            let secondary_metric = if cell.severity == CongestionSeverity::Empty {
                                "无样本".to_string()
                            } else if cell.tps_e2e.is_some() {
                                format!(
                                    "{} · {}",
                                    cell.severity.status_label(),
                                    fmt_opt_tps(cell.tps_e2e)
                                )
                            } else {
                                format!("{} · {} 次", cell.severity.status_label(), cell.samples)
                            };

                            v_flex()
                                .flex_1()
                                .min_w(px(72.))
                                .px(px(6.))
                                .py(px(6.))
                                .gap(px(2.))
                                .rounded(px(6.))
                                .bg(bg)
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .font_family(mono.clone())
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(fg)
                                        .whitespace_nowrap()
                                        .child(primary_metric),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(sub_fg)
                                        .truncate()
                                        .child(secondary_metric),
                                )
                        }))
                }));

            v_flex()
                .w_full()
                .gap(px(6.))
                .child(bucket_head)
                .child(rows)
                .into_any_element()
        };

        v_flex()
            .id("usage-chart-congestion-radar")
            .accessibility_id("usage.chart.congestion_radar")
            .role(Role::Region)
            .aria_label(aria_summary)
            .test_support()
            .w_full()
            .p(px(14.))
            .gap(px(10.))
            .rounded(px(10.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.border_default)
            .child(header)
            .child(body)
    }

    fn render_heatmap_52w_card(
        &self,
        palette: PanelPalette,
        mono: &SharedString,
    ) -> impl IntoElement {
        let days = &self.usage.dashboard.heatmap_52w;
        let aria_summary = build_heatmap_aria_label(days);

        let hm_sig = crate::usage_chart_cache::heatmap_signature(days);
        let (columns, stats) = {
            let mut cache = self.usage.overview_charts_cache.borrow_mut();
            if cache.heatmap_sig != hm_sig {
                let active_days = days
                    .iter()
                    .filter(|d| d.total_tokens > 0 || d.requests > 0 || d.level > 0)
                    .count();
                let total_requests = days
                    .iter()
                    .fold(0u64, |acc, d| acc.saturating_add(d.requests));
                let total_tokens = days
                    .iter()
                    .fold(0u64, |acc, d| acc.saturating_add(d.total_tokens));
                let peak_day = days
                    .iter()
                    .filter(|d| d.total_tokens > 0)
                    .max_by_key(|d| d.total_tokens);
                let cols_raw = build_heatmap_columns(days);
                let cols_levels: Vec<[Option<u8>; 7]> = cols_raw
                    .into_iter()
                    .map(|week| week.map(|slot| slot.map(|d| d.level)))
                    .collect();
                cache.heatmap_columns = Arc::from(cols_levels);
                cache.heatmap_stats = crate::usage_chart_cache::HeatmapCachedStats {
                    active_days,
                    total_requests,
                    total_tokens,
                    peak_date: peak_day.map(|p| p.date.clone()),
                    peak_tokens: peak_day.map(|p| p.total_tokens).unwrap_or(0),
                    start_date: days
                        .first()
                        .map(|d| d.date.clone())
                        .unwrap_or_else(|| "—".to_string()),
                    end_date: days
                        .last()
                        .map(|d| d.date.clone())
                        .unwrap_or_else(|| "—".to_string()),
                };
                cache.heatmap_sig = hm_sig;
            }
            (
                Arc::clone(&cache.heatmap_columns),
                cache.heatmap_stats.clone(),
            )
        };

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .flex_wrap()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .child("52 周活跃热力图"),
                    )
                    .child(render_precision_pill("exact", None, palette)),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_wrap()
                    .child(render_soft_pill(
                        format!("活跃 {} 天", stats.active_days),
                        palette.accent_soft,
                        palette.accent_text,
                    ))
                    .child(render_soft_pill(
                        format!("请求 {} 次", stats.total_requests),
                        palette.surface_subtle,
                        palette.text_secondary,
                    ))
                    .child(render_soft_pill(
                        format!("总计 {}", fmt_tokens_compact(stats.total_tokens)),
                        palette.surface_subtle,
                        palette.text_primary,
                    ))
                    .when_some(stats.peak_date, |this, peak_date| {
                        this.child(render_soft_pill(
                            format!(
                                "峰值 {} · {}",
                                peak_date,
                                fmt_tokens_compact(stats.peak_tokens)
                            ),
                            palette.success_bg,
                            palette.success_fg,
                        ))
                    }),
            );

        let body: AnyElement = if days.is_empty() {
            render_empty_placeholder(
                "暂无 52 周历史活跃记录",
                "完成首次会话索引后，此处将按周与日展示近 52 周的 Token 消耗强度分布。",
                palette,
            )
            .into_any_element()
        } else {
            let col_count = columns.len();
            let cell_sz = 10.0_f32;
            let cell_gap = 3.0_f32;
            let grid_w = (col_count as f32 * (cell_sz + cell_gap) - cell_gap).max(cell_sz);
            let grid_h = 7.0 * (cell_sz + cell_gap) - cell_gap;

            let weekday_axis = v_flex().gap(px(3.)).pr(px(4.)).flex_shrink_0().children(
                WEEKDAY_LABELS.iter().enumerate().map(|(r_idx, label)| {
                    let show = matches!(r_idx, 0 | 2 | 4 | 6);
                    div()
                        .h(px(10.))
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .text_color(palette.text_muted)
                        .child(if show { *label } else { "" })
                }),
            );

            let cols_for_paint = columns;
            let matrix_canvas = canvas(
                move |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    let x0 = f32::from(bounds.origin.x);
                    let y0 = f32::from(bounds.origin.y);
                    let stride = cell_sz + cell_gap;
                    for (c_idx, week_col) in cols_for_paint.iter().enumerate() {
                        let cx = x0 + c_idx as f32 * stride;
                        for (r_idx, slot) in week_col.iter().enumerate() {
                            let cy = y0 + r_idx as f32 * stride;
                            let color = match slot {
                                Some(level) => heatmap_cell_color(*level, palette),
                                None => palette.surface_subtle,
                            };
                            window.paint_quad(fill(
                                Bounds::new(point(px(cx), px(cy)), size(px(cell_sz), px(cell_sz))),
                                color,
                            ));
                        }
                    }
                },
            )
            .w(px(grid_w))
            .h(px(grid_h))
            .flex_shrink_0();

            let footer = h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .font_family(mono.clone())
                        .text_size(px(12.))
                        .text_color(palette.text_muted)
                        .child(format!("{}  至  {}", stats.start_date, stats.end_date)),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(palette.text_muted)
                                .child("少"),
                        )
                        .children((0u8..=4).map(|lv| {
                            div()
                                .size(px(10.))
                                .rounded(px(2.))
                                .bg(heatmap_cell_color(lv, palette))
                        }))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(palette.text_muted)
                                .child("多"),
                        ),
                );

            v_flex()
                .w_full()
                .gap(px(8.))
                .child(
                    h_flex()
                        .w_full()
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(palette.surface_subtle)
                        .items_center()
                        .gap(px(6.))
                        .overflow_hidden()
                        .child(weekday_axis)
                        .child(matrix_canvas),
                )
                .child(footer)
                .into_any_element()
        };

        v_flex()
            .id("usage-chart-heatmap-52w")
            .accessibility_id("usage.chart.heatmap_52w")
            .role(Role::Region)
            .aria_label(aria_summary)
            .test_support()
            .w_full()
            .p(px(14.))
            .gap(px(10.))
            .rounded(px(10.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.border_default)
            .child(header)
            .child(body)
    }

    fn render_cache_diagnostics_card(
        &self,
        palette: PanelPalette,
        mono: &SharedString,
    ) -> impl IntoElement {
        let diag = &self.usage.dashboard.cache_diagnostics;
        let effective_ttl = self.usage.effective_ttl_remaining_sec();
        let aria_summary = build_cache_aria_label(diag, effective_ttl);

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .flex_wrap()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .child("缓存失效归因与学习型 TTL 存活曲线"),
                    )
                    .child(render_precision_pill("estimated", None, palette)),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_wrap()
                    .child(self.usage_ttl_cache_view.clone())
                    .child(render_soft_pill(
                        format!(
                            "估算浪费 {} Token",
                            fmt_tokens_compact(diag.wasted_tokens_est)
                        ),
                        if diag.wasted_tokens_est > 0 {
                            palette.warning_bg
                        } else {
                            palette.surface_subtle
                        },
                        if diag.wasted_tokens_est > 0 {
                            palette.warning_fg
                        } else {
                            palette.text_secondary
                        },
                    )),
            );

        let causes: [(&str, u64, Hsla, Hsla); 5] = [
            (
                "闲置超时",
                diag.ttl_expired,
                palette.warning_fg,
                palette.warning_bg,
            ),
            (
                "疑似超时",
                diag.likely_ttl_expired,
                palette.chart_series[8],
                palette.warning_bg,
            ),
            (
                "容量驱逐",
                diag.evicted,
                palette.danger_fg,
                palette.danger_bg,
            ),
            (
                "前缀变更",
                diag.prefix_mutated,
                palette.chart_series[6],
                palette.accent_soft,
            ),
            (
                "未知原因",
                diag.unknown,
                palette.text_secondary,
                palette.elevated,
            ),
        ];
        let total_causes = causes
            .iter()
            .fold(0u64, |acc, (_, count, _, _)| acc.saturating_add(*count));

        let attribution_pane = v_flex()
            .flex_1()
            .min_w(px(280.))
            .p(px(12.))
            .gap(px(8.))
            .rounded(px(8.))
            .bg(palette.surface_subtle)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("缓存失效归因"),
                    )
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(12.))
                            .text_color(palette.text_secondary)
                            .child(format!("共 {total_causes} 次失效")),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .h(px(10.))
                    .rounded(px(5.))
                    .overflow_hidden()
                    .bg(palette.elevated)
                    .gap(px(1.))
                    .children(causes.iter().filter(|(_, count, _, _)| *count > 0).map(
                        |(_, count, bar_color, _)| {
                            let weight = ((*count as f64 / total_causes.max(1) as f64) * 1000.0)
                                .max(1.0) as f32;
                            div()
                                .h_full()
                                .flex_basis(px(0.))
                                .flex_grow(weight)
                                .flex_shrink_1()
                                .min_w(px(3.))
                                .bg(*bar_color)
                        },
                    )),
            )
            .child(v_flex().w_full().gap(px(6.)).children(causes.iter().map(
                |(label, count, fg, pill_bg)| {
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(div().size(px(8.)).rounded(px(2.)).bg(if *count > 0 {
                                    *fg
                                } else {
                                    palette.hairline
                                }))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(palette.text_primary)
                                        .child(*label),
                                ),
                        )
                        .child(render_soft_pill(
                            format!("{count} 次 · {}", fmt_pct_ratio(*count, total_causes)),
                            if *count > 0 {
                                *pill_bg
                            } else {
                                palette.elevated
                            },
                            if *count > 0 { *fg } else { palette.text_muted },
                        ))
                },
            )));

        let survival_pane = v_flex()
            .flex_1()
            .min_w(px(280.))
            .p(px(12.))
            .gap(px(8.))
            .rounded(px(8.))
            .bg(palette.surface_subtle)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("闲置间隔命中存活曲线"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(palette.text_muted)
                            .child("命中率 / 样本数"),
                    ),
            )
            .child(if diag.survival_curve.is_empty() {
                div()
                    .py(px(12.))
                    .text_size(px(12.))
                    .text_color(palette.text_muted)
                    .child("暂无闲置间隔存活观测样本")
                    .into_any_element()
            } else {
                v_flex()
                    .w_full()
                    .gap(px(7.))
                    .children(diag.survival_curve.iter().map(|bin_row| {
                        let has_samples = bin_row.samples > 0
                            && bin_row.hit_rate.is_finite()
                            && bin_row.hit_rate >= 0.0;
                        let clamped_pct = if has_samples {
                            bin_row.hit_rate.clamp(0.0, 100.0)
                        } else {
                            0.0
                        };
                        let bar_color = if !has_samples {
                            palette.hairline
                        } else if clamped_pct >= 70.0 {
                            palette.success_fg
                        } else if clamped_pct >= 35.0 {
                            palette.accent
                        } else {
                            palette.warning_fg
                        };
                        let rate_label = if has_samples {
                            format!("{clamped_pct:.1}% ({})", bin_row.samples)
                        } else {
                            "— (0)".to_string()
                        };
                        let bin_name = if bin_row.bin.trim().is_empty() {
                            "—".to_string()
                        } else {
                            bin_row.bin.clone()
                        };

                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .w(px(60.))
                                    .flex_shrink_0()
                                    .font_family(mono.clone())
                                    .text_size(px(12.))
                                    .text_color(palette.text_secondary)
                                    .child(bin_name),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(8.))
                                    .rounded(px(4.))
                                    .overflow_hidden()
                                    .bg(palette.elevated)
                                    .when(has_samples && clamped_pct > 0.0, |track| {
                                        track.child(
                                            div()
                                                .h_full()
                                                .w(relative((clamped_pct / 100.0) as f32))
                                                .min_w(px(3.))
                                                .rounded(px(4.))
                                                .bg(bar_color),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .w(px(94.))
                                    .flex_shrink_0()
                                    .text_right()
                                    .font_family(mono.clone())
                                    .text_size(px(12.))
                                    .text_color(if has_samples {
                                        palette.text_primary
                                    } else {
                                        palette.text_muted
                                    })
                                    .child(rate_label),
                            )
                    }))
                    .into_any_element()
            });

        v_flex()
            .id("usage-chart-cache-diagnostics")
            .accessibility_id("usage.chart.cache_diagnostics")
            .role(Role::Region)
            .aria_label(aria_summary)
            .test_support()
            .w_full()
            .p(px(14.))
            .gap(px(10.))
            .rounded(px(10.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.border_default)
            .child(header)
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .flex_wrap()
                    .gap(px(12.))
                    .child(attribution_pane)
                    .child(survival_pane),
            )
    }

    fn render_compaction_roi_card(
        &self,
        palette: PanelPalette,
        mono: &SharedString,
    ) -> impl IntoElement {
        let ctx = &self.usage.dashboard.active_context;
        let roi = &ctx.compact_roi;
        let aria_summary = build_compaction_aria_label(ctx);

        let (rec_label, rec_bg, rec_fg) = if roi.recommend_compact {
            ("建议执行压缩", palette.warning_bg, palette.warning_fg)
        } else if ctx.current_tokens > 0 {
            ("窗口余量健康", palette.success_bg, palette.success_fg)
        } else {
            ("待采样", palette.surface_subtle, palette.text_muted)
        };

        let avg_freed_str = if roi.events_count > 0 && roi.avg_freed_pct.is_finite() {
            format!("{:.1}%", roi.avg_freed_pct.clamp(0.0, 100.0))
        } else {
            "—".to_string()
        };
        let growth_str = if roi.growth_per_turn.is_finite() && roi.growth_per_turn > 0.0 {
            format!(
                "+{} / 回合",
                fmt_tokens_compact(roi.growth_per_turn.round() as u64)
            )
        } else {
            "—".to_string()
        };
        let est_turns_str = match roi.est_turns_left {
            Some(turns) => format!("{turns} 回合"),
            None => "—".to_string(),
        };

        let metrics: [(&str, String, &str); 4] = [
            ("历史压缩次数", format!("{} 次", roi.events_count), "精确"),
            ("平均释放窗口", avg_freed_str, "估算"),
            ("单回合增长率", growth_str, "估算"),
            ("预计可用回合", est_turns_str, "估算"),
        ];

        v_flex()
            .id("usage-chart-compaction-roi")
            .accessibility_id("usage.chart.compaction_roi")
            .role(Role::Region)
            .aria_label(aria_summary)
            .test_support()
            .w_full()
            .p(px(14.))
            .gap(px(10.))
            .rounded(px(10.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.border_default)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .flex_wrap()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("上下文压缩收益评估"),
                            )
                            .child(render_precision_pill("estimated", None, palette)),
                    )
                    .child(render_soft_pill(rec_label, rec_bg, rec_fg)),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(10.))
                    .flex_wrap()
                    .children(metrics.into_iter().map(|(title, value, badge)| {
                        let is_missing = value == "—";
                        v_flex()
                            .flex_1()
                            .min_w(px(156.))
                            .px(px(12.))
                            .py(px(10.))
                            .gap(px(4.))
                            .rounded(px(8.))
                            .bg(palette.surface_subtle)
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(palette.text_secondary)
                                            .child(title),
                                    )
                                    .child(render_soft_pill(
                                        badge,
                                        palette.elevated,
                                        palette.text_muted,
                                    )),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(if is_missing {
                                        palette.text_muted
                                    } else {
                                        palette.text_primary
                                    })
                                    .child(value),
                            )
                    })),
            )
            .when(roi.recommend_compact, |this| {
                this.child(
                    h_flex()
                        .w_full()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .bg(palette.warning_bg)
                        .items_center()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(palette.warning_fg)
                                .child("当前上下文负载已达周期成本最优压缩区间，建议适时执行上下文摘要压缩以释放窗口余量并减少后续重复缓存写入。"),
                        ),
                )
            })
    }

    fn render_models_breakdown_card(
        &self,
        palette: PanelPalette,
        mono: &SharedString,
        is_decode: bool,
    ) -> impl IntoElement {
        let models = &self.usage.dashboard.models;
        let aria_summary = build_models_aria_label(models, is_decode);
        let speed_col_label = speed_mode_display(is_decode);

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .flex_wrap()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .child("模型维度明细"),
                    )
                    .child(render_precision_pill("exact", Some("Token"), palette))
                    .child(render_precision_pill("estimated", Some("费用"), palette)),
            )
            .child(render_soft_pill(
                format!("速度列 · {speed_col_label}"),
                palette.accent_soft,
                palette.accent_text,
            ));

        let body: AnyElement = if models.is_empty() {
            render_empty_placeholder(
                "当前筛选条件下暂无模型记录",
                "放宽顶部筛选条件或产生模型调用后，此处将按总 Token 降序展示各模型命中率、延迟分位、速度与估算费用。",
                palette,
            )
            .into_any_element()
        } else {
            let max_model_tokens = models
                .iter()
                .map(|m| m.total_tokens)
                .max()
                .unwrap_or(1)
                .max(1);

            let table_head = h_flex()
                .w_full()
                .py(px(7.))
                .px(px(6.))
                .border_b_1()
                .border_color(palette.hairline)
                .items_center()
                .gap(px(8.))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_muted)
                .child(div().flex_1().min_w(px(148.)).child("模型"))
                .child(div().w(px(64.)).text_right().child("请求数"))
                .child(div().w(px(102.)).text_right().child("Token · 精确"))
                .child(div().w(px(84.)).text_right().child("缓存命中"))
                .child(div().w(px(124.)).text_right().child("首字 P50 / P95"))
                .child(div().w(px(100.)).text_right().child(speed_col_label))
                .child(div().w(px(96.)).text_right().child("费用 · 估算"));

            let rows = v_flex()
                .w_full()
                .children(models.iter().enumerate().map(|(idx, row)| {
                    let display_name = if !row.model_display.trim().is_empty() {
                        row.model_display.clone()
                    } else if !row.model_id.trim().is_empty() {
                        row.model_id.clone()
                    } else {
                        "未知模型".to_string()
                    };
                    let stable_key = if !row.model_id.trim().is_empty() {
                        format!("usage-model-row-{}", row.model_id.trim())
                    } else {
                        format!("usage-model-row-{display_name}-{idx}")
                    };
                    let share_frac =
                        (row.total_tokens as f64 / max_model_tokens as f64).clamp(0.0, 1.0) as f32;
                    let hit_str = if row.requests > 0 && row.cache_hit_rate.is_finite() {
                        format!("{:.1}%", row.cache_hit_rate.clamp(0.0, 100.0))
                    } else {
                        "—".to_string()
                    };
                    let ttft_pair = format!(
                        "{} / {}",
                        fmt_opt_ms_sec(row.ttft_p50_ms),
                        fmt_opt_ms_sec(row.ttft_p95_ms)
                    );
                    let chosen_tps = if is_decode {
                        row.tps_decode
                    } else {
                        row.tps_e2e
                    };
                    let cost_str =
                        fmt_usd_est(row.cost_usd_est, row.requests > 0 || row.total_tokens > 0);
                    let swatch = palette.chart_series[idx % palette.chart_series.len()];

                    h_flex()
                        .id(SharedString::from(stable_key))
                        .w_full()
                        .py(px(8.))
                        .px(px(6.))
                        .border_b_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .gap(px(8.))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(148.))
                                .gap(px(4.))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .size(px(8.))
                                                .rounded(px(2.))
                                                .bg(swatch)
                                                .flex_shrink_0(),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(palette.text_primary)
                                                .truncate()
                                                .child(display_name),
                                        ),
                                )
                                .when(!row.efforts_breakdown.is_empty(), |col| {
                                    col.child(
                                        h_flex()
                                            .id(SharedString::from(format!(
                                                "usage-model-efforts-{idx}"
                                            )))
                                            .test_support()
                                            .gap(px(4.))
                                            .flex_wrap()
                                            .children(row.efforts_breakdown.iter().take(4).map(
                                                |ef| {
                                                    let ef_label = if ef.effort.trim().is_empty() {
                                                        "默认".to_string()
                                                    } else {
                                                        ef.effort.trim().to_string()
                                                    };
                                                    div()
                                                        .px(px(5.))
                                                        .py(px(0.5))
                                                        .rounded(px(4.))
                                                        .bg(palette.surface_subtle)
                                                        .border_1()
                                                        .border_color(palette.hairline)
                                                        .text_size(px(10.))
                                                        .line_height(px(13.))
                                                        .text_color(palette.text_muted)
                                                        .child(format!(
                                                            "{ef_label} · {}次",
                                                            ef.requests
                                                        ))
                                                },
                                            )),
                                    )
                                })
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(3.))
                                        .rounded(px(2.))
                                        .overflow_hidden()
                                        .bg(palette.elevated)
                                        .when(row.total_tokens > 0, |track| {
                                            track.child(
                                                div()
                                                    .h_full()
                                                    .w(relative(share_frac))
                                                    .min_w(px(3.))
                                                    .rounded(px(2.))
                                                    .bg(swatch),
                                            )
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .w(px(64.))
                                .text_right()
                                .font_family(mono.clone())
                                .text_size(px(12.))
                                .text_color(palette.text_secondary)
                                .child(row.requests.to_string()),
                        )
                        .child(
                            div()
                                .w(px(102.))
                                .text_right()
                                .font_family(mono.clone())
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child(fmt_tokens_compact(row.total_tokens)),
                        )
                        .child(
                            div()
                                .w(px(84.))
                                .text_right()
                                .font_family(mono.clone())
                                .text_size(px(12.))
                                .text_color(if row.requests > 0 {
                                    palette.text_primary
                                } else {
                                    palette.text_muted
                                })
                                .child(hit_str),
                        )
                        .child(
                            div()
                                .w(px(124.))
                                .text_right()
                                .font_family(mono.clone())
                                .text_size(px(12.))
                                .text_color(
                                    if row.ttft_p50_ms.is_some() || row.ttft_p95_ms.is_some() {
                                        palette.text_primary
                                    } else {
                                        palette.text_muted
                                    },
                                )
                                .child(ttft_pair),
                        )
                        .child(
                            div()
                                .w(px(100.))
                                .text_right()
                                .font_family(mono.clone())
                                .text_size(px(12.))
                                .text_color(if chosen_tps.is_some() {
                                    palette.success_fg
                                } else {
                                    palette.text_muted
                                })
                                .child(fmt_opt_tps(chosen_tps)),
                        )
                        .child(
                            div()
                                .w(px(96.))
                                .text_right()
                                .font_family(mono.clone())
                                .text_size(px(12.))
                                .text_color(palette.text_secondary)
                                .child(cost_str),
                        )
                }));

            v_flex()
                .w_full()
                .child(table_head)
                .child(rows)
                .into_any_element()
        };

        v_flex()
            .id("usage-chart-models-table")
            .accessibility_id("usage.chart.models_table")
            .role(Role::Region)
            .aria_label(aria_summary)
            .test_support()
            .w_full()
            .p(px(14.))
            .gap(px(10.))
            .rounded(px(10.))
            .bg(palette.surface)
            .border_1()
            .border_color(palette.border_default)
            .child(header)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{UsageCompactionRoi, UsageContextHog, UsageSurvivalBin};

    #[test]
    fn missing_metrics_render_em_dash_and_never_zero() {
        assert_eq!(fmt_ttl_countdown(None), "—");
        assert_eq!(fmt_ttl_countdown(Some(0)), "已过期");
        assert_eq!(fmt_ttl_countdown(Some(185)), "3m 05s");
        assert_eq!(fmt_pct_ratio(0, 0), "—");
        assert_eq!(fmt_usd_est(0.0, false), "—");
        assert_eq!(fmt_usd_est(0.0042, true), "$0.0042");

        let ctx = UsageActiveContext {
            current_tokens: 64_000,
            compact_roi: UsageCompactionRoi {
                events_count: 0,
                avg_freed_pct: 0.0,
                growth_per_turn: 0.0,
                est_turns_left: None,
                recommend_compact: false,
            },
            ..Default::default()
        };
        let roi_aria = build_compaction_aria_label(&ctx);
        assert!(roi_aria.contains("平均释放 —"));
        assert!(roi_aria.contains("单回合增长 —"));
        assert!(roi_aria.contains("预计剩余 —"));
    }

    #[test]
    fn congestion_matrix_groups_six_four_hour_buckets_and_marks_unsampled_empty() {
        let models = vec![UsageModelRow {
            model_id: "claude-opus-4-6".to_string(),
            model_display: "Claude Opus 4.6".to_string(),
            requests: 12,
            total_tokens: 120_000,
            ..Default::default()
        }];
        let cells = vec![
            UsageCongestionCell {
                hour: 9,
                model_id: "claude-opus-4-6".to_string(),
                ttft_p50_ms: Some(600.0),
                tps_e2e: Some(48.0),
                samples: 4,
                level: "normal".to_string(),
            },
            UsageCongestionCell {
                hour: 11,
                model_id: "claude-opus-4-6".to_string(),
                ttft_p50_ms: Some(1800.0),
                tps_e2e: Some(24.0),
                samples: 4,
                level: "congested".to_string(),
            },
        ];

        let matrix = aggregate_congestion_matrix(&cells, &models);
        assert_eq!(matrix.len(), 1);
        assert_eq!(matrix[0].model_display, "Claude Opus 4.6");
        assert_eq!(matrix[0].buckets[0].severity, CongestionSeverity::Empty);
        assert_eq!(matrix[0].buckets[0].ttft_p50_ms, None);
        assert_eq!(matrix[0].buckets[2].severity, CongestionSeverity::Congested);
        assert_eq!(matrix[0].buckets[2].samples, 8);
        assert_eq!(matrix[0].buckets[2].ttft_p50_ms, Some(1200.0));
    }

    #[test]
    fn heatmap_weekday_alignment_and_cap_work_cleanly() {
        // 2026-12-20 is a Sunday -> Monday=0 index is 6.
        assert_eq!(parse_iso_weekday_mon0("2026-12-20"), Some(6));
        assert_eq!(parse_iso_weekday_mon0("2026-12-21"), Some(0));
        assert_eq!(parse_iso_weekday_mon0("  2026-12-21  "), Some(0));
        // 10-byte UTF-8 strings where bytes[4] and bytes[7] are '-' must return None cleanly.
        assert_eq!(parse_iso_weekday_mon0("12é-12-12"), None);
        assert_eq!(parse_iso_weekday_mon0("a中-bc-12"), None);

        let days: Vec<UsageHeatmapDay> = (0..370)
            .map(|i| UsageHeatmapDay {
                date: format!("day-{i}"),
                total_tokens: 100,
                requests: 1,
                level: 2,
            })
            .collect();
        let cols = build_heatmap_columns(&days);
        assert_eq!(cols.len(), 52);
    }

    #[test]
    fn aria_labels_exclude_raw_config_keys_and_distinguish_precision() {
        let mut ctx = UsageActiveContext {
            current_tokens: 128_000,
            effective_limit: 256_000,
            fill_pct: 50.0,
            model_display: "Gemini Pro".to_string(),
            ..Default::default()
        };
        ctx.top_hogs.push(UsageContextHog {
            label: "unexposedBaseline".to_string(),
            detail: String::new(),
            tool: "read_file".to_string(),
            category: "files".to_string(),
            tokens_est: 24_500,
            turn: 4,
            step_index: 9,
        });
        let ctx_aria = build_context_aria_label(&ctx);
        assert!(ctx_aria.contains("总窗口精确"));
        assert!(ctx_aria.contains("组分拆分估算"));
        assert!(!ctx_aria.contains("unexposedBaseline"));
        assert!(ctx_aria.contains("未暴露基线"));

        let diag = UsageCacheDiagnostics {
            ttl_expired: 2,
            wasted_tokens_est: 18_400,
            survival_curve: vec![UsageSurvivalBin {
                bin: "0-1m".to_string(),
                hit_rate: 92.5,
                samples: 12,
            }],
            ..Default::default()
        };
        let cache_aria = build_cache_aria_label(&diag, None);
        assert!(cache_aria.contains("缓存余量 —"));
        assert!(cache_aria.contains("92.5%"));
    }

    #[test]
    fn session_tri_axis_stats_and_aria_never_replace_missing_with_zero() {
        let series = vec![
            StepSeriesPoint {
                step_idx: 1,
                turn_number: 1,
                account_id: "acct-a".into(),
                context_tokens: Some(64_000),
                cache_hit_rate: None,
                ttft_ms: None,
                tps_e2e: Some(50.0),
                tps_decode: None,
                compacted: false,
                cache_bust: false,
                ..Default::default()
            },
            StepSeriesPoint {
                step_idx: 2,
                turn_number: 1,
                account_id: "acct-b".into(),
                context_tokens: Some(128_000),
                cache_hit_rate: Some(80.0),
                ttft_ms: Some(900.0),
                tps_e2e: None,
                tps_decode: None,
                compacted: true,
                cache_bust: true,
                ..Default::default()
            },
        ];
        let ordered = collect_ordered_curve_accounts(&series, &[]);
        assert_eq!(
            ordered.as_ref(),
            &["acct-a".to_string(), "acct-b".to_string()]
        );

        let decode_stats = build_prepared_curve_cache("test", &series, &[], true).stats;
        assert_eq!(decode_stats.step_count, 2);
        assert_eq!(decode_stats.peak_context, Some(128_000));
        assert_eq!(decode_stats.avg_cache_hit, Some(80.0));
        assert_eq!(decode_stats.peak_ttft_ms, Some(900.0));
        assert_eq!(decode_stats.peak_tps, None);
        assert_eq!(decode_stats.compaction_count, 1);
        assert_eq!(decode_stats.cache_bust_count, 1);
        assert_eq!(decode_stats.distinct_accounts, 2);

        let decode_aria = build_session_tri_axis_aria_label(&decode_stats, true);
        assert!(decode_aria.contains("峰值吞吐 —"));
        assert!(decode_aria.contains("上下文压缩 1 次"));
        assert!(decode_aria.contains("涉及 2 个账号"));

        let empty_stats = build_prepared_curve_cache("empty", &[], &[], false).stats;
        assert!(
            build_session_tri_axis_aria_label(&empty_stats, false).contains("暂无单步时序曲线数据")
        );
    }

    #[test]
    fn curve_cache_signature_changes_when_account_or_segments_change() {
        let mut series = vec![
            StepSeriesPoint {
                step_idx: 1,
                account_id: "acct-a".into(),
                ..Default::default()
            },
            StepSeriesPoint {
                step_idx: 2,
                account_id: "acct-a".into(),
                ..Default::default()
            },
        ];
        let segs_a = vec![AccountSegment {
            segment_index: 0,
            account_id: "acct-a".into(),
            start_step_idx: 1,
            end_step_idx: 2,
            steps_count: 2,
            ..Default::default()
        }];
        let c1 = build_prepared_curve_cache("s1", &series, &segs_a, false);
        assert_eq!(c1.stage_runs.as_ref(), &[(0, 2, "acct-a".to_string())]);

        // Flip step 2 to acct-b while keeping session_id, step_len, and step bounds identical.
        series[1].account_id = "acct-b".into();
        let c2 = build_prepared_curve_cache("s1", &series, &segs_a, false);
        assert_ne!(c1.attribution_signature, c2.attribution_signature);
        assert_eq!(
            c2.stage_runs.as_ref(),
            &[(0, 1, "acct-a".to_string()), (1, 2, "acct-b".to_string())]
        );

        // Changing segments metadata alone also invalidates signature.
        let segs_b = vec![AccountSegment {
            segment_index: 0,
            account_id: "acct-b".into(),
            start_step_idx: 1,
            end_step_idx: 2,
            steps_count: 2,
            ..Default::default()
        }];
        let c3 = build_prepared_curve_cache("s1", &series, &segs_b, false);
        assert_ne!(c2.attribution_signature, c3.attribution_signature);
    }
}
