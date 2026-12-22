/**
 * Dual-regime (e2e / decode) speed evaluation, distortion sample filtering,
 * percentile aggregation, recent speed windowing, and congestion radar.
 *
 * Adapted from VibeBar v0.1.18 (MIT License, Copyright (c) 2026 VibeBar Contributors).
 */

export const SPEED_CONSTANTS = Object.freeze({
  MIN_PLAUSIBLE_LATENCY_MS: 100,
  MAX_PLAUSIBLE_LATENCY_MS: 3_600_000,
  EXACT_SPEED_MIN_GEN_TOKENS: 100,
  EXACT_SPEED_MIN_DECODE_MS: 500,
  AGY_THINKING_MIN_DECODE_MS: 4_000,
  EXACT_COLLAPSE_MIN_DECODE_RATIO: 0.15,
  EXACT_COLLAPSE_MAX_TPS: 350.0,
  SPEED_MAX_TPS: 1_000.0,
  RECENT_SPEED_WINDOW_MS: 900_000,
  RECENT_SPEED_FALLBACK_SAMPLES: 20,
});

/**
 * Evaluate dual-regime speed telemetry and distortion filters for a single step.
 *
 * @param {object} [params]
 * @param {number} [params.visibleOutput=0]
 * @param {number} [params.thinking=0]
 * @param {number | null} [params.ttftMs=null]
 * @param {number | null} [params.decodeMs=null]
 * @param {number | null} [params.latencyMs=null]
 * @param {boolean} [params.rawDecodeZero=false]
 * @param {boolean} [params.isClaude=false]
 * @param {{ hasText?: boolean, hasThinkingSummary?: boolean, hasToolCall?: boolean } | null} [params.payloadFlags=null]
 */
export function evaluateStepSpeed({
  visibleOutput = 0,
  thinking = 0,
  ttftMs = null,
  decodeMs = null,
  latencyMs = null,
  rawDecodeZero = false,
  isClaude = false,
  payloadFlags = null,
} = {}) {
  const vis = Math.max(0, Number(visibleOutput) || 0);
  const think = Math.max(0, Number(thinking) || 0);
  const gen_tokens = vis + think;

  let ttft_ms =
    typeof ttftMs === 'number' && Number.isFinite(ttftMs) && ttftMs >= 0 ? ttftMs : null;
  let decode_ms =
    typeof decodeMs === 'number' && Number.isFinite(decodeMs) && decodeMs >= 0 ? decodeMs : null;
  let latency_ms =
    typeof latencyMs === 'number' && Number.isFinite(latencyMs) && latencyMs >= 0
      ? latencyMs
      : null;

  const hadRawTiming = ttft_ms !== null || decode_ms !== null || latency_ms !== null;
  if (latency_ms === null && ttft_ms !== null && decode_ms !== null) {
    latency_ms = ttft_ms + decode_ms;
  }

  if (
    latency_ms === null ||
    latency_ms < SPEED_CONSTANTS.MIN_PLAUSIBLE_LATENCY_MS ||
    latency_ms > SPEED_CONSTANTS.MAX_PLAUSIBLE_LATENCY_MS
  ) {
    const outOfBounds = latency_ms !== null || hadRawTiming;
    return {
      ttft_ms: null,
      decode_ms: null,
      latency_ms: null,
      tps_e2e: null,
      tps_decode: null,
      speed_regime_used: 'none',
      filter_reason: outOfBounds ? 'implausible_latency' : null,
      is_filtered_sample: outOfBounds,
      gen_tokens,
    };
  }

  if (ttft_ms !== null && ttft_ms > SPEED_CONSTANTS.MAX_PLAUSIBLE_LATENCY_MS) {
    ttft_ms = null;
  }
  if (decode_ms !== null && decode_ms > SPEED_CONSTANTS.MAX_PLAUSIBLE_LATENCY_MS) {
    decode_ms = null;
  }

  let filter_reason = null;
  let is_filtered_sample = false;

  const hasText = Boolean(payloadFlags?.hasText);
  const hasThinkingSummary = Boolean(payloadFlags?.hasThinkingSummary);
  const hasToolCall = Boolean(payloadFlags?.hasToolCall);

  if (!isClaude) {
    const isPureBufferedTool = hasToolCall && !hasText && !hasThinkingSummary;
    if (isPureBufferedTool || rawDecodeZero) {
      ttft_ms = null;
      decode_ms = null;
      filter_reason = 'buffered_tool_collapse';
      is_filtered_sample = true;
    } else if (
      (hasThinkingSummary || think > 0) &&
      decode_ms !== null &&
      decode_ms < SPEED_CONSTANTS.AGY_THINKING_MIN_DECODE_MS
    ) {
      decode_ms = null;
      filter_reason = 'short_thinking_buffer';
      is_filtered_sample = true;
    } else if (hasText && !hasThinkingSummary && think > 0 && think * 2 >= vis) {
      decode_ms = null;
      filter_reason = 'short_thinking_buffer';
      is_filtered_sample = true;
    }
  } else if (rawDecodeZero) {
    ttft_ms = null;
    decode_ms = null;
  }

  let tps_e2e = null;
  if (
    gen_tokens >= SPEED_CONSTANTS.EXACT_SPEED_MIN_GEN_TOKENS &&
    latency_ms >= SPEED_CONSTANTS.EXACT_SPEED_MIN_DECODE_MS
  ) {
    const rawE2e = (gen_tokens * 1000) / latency_ms;
    if (rawE2e > SPEED_CONSTANTS.SPEED_MAX_TPS) {
      tps_e2e = null;
      filter_reason = 'burst_artifact';
      is_filtered_sample = true;
    } else {
      tps_e2e = rawE2e;
    }
  } else {
    if (filter_reason === null) {
      filter_reason =
        gen_tokens < SPEED_CONSTANTS.EXACT_SPEED_MIN_GEN_TOKENS
          ? 'below_min_tokens'
          : 'below_min_duration';
    }
    is_filtered_sample = true;
  }

  let tps_decode = null;
  if (
    decode_ms !== null &&
    gen_tokens >= SPEED_CONSTANTS.EXACT_SPEED_MIN_GEN_TOKENS &&
    decode_ms >= SPEED_CONSTANTS.EXACT_SPEED_MIN_DECODE_MS
  ) {
    const rawDecodeTps = (gen_tokens * 1000) / decode_ms;
    if (rawDecodeTps > SPEED_CONSTANTS.SPEED_MAX_TPS) {
      tps_decode = null;
      decode_ms = null;
      filter_reason = 'burst_artifact';
      is_filtered_sample = true;
    } else if (
      latency_ms > 0 &&
      decode_ms / latency_ms < SPEED_CONSTANTS.EXACT_COLLAPSE_MIN_DECODE_RATIO &&
      rawDecodeTps > SPEED_CONSTANTS.EXACT_COLLAPSE_MAX_TPS
    ) {
      tps_decode = null;
      decode_ms = null;
      filter_reason = 'buffered_tool_collapse';
      is_filtered_sample = true;
    } else {
      tps_decode = rawDecodeTps;
    }
  } else if (
    decode_ms !== null &&
    decode_ms < SPEED_CONSTANTS.EXACT_SPEED_MIN_DECODE_MS &&
    gen_tokens >= SPEED_CONSTANTS.EXACT_SPEED_MIN_GEN_TOKENS
  ) {
    if (filter_reason === null) {
      filter_reason = 'below_min_duration';
    }
    is_filtered_sample = true;
  }

  const speed_regime_used =
    tps_decode !== null ? 'decode' : tps_e2e !== null ? 'e2e' : 'none';

  return {
    ttft_ms,
    decode_ms,
    latency_ms,
    tps_e2e,
    tps_decode,
    speed_regime_used,
    filter_reason,
    is_filtered_sample,
    gen_tokens,
  };
}

/**
 * Nearest-rank percentile (`Math.round((n - 1) * pct)`), returning `null` if empty.
 *
 * @param {number[]} values
 * @param {number} pct
 * @returns {number | null}
 */
export function computePercentile(values, pct) {
  if (!Array.isArray(values) || values.length === 0) return null;
  const sorted = values
    .filter((v) => typeof v === 'number' && Number.isFinite(v))
    .sort((a, b) => a - b);
  if (sorted.length === 0) return null;

  const clamped = Math.min(1, Math.max(0, Number(pct) || 0));
  const idx = Math.round((sorted.length - 1) * clamped);
  return sorted[idx];
}

/**
 * Compute token-weighted TPS across steps with valid `tps_e2e` or `tps_decode`.
 *
 * @param {Array<object>} steps
 * @param {'e2e' | 'decode'} [mode='e2e']
 * @returns {number | null}
 */
export function computeWeightedTps(steps, mode = 'e2e') {
  if (!Array.isArray(steps) || steps.length === 0) return null;

  let sumGen = 0;
  let sumDur = 0;

  for (const s of steps) {
    if (!s) continue;
    const gen =
      typeof s.gen_tokens === 'number' && Number.isFinite(s.gen_tokens)
        ? s.gen_tokens
        : (Number(s.visible_output ?? s.visibleOutput ?? 0) || 0) +
          (Number(s.thinking ?? 0) || 0);
    if (gen <= 0) continue;

    if (mode === 'decode') {
      if (
        typeof s.tps_decode === 'number' &&
        Number.isFinite(s.tps_decode) &&
        typeof s.decode_ms === 'number' &&
        s.decode_ms > 0
      ) {
        sumGen += gen;
        sumDur += s.decode_ms;
      }
    } else if (
      typeof s.tps_e2e === 'number' &&
      Number.isFinite(s.tps_e2e) &&
      typeof s.latency_ms === 'number' &&
      s.latency_ms > 0
    ) {
      sumGen += gen;
      sumDur += s.latency_ms;
    }
  }

  if (sumGen <= 0 || sumDur <= 0) return null;
  return (sumGen * 1000) / sumDur;
}

/**
 * Compute recent 15-minute weighted speed, falling back to the latest <= 20 valid samples
 * when the 15-minute window has zero valid samples.
 *
 * @param {Array<object>} steps
 * @param {number} [nowMs=Date.now()]
 */
export function computeRecentSpeed(steps, nowMs = Date.now()) {
  if (!Array.isArray(steps) || steps.length === 0) {
    return {
      recent_15m_tps_e2e: null,
      recent_15m_tps_decode: null,
      recent_15m_samples: 0,
      recent_fallback_used: false,
    };
  }

  const valid = steps.filter(
    (s) =>
      s &&
      ((typeof s.tps_e2e === 'number' && Number.isFinite(s.tps_e2e)) ||
        (typeof s.tps_decode === 'number' && Number.isFinite(s.tps_decode))),
  );

  if (valid.length === 0) {
    return {
      recent_15m_tps_e2e: null,
      recent_15m_tps_decode: null,
      recent_15m_samples: 0,
      recent_fallback_used: false,
    };
  }

  const cutoff = nowMs - SPEED_CONSTANTS.RECENT_SPEED_WINDOW_MS;
  const inWindow = valid.filter(
    (s) => typeof s.ts_ms === 'number' && Number.isFinite(s.ts_ms) && s.ts_ms >= cutoff && s.ts_ms <= nowMs,
  );

  if (inWindow.length > 0) {
    return {
      recent_15m_tps_e2e: computeWeightedTps(inWindow, 'e2e'),
      recent_15m_tps_decode: computeWeightedTps(inWindow, 'decode'),
      recent_15m_samples: inWindow.length,
      recent_fallback_used: false,
    };
  }

  const fallback = [...valid]
    .sort((a, b) => (Number(b.ts_ms) || 0) - (Number(a.ts_ms) || 0))
    .slice(0, SPEED_CONSTANTS.RECENT_SPEED_FALLBACK_SAMPLES);

  return {
    recent_15m_tps_e2e: computeWeightedTps(fallback, 'e2e'),
    recent_15m_tps_decode: computeWeightedTps(fallback, 'decode'),
    recent_15m_samples: fallback.length,
    recent_fallback_used: true,
  };
}

/**
 * Build hour x model congestion radar buckets with `normal` / `elevated` / `congested` classification.
 *
 * @param {Array<object>} steps
 * @returns {Array<{ hour: number, model_id: string, ttft_p50_ms: number | null, tps_e2e: number | null, samples: number, level: 'normal' | 'elevated' | 'congested' }>}
 */
export function buildCongestionRadar(steps) {
  if (!Array.isArray(steps) || steps.length === 0) return [];

  const modelStats = new Map();
  const buckets = new Map();

  for (const s of steps) {
    if (!s || typeof s.ts_ms !== 'number' || !Number.isFinite(s.ts_ms) || s.ts_ms <= 0) {
      continue;
    }
    const hasTtft = typeof s.ttft_ms === 'number' && Number.isFinite(s.ttft_ms);
    const hasTps = typeof s.tps_e2e === 'number' && Number.isFinite(s.tps_e2e);
    if (!hasTtft && !hasTps) continue;

    const modelId = String(s.model_id || 'antigravity');
    const hour = new Date(s.ts_ms).getHours();

    if (!modelStats.has(modelId)) {
      modelStats.set(modelId, { ttfts: [], steps: [] });
    }
    const ms = modelStats.get(modelId);
    if (hasTtft) ms.ttfts.push(s.ttft_ms);
    ms.steps.push(s);

    const key = `${modelId}\u0000${hour}`;
    if (!buckets.has(key)) {
      buckets.set(key, { hour, model_id: modelId, ttfts: [], steps: [] });
    }
    const b = buckets.get(key);
    if (hasTtft) b.ttfts.push(s.ttft_ms);
    b.steps.push(s);
  }

  const baselines = new Map();
  for (const [modelId, data] of modelStats.entries()) {
    baselines.set(modelId, {
      ttftP50: computePercentile(data.ttfts, 0.5),
      tpsE2e: computeWeightedTps(data.steps, 'e2e'),
    });
  }

  const result = [];
  for (const b of buckets.values()) {
    const ttft_p50_ms = computePercentile(b.ttfts, 0.5);
    const tps_e2e = computeWeightedTps(b.steps, 'e2e');
    const base = baselines.get(b.model_id);

    const ttftRatio =
      ttft_p50_ms !== null && base?.ttftP50 != null && base.ttftP50 > 0
        ? ttft_p50_ms / base.ttftP50
        : 1.0;
    const tpsRatio =
      tps_e2e !== null && base?.tpsE2e != null && base.tpsE2e > 0
        ? tps_e2e / base.tpsE2e
        : 1.0;

    let level = 'normal';
    if (
      (ttft_p50_ms !== null && ttft_p50_ms >= 8_000) ||
      (ttft_p50_ms !== null && ttft_p50_ms >= 4_000 && ttftRatio >= 1.8) ||
      (tps_e2e !== null && tps_e2e < 15) ||
      (tps_e2e !== null && base?.tpsE2e != null && tpsRatio <= 0.55)
    ) {
      level = 'congested';
    } else if (
      (ttft_p50_ms !== null && ttft_p50_ms >= 3_500) ||
      (ttft_p50_ms !== null && ttft_p50_ms >= 2_000 && ttftRatio >= 1.35) ||
      (tps_e2e !== null && tps_e2e < 30) ||
      (tps_e2e !== null && base?.tpsE2e != null && tpsRatio <= 0.78)
    ) {
      level = 'elevated';
    }

    result.push({
      hour: b.hour,
      model_id: b.model_id,
      ttft_p50_ms,
      tps_e2e,
      samples: b.steps.length,
      level,
    });
  }

  result.sort((a, b) => {
    if (a.model_id !== b.model_id) return a.model_id.localeCompare(b.model_id);
    return a.hour - b.hour;
  });

  return result;
}
