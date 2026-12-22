/**
 * Antigravity model ID normalization, display formatting, context window limits,
 * and offline static USD/1M pricing catalog.
 *
 * Adapted from VibeBar v0.1.18 (MIT License, Copyright (c) 2026 VibeBar Contributors)
 * and antigravity-context-intelligence v1.5.4 (MIT License, Copyright (c) 2026 souhhcong).
 */

const ORCHESTRATOR_MODEL_MAP = Object.freeze({
  'gemini-pro-orchestrator': 'gemini-4-carbon',
  'gemini-pro-orchestrator-argon': 'gemini-4-argon',
  'gemini-pro-orchestrator-g1-pro': 'gemini-4-argon',
  'gemini-pro-orchestrator-neon': 'gemini-4-neon',
  'gemini-flash-worker-agy': 'gemini-4-hydrogen',
  'orchestrator-neon': 'gemini-4-neon',
  'orchestrator-carbon': 'gemini-4-carbon',
  'orchestrator-argon': 'gemini-4-argon',
});

const EFFORT_ENUM_TOKEN = 'extra[-_\\s]+high|xhigh|high|medium|low|xlow|minimal|max';
const PAREN_EFFORT_SUFFIX_RE = new RegExp(`\\s*\\((${EFFORT_ENUM_TOKEN})\\)\\s*$`, 'i');
const SEP_EFFORT_SUFFIX_RE = new RegExp(`[-_\\s]+(${EFFORT_ENUM_TOKEN})\\s*$`, 'i');
const NORMALIZED_EFFORT_RE = /-(?:extra-high|xhigh|high|medium|low|xlow|minimal|max)$/i;
const GEMINI_4_ALIAS_RE = /^gemini-(?:4-)?(neon|carbon|helium|hydrogen|argon)(?:-[a-z])?$/i;
const WORKER_ROLE_RE = /(?:^|[-_\s/])worker(?:[-_\s/]|$)/i;
const CLAUDE_MODEL_RE = /claude|(?:^|[-_])(?:opus|sonnet|haiku|fable|mythos)(?:[-_]|$)/i;
const PLACEHOLDER_RE = /^model_placeholder_/i;
const GEMINI_4_FAMILY_RE = /gemini[-_ ]?4(?:\b|[-_\s(])|(?:^|[-_\s(])(?:neon|carbon|helium|hydrogen|argon)(?:[-_\s)]|$)/i;
const CONTEXT_TIERS = Object.freeze([
  128_000,
  200_000,
  256_000,
  400_000,
  512_000,
  1_000_000,
  2_000_000,
]);

/**
 * Canonicalize a matched effort token into lowercase enum form.
 * @param {string} raw
 * @returns {string}
 */
function canonicalizeEffort(raw) {
  const clean = String(raw ?? '').trim().toLowerCase().replace(/[\s_]+/g, '-');
  if (clean === 'extra-high') return 'xhigh';
  if (
    clean === 'xhigh' ||
    clean === 'high' ||
    clean === 'medium' ||
    clean === 'low' ||
    clean === 'xlow' ||
    clean === 'minimal' ||
    clean === 'max'
  ) {
    return clean;
  }
  return '';
}

/**
 * Strip leading `models/` prefix while preserving `model_placeholder_*` body.
 * @param {string} id
 * @returns {string}
 */
function stripModelsPrefix(id) {
  if (!id) return '';
  return String(id).replace(/^models\//i, '');
}

/**
 * Repeatedly strip trailing parenthesized and separator effort suffixes.
 * @param {string} input
 * @returns {string}
 */
function stripTrailingEffortSuffixes(input) {
  let cur = String(input ?? '').trim();
  while (cur) {
    const next = cur
      .replace(PAREN_EFFORT_SUFFIX_RE, '')
      .replace(SEP_EFFORT_SUFFIX_RE, '')
      .trim();
    if (next === cur) break;
    cur = next;
  }
  return cur;
}

/**
 * Produce a lowercase hyphenated slug before orchestrator/family alias mapping.
 * @param {string} raw
 * @returns {string}
 */
function toBaseSlug(raw) {
  let s = stripTrailingEffortSuffixes(stripModelsPrefix(raw)).toLowerCase().replace(/[\s_]+/g, '-');
  while (/(\d)\.(\d)/.test(s)) {
    s = s.replace(/(\d)\.(\d)/g, '$1-$2');
  }
  return s.replace(/[^a-z0-9-]+/g, '-').replace(/-+/g, '-').replace(/^-+|-+$/g, '');
}

/**
 * Resolve Antigravity model ID from `baseModel` (f1.f19) and `tieredModel` (f1.f21).
 *
 * @param {string} [baseModel='']
 * @param {string} [tieredModel='']
 * @returns {string}
 */
export function resolveAntigravityModelId(baseModel = '', tieredModel = '') {
  const base = String(baseModel ?? '').trim();
  const tiered = String(tieredModel ?? '').trim();

  const baseLower = stripModelsPrefix(base).trim().toLowerCase();
  const baseSlug = toBaseSlug(base);
  const orchestratorModel =
    ORCHESTRATOR_MODEL_MAP[baseLower] || ORCHESTRATOR_MODEL_MAP[baseSlug] || '';

  let filteredTiered = tiered;
  if (orchestratorModel && filteredTiered) {
    const tieredLower = stripModelsPrefix(filteredTiered).trim().toLowerCase();
    if (
      tieredLower.includes('orchestrator') ||
      tieredLower === 'gemini-flash' ||
      tieredLower === 'gemini-flash-worker-agy'
    ) {
      filteredTiered = '';
    }
  }

  for (const candidate of [filteredTiered, orchestratorModel, base]) {
    const trimmed = String(candidate ?? '').trim();
    if (trimmed && trimmed.toLowerCase() !== 'unknown') {
      return normalizeModelKey(trimmed);
    }
  }

  return '';
}

/**
 * Detect orchestrator planner/executor role from raw baseModel, tieredModel, and KV metadata.
 *
 * @param {string} [baseModel='']
 * @param {string} [tieredModel='']
 * @param {Record<string, any> | null} [kv=null]
 * @returns {'planner' | 'executor' | ''}
 */
export function detectOrchestratorRole(baseModel = '', tieredModel = '', kv = null) {
  const base = String(baseModel ?? '').trim().toLowerCase();
  const tiered = String(tieredModel ?? '').trim().toLowerCase();

  if (
    base.includes('gemini-flash-worker-agy') ||
    tiered.includes('gemini-flash-worker-agy') ||
    WORKER_ROLE_RE.test(base) ||
    WORKER_ROLE_RE.test(tiered)
  ) {
    return 'executor';
  }

  if (base.includes('orchestrator') || tiered.includes('orchestrator')) {
    return 'planner';
  }

  if (kv && typeof kv === 'object') {
    const rawRole = String(kv.orchestrator_role ?? kv.agent_role ?? kv.role ?? '')
      .trim()
      .toLowerCase();
    if (rawRole === 'planner' || rawRole === 'orchestrator') return 'planner';
    if (rawRole === 'executor' || rawRole === 'worker') return 'executor';
  }

  return '';
}

/**
 * Normalize model ID to canonical lowercase key with prefixes, effort suffixes,
 * tiered suffixes, orchestrator aliases, and Gemini 4 variant suffixes unified.
 *
 * @param {string} [rawModel='']
 * @returns {string}
 */
export function normalizeModelKey(rawModel = '') {
  const trimmed = String(rawModel ?? '').trim();
  if (!trimmed) return '';
  const stripped = stripModelsPrefix(trimmed).trim();
  if (!stripped) return '';
  if (PLACEHOLDER_RE.test(stripped)) return stripped.toLowerCase();

  let s = toBaseSlug(stripped);
  if (!s) return '';

  if (ORCHESTRATOR_MODEL_MAP[s]) {
    s = ORCHESTRATOR_MODEL_MAP[s];
  }

  s = s.replace(/-tiered(?:-[a-z0-9]+)*$/i, '');
  while (NORMALIZED_EFFORT_RE.test(s)) {
    s = s.replace(NORMALIZED_EFFORT_RE, '');
  }
  s = s.replace(/-+/g, '-').replace(/^-+|-+$/g, '');

  if (ORCHESTRATOR_MODEL_MAP[s]) {
    s = ORCHESTRATOR_MODEL_MAP[s];
  }

  const g4Match = s.match(GEMINI_4_ALIAS_RE);
  if (g4Match) {
    s = `gemini-4-${g4Match[1].toLowerCase()}`;
  }

  return s;
}

/**
 * Extract trailing effort suffix (xhigh/high/medium/low/xlow/minimal/max) in lowercase.
 * Supports parenthesized suffixes like `(XHigh)` / `(Extra High)` and `-`/`_`/space suffixes.
 *
 * @param {string} [rawModel='']
 * @returns {string}
 */
export function extractModelEffort(rawModel = '') {
  const trimmed = String(rawModel ?? '').trim();
  if (!trimmed) return '';
  const parenMatch = trimmed.match(PAREN_EFFORT_SUFFIX_RE);
  if (parenMatch) return canonicalizeEffort(parenMatch[1]);
  const sepMatch = trimmed.match(SEP_EFFORT_SUFFIX_RE);
  if (sepMatch) return canonicalizeEffort(sepMatch[1]);
  return '';
}

/**
 * Format a single display token with proper casing/acronyms.
 * @param {string} tok
 * @returns {string}
 */
function formatDisplayToken(tok) {
  if (!tok) return '';
  const lower = tok.toLowerCase();
  if (lower === 'gpt') return 'GPT';
  if (lower === 'ai') return 'AI';
  if (lower === 'oss') return 'OSS';
  if (lower === 'llm') return 'LLM';
  if (lower === '1m' || lower === '2m') return lower.toUpperCase();
  if (/^o\d/.test(lower)) return lower;
  if (/^\d/.test(lower)) return lower;
  return lower.charAt(0).toUpperCase() + lower.slice(1);
}

/**
 * Format a raw model ID into a human-readable display name.
 * Examples:
 *  - `gemini-4-carbon-high` -> `Gemini 4 Carbon`
 *  - `claude-sonnet-4-5` -> `Claude Sonnet 4.5`
 *  - `gpt-4o` -> `GPT 4o`
 *  - `antigravity` -> `Antigravity`
 *
 * @param {string} [rawModel='']
 * @returns {string}
 */
export function formatModelName(rawModel = '') {
  const raw = String(rawModel ?? '').trim();
  if (!raw) return '';
  if (raw.toLowerCase() === 'unknown') return 'Unknown';
  const rawStripped = stripModelsPrefix(raw).trim();
  if (PLACEHOLDER_RE.test(rawStripped)) return rawStripped;

  const resolved = resolveAntigravityModelId(raw, '');
  const clean = normalizeModelKey(resolved || raw);
  if (!clean) return '';
  if (PLACEHOLDER_RE.test(clean)) return resolved || rawStripped;

  const noDate = clean.replace(/-20\d{6}$/, '');
  const rawParts = noDate.split(/[\s\-_]+/).filter(Boolean);
  if (rawParts.length === 0) return '';

  // Join adjacent short numeric segments as dotted version numbers (e.g., 4 + 5 -> 4.5).
  const merged = [];
  for (let i = 0; i < rawParts.length; i++) {
    const part = rawParts[i];
    if (
      /^\d{1,2}$/.test(part) &&
      merged.length > 0 &&
      /^\d{1,2}(?:\.\d{1,2})*$/.test(merged[merged.length - 1])
    ) {
      merged[merged.length - 1] = `${merged[merged.length - 1]}.${part}`;
    } else {
      merged.push(part);
    }
  }

  return merged.map(formatDisplayToken).join(' ');
}

/**
 * Format a compact header display name combining planner & executor models.
 *
 * @param {string} [plannerModel='']
 * @param {string} [executorModel='']
 * @param {string} [fallbackModel='']
 * @returns {string}
 */
export function formatHeaderModelName(plannerModel = '', executorModel = '', fallbackModel = '') {
  const planner = formatModelName(plannerModel);
  const executor = formatModelName(executorModel);
  const fallback = formatModelName(fallbackModel);

  if (planner && executor && planner !== executor) {
    return `${planner} / ${executor}`;
  }
  return planner || executor || fallback || 'Antigravity';
}

/**
 * Determine whether a step/model belongs to the Claude family.
 *
 * @param {string} [rawModel='']
 * @param {string} [kvUsedClaude='']
 * @returns {boolean}
 */
export function isClaudeModel(rawModel = '', kvUsedClaude = '') {
  const flag = String(kvUsedClaude ?? '').trim().toLowerCase();
  if (flag === 'true' || flag === '1') return true;
  return CLAUDE_MODEL_RE.test(String(rawModel ?? ''));
}

const GEMINI_BUCKET_RE = /gemini|neon|carbon|helium|hydrogen|argon|flash/i;

/**
 * Classify a model ID into `"gemini"` or `"3p"` quota pool (aligned with Rust `classify_quota_bucket`).
 *
 * @param {string} [modelId='']
 * @returns {'gemini' | '3p'}
 */
export function classifyQuotaBucket(modelId = '') {
  const normalized = normalizeModelKey(modelId) || String(modelId ?? '').trim().toLowerCase();
  return GEMINI_BUCKET_RE.test(normalized) ? 'gemini' : '3p';
}

/**
 * Parse a context override specification such as `256k`, `0.5m`, `50%`, or `512000`.
 * @param {string} envOverride
 * @param {number} modelWindowLimit
 * @returns {number | null}
 */
function parseLimitOverride(envOverride, modelWindowLimit) {
  const raw = String(envOverride ?? '').trim().toLowerCase();
  if (!raw) return null;

  const pctMatch = raw.match(/^(\d+(?:\.\d+)?)%$/);
  if (pctMatch) {
    const pct = Number(pctMatch[1]);
    if (Number.isFinite(pct) && pct > 0) {
      return Math.round(modelWindowLimit * (pct / 100));
    }
    return null;
  }

  const kMatch = raw.match(/^(\d+(?:\.\d+)?)k$/);
  if (kMatch) {
    const val = Number(kMatch[1]);
    if (Number.isFinite(val) && val > 0) {
      return Math.round(val * 1_000);
    }
    return null;
  }

  const mMatch = raw.match(/^(\d+(?:\.\d+)?)m$/);
  if (mMatch) {
    const val = Number(mMatch[1]);
    if (Number.isFinite(val) && val > 0) {
      return Math.round(val * 1_000_000);
    }
    return null;
  }

  const numMatch = raw.match(/^(\d+(?:\.\d+)?)$/);
  if (numMatch) {
    const val = Number(numMatch[1]);
    if (Number.isFinite(val) && val > 0) {
      return Math.round(val);
    }
  }

  return null;
}

/**
 * Infer effective, auto-compact, and physical window limits for a model.
 *
 * @param {string} [rawModel='']
 * @param {number} [peakContext=0]
 * @param {string} [envOverride='']
 * @returns {{ effective_limit: number, auto_compact_limit: number, model_window_limit: number, limit_source: 'default' | 'override' }}
 */
export function inferModelLimits(rawModel = '', peakContext = 0, envOverride = '') {
  const resolved = resolveAntigravityModelId(rawModel, '');
  const key = normalizeModelKey(resolved || rawModel);

  let model_window_limit = 200_000;
  if (/gemini[-_ ]?1[.-]5[-_ ]?pro/i.test(key)) {
    model_window_limit = 2_000_000;
  } else if (
    /gemini[-_ ]?(?:1[.-]5|2[.-]5|2|3|4)(?:\b|[-_\s(])/i.test(key) ||
    /(?:^|[-_\s(])(?:neon|carbon|helium|hydrogen|argon)(?:[-_\s)]|$)/i.test(key)
  ) {
    model_window_limit = 1_000_000;
  } else if (isClaudeModel(key)) {
    model_window_limit = /-1m\b/i.test(key) ? 1_000_000 : 200_000;
  } else if (/gpt[-_ ]?4[.-]1/i.test(key)) {
    model_window_limit = 1_000_000;
  } else if (/gpt[-_ ]?5(?:\b|[-_])/i.test(key)) {
    model_window_limit = 400_000;
  } else if (/(?:^|[-_])(?:o1|o3|o4)(?:[-_]|$)/i.test(key)) {
    model_window_limit = 200_000;
  } else if (/gpt[-_ ]?4o/i.test(key)) {
    model_window_limit = 128_000;
  }

  let auto_compact_limit = GEMINI_4_FAMILY_RE.test(key) ? 512_000 : model_window_limit;
  let limit_source = 'default';

  const parsedOverride = parseLimitOverride(envOverride, model_window_limit);
  if (parsedOverride !== null && parsedOverride > 0) {
    auto_compact_limit = parsedOverride;
    limit_source = 'override';
  }

  const peak = Number.isFinite(peakContext) && peakContext > 0 ? peakContext : 0;
  let effective_limit = model_window_limit;

  if (auto_compact_limit > 0 && peak <= auto_compact_limit * 1.1) {
    effective_limit = auto_compact_limit;
  } else if (peak <= model_window_limit) {
    effective_limit = model_window_limit;
  } else {
    const matchedTier = CONTEXT_TIERS.find((tier) => tier >= peak);
    effective_limit = matchedTier ?? Math.ceil(peak);
  }

  return {
    effective_limit,
    auto_compact_limit,
    model_window_limit,
    limit_source,
  };
}

/**
 * 21-entry offline static USD per 1M tokens pricing catalog.
 */
export const DEFAULT_MODEL_PRICING = Object.freeze([
  Object.freeze({
    id: 'claude-fable-mythos-5-2',
    pattern: /claude-(?:fable|mythos)-5[.-]2/i,
    input_per_m: 8,
    cache_write_per_m: 8,
    cache_read_per_m: 0.2,
    output_per_m: 40,
  }),
  Object.freeze({
    id: 'claude-fable-mythos-5',
    pattern: /claude-(?:fable|mythos)-5(?:[.-]1)?$/i,
    input_per_m: 10,
    cache_write_per_m: 10,
    cache_read_per_m: 1,
    output_per_m: 50,
  }),
  Object.freeze({
    id: 'claude-opus-5-5',
    pattern: /claude-opus-5[.-]5/i,
    input_per_m: 4,
    cache_write_per_m: 4,
    cache_read_per_m: 0.2,
    output_per_m: 20,
  }),
  Object.freeze({
    id: 'claude-opus-5-4x',
    pattern: /claude-opus-(?:5|4[.-]8|4[.-]7|4[.-]6)$/i,
    input_per_m: 5,
    cache_write_per_m: 5,
    cache_read_per_m: 0.5,
    output_per_m: 25,
  }),
  Object.freeze({
    id: 'claude-sonnet-5-5',
    pattern: /claude-sonnet-5[.-]5/i,
    input_per_m: 2,
    cache_write_per_m: 2,
    cache_read_per_m: 0.1,
    output_per_m: 10,
  }),
  Object.freeze({
    id: 'claude-sonnet-5',
    pattern: /claude-sonnet-5$/i,
    input_per_m: 2,
    cache_write_per_m: 2,
    cache_read_per_m: 0.2,
    output_per_m: 10,
  }),
  Object.freeze({
    id: 'claude-sonnet-4',
    pattern: /claude-sonnet-4/i,
    input_per_m: 3,
    cache_write_per_m: 3,
    cache_read_per_m: 0.3,
    output_per_m: 15,
  }),
  Object.freeze({
    id: 'claude-haiku-5-5',
    pattern: /claude-haiku-5[.-]5/i,
    input_per_m: 0.1,
    cache_write_per_m: 0.1,
    cache_read_per_m: 0.01,
    output_per_m: 0.5,
  }),
  Object.freeze({
    id: 'claude-haiku-4',
    pattern: /claude-haiku-4/i,
    input_per_m: 1,
    cache_write_per_m: 1,
    cache_read_per_m: 0.1,
    output_per_m: 5,
  }),
  Object.freeze({
    id: 'opus',
    pattern: /opus/i,
    input_per_m: 5,
    cache_write_per_m: 5,
    cache_read_per_m: 0.5,
    output_per_m: 25,
  }),
  Object.freeze({
    id: 'sonnet',
    pattern: /sonnet/i,
    input_per_m: 3,
    cache_write_per_m: 3,
    cache_read_per_m: 0.3,
    output_per_m: 15,
  }),
  Object.freeze({
    id: 'claude',
    pattern: /claude/i,
    input_per_m: 3,
    cache_write_per_m: 3,
    cache_read_per_m: 0.3,
    output_per_m: 15,
  }),
  Object.freeze({
    id: 'carbon',
    pattern: /carbon/i,
    input_per_m: 5,
    cache_write_per_m: 5,
    cache_read_per_m: 0.5,
    output_per_m: 25,
  }),
  Object.freeze({
    id: 'neon',
    pattern: /neon/i,
    input_per_m: 4,
    cache_write_per_m: 4,
    cache_read_per_m: 0.4,
    output_per_m: 20,
  }),
  Object.freeze({
    id: 'helium',
    pattern: /helium/i,
    input_per_m: 1.25,
    cache_write_per_m: 1.25,
    cache_read_per_m: 0.125,
    output_per_m: 10,
  }),
  Object.freeze({
    id: 'hydrogen',
    pattern: /hydrogen/i,
    input_per_m: 1.25,
    cache_write_per_m: 1.25,
    cache_read_per_m: 0.125,
    output_per_m: 10,
  }),
  Object.freeze({
    id: 'argon',
    pattern: /argon/i,
    input_per_m: 2,
    cache_write_per_m: 2,
    cache_read_per_m: 0.2,
    output_per_m: 12,
  }),
  Object.freeze({
    id: 'flash',
    pattern: /flash/i,
    input_per_m: 0.3,
    cache_write_per_m: 0.3,
    cache_read_per_m: 0.03,
    output_per_m: 2.5,
  }),
  Object.freeze({
    id: 'gemini',
    pattern: /gemini/i,
    input_per_m: 1.25,
    cache_write_per_m: 1.25,
    cache_read_per_m: 0.125,
    output_per_m: 10,
  }),
  Object.freeze({
    id: 'gpt',
    pattern: /gpt/i,
    input_per_m: 2,
    cache_write_per_m: 2,
    cache_read_per_m: 0.2,
    output_per_m: 10,
  }),
  Object.freeze({
    id: 'default',
    pattern: /.*/,
    input_per_m: 2,
    cache_write_per_m: 2,
    cache_read_per_m: 0.2,
    output_per_m: 10,
  }),
]);

/**
 * Sanitize a non-negative price value.
 * @param {unknown} v
 * @returns {number}
 */
function safePrice(v) {
  const n = Number(v);
  return Number.isFinite(n) && n >= 0 ? n : 0;
}

/**
 * Resolve offline USD/1M pricing for a model, preferring longest-matching user override.
 *
 * @param {string} [rawModel='']
 * @param {Array<{ model_pattern: string, input_per_m: number, cache_write_per_m: number, cache_read_per_m: number, output_per_m: number }>} [overrides=[]]
 * @returns {{ input_per_m: number, cache_write_per_m: number, cache_read_per_m: number, output_per_m: number, source: 'override' | 'default' }}
 */
export function resolveModelPricing(rawModel = '', overrides = []) {
  const resolved = resolveAntigravityModelId(rawModel, '');
  const key = normalizeModelKey(resolved || rawModel);
  const rawLower = String(rawModel ?? '').trim().toLowerCase();

  if (Array.isArray(overrides) && overrides.length > 0) {
    const normalizedOverrides = overrides
      .filter((o) => o && typeof o.model_pattern === 'string' && o.model_pattern.trim().length > 0)
      .map((o) => ({
        pattern: o.model_pattern.trim().toLowerCase(),
        override: o,
      }))
      .sort((a, b) => b.pattern.length - a.pattern.length);

    for (const { pattern, override } of normalizedOverrides) {
      if (
        key === pattern ||
        rawLower === pattern ||
        key.includes(pattern) ||
        rawLower.includes(pattern)
      ) {
        return {
          input_per_m: safePrice(override.input_per_m),
          cache_write_per_m: safePrice(override.cache_write_per_m),
          cache_read_per_m: safePrice(override.cache_read_per_m),
          output_per_m: safePrice(override.output_per_m),
          source: 'override',
        };
      }
    }
  }

  const matchKey = key.replace(/(?:-thinking|-20\d{6})+$/g, '');
  for (const entry of DEFAULT_MODEL_PRICING) {
    if (entry.pattern.test(matchKey)) {
      return {
        input_per_m: entry.input_per_m,
        cache_write_per_m: entry.cache_write_per_m,
        cache_read_per_m: entry.cache_read_per_m,
        output_per_m: entry.output_per_m,
        source: 'default',
      };
    }
  }

  const fallback = DEFAULT_MODEL_PRICING[DEFAULT_MODEL_PRICING.length - 1];
  return {
    input_per_m: fallback.input_per_m,
    cache_write_per_m: fallback.cache_write_per_m,
    cache_read_per_m: fallback.cache_read_per_m,
    output_per_m: fallback.output_per_m,
    source: 'default',
  };
}

/**
 * Estimate reference USD cost and cache savings for a single step.
 *
 * @param {{ freshInput?: number, fresh_input?: number, cacheWrite?: number, cache_write?: number, cacheRead?: number, cache_read?: number, visibleOutput?: number, visible_output?: number, thinking?: number, billedOutput?: number, billed_output?: number }} tokens
 * @param {{ input_per_m: number, cache_write_per_m: number, cache_read_per_m: number, output_per_m: number }} pricing
 * @returns {{ cost_usd_est: number, cache_saved_usd_est: number }}
 */
export function estimateStepCostUsd(tokens, pricing) {
  const p = pricing || DEFAULT_MODEL_PRICING[DEFAULT_MODEL_PRICING.length - 1];
  const freshIn = Math.max(0, Number(tokens?.freshInput ?? tokens?.fresh_input ?? 0) || 0);
  const cacheWrite = Math.max(0, Number(tokens?.cacheWrite ?? tokens?.cache_write ?? 0) || 0);
  const cacheRead = Math.max(0, Number(tokens?.cacheRead ?? tokens?.cache_read ?? 0) || 0);
  const visibleOut = Math.max(0, Number(tokens?.visibleOutput ?? tokens?.visible_output ?? 0) || 0);
  const thinking = Math.max(0, Number(tokens?.thinking ?? 0) || 0);
  const rawBilled = Math.max(0, Number(tokens?.billedOutput ?? tokens?.billed_output ?? 0) || 0);
  const billedOut = rawBilled > 0 ? rawBilled : visibleOut + thinking;

  const cost_usd_est =
    (freshIn * safePrice(p.input_per_m) +
      cacheWrite * safePrice(p.cache_write_per_m) +
      cacheRead * safePrice(p.cache_read_per_m) +
      billedOut * safePrice(p.output_per_m)) /
    1_000_000;

  const savedRate = Math.max(0, safePrice(p.input_per_m) - safePrice(p.cache_read_per_m));
  const cache_saved_usd_est = (cacheRead * savedRate) / 1_000_000;

  return { cost_usd_est, cache_saved_usd_est };
}
