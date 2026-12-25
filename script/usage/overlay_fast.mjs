// Cohesive B10 fast-path helpers for persistent SQLite handle reuse,
// WAL-aware dirty-check short-circuiting, cached TTL profiles, and
// SQL-aggregated ledger/overlay refreshes.
//
// Zero external npm dependencies; zero network requests.

import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

import {
  ACCOUNT_STATS_FILENAME,
  INDEX_FILENAME,
  OVERLAY_SNAPSHOT_FILENAME,
  atomicWriteJson,
  computePricingSig,
  openUsageIndex,
} from './store.mjs';
import {
  computeTtlRemainingSec,
  estimateTtlProfile,
} from './cache.mjs';
import {
  classifyQuotaBucket,
  normalizeModelKey,
} from './models.mjs';

const IDLE_CLOSE_MS = 60_000;
const DEFAULT_TTL_MS = 300_000;
const MS_PER_MIN = 60_000;

const storePool = new Map();
const overlayCacheByDir = new Map();
const ttlProfileCacheByDir = new Map();

function normalizeStateKey(stateDir) {
  if (!stateDir || typeof stateDir !== 'string') return '';
  return path.resolve(stateDir).toLowerCase();
}

function statSig(filePath) {
  if (!filePath || typeof filePath !== 'string') return '0:0';
  try {
    const st = fs.statSync(filePath);
    if (!st.isFile()) return '0:0';
    return `${st.mtimeMs}:${st.size}`;
  } catch {
    return '0:0';
  }
}

function indexIdentity(indexPath) {
  try {
    const st = fs.statSync(indexPath);
    if (!st.isFile()) return null;
    return `${st.dev}:${st.ino}:${st.birthtimeMs}`;
  } catch {
    return null;
  }
}

function clearPoolTimer(entry) {
  if (entry && entry.idleTimer !== null) {
    clearTimeout(entry.idleTimer);
    entry.idleTimer = null;
  }
}

function schedulePoolClose(key, entry) {
  clearPoolTimer(entry);
  entry.idleTimer = setTimeout(() => {
    const cur = storePool.get(key);
    if (cur !== entry) return;
    if (entry.inUse) return;
    storePool.delete(key);
    try { entry.store.close(); } catch { /* ignore */ }
  }, IDLE_CLOSE_MS);
  if (typeof entry.idleTimer.unref === 'function') {
    entry.idleTimer.unref();
  }
}

export function acquireUsageStore(stateDir, { readOnly = false, keepOpen = false } = {}) {
  if (readOnly || !keepOpen) {
    return {
      store: openUsageIndex(stateDir, { readOnly }),
      pooled: false,
      key: normalizeStateKey(stateDir),
    };
  }
  const key = normalizeStateKey(stateDir);
  const indexPath = path.join(stateDir, INDEX_FILENAME);
  const existing = storePool.get(key);
  if (existing && !existing.inUse) {
    const curId = indexIdentity(indexPath);
    if (curId && existing.identity === curId) {
      clearPoolTimer(existing);
      existing.inUse = true;
      existing.lastUsedMs = Date.now();
      return { store: existing.store, pooled: true, key };
    }
    // Index file was removed or replaced externally: close stale handle cleanly.
    clearPoolTimer(existing);
    storePool.delete(key);
    try { existing.store.close(); } catch { /* ignore */ }
  }
  const store = openUsageIndex(stateDir, { readOnly: false });
  const entry = {
    store,
    indexPath,
    identity: indexIdentity(indexPath),
    inUse: true,
    lastUsedMs: Date.now(),
    idleTimer: null,
  };
  storePool.set(key, entry);
  return { store, pooled: true, key };
}

export function releaseUsageStore(handle, { keepOpen = false } = {}) {
  if (!handle || !handle.store) return;
  if (!handle.pooled) {
    try { handle.store.close(); } catch { /* ignore */ }
    return;
  }
  const entry = storePool.get(handle.key);
  if (!entry || entry.store !== handle.store) {
    try { handle.store.close(); } catch { /* ignore */ }
    return;
  }
  entry.inUse = false;
  entry.lastUsedMs = Date.now();
  entry.identity = indexIdentity(entry.indexPath);
  if (keepOpen) {
    schedulePoolClose(handle.key, entry);
  } else {
    clearPoolTimer(entry);
    storePool.delete(handle.key);
    try { entry.store.close(); } catch { /* ignore */ }
  }
}

export function closePersistentUsageStore(stateDir = null) {
  if (stateDir) {
    const key = normalizeStateKey(stateDir);
    const entry = storePool.get(key);
    if (entry) {
      clearPoolTimer(entry);
      storePool.delete(key);
      try { entry.store.close(); } catch { /* ignore */ }
    }
    return;
  }
  for (const [key, entry] of storePool.entries()) {
    clearPoolTimer(entry);
    storePool.delete(key);
    try { entry.store.close(); } catch { /* ignore */ }
  }
}

export function resetOverlayFastCache(stateDir = null) {
  if (stateDir) {
    const key = normalizeStateKey(stateDir);
    // Snapshot entries are stored per session as `${key}::${preferredSessionId || ''}`. Delete
    // every entry belonging to exactly this normalized directory, including the empty-ID entry,
    // so invalidation never depends on an index write changing the dirty signature.
    const entryPrefix = `${key}::`;
    for (const cacheKey of [...overlayCacheByDir.keys()]) {
      if (cacheKey.startsWith(entryPrefix)) {
        overlayCacheByDir.delete(cacheKey);
      }
    }
    // TTL profiles are stored under the bare normalized directory key.
    ttlProfileCacheByDir.delete(key);
    return;
  }
  overlayCacheByDir.clear();
  ttlProfileCacheByDir.clear();
}

export function getPoolDebugStats() {
  return {
    openStores: storePool.size,
    cachedOverlays: overlayCacheByDir.size,
    cachedTtlPools: ttlProfileCacheByDir.size,
  };
}

function hashObjectShort(value) {
  return crypto.createHash('sha256').update(JSON.stringify(value)).digest('hex').slice(0, 24);
}

export function getIndexFileSig(stateDir) {
  if (!stateDir || typeof stateDir !== 'string') return '0:0|0:0';
  const indexPath = path.join(stateDir, INDEX_FILENAME);
  return `${statSig(indexPath)}|${statSig(`${indexPath}-wal`)}`;
}

export function computeOverlayDirtySignature(env, files, preferredSessionId, strictSessionMatch) {
  const fileEntries = files
    .map(f => [
      f.sessionId,
      f.dbMtimeMs,
      f.dbSizeBytes,
      f.walMtimeMs || 0,
      f.walSizeBytes || 0,
      f.transcriptMtimeMs,
      f.transcriptSizeBytes,
    ])
    .sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));

  const indexPath = path.join(env.stateDir, INDEX_FILENAME);
  const ledgerPath = path.join(env.stateDir, 'usage-ledger.json');
  const summariesPath = env.summariesDbPath || '';
  const pricingSig = computePricingSig(env.config);

  const fsSig = {
    files: fileEntries,
    summaries: summariesPath ? `${statSig(summariesPath)}|${statSig(`${summariesPath}-wal`)}` : '0:0|0:0',
    ledger: statSig(ledgerPath),
    index: `${statSig(indexPath)}|${statSig(`${indexPath}-wal`)}`,
  };
  const cfgSig = {
    pricingSig,
    enabled: Boolean(env.config.enabled),
    overlay_enabled: Boolean(env.config.overlay_enabled),
    overlay_slots: env.config.overlay_slots,
    overlay_speed_mode: env.config.overlay_speed_mode,
    compact_warn_pct: env.config.compact_warn_pct,
    ttl_warn_sec: env.config.ttl_warn_sec,
    ttl_override_sec: env.config.ttl_override_sec,
    active_account_id: env.config.active_account_id || '',
    detected_account_id: env.detectedAccountId || '',
    detected_fp: env.detectedFp || '',
    accounts: (env.config.accounts || []).map(a => ({
      id: a.id,
      label: a.label,
      tier: a.tier,
      is_family_pool: Boolean(a.is_family_pool),
      share_budget_pct: a.share_budget_pct,
      auto_match_fingerprint: a.auto_match_fingerprint || '',
    })),
  };

  const fullHash = hashObjectShort({
    fsSig,
    cfgSig,
    preferredSessionId: preferredSessionId || '',
    strictSessionMatch: Boolean(strictSessionMatch),
  });
  const dataHash = hashObjectShort({
    files: fsSig.files,
    summaries: fsSig.summaries,
    ledger: fsSig.ledger,
    index: fsSig.index,
    pricingSig,
    active_account_id: cfgSig.active_account_id,
    detected_account_id: cfgSig.detected_account_id,
    detected_fp: cfgSig.detected_fp,
    accounts: cfgSig.accounts,
  });
  const indexSig = fsSig.index;
  const statsSig = hashObjectShort({
    ledger: fsSig.ledger,
    pricingSig,
    active_account_id: cfgSig.active_account_id,
    accounts: cfgSig.accounts,
  });
  return { fullHash, dataHash, indexSig, statsSig };
}

function cloneSnapshotWithUpdatedTtl(cached, nowMs) {
  const base = cached.snapshot;
  const ctx = base.popover?.context || null;
  let nextTtlSec = base.capsule?.ttl_remaining_sec ?? null;
  const compactedPending = ctx && ctx.ttl_remaining_sec === null && ctx.precision_total === 'estimated';
  if (!compactedPending && cached.lastStepTsMs > 0 && cached.effectiveTtlMs > 0) {
    try {
      const sec = computeTtlRemainingSec(cached.lastStepTsMs, cached.effectiveTtlMs, nowMs, false);
      nextTtlSec = sec === null ? null : Math.max(0, Math.round(sec));
    } catch {
      // Keep prior value on transient calculation error.
    }
  }
  return {
    ...base,
    updated_at_ms: nowMs,
    capsule: {
      ...base.capsule,
      ttl_remaining_sec: nextTtlSec,
    },
    popover: {
      ...base.popover,
      context: ctx
        ? {
            ...ctx,
            ttl_remaining_sec: nextTtlSec,
          }
        : ctx,
    },
  };
}

export function tryGetIdleOverlaySnapshot(stateDir, signature, preferredSessionId, nowMs, writeFile) {
  const key = normalizeStateKey(stateDir);
  const cacheKey = `${key}::${preferredSessionId || ''}`;
  const cached = overlayCacheByDir.get(cacheKey);
  if (!cached || cached.fullHash !== signature.fullHash) return null;
  const outPath = path.join(stateDir, OVERLAY_SNAPSHOT_FILENAME);
  if (writeFile && (cached.writtenHash !== signature.fullHash || !fs.existsSync(outPath))) {
    return null;
  }
  return cloneSnapshotWithUpdatedTtl(cached, nowMs);
}

export function storeCachedOverlaySnapshot(stateDir, preferredSessionId, signature, entry, writeFile) {
  const key = normalizeStateKey(stateDir);
  const cacheKey = `${key}::${preferredSessionId || ''}`;
  overlayCacheByDir.set(cacheKey, {
    ...entry,
    fullHash: signature.fullHash,
    dataHash: signature.dataHash,
    statsSig: signature.statsSig,
    writtenHash: writeFile ? signature.fullHash : (entry.writtenHash || ''),
  });
}

export function getPrevStatsSig(stateDir, preferredSessionId) {
  const key = normalizeStateKey(stateDir);
  const cacheKey = `${key}::${preferredSessionId || ''}`;
  return overlayCacheByDir.get(cacheKey)?.statsSig || '';
}

function getPooledTtlObservations(store, stateDir, nowMs, { invalidate = false, indexSig = '' } = {}) {
  const key = normalizeStateKey(stateDir);
  let cached = ttlProfileCacheByDir.get(key);
  if (!invalidate && cached && cached.indexSig === indexSig) {
    return cached;
  }
  const allObs = store.getAllTtlObservations({ includeExcluded: false });
  const byModel = new Map();
  for (const item of allObs) {
    const obsKey = item?.modelKey || normalizeModelKey(item?.model_id || '');
    if (!obsKey) continue;
    if (!byModel.has(obsKey)) byModel.set(obsKey, []);
    byModel.get(obsKey).push(item);
  }
  let pooledProfile = null;
  try {
    pooledProfile = estimateTtlProfile(allObs, { nowMs });
  } catch {
    pooledProfile = null;
  }
  cached = {
    indexSig,
    allObs,
    byModel,
    pooledProfile,
    profileByModel: new Map(),
    computedAtMs: nowMs,
  };
  ttlProfileCacheByDir.set(key, cached);
  return cached;
}

export function getCachedTtlProfile(store, stateDir, modelId, nowMs, { invalidate = false, indexSig = '' } = {}) {
  const cache = getPooledTtlObservations(store, stateDir, nowMs, { invalidate, indexSig });
  const modelKey = normalizeModelKey(modelId || '');
  if (!modelKey) return cache.pooledProfile;
  if (cache.profileByModel.has(modelKey)) {
    return cache.profileByModel.get(modelKey);
  }
  const modelObs = cache.byModel.get(modelKey) || [];
  let profile = cache.pooledProfile;
  if (modelObs.length >= 2) {
    try {
      profile = estimateTtlProfile(modelObs, { nowMs });
    } catch {
      profile = cache.pooledProfile;
    }
  }
  cache.profileByModel.set(modelKey, profile);
  return profile;
}

export function applyCachedTtlToContext(activeContext, lastStepTsMs, store, stateDir, nowMs, ttlOverrideSec = 0, opts = {}) {
  if (!activeContext || !activeContext.session_id || !Number.isFinite(lastStepTsMs) || lastStepTsMs <= 0) {
    return { context: activeContext, effectiveTtlMs: DEFAULT_TTL_MS };
  }
  const compactedPending = activeContext.ttl_remaining_sec === null && activeContext.precision_total === 'estimated';
  if (compactedPending) {
    return { context: activeContext, effectiveTtlMs: 0 };
  }
  if (Number.isFinite(ttlOverrideSec) && ttlOverrideSec >= 60 && ttlOverrideSec <= 3600) {
    const ttlMs = Math.round(ttlOverrideSec) * 1000;
    try {
      const sec = computeTtlRemainingSec(lastStepTsMs, ttlMs, nowMs, false);
      return {
        context: {
          ...activeContext,
          ttl_remaining_sec: sec === null ? null : Math.max(0, Math.round(sec)),
          ttl_source: 'manual',
        },
        effectiveTtlMs: ttlMs,
      };
    } catch {
      return { context: activeContext, effectiveTtlMs: ttlMs };
    }
  }
  try {
    const profile = getCachedTtlProfile(store, stateDir, activeContext.model_id, nowMs, opts);
    const ttlMs = Number.isFinite(profile?.safeTtlMs) && profile.safeTtlMs > 0
      ? profile.safeTtlMs
      : (Number.isFinite(profile?.ttlMs) && profile.ttlMs > 0 ? profile.ttlMs : DEFAULT_TTL_MS);
    const sec = computeTtlRemainingSec(lastStepTsMs, ttlMs, nowMs, false);
    const src = typeof profile?.source === 'string' && profile.source
      ? profile.source
      : activeContext.ttl_source;
    return {
      context: {
        ...activeContext,
        ttl_remaining_sec: sec === null ? null : Math.max(0, Math.round(sec)),
        ttl_source: String(src || '').slice(0, 24) || activeContext.ttl_source,
      },
      effectiveTtlMs: ttlMs,
    };
  } catch {
    return { context: activeContext, effectiveTtlMs: DEFAULT_TTL_MS };
  }
}

export function aggregateLedgerFromStore(store, config, validAccountIds = null) {
  const configuredAccountIds = new Set(
    (Array.isArray(config?.accounts) ? config.accounts : [])
      .map(a => (a && typeof a.id === 'string' ? a.id.trim() : ''))
      .filter(Boolean),
  );
  const hasValidSet = validAccountIds instanceof Set;
  const isKnownAccount = id => configuredAccountIds.has(id) && (!hasValidSet || validAccountIds.has(id));

  const tokensByAccount = new Map();
  const costByAccount = new Map();
  const geminiTokensByAccount = new Map();
  const geminiCostByAccount = new Map();
  const thirdPartyTokensByAccount = new Map();
  const thirdPartyCostByAccount = new Map();
  for (const id of configuredAccountIds) {
    tokensByAccount.set(id, 0);
    costByAccount.set(id, 0);
    geminiTokensByAccount.set(id, 0);
    geminiCostByAccount.set(id, 0);
    thirdPartyTokensByAccount.set(id, 0);
    thirdPartyCostByAccount.set(id, 0);
  }

  let unattributedTokens = 0;
  const draftMap = new Map();
  const aggRows = store.getLedgerAccountModelAggregates();
  for (const row of aggRows) {
    const rawAccId = typeof row.account_id === 'string' && row.account_id.trim()
      ? row.account_id.trim()
      : 'unattributed';
    const tok = Math.max(0, Math.round(Number(row.total_tokens) || 0));
    const cost = Number.isFinite(Number(row.cost_usd_est)) ? Math.max(0, Number(row.cost_usd_est)) : 0;
    const count = Math.max(0, Math.trunc(Number(row.steps_count) || 0));
    const firstMs = row.first_seen_ms !== null && row.first_seen_ms !== undefined ? Math.max(0, Math.trunc(Number(row.first_seen_ms) || 0)) : 0;
    const lastMs = row.last_seen_ms !== null && row.last_seen_ms !== undefined ? Math.max(0, Math.trunc(Number(row.last_seen_ms) || 0)) : 0;

    if (isKnownAccount(rawAccId)) {
      tokensByAccount.set(rawAccId, (tokensByAccount.get(rawAccId) || 0) + tok);
      costByAccount.set(rawAccId, (costByAccount.get(rawAccId) || 0) + cost);
      if (classifyQuotaBucket(row.model_id || '') === '3p') {
        thirdPartyTokensByAccount.set(rawAccId, (thirdPartyTokensByAccount.get(rawAccId) || 0) + tok);
        thirdPartyCostByAccount.set(rawAccId, (thirdPartyCostByAccount.get(rawAccId) || 0) + cost);
      } else {
        geminiTokensByAccount.set(rawAccId, (geminiTokensByAccount.get(rawAccId) || 0) + tok);
        geminiCostByAccount.set(rawAccId, (geminiCostByAccount.get(rawAccId) || 0) + cost);
      }
    } else if (rawAccId.startsWith('draft:')) {
      const fpHash = typeof row.fp_hash === 'string' && row.fp_hash.trim()
        ? row.fp_hash.trim().toLowerCase()
        : rawAccId.slice(6).toLowerCase();
      const shortCode = fpHash.slice(0, 8);
      const draftId = `draft:${shortCode}`;
      const key = fpHash || draftId;
      if (!draftMap.has(key)) {
        draftMap.set(key, {
          fp_hash: fpHash,
          short_code: shortCode,
          draft_id: draftId,
          steps_count: 0,
          total_tokens: 0,
          first_seen_ms: firstMs,
          last_seen_ms: lastMs,
        });
      }
      const entry = draftMap.get(key);
      entry.steps_count += count;
      entry.total_tokens += tok;
      if (firstMs > 0 && (entry.first_seen_ms <= 0 || firstMs < entry.first_seen_ms)) {
        entry.first_seen_ms = firstMs;
      }
      if (lastMs > entry.last_seen_ms) {
        entry.last_seen_ms = lastMs;
      }
    } else {
      unattributedTokens += tok;
    }
  }

  const unattributedSessionIds = new Set();
  for (const pair of store.getLedgerSessionAccountPairs()) {
    const rawAccId = typeof pair.account_id === 'string' && pair.account_id.trim()
      ? pair.account_id.trim()
      : 'unattributed';
    if (!isKnownAccount(rawAccId) && !rawAccId.startsWith('draft:')) {
      unattributedSessionIds.add(String(pair.session_id));
    }
  }
  for (const empty of store.getEmptySessionsMeta()) {
    const rawAccId = typeof empty.fallback_account_id === 'string' && empty.fallback_account_id.trim()
      ? empty.fallback_account_id.trim()
      : 'unattributed';
    if (!isKnownAccount(rawAccId) && !rawAccId.startsWith('draft:')) {
      unattributedSessionIds.add(String(empty.session_id));
    }
  }

  const unclaimedFingerprints = [...draftMap.values()].sort(
    (a, b) => b.last_seen_ms - a.last_seen_ms || a.fp_hash.localeCompare(b.fp_hash),
  );

  return {
    tokensByAccount,
    costByAccount,
    geminiTokensByAccount,
    geminiCostByAccount,
    thirdPartyTokensByAccount,
    thirdPartyCostByAccount,
    unattributedSessions: unattributedSessionIds.size,
    unattributedTokens,
    unclaimedFingerprints,
  };
}

function roundNum(value, decimals = 2) {
  if (!Number.isFinite(value)) return 0;
  const factor = 10 ** decimals;
  return Math.round(value * factor) / factor;
}

export function writeAccountStatsFromAggSafe(stateDir, agg, nowMs) {
  try {
    const account_totals = {};
    for (const [id, tokens] of agg.tokensByAccount.entries()) {
      account_totals[id] = {
        attributed_tokens_total: Math.max(0, Math.round(tokens)),
        attributed_cost_usd_est: roundNum(agg.costByAccount.get(id) || 0, 6),
        gemini_tokens_total: Math.max(0, Math.round(agg.geminiTokensByAccount.get(id) || 0)),
        gemini_cost_usd_est: roundNum(agg.geminiCostByAccount.get(id) || 0, 6),
        third_party_tokens_total: Math.max(0, Math.round(agg.thirdPartyTokensByAccount.get(id) || 0)),
        third_party_cost_usd_est: roundNum(agg.thirdPartyCostByAccount.get(id) || 0, 6),
      };
    }
    const statsPayload = {
      schema_version: 2,
      updated_at_ms: Math.max(0, Math.floor(nowMs)),
      account_totals,
      unattributed_sessions: agg.unattributedSessions,
      unattributed_tokens: agg.unattributedTokens,
      unclaimed_fingerprints: agg.unclaimedFingerprints,
    };
    atomicWriteJson(path.join(stateDir, ACCOUNT_STATS_FILENAME), statsPayload);
  } catch {
    // Never fail refresh on transient sidecar write errors.
  }
}

export function buildEnrichedLedgerFromStore(store, env, helpers) {
  const { config, ledger, validAccountIds, detectedFp, detectedAccountId } = env;
  const agg = aggregateLedgerFromStore(store, config, validAccountIds);

  const normalizedSnaps = ledger.quota_snapshots
    .map((raw, origIdx) => ({ snap: helpers.normalizeQuotaSnapshot(raw), origIdx }))
    .filter(item => Boolean(item.snap))
    .sort((a, b) => a.snap.recorded_at_ms - b.snap.recorded_at_ms || a.origIdx - b.origIdx)
    .map(item => item.snap);

  const accounts = config.accounts.map(acc => {
    const accSnaps = normalizedSnaps.filter(s => s.account_id === acc.id);
    const latestGemini5h = helpers.pickLatestQuota(accSnaps, '5h', 'gemini');
    const latestGeminiWeekly = helpers.pickLatestQuota(accSnaps, 'weekly', 'gemini');
    const latest3p5h = helpers.pickLatestQuota(accSnaps, '5h', '3p');
    const latest3pWeekly = helpers.pickLatestQuota(accSnaps, 'weekly', '3p');
    const latest5h = helpers.pickLatestQuota(accSnaps, '5h');
    const latestWeekly = helpers.pickLatestQuota(accSnaps, 'weekly');
    const liveTokens = agg.tokensByAccount.get(acc.id) || 0;
    const liveCostUsd = agg.costByAccount.get(acc.id) || 0;
    const livePoolTotals = {
      tokens: liveTokens,
      cost_usd: liveCostUsd,
      gemini_tokens: agg.geminiTokensByAccount.get(acc.id) || 0,
      gemini_cost_usd: agg.geminiCostByAccount.get(acc.id) || 0,
      third_party_tokens: agg.thirdPartyTokensByAccount.get(acc.id) || 0,
      third_party_cost_usd: agg.thirdPartyCostByAccount.get(acc.id) || 0,
    };
    const accSteps = (acc.is_family_pool && accSnaps.length > 0)
      ? store.getLedgerStepsForAccount(acc.id)
      : [];
    const share5h = helpers.computeFamilyShareForWindow(acc, accSnaps, accSteps, livePoolTotals, liveCostUsd, ledger, '5h');
    const shareWeekly = helpers.computeFamilyShareForWindow(acc, accSnaps, accSteps, livePoolTotals, liveCostUsd, ledger, 'weekly');

    return {
      id: acc.id,
      label: acc.label,
      tier: acc.tier,
      is_family_pool: Boolean(acc.is_family_pool),
      share_budget_pct: roundNum(acc.share_budget_pct, 2),
      auto_match_fingerprint: acc.auto_match_fingerprint || '',
      attributed_tokens_total: liveTokens,
      attributed_cost_usd_est: roundNum(liveCostUsd, 6),
      latest_quota_5h: latest5h,
      latest_quota_weekly: latestWeekly,
      latest_quota_gemini_5h: latestGemini5h,
      latest_quota_gemini_weekly: latestGeminiWeekly,
      latest_quota_3p_5h: latest3p5h,
      latest_quota_3p_weekly: latest3pWeekly,
      family_share: share5h?.share ?? shareWeekly?.share ?? null,
      family_share_5h: share5h?.share ?? null,
      family_share_weekly: shareWeekly?.share ?? null,
      family_share_5h_bucket: share5h?.bucket ?? null,
      family_share_weekly_bucket: shareWeekly?.bucket ?? null,
    };
  });

  return {
    agg,
    enrichedLedger: {
      active_account_id: config.active_account_id || '',
      quota_auto_cli: Boolean(config.quota_auto_cli),
      usd_cny_rate: roundNum(config.usd_cny_rate, 4),
      pricing_overrides: config.pricing_overrides.map(o => ({
        model_pattern: String(o?.model_pattern ?? ''),
        input_per_m: Number(o?.input_per_m ?? 0) || 0,
        cache_write_per_m: Number(o?.cache_write_per_m ?? 0) || 0,
        cache_read_per_m: Number(o?.cache_read_per_m ?? 0) || 0,
        output_per_m: Number(o?.output_per_m ?? 0) || 0,
      })),
      detected_fingerprint: detectedFp ?? null,
      detected_account_id: detectedAccountId ?? null,
      unclaimed_fingerprints: agg.unclaimedFingerprints,
      accounts,
      unattributed_sessions: agg.unattributedSessions,
      unattributed_tokens: agg.unattributedTokens,
      quota_snapshots: normalizedSnaps.slice().sort((a, b) => b.recorded_at_ms - a.recorded_at_ms),
      solo_claimed_snapshot_ids: ledger.solo_claimed_snapshot_ids,
      solo_windows: ledger.solo_windows,
    },
  };
}

export function buildParentChildIndexFromMeta(parentMetaRows, summariesMap) {
  const byId = new Map();
  const parentByChild = new Map();
  const childrenByParent = new Map();
  for (const row of parentMetaRows) {
    byId.set(row.session_id, row);
    childrenByParent.set(row.session_id, []);
  }
  const refSet = new Map();
  for (const row of parentMetaRows) {
    const sum = summariesMap?.get(row.session_id) || null;
    const rawParent = sum?.parent_session_id ?? sum?.parent_conversation_id ?? row.saved_parent_session_id ?? '';
    const p = typeof rawParent === 'string' && rawParent.trim() ? rawParent.trim() : '';
    if (p && p !== row.session_id && byId.has(p)) {
      parentByChild.set(row.session_id, p);
    } else if (Array.isArray(row.parent_ref_uuids) && row.parent_ref_uuids.length > 0) {
      refSet.set(row.session_id, row.parent_ref_uuids);
    }
  }
  for (const [childId, refs] of refSet.entries()) {
    if (parentByChild.has(childId)) continue;
    for (const ref of refs) {
      if (ref && ref !== childId && byId.has(ref)) {
        parentByChild.set(childId, ref);
        break;
      }
    }
  }
  for (const [childId, parentId] of parentByChild.entries()) {
    if (childrenByParent.has(parentId)) {
      childrenByParent.get(parentId).push(childId);
    }
  }
  return { byId, parentByChild, childrenByParent };
}

export function pickActiveSessionIdFromMeta(parentMetaRows, summariesMap, preferredSessionId = '', strictSessionMatch = false) {
  const { byId, parentByChild } = buildParentChildIndexFromMeta(parentMetaRows, summariesMap);
  if (preferredSessionId) {
    if (byId.has(preferredSessionId)) return preferredSessionId;
    if (strictSessionMatch) return null;
  }
  const included = parentMetaRows.filter(r => !r.exclude_from_totals);
  if (included.length === 0) return null;
  const topLevel = included.filter(r => !parentByChild.has(r.session_id));
  const pool = topLevel.length > 0 ? topLevel : included;
  pool.sort((a, b) => (b.last_modified_ms || 0) - (a.last_modified_ms || 0) || a.session_id.localeCompare(b.session_id));
  return pool[0]?.session_id || null;
}

export function getDescendantIdsFromMeta(sessionId, childrenByParent) {
  const rootId = typeof sessionId === 'string' ? sessionId.trim() : '';
  if (!rootId || !(childrenByParent instanceof Map)) return [];
  const visited = new Set([rootId]);
  const queue = [rootId];
  const out = [];
  while (queue.length > 0) {
    const cur = queue.shift();
    const kids = childrenByParent.get(cur) || [];
    for (const cid of kids) {
      if (!cid || visited.has(cid)) continue;
      visited.add(cid);
      out.push(cid);
      queue.push(cid);
    }
  }
  return out;
}

function mapSpeedRow(row) {
  return {
    ts_ms: Number(row.ts_ms) || 0,
    visible_output: Number(row.visible_output) || 0,
    thinking: Number(row.thinking) || 0,
    billed_output: Number(row.billed_output) || 0,
    total_tokens: Number(row.total_tokens) || 0,
    ttft_ms: row.ttft_ms === null || row.ttft_ms === undefined ? null : Number(row.ttft_ms),
    decode_ms: row.decode_ms === null || row.decode_ms === undefined ? null : Number(row.decode_ms),
    latency_ms: row.latency_ms === null || row.latency_ms === undefined ? null : Number(row.latency_ms),
    tps_e2e: row.tps_e2e === null || row.tps_e2e === undefined ? null : Number(row.tps_e2e),
    tps_decode: row.tps_decode === null || row.tps_decode === undefined ? null : Number(row.tps_decode),
    filter_reason: typeof row.filter_reason === 'string' && row.filter_reason ? row.filter_reason : null,
    is_fork_deduped: false,
  };
}

export function loadRecentSpeedRowsForWindow(store, nowMs, windowMin = 15) {
  const sinceMs = Math.max(0, Math.floor(nowMs - windowMin * MS_PER_MIN));
  const recentRows = store.getLedgerRecentSpeedRows(sinceMs);
  const hasValidRecent = recentRows.some(
    r => r && (r.ts_ms <= nowMs) && (r.tps_e2e !== null || r.tps_decode !== null),
  );
  if (hasValidRecent) {
    return recentRows.map(mapSpeedRow);
  }
  // Exact fallback parity with computeRecentSpeed(): latest 20 valid samples across all included sessions.
  return store.getLedgerLatestValidSpeedRows(20).map(mapSpeedRow);
}
