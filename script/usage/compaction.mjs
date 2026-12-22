// @ts-check
// Adapted from antigravity-context-intelligence v1.5.4 (MIT License, Copyright (c) 2026 souhhcong).
// Compaction detection (explicit CHECKPOINT + implicit shrink), steady-state growth learning,
// recovery-turn estimation, LangWatch cycle-cost optimum, and compaction ROI summary.

const COMPACTION_SHRINK = 0.7;
const STEADY_WARMUP_TURNS = 10;
const RECOVERY_WINDOW = 25;
const GROWTH_WINDOW = 8;
const MAX_EST_TURNS_LEFT = 200;
const MAX_TARGET_SHARE = 0.85;
const BEHAVIORAL_MULTIPLIER = 1.95;
const P_PRIOR_WEIGHT = 3;

const PRIOR_PARAMS = Object.freeze({
  S: 30_000,
  D: 1_500,
  SUMM: 3_000,
  P: 55,
});

/**
 * Normalize a model identifier by lowercasing and stripping effort suffixes.
 * @param {unknown} rawModel
 * @returns {string}
 */
function normalizeModelKey(rawModel) {
  if (!rawModel || typeof rawModel !== 'string') return '';
  return rawModel
    .trim()
    .toLowerCase()
    .replace(/-(xhigh|high|medium|low|xlow|minimal|max)$/i, '');
}

/**
 * Parse a timestamp (ms number or ISO string) into epoch ms, or 0 if invalid.
 * @param {unknown} raw
 * @returns {number}
 */
function parseTsMs(raw) {
  if (typeof raw === 'number' && Number.isFinite(raw) && raw > 0) return Math.round(raw);
  if (typeof raw === 'string' && raw.trim()) {
    const parsed = Date.parse(raw);
    if (Number.isFinite(parsed) && parsed > 0) return Math.round(parsed);
  }
  return 0;
}

/**
 * Median of finite numbers, or null when empty.
 * @param {number[]} values
 * @returns {number | null}
 */
function median(values) {
  const v = values.filter(Number.isFinite).sort((a, b) => a - b);
  if (v.length === 0) return null;
  const mid = Math.floor(v.length / 2);
  return v.length % 2 === 1 ? v[mid] : (v[mid - 1] + v[mid]) / 2;
}

/**
 * Arithmetic mean with right-tail outliers capped at percentile `p` once n >= 20.
 * @param {number[]} values
 * @param {number} [p]
 * @returns {number | null}
 */
function winsorizedMean(values, p = 0.95) {
  const v = values.filter(Number.isFinite);
  if (v.length === 0) return null;
  if (v.length < 20) return v.reduce((a, b) => a + b, 0) / v.length;
  const sorted = [...v].sort((a, b) => a - b);
  const cap = sorted[Math.floor((sorted.length - 1) * p)];
  let sum = 0;
  for (const x of v) sum += Math.min(x, cap);
  return sum / v.length;
}

/**
 * Compute LangWatch cycle-cost closed-form optimum target clamped to `85%` of `effectiveLimit`.
 * @param {{ S: number, D: number, SUMM: number, P: number }} params
 * @param {number} effectiveLimit
 * @returns {number | null}
 */
function computeCycleOptimumTarget(params, effectiveLimit) {
  const S = Math.max(0, Number(params.S) || PRIOR_PARAMS.S);
  const D = Math.max(50, Number(params.D) || PRIOR_PARAMS.D);
  const SUMM = Math.max(0, Number(params.SUMM) || PRIOR_PARAMS.SUMM);
  const P = Math.max(0, Number(params.P) || PRIOR_PARAMS.P);

  const K = SUMM + P * S;
  const C = (D / 2) * P * P + (S + D) * P + S + K;
  const u = Math.sqrt((2 * C) / D);
  const optimum = S + D * (P + u);
  if (!Number.isFinite(optimum) || optimum <= 0) return null;

  const rounded = Math.round(optimum / 1000) * 1000;
  const cap = effectiveLimit > 0 ? Math.round(effectiveLimit * MAX_TARGET_SHARE) : Infinity;
  return Math.min(rounded, cap);
}

/**
 * Detect explicit `CHECKPOINT` and implicit (`< 0.7 * before` same-model) compactions,
 * learn steady-state context growth `D` to estimate `recovery_turns`, and summarize `compact_roi`.
 * @param {Array<Record<string, any>>} [stepSeries]
 * @param {Array<Record<string, any>>} [checkpoints]
 * @param {{ effectiveLimit?: number, compactWarnPct?: number }} [options]
 * @returns {{
 *   compactions: Array<{
 *     step_index: number,
 *     ts_ms: number,
 *     before_tokens: number,
 *     after_tokens: number,
 *     freed_tokens: number,
 *     freed_pct: number,
 *     summary_tokens: number,
 *     recovery_turns: number | null
 *   }>,
 *   compact_roi: {
 *     events_count: number,
 *     avg_freed_pct: number,
 *     growth_per_turn: number,
 *     est_turns_left: number | null,
 *     recommend_compact: boolean
 *   }
 * }}
 */
export function detectAndSummarizeCompactions(
  stepSeries = [],
  checkpoints = [],
  { effectiveLimit = 256_000, compactWarnPct = 75 } = {},
) {
  const safeLimit =
    typeof effectiveLimit === 'number' && Number.isFinite(effectiveLimit) && effectiveLimit > 0
      ? effectiveLimit
      : 256_000;
  const safeWarnPct =
    typeof compactWarnPct === 'number' && Number.isFinite(compactWarnPct)
      ? Math.min(100, Math.max(1, compactWarnPct))
      : 75;

  /**
   * @type {Array<{
   *   idx: number,
   *   step_index: number,
   *   ts_ms: number,
   *   ctx: number,
   *   modelKey: string,
   *   explicitCompacted: boolean,
   *   explicitBefore: number | null,
   *   explicitSummary: number
   * }>}
   */
  const steps = [];
  for (let i = 0; i < (stepSeries || []).length; i++) {
    const raw = stepSeries[i];
    if (!raw || typeof raw !== 'object') continue;
    const ctx = Math.max(
      0,
      Math.round(Number(raw.context_tokens ?? raw.contextTokens ?? raw.ctx ?? 0) || 0),
    );
    if (!(ctx > 0)) continue;
    const stepIdxRaw = raw.step_index ?? raw.stepIndex;
    const step_index =
      typeof stepIdxRaw === 'number' && Number.isFinite(stepIdxRaw) ? Math.round(stepIdxRaw) : i;
    const ts_ms = parseTsMs(raw.ts_ms ?? raw.tsMs ?? raw.created_at ?? raw.createdAt);
    const modelKey = normalizeModelKey(
      raw.modelKey ?? raw.model_id ?? raw.model ?? raw.model_display ?? raw.modelName ?? '',
    );
    const explicitBeforeRaw = raw.before_tokens ?? raw.beforeTokens;
    const explicitBefore =
      typeof explicitBeforeRaw === 'number' && Number.isFinite(explicitBeforeRaw) && explicitBeforeRaw > 0
        ? Math.round(explicitBeforeRaw)
        : null;
    const explicitSummary = Math.max(
      0,
      Math.round(Number(raw.summary_tokens ?? raw.summaryTokens ?? 0) || 0),
    );
    steps.push({
      idx: steps.length,
      step_index,
      ts_ms,
      ctx,
      modelKey,
      explicitCompacted: Boolean(raw.compacted),
      explicitBefore,
      explicitSummary,
    });
  }

  /**
   * Map series index -> detected compaction record.
   * @type {Map<number, {
   *   seriesIdx: number,
   *   step_index: number,
   *   ts_ms: number,
   *   before_tokens: number,
   *   after_tokens: number,
   *   summary_tokens: number,
   *   fromCheckpoint: boolean
   * }>}
   */
  const compactionBySeriesIdx = new Map();

  /**
   * Pending checkpoints that happened after the last measured step.
   * @type {Array<{
   *   seriesIdx: number,
   *   step_index: number,
   *   ts_ms: number,
   *   before_tokens: number,
   *   after_tokens: number,
   *   summary_tokens: number,
   *   fromCheckpoint: boolean
   * }>}
   */
  const pendingCheckpoints = [];

  for (const cp of checkpoints || []) {
    if (!cp || typeof cp !== 'object') continue;
    const cpStepRaw = cp.step_index ?? cp.stepIndex;
    const cpStepIdx =
      typeof cpStepRaw === 'number' && Number.isFinite(cpStepRaw) ? Math.round(cpStepRaw) : null;
    const cpTs = parseTsMs(cp.ts_ms ?? cp.tsMs ?? cp.created_at ?? cp.createdAt);
    const cpSeriesRaw = cp.series_index ?? cp.seriesIndex;
    const cpSeriesIdx =
      typeof cpSeriesRaw === 'number' && Number.isFinite(cpSeriesRaw) ? Math.round(cpSeriesRaw) : null;
    const summaryTokens = Math.max(
      0,
      Math.round(
        Number(
          cp.summary_tokens ??
            cp.summaryTokens ??
            cp.output_tokens ??
            (typeof cp.content === 'string' ? Math.ceil(cp.content.length / 3.8) : 0),
        ) || 0,
      ),
    );
    const cpBeforeRaw = cp.before_tokens ?? cp.beforeTokens ?? cp.preCompactCtx;
    const cpBefore =
      typeof cpBeforeRaw === 'number' && Number.isFinite(cpBeforeRaw) && cpBeforeRaw > 0
        ? Math.round(cpBeforeRaw)
        : null;
    const cpAfterRaw = cp.after_tokens ?? cp.afterTokens;
    const cpAfter =
      typeof cpAfterRaw === 'number' && Number.isFinite(cpAfterRaw) && cpAfterRaw >= 0
        ? Math.round(cpAfterRaw)
        : null;

    let afterIdx = -1;
    let prevIdx = -1;

    if (cpSeriesIdx !== null) {
      if (cpSeriesIdx >= 0 && cpSeriesIdx < steps.length) {
        afterIdx = cpSeriesIdx;
        prevIdx = cpSeriesIdx - 1;
      } else {
        prevIdx = steps.length - 1;
      }
    } else if (cpStepIdx !== null) {
      afterIdx = steps.findIndex((s) => s.step_index > cpStepIdx);
      if (afterIdx >= 0) {
        prevIdx = afterIdx - 1;
      } else {
        prevIdx = steps.length - 1;
      }
    } else if (cpTs > 0) {
      afterIdx = steps.findIndex((s) => s.ts_ms > 0 && s.ts_ms >= cpTs);
      if (afterIdx >= 0) {
        prevIdx = afterIdx - 1;
      } else {
        prevIdx = steps.length - 1;
      }
    } else {
      prevIdx = steps.length - 1;
    }

    const before_tokens = cpBefore ?? (prevIdx >= 0 ? steps[prevIdx].ctx : 0);
    if (afterIdx >= 0) {
      const existing = compactionBySeriesIdx.get(afterIdx);
      const mergedBefore = existing ? Math.max(existing.before_tokens, before_tokens) : before_tokens;
      compactionBySeriesIdx.set(afterIdx, {
        seriesIdx: afterIdx,
        step_index: cpStepIdx ?? steps[afterIdx].step_index,
        ts_ms: cpTs || steps[afterIdx].ts_ms,
        before_tokens: mergedBefore,
        after_tokens: cpAfter ?? steps[afterIdx].ctx,
        summary_tokens: summaryTokens,
        fromCheckpoint: true,
      });
    } else if (before_tokens > 0 || summaryTokens > 0) {
      pendingCheckpoints.push({
        seriesIdx: steps.length,
        step_index: cpStepIdx ?? (steps.length > 0 ? steps[steps.length - 1].step_index + 1 : 0),
        ts_ms: cpTs || (steps.length > 0 ? steps[steps.length - 1].ts_ms : 0),
        before_tokens,
        after_tokens: cpAfter ?? summaryTokens,
        summary_tokens: summaryTokens,
        fromCheckpoint: true,
      });
    }
  }

  // Detect implicit compactions (`sameModel && before > 0 && after < before * 0.7`).
  /** @type {Map<string, number>} */
  const lastCtxByModel = new Map();
  for (let i = 0; i < steps.length; i++) {
    const cur = steps[i];
    const prev = i > 0 ? steps[i - 1] : null;
    if (i > 0 && !compactionBySeriesIdx.has(i)) {
      const sameModel = !prev.modelKey || !cur.modelKey || prev.modelKey === cur.modelKey;
      const before = sameModel
        ? prev.ctx
        : cur.modelKey
          ? (lastCtxByModel.get(cur.modelKey) ?? 0)
          : 0;
      const isImplicit = sameModel && before > 0 && cur.ctx < before * COMPACTION_SHRINK;
      const isCrossModelReturnShrink =
        !sameModel && before > 0 && cur.ctx < before * COMPACTION_SHRINK;
      if (cur.explicitCompacted || isImplicit || isCrossModelReturnShrink) {
        const effectiveBefore = cur.explicitBefore ?? before;
        if (effectiveBefore > 0) {
          compactionBySeriesIdx.set(i, {
            seriesIdx: i,
            step_index: cur.step_index,
            ts_ms: cur.ts_ms,
            before_tokens: effectiveBefore,
            after_tokens: cur.ctx,
            summary_tokens: cur.explicitSummary,
            fromCheckpoint: false,
          });
        }
      }
    }
    if (cur.modelKey) {
      lastCtxByModel.set(cur.modelKey, cur.ctx);
    }
  }

  const orderedEvents = [
    ...[...compactionBySeriesIdx.values()].sort((a, b) => a.seriesIdx - b.seriesIdx),
    ...pendingCheckpoints,
  ];
  const compIndices = [...compactionBySeriesIdx.keys()].sort((a, b) => a - b);

  /** @param {number} idx */
  const lastCompAtOrBefore = (idx) => {
    let last = -1;
    for (const c of compIndices) {
      if (c <= idx) last = c;
    }
    return last;
  };

  // Learn steady-state growth D (winsorized mean after warmup, excluding post-compaction recovery).
  /** @type {number[]} */
  const steadySamples = [];
  for (let k = 1; k < steps.length; k++) {
    const prev = steps[k - 1];
    const cur = steps[k];
    const sameModel = !prev.modelKey || !cur.modelKey || prev.modelKey === cur.modelKey;
    if (!sameModel) continue;
    const c = lastCompAtOrBefore(k);
    if (c > k - 1) continue; // transition spans a compaction
    if (k < STEADY_WARMUP_TURNS) continue;
    if (c >= 0 && k - c <= RECOVERY_WINDOW) continue;
    const d = cur.ctx - prev.ctx;
    if (d >= 0) steadySamples.push(d);
  }
  const learnedD = steadySamples.length >= 5 ? winsorizedMean(steadySamples, 0.95) : null;

  /** @type {number[]} */
  const measuredPs = [];

  const compactions = orderedEvents.map((ev, idx) => {
    const before_tokens = Math.max(0, Math.round(ev.before_tokens));
    const after_tokens = Math.max(0, Math.round(ev.after_tokens));
    const freed_tokens = Math.max(0, before_tokens - after_tokens);
    const freed_pct =
      before_tokens > 0 ? Number(((freed_tokens / before_tokens) * 100).toFixed(2)) : 0.0;
    const summary_tokens = Math.max(0, Math.round(ev.summary_tokens || 0));

    /** @type {number | null} */
    let recovery_turns = null;
    if (ev.seriesIdx < steps.length && learnedD !== null && learnedD > 0) {
      const first = ev.seriesIdx;
      const nextComp =
        idx + 1 < orderedEvents.length ? orderedEvents[idx + 1].seriesIdx : Infinity;
      const targetModel = steps[first].modelKey;
      let last = null;
      for (let i = first + 1; i < steps.length && i < nextComp && i - first <= RECOVERY_WINDOW; i++) {
        if (!targetModel || !steps[i].modelKey || steps[i].modelKey === targetModel) {
          last = i;
        }
      }
      if (last !== null && last - first >= STEADY_WARMUP_TURNS) {
        const span = last - first;
        const growth = steps[last].ctx - steps[first].ctx;
        const pRedisc = Math.max(0, (growth - span * learnedD) / learnedD);
        recovery_turns = Math.round(pRedisc);
        measuredPs.push(pRedisc);
      }
    }

    return {
      step_index: ev.step_index,
      ts_ms: ev.ts_ms,
      before_tokens,
      after_tokens,
      freed_tokens,
      freed_pct,
      summary_tokens,
      recovery_turns,
    };
  });

  // Determine post-compaction segment and current context tokens.
  const hasPendingAtEnd = pendingCheckpoints.length > 0;
  let postStart = 0;
  if (hasPendingAtEnd) {
    postStart = steps.length;
  } else if (compIndices.length > 0) {
    postStart = compIndices[compIndices.length - 1];
  }
  const postSteps = steps.slice(postStart);
  const turnsSinceCompact = postSteps.length;
  const currentTokens = hasPendingAtEnd
    ? pendingCheckpoints[pendingCheckpoints.length - 1].after_tokens
    : steps.length > 0
      ? steps[steps.length - 1].ctx
      : 0;

  // Compute growth_per_turn: median positive growth over last <= 8 post-compaction transitions.
  /** @type {number[]} */
  const postTransitions = [];
  if (postSteps.length >= 2) {
    const activeModel = postSteps[postSteps.length - 1].modelKey;
    const sameModelPost = activeModel
      ? postSteps.filter((s) => !s.modelKey || s.modelKey === activeModel)
      : postSteps;
    for (let i = 1; i < sameModelPost.length; i++) {
      const span = Math.max(1, sameModelPost[i].idx - sameModelPost[i - 1].idx);
      postTransitions.push((sameModelPost[i].ctx - sameModelPost[i - 1].ctx) / span);
    }
  }
  const recentTransitions = postTransitions.slice(-GROWTH_WINDOW);
  const positiveRecent = recentTransitions.filter((d) => d > 0);
  const growthMedian = positiveRecent.length > 0 ? median(positiveRecent) : null;
  const growth_per_turn =
    growthMedian !== null && growthMedian > 0 ? Number(growthMedian.toFixed(1)) : 0.0;

  // Compute optional learned cycle-cost optimum target.
  const hasLearnedParams = compactions.length > 0 || learnedD !== null;
  let cycleOptimumTarget = null;
  if (hasLearnedParams) {
    const afters = compactions.map((c) => c.after_tokens).filter((v) => v > 0);
    const summaries = compactions.map((c) => c.summary_tokens).filter((v) => v > 0);
    const S = afters.length > 0 ? (median(afters) ?? PRIOR_PARAMS.S) : PRIOR_PARAMS.S;
    const D = learnedD !== null ? Math.max(50, learnedD) : PRIOR_PARAMS.D;
    const SUMM = summaries.length > 0 ? (median(summaries) ?? PRIOR_PARAMS.SUMM) : PRIOR_PARAMS.SUMM;
    const measuredP =
      measuredPs.length > 0
        ? measuredPs.reduce((a, b) => a + b, 0) / measuredPs.length
        : null;
    const shrunkP =
      measuredP !== null
        ? (measuredPs.length * measuredP * BEHAVIORAL_MULTIPLIER +
            P_PRIOR_WEIGHT * PRIOR_PARAMS.P) /
          (measuredPs.length + P_PRIOR_WEIGHT)
        : PRIOR_PARAMS.P;
    const P = Math.min(150, Math.max(PRIOR_PARAMS.P, shrunkP));
    cycleOptimumTarget = computeCycleOptimumTarget({ S, D, SUMM, P }, safeLimit);
  }

  const fillPct = safeLimit > 0 ? (currentTokens / safeLimit) * 100 : 0;
  const warnLimit = Math.round((safeLimit * safeWarnPct) / 100);
  const targetLimit =
    cycleOptimumTarget !== null && cycleOptimumTarget > 0
      ? Math.min(warnLimit > 0 ? warnLimit : safeLimit, cycleOptimumTarget)
      : warnLimit > 0
        ? warnLimit
        : safeLimit;

  /** @type {number | null} */
  let est_turns_left = null;
  if (turnsSinceCompact >= 3 && growth_per_turn > 0 && currentTokens < targetLimit) {
    const turns = Math.ceil((targetLimit - currentTokens) / growth_per_turn);
    if (turns <= MAX_EST_TURNS_LEFT) {
      est_turns_left = turns;
    }
  }

  const recommend_compact = Boolean(
    currentTokens > 0 &&
      (fillPct >= safeWarnPct ||
        (cycleOptimumTarget !== null && currentTokens >= cycleOptimumTarget)),
  );

  const events_count = compactions.length;
  const avg_freed_pct =
    events_count > 0
      ? Number(
          (compactions.reduce((acc, c) => acc + c.freed_pct, 0) / events_count).toFixed(2),
        )
      : 0.0;

  return {
    compactions,
    compact_roi: {
      events_count,
      avg_freed_pct,
      growth_per_turn,
      est_turns_left,
      recommend_compact,
    },
  };
}
