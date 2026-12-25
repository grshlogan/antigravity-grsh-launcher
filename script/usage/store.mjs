// Incremental SQLite index cache, file lock, and honest local-opt account attribution
// for Antigravity-Control v0.7.0 usage telemetry.
// Strictly writes ONLY inside the project-owned stateDir (or validated export path).
// Zero external packages; zero network requests.

import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';

export const SCHEMA_VERSION = '2';
export const PARSER_VERSION = 'v0.7.2-1';
export const INDEX_FILENAME = 'usage-index.sqlite';
export const LOCK_FILENAME = 'index.lock';
export const OVERLAY_SNAPSHOT_FILENAME = 'overlay-snapshot.json';
export const ACCOUNT_STATS_FILENAME = 'account-stats.json';

const DEFAULT_LOCK_TIMEOUT_MS = 5_000;
const DEFAULT_LOCK_STALE_MS = 30_000;
const EMPTY_LOCK_GRACE_MS = 1_000;

function sleepMs(ms) {
  return new Promise(resolve => setTimeout(resolve, ms));
}

const syncSleepArray = typeof SharedArrayBuffer === 'function' && typeof Atomics?.wait === 'function'
  ? new Int32Array(new SharedArrayBuffer(4))
  : null;

function sleepSyncMs(delayMs) {
  const ms = Math.max(0, Math.min(250, Math.trunc(Number(delayMs) || 0)));
  if (ms <= 0) return;
  if (syncSleepArray) {
    try {
      Atomics.wait(syncSleepArray, 0, 0, ms);
      return;
    } catch {
      // Fallback only if Atomics.wait is disallowed on the current thread.
    }
  }
  const waitUntil = Date.now() + ms;
  while (Date.now() < waitUntil) {
    // Bounded fallback when SharedArrayBuffer/Atomics.wait is unavailable.
  }
}

function isPidAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  if (pid === process.pid) return true;
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    if (err && err.code === 'EPERM') return true;
    return false;
  }
}

export function readJsonFileSafe(filePath, fallback = null) {
  if (!filePath || typeof filePath !== 'string') return fallback;
  try {
    const raw = fs.readFileSync(filePath, 'utf8').replace(/^\uFEFF/, '');
    if (!raw.trim()) return fallback;
    return JSON.parse(raw);
  } catch {
    return fallback;
  }
}

export function atomicWriteText(targetPath, text) {
  if (!targetPath || typeof targetPath !== 'string') {
    const err = new Error('Target path is required for atomic write.');
    err.code = 'USAGE_INVALID_PATH';
    throw err;
  }
  const dir = path.dirname(targetPath);
  fs.mkdirSync(dir, { recursive: true });
  const nonce = crypto.randomBytes(6).toString('hex');
  const tmpPath = `${targetPath}.${process.pid}.${nonce}.tmp`;
  try {
    fs.writeFileSync(tmpPath, String(text), 'utf8');
    let lastErr = null;
    for (let attempt = 0; attempt < 4; attempt += 1) {
      try {
        fs.renameSync(tmpPath, targetPath);
        lastErr = null;
        break;
      } catch (err) {
        lastErr = err;
        if (err && (err.code === 'EPERM' || err.code === 'EACCES' || err.code === 'EBUSY') && attempt < 3) {
          sleepSyncMs(15 * (attempt + 1));
          continue;
        }
        throw err;
      }
    }
    if (lastErr) throw lastErr;
  } catch (err) {
    try { fs.unlinkSync(tmpPath); } catch { /* ignore cleanup error */ }
    throw err;
  }
}

export function atomicWriteJson(targetPath, obj) {
  atomicWriteText(targetPath, JSON.stringify(obj));
}

function tryReadLockInfo(lockPath) {
  try {
    const stat = fs.statSync(lockPath);
    const raw = fs.readFileSync(lockPath, 'utf8');
    if (!raw || !raw.trim()) {
      return { exists: true, empty: true, mtimeMs: stat.mtimeMs, data: null };
    }
    try {
      const data = JSON.parse(raw);
      return { exists: true, empty: false, mtimeMs: stat.mtimeMs, data };
    } catch {
      return { exists: true, empty: true, mtimeMs: stat.mtimeMs, data: null };
    }
  } catch (err) {
    if (err && err.code === 'ENOENT') {
      return { exists: false, empty: false, mtimeMs: 0, data: null };
    }
    return { exists: true, empty: false, mtimeMs: Date.now(), data: null };
  }
}

function isLockStale(info, nowMs, staleMs) {
  if (!info.exists) return false;
  if (info.empty) {
    return (nowMs - info.mtimeMs) > EMPTY_LOCK_GRACE_MS;
  }
  const data = info.data;
  if (!data || typeof data !== 'object') {
    return (nowMs - info.mtimeMs) > staleMs;
  }
  const pid = Number(data.pid);
  const ts = Number(data.ts);
  const ageMs = Number.isFinite(ts) ? (nowMs - ts) : (nowMs - info.mtimeMs);
  if (ageMs > staleMs) return true;
  if (!Number.isInteger(pid) || pid <= 0) return ageMs > EMPTY_LOCK_GRACE_MS;
  if (pid !== process.pid && !isPidAlive(pid)) return true;
  return false;
}

/**
 * Serializes concurrent writers to `<stateDir>/index.lock`.
 * Safely breaks dead-PID or stale (>30s) locks and always releases its own lock in `finally`.
 */
export async function withIndexLock(stateDir, fn, { timeoutMs = DEFAULT_LOCK_TIMEOUT_MS, staleMs = DEFAULT_LOCK_STALE_MS } = {}) {
  fs.mkdirSync(stateDir, { recursive: true });
  const lockPath = path.join(stateDir, LOCK_FILENAME);
  const nonce = crypto.randomBytes(8).toString('hex');
  const deadline = Date.now() + Math.max(0, Number.isFinite(timeoutMs) ? timeoutMs : DEFAULT_LOCK_TIMEOUT_MS);
  const effectiveStaleMs = Math.max(1_000, Number.isFinite(staleMs) ? staleMs : DEFAULT_LOCK_STALE_MS);

  let acquired = false;
  while (!acquired) {
    let fd = null;
    try {
      fd = fs.openSync(lockPath, 'wx');
      const payload = JSON.stringify({ pid: process.pid, ts: Date.now(), nonce });
      fs.writeSync(fd, payload, null, 'utf8');
      fs.closeSync(fd);
      fd = null;
      acquired = true;
      break;
    } catch (err) {
      if (fd !== null) {
        try { fs.closeSync(fd); } catch { /* ignore */ }
      }
      if (!err || err.code !== 'EEXIST') {
        throw err;
      }

      const nowMs = Date.now();
      const info = tryReadLockInfo(lockPath);
      if (!info.exists) {
        continue;
      }
      if (isLockStale(info, nowMs, effectiveStaleMs)) {
        try { fs.unlinkSync(lockPath); } catch { /* another waiter may have unlinked */ }
        continue;
      }
      if (nowMs >= deadline) {
        const busyErr = new Error('Usage index lock busy.');
        busyErr.code = 'INDEX_LOCK_BUSY';
        throw busyErr;
      }
      const waitMs = Math.min(40, Math.max(10, deadline - nowMs));
      await sleepMs(waitMs);
    }
  }

  try {
    return await fn();
  } finally {
    try {
      const info = tryReadLockInfo(lockPath);
      if (info.exists && info.data && info.data.pid === process.pid && info.data.nonce === nonce) {
        fs.unlinkSync(lockPath);
      }
    } catch {
      // Lock file already gone or inaccessible; never mask fn() result.
    }
  }
}

export function computePricingSig(config = {}) {
  const overrides = Array.isArray(config.pricing_overrides)
    ? config.pricing_overrides
        .map(o => ({
          model_pattern: String(o?.model_pattern ?? ''),
          input_per_m: Number(o?.input_per_m ?? 0),
          cache_write_per_m: Number(o?.cache_write_per_m ?? 0),
          cache_read_per_m: Number(o?.cache_read_per_m ?? 0),
          output_per_m: Number(o?.output_per_m ?? 0),
        }))
        .sort((a, b) => a.model_pattern.localeCompare(b.model_pattern))
    : [];
  const canonical = JSON.stringify({
    usd_cny_rate: Number(config.usd_cny_rate ?? 7.2),
    compact_warn_pct: Number(config.compact_warn_pct ?? 75),
    ttl_warn_sec: Number(config.ttl_warn_sec ?? 300),
    pricing_overrides: overrides,
  });
  return crypto.createHash('sha256').update(canonical).digest('hex').slice(0, 16);
}

function toFiniteOrNull(v) {
  if (v === null || v === undefined || v === '' || typeof v === 'boolean') return null;
  const n = Number(v);
  return Number.isFinite(n) ? n : null;
}

function toNonNegInt(v, fallback = 0) {
  if (v === null || v === undefined || v === '' || typeof v === 'boolean') return fallback;
  const n = Number(v);
  return Number.isFinite(n) ? Math.max(0, Math.trunc(Math.round(n))) : fallback;
}

function toSignedInt(v, fallback = 0) {
  if (v === null || v === undefined || v === '' || typeof v === 'boolean') return fallback;
  const n = Number(v);
  return Number.isFinite(n) ? Math.trunc(Math.round(n)) : fallback;
}

function computeCacheHitRate(freshInput, cacheWrite, cacheRead) {
  const denom = freshInput + cacheWrite + cacheRead;
  return denom > 0 ? Math.round((cacheRead / denom) * 10000) / 100 : 0.0;
}

function mapV1AttrSource(source) {
  if (source === 'manual') return 'manual';
  if (source === 'incremental') return 'manual_active';
  return 'historical_unattributed';
}

function getTableSet(db) {
  const rows = db.prepare("SELECT name FROM sqlite_master WHERE type = 'table'").all();
  return new Set(rows.map(r => String(r.name)));
}

function getColumnSet(db, tableName) {
  try {
    const rows = db.prepare(`PRAGMA table_info(${tableName})`).all();
    return new Set(rows.map(r => String(r.name)));
  } catch {
    return new Set();
  }
}

function normalizeAnnotationRow(row) {
  let tags = [];
  if (row && typeof row.tags_json === 'string' && row.tags_json.trim()) {
    try {
      const parsed = JSON.parse(row.tags_json);
      if (Array.isArray(parsed)) {
        tags = parsed.filter(t => typeof t === 'string' && t.trim().length > 0).map(t => t.trim());
      }
    } catch {
      tags = [];
    }
  }
  return {
    tags,
    note: row && typeof row.note === 'string' ? row.note : '',
    pinned: Boolean(row && Number(row.pinned) !== 0),
    exclude_from_totals: Boolean(row && Number(row.exclude_from_totals) !== 0),
    updated_at_ms: row ? toNonNegInt(row.updated_at_ms, 0) : 0,
  };
}

function initSchema(db) {
  db.exec(`
    PRAGMA journal_mode = WAL;
    PRAGMA synchronous = NORMAL;
    PRAGMA busy_timeout = 3000;
    PRAGMA cache_size = -8000;

    CREATE TABLE IF NOT EXISTS index_meta (
      key TEXT PRIMARY KEY,
      value TEXT NOT NULL
    );

    CREATE TABLE IF NOT EXISTS cached_sessions (
      session_id TEXT PRIMARY KEY,
      db_mtime_ms REAL NOT NULL,
      db_size_bytes INTEGER NOT NULL,
      wal_mtime_ms REAL NOT NULL DEFAULT 0,
      wal_size_bytes INTEGER NOT NULL DEFAULT 0,
      transcript_mtime_ms REAL NOT NULL,
      transcript_size_bytes INTEGER NOT NULL,
      pricing_sig TEXT NOT NULL,
      parser_version TEXT NOT NULL,
      session_json TEXT NOT NULL,
      steps_json TEXT NOT NULL,
      context_json TEXT NOT NULL,
      updated_at_ms INTEGER NOT NULL,
      source_present INTEGER NOT NULL DEFAULT 1,
      lifecycle_state TEXT NOT NULL DEFAULT 'idle',
      project_id TEXT NOT NULL DEFAULT '',
      archived_at_ms INTEGER,
      deleted_detected_at_ms INTEGER
    );

    CREATE TABLE IF NOT EXISTS session_attribution (
      session_id TEXT PRIMARY KEY,
      account_id TEXT NOT NULL,
      source TEXT NOT NULL,
      first_seen_ms INTEGER NOT NULL
    );
  `);

  // Lossless additive migration for v1/v2 cached_sessions tables.
  const cachedCols = getColumnSet(db, 'cached_sessions');
  const additiveCols = [
    ['wal_mtime_ms', 'REAL NOT NULL DEFAULT 0'],
    ['wal_size_bytes', 'INTEGER NOT NULL DEFAULT 0'],
    ['source_present', 'INTEGER NOT NULL DEFAULT 1'],
    ['lifecycle_state', "TEXT NOT NULL DEFAULT 'idle'"],
    ['project_id', "TEXT NOT NULL DEFAULT ''"],
    ['archived_at_ms', 'INTEGER'],
    ['deleted_detected_at_ms', 'INTEGER'],
  ];
  for (const [colName, colDef] of additiveCols) {
    if (!cachedCols.has(colName)) {
      db.exec(`ALTER TABLE cached_sessions ADD COLUMN ${colName} ${colDef}`);
    }
  }

  db.exec(`
    CREATE TABLE IF NOT EXISTS ledger_steps (
      session_id TEXT NOT NULL,
      step_idx INTEGER NOT NULL,
      ts_ms INTEGER NOT NULL,
      model_id TEXT NOT NULL,
      model_display TEXT NOT NULL,
      model_effort TEXT NOT NULL DEFAULT '',
      orchestrator_role TEXT NOT NULL DEFAULT '',
      fresh_input INTEGER NOT NULL DEFAULT 0,
      cache_write INTEGER NOT NULL DEFAULT 0,
      cache_read INTEGER NOT NULL DEFAULT 0,
      visible_output INTEGER NOT NULL DEFAULT 0,
      thinking INTEGER NOT NULL DEFAULT 0,
      billed_output INTEGER NOT NULL DEFAULT 0,
      total_tokens INTEGER NOT NULL DEFAULT 0,
      context_tokens INTEGER NOT NULL DEFAULT 0,
      delta_context INTEGER NOT NULL DEFAULT 0,
      cache_hit_rate REAL NOT NULL DEFAULT 0.0,
      ttft_ms REAL,
      decode_ms REAL,
      latency_ms REAL,
      tps_e2e REAL,
      tps_decode REAL,
      speed_regime_used TEXT,
      filter_reason TEXT,
      cache_event TEXT,
      compacted INTEGER NOT NULL DEFAULT 0,
      is_fork_deduped INTEGER NOT NULL DEFAULT 0,
      account_id TEXT NOT NULL DEFAULT 'unattributed',
      fp_hash TEXT,
      attr_source TEXT NOT NULL DEFAULT 'historical_unattributed',
      cost_usd_est REAL NOT NULL DEFAULT 0.0,
      cache_saved_usd_est REAL NOT NULL DEFAULT 0.0,
      wasted_tokens_est INTEGER NOT NULL DEFAULT 0,
      PRIMARY KEY (session_id, step_idx)
    );
    CREATE INDEX IF NOT EXISTS idx_ledger_steps_ts ON ledger_steps(ts_ms);
    CREATE INDEX IF NOT EXISTS idx_ledger_steps_account ON ledger_steps(account_id);
    CREATE INDEX IF NOT EXISTS idx_ledger_steps_fp ON ledger_steps(fp_hash);

    CREATE TABLE IF NOT EXISTS session_events (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      session_id TEXT NOT NULL,
      event_type TEXT NOT NULL,
      ts_ms INTEGER NOT NULL,
      step_idx INTEGER NOT NULL DEFAULT -1,
      event_key TEXT NOT NULL DEFAULT '',
      detail_json TEXT NOT NULL DEFAULT '{}',
      UNIQUE (session_id, event_type, step_idx, event_key)
    );
    CREATE INDEX IF NOT EXISTS idx_session_events_session ON session_events(session_id, ts_ms);

    CREATE TABLE IF NOT EXISTS session_annotations (
      session_id TEXT PRIMARY KEY,
      tags_json TEXT NOT NULL DEFAULT '[]',
      note TEXT NOT NULL DEFAULT '',
      pinned INTEGER NOT NULL DEFAULT 0,
      exclude_from_totals INTEGER NOT NULL DEFAULT 0,
      updated_at_ms INTEGER NOT NULL
    );
  `);

  // Lossless idempotent migration for existing v2 ledger_steps missing v0.7.2 columns.
  const ledgerCols = getColumnSet(db, 'ledger_steps');
  const additiveLedgerCols = [
    ['model_effort', "TEXT NOT NULL DEFAULT ''"],
    ['orchestrator_role', "TEXT NOT NULL DEFAULT ''"],
  ];
  for (const [colName, colDef] of additiveLedgerCols) {
    if (!ledgerCols.has(colName)) {
      db.exec(`ALTER TABLE ledger_steps ADD COLUMN ${colName} ${colDef}`);
    }
  }

  // Lossless v1 -> v2 ledger_steps backfill.
  const metaRow = db.prepare("SELECT value FROM index_meta WHERE key = 'schema_version'").get();
  const currentSchemaVer = metaRow ? String(metaRow.value) : null;
  if (currentSchemaVer === null || currentSchemaVer === '1') {
    const stmtHasLedger = db.prepare('SELECT 1 AS found FROM ledger_steps WHERE session_id = ? LIMIT 1');
    const stmtInsertIgnore = db.prepare(`
      INSERT OR IGNORE INTO ledger_steps (
        session_id, step_idx, ts_ms, model_id, model_display,
        model_effort, orchestrator_role,
        fresh_input, cache_write, cache_read, visible_output, thinking,
        billed_output, total_tokens, context_tokens, delta_context, cache_hit_rate,
        ttft_ms, decode_ms, latency_ms, tps_e2e, tps_decode,
        speed_regime_used, filter_reason, cache_event, compacted, is_fork_deduped,
        account_id, fp_hash, attr_source,
        cost_usd_est, cache_saved_usd_est, wasted_tokens_est
      ) VALUES (
        ?, ?, ?, ?, ?,
        ?, ?,
        ?, ?, ?, ?, ?,
        ?, ?, ?, ?, ?,
        ?, ?, ?, ?, ?,
        ?, ?, ?, ?, ?,
        ?, ?, ?,
        ?, ?, ?
      )
    `);
    const cachedRows = db.prepare('SELECT session_id, steps_json, context_json FROM cached_sessions').all();
    const attrRows = db.prepare('SELECT session_id, account_id, source FROM session_attribution').all();
    const attrBySession = new Map(attrRows.map(r => [String(r.session_id), r]));

    db.exec('BEGIN IMMEDIATE');
    try {
      for (const row of cachedRows) {
        const sid = String(row.session_id || '');
        if (!sid) continue;
        if (stmtHasLedger.get(sid)) continue;

        let steps = [];
        try {
          const parsed = JSON.parse(row.steps_json || '[]');
          if (Array.isArray(parsed)) steps = parsed;
        } catch {
          steps = [];
        }
        const compactedSet = new Set();
        try {
          const ctx = JSON.parse(row.context_json || '{}');
          if (Array.isArray(ctx?.compactions)) {
            for (const c of ctx.compactions) {
              compactedSet.add(toNonNegInt(c?.step_index, -1));
            }
          }
        } catch {
          // Ignore malformed context_json during backfill.
        }
        const attr = attrBySession.get(sid);
        const accId = attr && typeof attr.account_id === 'string' && attr.account_id.trim()
          ? attr.account_id.trim()
          : 'unattributed';
        const attrSource = mapV1AttrSource(attr ? String(attr.source || '') : '');

        for (const st of steps) {
          if (!st || typeof st !== 'object') continue;
          const stepIdx = toNonNegInt(st.step_idx ?? st.step_index ?? st.idx, 0);
          const freshInput = toNonNegInt(st.fresh_input, 0);
          const cacheWrite = toNonNegInt(st.cache_write, 0);
          const cacheRead = toNonNegInt(st.cache_read, 0);
          const thinking = toNonNegInt(st.thinking, 0);
          const rawBilled = toNonNegInt(st.billed_output, 0);
          const visibleOutput = st.visible_output !== undefined && st.visible_output !== null
            ? toNonNegInt(st.visible_output, 0)
            : Math.max(0, rawBilled - Math.min(thinking, rawBilled));
          const billedOutput = rawBilled > 0 ? rawBilled : (visibleOutput + thinking);
          const totalTokens = st.total_tokens !== undefined && st.total_tokens !== null
            ? toNonNegInt(st.total_tokens, freshInput + cacheWrite + cacheRead + visibleOutput + thinking)
            : (freshInput + cacheWrite + cacheRead + visibleOutput + thinking);
          const contextTokens = st.context_tokens !== undefined && st.context_tokens !== null
            ? toNonNegInt(st.context_tokens, freshInput + cacheWrite + cacheRead)
            : (freshInput + cacheWrite + cacheRead);
          const cacheHitRate = toFiniteOrNull(st.cache_hit_rate) ?? computeCacheHitRate(freshInput, cacheWrite, cacheRead);

          stmtInsertIgnore.run(
            sid,
            stepIdx,
            toNonNegInt(st.ts_ms, 0),
            String(st.model_id || 'unknown'),
            String(st.model_display || 'Unknown'),
            typeof st.model_effort === 'string' ? st.model_effort.trim().toLowerCase() : '',
            typeof st.orchestrator_role === 'string' ? st.orchestrator_role.trim().toLowerCase() : '',
            freshInput,
            cacheWrite,
            cacheRead,
            visibleOutput,
            thinking,
            billedOutput,
            totalTokens,
            contextTokens,
            toSignedInt(st.delta_context, 0),
            cacheHitRate,
            toFiniteOrNull(st.ttft_ms),
            toFiniteOrNull(st.decode_ms),
            toFiniteOrNull(st.latency_ms),
            toFiniteOrNull(st.tps_e2e),
            toFiniteOrNull(st.tps_decode),
            typeof st.speed_regime_used === 'string' && st.speed_regime_used ? st.speed_regime_used : null,
            typeof st.filter_reason === 'string' && st.filter_reason ? st.filter_reason : null,
            typeof st.cache_event === 'string' && st.cache_event ? st.cache_event : null,
            (st.compacted || compactedSet.has(stepIdx)) ? 1 : 0,
            st.is_fork_deduped ? 1 : 0,
            accId,
            null,
            attrSource,
            Math.max(0, Number(st.cost_usd_est || 0) || 0),
            Math.max(0, Number(st.cache_saved_usd_est || 0) || 0),
            toNonNegInt(st.wasted_tokens_est, 0),
          );
        }
      }

      db.prepare('INSERT INTO index_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value')
        .run('schema_version', SCHEMA_VERSION);
      db.exec('COMMIT');
    } catch (err) {
      try { db.exec('ROLLBACK'); } catch { /* ignore */ }
      throw err;
    }
  }
}

export function openUsageIndex(stateDir, { readOnly = false } = {}) {
  const indexPath = path.join(stateDir, INDEX_FILENAME);
  if (readOnly) {
    if (!fs.existsSync(indexPath)) {
      return null;
    }
  } else {
    fs.mkdirSync(stateDir, { recursive: true });
  }

  const db = readOnly
    ? new DatabaseSync(indexPath, { readOnly: true })
    : new DatabaseSync(indexPath);

  if (readOnly) {
    try { db.exec('PRAGMA busy_timeout = 1000; PRAGMA cache_size = -8000;'); } catch { /* ignore */ }
  } else {
    initSchema(db);
  }

  const tables = readOnly ? getTableSet(db) : new Set([
    'index_meta',
    'cached_sessions',
    'session_attribution',
    'ledger_steps',
    'session_events',
    'session_annotations',
  ]);
  const cachedCols = readOnly ? getColumnSet(db, 'cached_sessions') : new Set([
    'wal_mtime_ms',
    'wal_size_bytes',
    'source_present',
    'lifecycle_state',
    'project_id',
    'archived_at_ms',
    'deleted_detected_at_ms',
  ]);
  const hasWalCols = cachedCols.has('wal_mtime_ms') && cachedCols.has('wal_size_bytes');
  const hasV2CachedCols = cachedCols.has('source_present')
    && cachedCols.has('lifecycle_state')
    && cachedCols.has('project_id')
    && cachedCols.has('archived_at_ms')
    && cachedCols.has('deleted_detected_at_ms');
  const hasLedgerSteps = tables.has('ledger_steps');
  const hasSessionEvents = tables.has('session_events');
  const hasSessionAnnotations = tables.has('session_annotations');

  const stmtGetMeta = db.prepare('SELECT value FROM index_meta WHERE key = ?');
  const stmtSetMeta = readOnly
    ? null
    : db.prepare('INSERT INTO index_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value');

  const walSelectExpr = hasWalCols
    ? 'wal_mtime_ms, wal_size_bytes,'
    : '0 AS wal_mtime_ms, 0 AS wal_size_bytes,';

  const cachedMetaSelectCols = hasV2CachedCols
    ? `session_id, db_mtime_ms, db_size_bytes,
       ${walSelectExpr}
       transcript_mtime_ms, transcript_size_bytes,
       pricing_sig, parser_version, updated_at_ms,
       source_present, lifecycle_state, project_id,
       archived_at_ms, deleted_detected_at_ms`
    : `session_id, db_mtime_ms, db_size_bytes,
       ${walSelectExpr}
       transcript_mtime_ms, transcript_size_bytes,
       pricing_sig, parser_version, updated_at_ms,
       1 AS source_present, 'idle' AS lifecycle_state, '' AS project_id,
       NULL AS archived_at_ms, NULL AS deleted_detected_at_ms`;

  const cachedSelectCols = hasV2CachedCols
    ? `session_id, db_mtime_ms, db_size_bytes,
       ${walSelectExpr}
       transcript_mtime_ms, transcript_size_bytes,
       pricing_sig, parser_version,
       session_json, steps_json, context_json, updated_at_ms,
       source_present, lifecycle_state, project_id,
       archived_at_ms, deleted_detected_at_ms`
    : `session_id, db_mtime_ms, db_size_bytes,
       ${walSelectExpr}
       transcript_mtime_ms, transcript_size_bytes,
       pricing_sig, parser_version,
       session_json, steps_json, context_json, updated_at_ms,
       1 AS source_present, 'idle' AS lifecycle_state, '' AS project_id,
       NULL AS archived_at_ms, NULL AS deleted_detected_at_ms`;

  const stmtGetAllCachedMeta = db.prepare(`SELECT ${cachedMetaSelectCols} FROM cached_sessions`);
  const stmtGetCachedMetaById = db.prepare(`SELECT ${cachedMetaSelectCols} FROM cached_sessions WHERE session_id = ?`);
  const stmtGetAllCached = db.prepare(`SELECT ${cachedSelectCols} FROM cached_sessions`);
  const stmtGetCached = db.prepare(`SELECT ${cachedSelectCols} FROM cached_sessions WHERE session_id = ?`);
  const stmtUpsertCached = readOnly
    ? null
    : db.prepare(`
      INSERT INTO cached_sessions (
        session_id, db_mtime_ms, db_size_bytes,
        wal_mtime_ms, wal_size_bytes,
        transcript_mtime_ms, transcript_size_bytes,
        pricing_sig, parser_version,
        session_json, steps_json, context_json, updated_at_ms,
        source_present, lifecycle_state, project_id,
        archived_at_ms, deleted_detected_at_ms
      ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      ON CONFLICT(session_id) DO UPDATE SET
        db_mtime_ms = excluded.db_mtime_ms,
        db_size_bytes = excluded.db_size_bytes,
        wal_mtime_ms = excluded.wal_mtime_ms,
        wal_size_bytes = excluded.wal_size_bytes,
        transcript_mtime_ms = excluded.transcript_mtime_ms,
        transcript_size_bytes = excluded.transcript_size_bytes,
        pricing_sig = excluded.pricing_sig,
        parser_version = excluded.parser_version,
        session_json = excluded.session_json,
        steps_json = excluded.steps_json,
        context_json = excluded.context_json,
        updated_at_ms = excluded.updated_at_ms,
        source_present = excluded.source_present,
        lifecycle_state = excluded.lifecycle_state,
        project_id = excluded.project_id,
        archived_at_ms = excluded.archived_at_ms,
        deleted_detected_at_ms = excluded.deleted_detected_at_ms
    `);
  const stmtUpdateCachedLifecycle = readOnly
    ? null
    : db.prepare(`
      UPDATE cached_sessions
      SET source_present = ?,
          lifecycle_state = ?,
          project_id = ?,
          archived_at_ms = ?,
          deleted_detected_at_ms = ?,
          updated_at_ms = ?
      WHERE session_id = ?
    `);
  const stmtMarkDeleted = readOnly
    ? null
    : db.prepare(`
      UPDATE cached_sessions
      SET source_present = 0,
          lifecycle_state = 'deleted_by_host',
          deleted_detected_at_ms = COALESCE(deleted_detected_at_ms, ?),
          updated_at_ms = ?
      WHERE session_id = ?
    `);
  const stmtInvalidatePresent = readOnly
    ? null
    : db.prepare(`
      UPDATE cached_sessions
      SET pricing_sig = '', parser_version = ''
      WHERE source_present = 1
    `);
  const stmtCountArchived = hasV2CachedCols
    ? db.prepare('SELECT COUNT(*) AS cnt FROM cached_sessions WHERE source_present = 0')
    : null;
  const stmtClearCached = readOnly
    ? null
    : db.prepare('DELETE FROM cached_sessions');

  const stmtGetAllAttr = db.prepare(`
    SELECT session_id, account_id, source, first_seen_ms
    FROM session_attribution
  `);
  const stmtGetAttr = db.prepare(`
    SELECT session_id, account_id, source, first_seen_ms
    FROM session_attribution
    WHERE session_id = ?
  `);
  const stmtUpsertAttr = readOnly
    ? null
    : db.prepare(`
      INSERT INTO session_attribution (session_id, account_id, source, first_seen_ms)
      VALUES (?, ?, ?, ?)
      ON CONFLICT(session_id) DO UPDATE SET
        account_id = excluded.account_id,
        source = excluded.source,
        first_seen_ms = excluded.first_seen_ms
    `);

  // ledger_steps statements (CRITICAL: upsert NEVER overwrites account_id, fp_hash, or attr_source!)
  const stmtGetAllLedgerSteps = hasLedgerSteps
    ? db.prepare(`
      SELECT *
      FROM ledger_steps
      ORDER BY session_id ASC, step_idx ASC
    `)
    : null;
  const stmtGetSessionLedgerSteps = hasLedgerSteps
    ? db.prepare(`
      SELECT *
      FROM ledger_steps
      WHERE session_id = ?
      ORDER BY step_idx ASC
    `)
    : null;
  const stmtUpsertLedgerStep = readOnly
    ? null
    : db.prepare(`
      INSERT INTO ledger_steps (
        session_id, step_idx, ts_ms, model_id, model_display,
        model_effort, orchestrator_role,
        fresh_input, cache_write, cache_read, visible_output, thinking,
        billed_output, total_tokens, context_tokens, delta_context, cache_hit_rate,
        ttft_ms, decode_ms, latency_ms, tps_e2e, tps_decode,
        speed_regime_used, filter_reason, cache_event, compacted, is_fork_deduped,
        account_id, fp_hash, attr_source,
        cost_usd_est, cache_saved_usd_est, wasted_tokens_est
      ) VALUES (
        ?, ?, ?, ?, ?,
        ?, ?,
        ?, ?, ?, ?, ?,
        ?, ?, ?, ?, ?,
        ?, ?, ?, ?, ?,
        ?, ?, ?, ?, ?,
        ?, ?, ?,
        ?, ?, ?
      )
      ON CONFLICT(session_id, step_idx) DO UPDATE SET
        ts_ms = excluded.ts_ms,
        model_id = excluded.model_id,
        model_display = excluded.model_display,
        model_effort = excluded.model_effort,
        orchestrator_role = excluded.orchestrator_role,
        fresh_input = excluded.fresh_input,
        cache_write = excluded.cache_write,
        cache_read = excluded.cache_read,
        visible_output = excluded.visible_output,
        thinking = excluded.thinking,
        billed_output = excluded.billed_output,
        total_tokens = excluded.total_tokens,
        context_tokens = excluded.context_tokens,
        delta_context = excluded.delta_context,
        cache_hit_rate = excluded.cache_hit_rate,
        ttft_ms = excluded.ttft_ms,
        decode_ms = excluded.decode_ms,
        latency_ms = excluded.latency_ms,
        tps_e2e = excluded.tps_e2e,
        tps_decode = excluded.tps_decode,
        speed_regime_used = excluded.speed_regime_used,
        filter_reason = excluded.filter_reason,
        cache_event = excluded.cache_event,
        compacted = excluded.compacted,
        is_fork_deduped = excluded.is_fork_deduped,
        cost_usd_est = excluded.cost_usd_est,
        cache_saved_usd_est = excluded.cache_saved_usd_est,
        wasted_tokens_est = excluded.wasted_tokens_est
    `);
  const stmtUpdateStepCost = readOnly
    ? null
    : db.prepare(`
      UPDATE ledger_steps
      SET cost_usd_est = ?, cache_saved_usd_est = ?
      WHERE session_id = ? AND step_idx = ?
    `);
  const stmtAssignSessionSteps = readOnly
    ? null
    : db.prepare(`
      UPDATE ledger_steps
      SET account_id = ?, attr_source = ?
      WHERE session_id = ?
    `);
  const stmtAssignStepRange = readOnly
    ? null
    : db.prepare(`
      UPDATE ledger_steps
      SET account_id = ?, attr_source = ?
      WHERE session_id = ? AND step_idx >= ? AND step_idx <= ?
    `);
  const stmtCountDistinctClaim = readOnly
    ? null
    : db.prepare(`
      SELECT COUNT(DISTINCT session_id) AS cnt
      FROM ledger_steps
      WHERE (fp_hash = ? AND (account_id = ? OR attr_source = 'draft_fp'))
         OR account_id = ?
    `);
  const stmtClaimFingerprint = readOnly
    ? null
    : db.prepare(`
      UPDATE ledger_steps
      SET account_id = ?,
          attr_source = 'auto_fp',
          fp_hash = COALESCE(fp_hash, ?)
      WHERE (fp_hash = ? AND (account_id = ? OR attr_source = 'draft_fp'))
         OR account_id = ?
    `);
  const stmtDistinctNonDraftAccounts = hasLedgerSteps
    ? db.prepare(`
      SELECT DISTINCT account_id
      FROM ledger_steps
      WHERE account_id != 'unattributed' AND account_id NOT LIKE 'draft:%'
    `)
    : null;

  // session_events statements
  const stmtInsertEvent = readOnly
    ? null
    : db.prepare(`
      INSERT OR IGNORE INTO session_events (
        session_id, event_type, ts_ms, step_idx, event_key, detail_json
      ) VALUES (?, ?, ?, ?, ?, ?)
    `);
  const stmtGetSessionEvents = hasSessionEvents
    ? db.prepare(`
      SELECT session_id, event_type, ts_ms, step_idx, event_key, detail_json
      FROM session_events
      WHERE session_id = ?
      ORDER BY ts_ms ASC, id ASC
    `)
    : null;
  const stmtDeleteEventsByType = readOnly
    ? null
    : db.prepare('DELETE FROM session_events WHERE session_id = ? AND event_type = ?');

  // session_annotations statements
  const stmtGetAllAnnotations = hasSessionAnnotations
    ? db.prepare(`
      SELECT session_id, tags_json, note, pinned, exclude_from_totals, updated_at_ms
      FROM session_annotations
    `)
    : null;
  const stmtGetAnnotation = hasSessionAnnotations
    ? db.prepare(`
      SELECT session_id, tags_json, note, pinned, exclude_from_totals, updated_at_ms
      FROM session_annotations
      WHERE session_id = ?
    `)
    : null;
  const stmtUpsertAnnotation = readOnly
    ? null
    : db.prepare(`
      INSERT INTO session_annotations (
        session_id, tags_json, note, pinned, exclude_from_totals, updated_at_ms
      ) VALUES (?, ?, ?, ?, ?, ?)
      ON CONFLICT(session_id) DO UPDATE SET
        tags_json = excluded.tags_json,
        note = excluded.note,
        pinned = excluded.pinned,
        exclude_from_totals = excluded.exclude_from_totals,
        updated_at_ms = excluded.updated_at_ms
    `);

  function getMeta(key) {
    try {
      const row = stmtGetMeta.get(key);
      return row ? String(row.value) : null;
    } catch {
      return null;
    }
  }

  function setMeta(key, value) {
    if (readOnly) return;
    stmtSetMeta.run(String(key), String(value));
  }

  function ensureLedgerBaseline(nowMs, explicitFirstEnableMs = null) {
    const existingRaw = getMeta('first_ledger_enable_ms');
    if (existingRaw !== null) {
      const parsed = Number(existingRaw);
      if (Number.isFinite(parsed) && parsed > 0) {
        return { firstLedgerEnableMs: parsed, isFirstBuild: false };
      }
    }
    const baseline = Number.isFinite(explicitFirstEnableMs) && explicitFirstEnableMs > 0
      ? Math.floor(explicitFirstEnableMs)
      : Math.floor(nowMs);
    if (!readOnly) {
      setMeta('schema_version', SCHEMA_VERSION);
      setMeta('parser_version', PARSER_VERSION);
      setMeta('first_ledger_enable_ms', String(baseline));
    }
    return { firstLedgerEnableMs: baseline, isFirstBuild: true };
  }

  function syncActiveAccountMeta(activeAccountId, nowMs) {
    const cleanId = typeof activeAccountId === 'string' ? activeAccountId.trim() : '';
    const prevId = getMeta('last_active_account_id') ?? '';
    const prevSinceRaw = getMeta('active_account_since_ms');
    const prevSince = prevSinceRaw !== null && Number.isFinite(Number(prevSinceRaw)) ? Number(prevSinceRaw) : 0;

    if (cleanId !== prevId) {
      const sinceMs = cleanId ? Math.floor(nowMs) : 0;
      if (!readOnly) {
        setMeta('last_active_account_id', cleanId);
        setMeta('active_account_since_ms', String(sinceMs));
      }
      return { activeAccountId: cleanId, activeAccountSinceMs: sinceMs };
    }
    return { activeAccountId: cleanId, activeAccountSinceMs: prevSince };
  }

  const stmtGetCachedSessionParentMeta = db.prepare(
    hasSessionAnnotations
      ? `SELECT cs.session_id,
                json_extract(cs.session_json, '$.saved_parent_session_id') AS saved_parent_session_id,
                json_extract(cs.session_json, '$.parent_ref_uuids') AS parent_ref_uuids_json,
                COALESCE(json_extract(cs.session_json, '$.last_modified_ms'), cs.updated_at_ms, 0) AS last_modified_ms,
                ${hasV2CachedCols ? 'cs.source_present' : '1 AS source_present'},
                COALESCE(sa.exclude_from_totals, 0) AS exclude_from_totals
         FROM cached_sessions cs
         LEFT JOIN session_annotations sa ON sa.session_id = cs.session_id`
      : `SELECT cs.session_id,
                json_extract(cs.session_json, '$.saved_parent_session_id') AS saved_parent_session_id,
                json_extract(cs.session_json, '$.parent_ref_uuids') AS parent_ref_uuids_json,
                COALESCE(json_extract(cs.session_json, '$.last_modified_ms'), cs.updated_at_ms, 0) AS last_modified_ms,
                ${hasV2CachedCols ? 'cs.source_present' : '1 AS source_present'},
                0 AS exclude_from_totals
         FROM cached_sessions cs`,
  );

  const stmtGetAllTtlObservations = db.prepare(
    hasSessionAnnotations
      ? `SELECT cs.session_id,
                json_extract(cs.context_json, '$.ttl_observations') AS obs_json,
                COALESCE(sa.exclude_from_totals, 0) AS exclude_from_totals
         FROM cached_sessions cs
         LEFT JOIN session_annotations sa ON sa.session_id = cs.session_id`
      : `SELECT cs.session_id,
                json_extract(cs.context_json, '$.ttl_observations') AS obs_json,
                0 AS exclude_from_totals
         FROM cached_sessions cs`,
  );

  const stmtGetLedgerAccountModelAgg = hasLedgerSteps
    ? db.prepare(
      hasSessionAnnotations
        ? `SELECT ls.account_id,
                  COALESCE(ls.fp_hash, '') AS fp_hash,
                  ls.model_id,
                  COUNT(*) AS steps_count,
                  COALESCE(SUM(ls.total_tokens), 0) AS total_tokens,
                  COALESCE(SUM(CASE WHEN ls.cost_usd_est > 0 THEN ls.cost_usd_est ELSE 0 END), 0.0) AS cost_usd_est,
                  MIN(CASE WHEN ls.ts_ms > 0 THEN ls.ts_ms ELSE NULL END) AS first_seen_ms,
                  MAX(CASE WHEN ls.ts_ms > 0 THEN ls.ts_ms ELSE 0 END) AS last_seen_ms
           FROM ledger_steps ls
           LEFT JOIN session_annotations sa ON sa.session_id = ls.session_id
           WHERE ls.is_fork_deduped = 0
             AND COALESCE(sa.exclude_from_totals, 0) = 0
           GROUP BY ls.account_id, COALESCE(ls.fp_hash, ''), ls.model_id`
        : `SELECT ls.account_id,
                  COALESCE(ls.fp_hash, '') AS fp_hash,
                  ls.model_id,
                  COUNT(*) AS steps_count,
                  COALESCE(SUM(ls.total_tokens), 0) AS total_tokens,
                  COALESCE(SUM(CASE WHEN ls.cost_usd_est > 0 THEN ls.cost_usd_est ELSE 0 END), 0.0) AS cost_usd_est,
                  MIN(CASE WHEN ls.ts_ms > 0 THEN ls.ts_ms ELSE NULL END) AS first_seen_ms,
                  MAX(CASE WHEN ls.ts_ms > 0 THEN ls.ts_ms ELSE 0 END) AS last_seen_ms
           FROM ledger_steps ls
           WHERE ls.is_fork_deduped = 0
           GROUP BY ls.account_id, COALESCE(ls.fp_hash, ''), ls.model_id`,
    )
    : null;

  const stmtGetLedgerUnattributedSessions = hasLedgerSteps
    ? db.prepare(
      hasSessionAnnotations
        ? `SELECT DISTINCT ls.session_id, ls.account_id
           FROM ledger_steps ls
           LEFT JOIN session_annotations sa ON sa.session_id = ls.session_id
           WHERE ls.is_fork_deduped = 0
             AND COALESCE(sa.exclude_from_totals, 0) = 0`
        : `SELECT DISTINCT ls.session_id, ls.account_id
           FROM ledger_steps ls
           WHERE ls.is_fork_deduped = 0`,
    )
    : null;

  const stmtGetEmptySessionIds = hasLedgerSteps
    ? db.prepare(
      hasSessionAnnotations
        ? `SELECT cs.session_id,
                  COALESCE(sattr.account_id, 'unattributed') AS fallback_account_id
           FROM cached_sessions cs
           LEFT JOIN session_annotations sa ON sa.session_id = cs.session_id
           LEFT JOIN session_attribution sattr ON sattr.session_id = cs.session_id
           WHERE COALESCE(sa.exclude_from_totals, 0) = 0
             AND NOT EXISTS (
               SELECT 1 FROM ledger_steps ls
               WHERE ls.session_id = cs.session_id AND ls.is_fork_deduped = 0
             )`
        : `SELECT cs.session_id,
                  COALESCE(sattr.account_id, 'unattributed') AS fallback_account_id
           FROM cached_sessions cs
           LEFT JOIN session_attribution sattr ON sattr.session_id = cs.session_id
           WHERE NOT EXISTS (
             SELECT 1 FROM ledger_steps ls
             WHERE ls.session_id = cs.session_id AND ls.is_fork_deduped = 0
           )`,
    )
    : null;

  const stmtGetLedgerStepsForAccount = hasLedgerSteps
    ? db.prepare(
      hasSessionAnnotations
        ? `SELECT ls.ts_ms, ls.model_id, ls.total_tokens, ls.cost_usd_est, ls.account_id, ls.is_fork_deduped
           FROM ledger_steps ls
           LEFT JOIN session_annotations sa ON sa.session_id = ls.session_id
           WHERE ls.is_fork_deduped = 0
             AND COALESCE(sa.exclude_from_totals, 0) = 0
             AND ls.account_id = ?
           ORDER BY ls.ts_ms ASC, ls.step_idx ASC`
        : `SELECT ls.ts_ms, ls.model_id, ls.total_tokens, ls.cost_usd_est, ls.account_id, ls.is_fork_deduped
           FROM ledger_steps ls
           WHERE ls.is_fork_deduped = 0
             AND ls.account_id = ?
           ORDER BY ls.ts_ms ASC, ls.step_idx ASC`,
    )
    : null;

  const stmtGetLedgerRecentSpeedRows = hasLedgerSteps
    ? db.prepare(
      hasSessionAnnotations
        ? `SELECT ls.ts_ms, ls.visible_output, ls.thinking, ls.billed_output, ls.total_tokens,
                  ls.ttft_ms, ls.decode_ms, ls.latency_ms, ls.tps_e2e, ls.tps_decode,
                  ls.filter_reason, ls.is_fork_deduped
           FROM ledger_steps ls
           LEFT JOIN session_annotations sa ON sa.session_id = ls.session_id
           WHERE ls.is_fork_deduped = 0
             AND COALESCE(sa.exclude_from_totals, 0) = 0
             AND ls.ts_ms >= ?
           ORDER BY ls.ts_ms ASC`
        : `SELECT ls.ts_ms, ls.visible_output, ls.thinking, ls.billed_output, ls.total_tokens,
                  ls.ttft_ms, ls.decode_ms, ls.latency_ms, ls.tps_e2e, ls.tps_decode,
                  ls.filter_reason, ls.is_fork_deduped
           FROM ledger_steps ls
           WHERE ls.is_fork_deduped = 0
             AND ls.ts_ms >= ?
           ORDER BY ls.ts_ms ASC`,
    )
    : null;

  const stmtGetLedgerLatestValidSpeedRows = hasLedgerSteps
    ? db.prepare(
      hasSessionAnnotations
        ? `SELECT ls.ts_ms, ls.visible_output, ls.thinking, ls.billed_output, ls.total_tokens,
                  ls.ttft_ms, ls.decode_ms, ls.latency_ms, ls.tps_e2e, ls.tps_decode,
                  ls.filter_reason, ls.is_fork_deduped
           FROM ledger_steps ls
           LEFT JOIN session_annotations sa ON sa.session_id = ls.session_id
           WHERE ls.is_fork_deduped = 0
             AND COALESCE(sa.exclude_from_totals, 0) = 0
             AND (ls.tps_e2e IS NOT NULL OR ls.tps_decode IS NOT NULL)
           ORDER BY ls.ts_ms DESC
           LIMIT ?`
        : `SELECT ls.ts_ms, ls.visible_output, ls.thinking, ls.billed_output, ls.total_tokens,
                  ls.ttft_ms, ls.decode_ms, ls.latency_ms, ls.tps_e2e, ls.tps_decode,
                  ls.filter_reason, ls.is_fork_deduped
           FROM ledger_steps ls
           WHERE ls.is_fork_deduped = 0
             AND (ls.tps_e2e IS NOT NULL OR ls.tps_decode IS NOT NULL)
           ORDER BY ls.ts_ms DESC
           LIMIT ?`,
    )
    : null;

  function getAllCachedMeta() {
    const map = new Map();
    let rows = [];
    try {
      rows = stmtGetAllCachedMeta.all();
    } catch {
      return map;
    }
    for (const row of rows) {
      map.set(row.session_id, row);
    }
    return map;
  }

  function getCachedSessionMeta(sessionId) {
    try {
      return stmtGetCachedMetaById.get(sessionId) || null;
    } catch {
      return null;
    }
  }

  function getAllCachedSessions() {
    const map = new Map();
    let rows = [];
    try {
      rows = stmtGetAllCached.all();
    } catch {
      return map;
    }
    for (const row of rows) {
      map.set(row.session_id, row);
    }
    return map;
  }

  function getCachedSession(sessionId) {
    try {
      return stmtGetCached.get(sessionId) || null;
    } catch {
      return null;
    }
  }

  function upsertCachedSession(entry) {
    if (readOnly) return;
    stmtUpsertCached.run(
      entry.session_id,
      Number(entry.db_mtime_ms || 0),
      Math.trunc(Number(entry.db_size_bytes || 0)),
      Number(entry.wal_mtime_ms || 0),
      Math.trunc(Number(entry.wal_size_bytes || 0)),
      Number(entry.transcript_mtime_ms || 0),
      Math.trunc(Number(entry.transcript_size_bytes || 0)),
      String(entry.pricing_sig || ''),
      String(entry.parser_version || PARSER_VERSION),
      typeof entry.session_json === 'string' ? entry.session_json : JSON.stringify(entry.session_json ?? {}),
      typeof entry.steps_json === 'string' ? entry.steps_json : JSON.stringify(entry.steps_json ?? []),
      typeof entry.context_json === 'string' ? entry.context_json : JSON.stringify(entry.context_json ?? {}),
      Math.trunc(Number(entry.updated_at_ms || Date.now())),
      entry.source_present === undefined ? 1 : (entry.source_present ? 1 : 0),
      String(entry.lifecycle_state || 'idle'),
      String(entry.project_id || ''),
      entry.archived_at_ms !== null && entry.archived_at_ms !== undefined && Number.isFinite(Number(entry.archived_at_ms))
        ? Math.trunc(Number(entry.archived_at_ms))
        : null,
      entry.deleted_detected_at_ms !== null && entry.deleted_detected_at_ms !== undefined && Number.isFinite(Number(entry.deleted_detected_at_ms))
        ? Math.trunc(Number(entry.deleted_detected_at_ms))
        : null,
    );
  }

  function updateCachedSessionLifecycle(sessionId, patch = {}) {
    if (readOnly || !sessionId) return;
    const existing = getCachedSessionMeta(sessionId);
    if (!existing) return;
    const sourcePresent = patch.source_present !== undefined
      ? (patch.source_present ? 1 : 0)
      : Number(existing.source_present ?? 1);
    const lifecycleState = patch.lifecycle_state !== undefined
      ? String(patch.lifecycle_state || 'idle')
      : String(existing.lifecycle_state || 'idle');
    const projectId = patch.project_id !== undefined
      ? String(patch.project_id || '')
      : String(existing.project_id || '');
    const archivedAtMs = patch.archived_at_ms !== undefined
      ? (patch.archived_at_ms === null ? null : Math.trunc(Number(patch.archived_at_ms)))
      : (existing.archived_at_ms === null || existing.archived_at_ms === undefined ? null : Math.trunc(Number(existing.archived_at_ms)));
    const deletedDetectedAtMs = patch.deleted_detected_at_ms !== undefined
      ? (patch.deleted_detected_at_ms === null ? null : Math.trunc(Number(patch.deleted_detected_at_ms)))
      : (existing.deleted_detected_at_ms === null || existing.deleted_detected_at_ms === undefined ? null : Math.trunc(Number(existing.deleted_detected_at_ms)));
    const updatedAtMs = patch.updated_at_ms !== undefined
      ? Math.trunc(Number(patch.updated_at_ms))
      : Math.trunc(Number(existing.updated_at_ms || Date.now()));
    stmtUpdateCachedLifecycle.run(
      sourcePresent,
      lifecycleState,
      projectId,
      archivedAtMs,
      deletedDetectedAtMs,
      updatedAtMs,
      sessionId,
    );
  }

  function recordSessionEvent({
    session_id,
    event_type,
    ts_ms = 0,
    step_idx = -1,
    event_key = '',
    detail = {},
  }) {
    if (readOnly || !session_id || !event_type) return false;
    const detailJson = typeof detail === 'string' ? detail : JSON.stringify(detail ?? {});
    const res = stmtInsertEvent.run(
      String(session_id),
      String(event_type),
      toNonNegInt(ts_ms, 0),
      toSignedInt(step_idx, -1),
      String(event_key ?? ''),
      detailJson,
    );
    return Number(res?.changes || 0) > 0;
  }

  function getSessionEvents(sessionId) {
    if (!stmtGetSessionEvents || !sessionId) return [];
    try {
      return stmtGetSessionEvents.all(String(sessionId));
    } catch {
      return [];
    }
  }

  function replaceSessionAccountSwitchEvents(sessionId, events = []) {
    if (readOnly || !sessionId) return;
    stmtDeleteEventsByType.run(String(sessionId), 'account_switched');
    for (const ev of events) {
      if (!ev || typeof ev !== 'object') continue;
      recordSessionEvent({
        session_id: sessionId,
        event_type: 'account_switched',
        ts_ms: ev.ts_ms ?? 0,
        step_idx: ev.step_idx ?? -1,
        event_key: ev.event_key ?? '',
        detail: ev.detail ?? {},
      });
    }
  }

  function replaceSessionModelSwitchEvents(sessionId, events = []) {
    if (readOnly || !sessionId) return;
    stmtDeleteEventsByType.run(String(sessionId), 'model_switched');
    for (const ev of events) {
      if (!ev || typeof ev !== 'object') continue;
      recordSessionEvent({
        session_id: sessionId,
        event_type: 'model_switched',
        ts_ms: ev.ts_ms ?? 0,
        step_idx: ev.step_idx ?? -1,
        event_key: ev.event_key ?? '',
        detail: ev.detail ?? {},
      });
    }
  }

  /**
   * Soft-archive missing host `.db` sessions instead of hard-deleting them (`Contract §8.1`).
   * Marks `source_present = 0`, `lifecycle_state = 'deleted_by_host'`, records `deleted_detected_at_ms`,
   * and inserts a deduplicated `deleted_by_host` lifecycle event.
   */
  function markMissingSessionsDeleted(activeSessionIdSet, nowMs = Date.now()) {
    if (readOnly) return 0;
    const ts = toNonNegInt(nowMs, Date.now());
    const rows = stmtGetAllCachedMeta.all();
    let marked = 0;
    for (const row of rows) {
      if (Number(row.source_present) === 1 && !activeSessionIdSet.has(row.session_id)) {
        const deletedAt = row.deleted_detected_at_ms !== null && row.deleted_detected_at_ms !== undefined
          ? toNonNegInt(row.deleted_detected_at_ms, ts)
          : ts;
        stmtMarkDeleted.run(deletedAt, ts, row.session_id);
        recordSessionEvent({
          session_id: row.session_id,
          event_type: 'deleted_by_host',
          ts_ms: deletedAt,
          step_idx: -1,
          event_key: `deleted:${deletedAt}`,
          detail: {},
        });
        marked += 1;
      }
    }
    return marked;
  }

  function invalidatePresentCachedSessions() {
    if (readOnly) return 0;
    const res = stmtInvalidatePresent.run();
    return Number(res?.changes || 0);
  }

  function countArchivedSessions() {
    if (!stmtCountArchived) return 0;
    try {
      const row = stmtCountArchived.get();
      return toNonNegInt(row?.cnt, 0);
    } catch {
      return 0;
    }
  }

  function clearCachedSessions() {
    if (readOnly) return;
    stmtClearCached.run();
  }

  function getAllLedgerSteps() {
    if (!stmtGetAllLedgerSteps) return [];
    try {
      return stmtGetAllLedgerSteps.all();
    } catch {
      return [];
    }
  }

  function getSessionLedgerSteps(sessionId) {
    if (!stmtGetSessionLedgerSteps || !sessionId) return [];
    try {
      return stmtGetSessionLedgerSteps.all(String(sessionId));
    } catch {
      return [];
    }
  }

  function getCachedSessionParentMeta() {
    try {
      const rows = stmtGetCachedSessionParentMeta.all();
      return rows.map(r => {
        let parentRefUuids = [];
        if (typeof r.parent_ref_uuids_json === 'string' && r.parent_ref_uuids_json.trim()) {
          try {
            const parsed = JSON.parse(r.parent_ref_uuids_json);
            if (Array.isArray(parsed)) {
              parentRefUuids = parsed.filter(u => typeof u === 'string' && u.trim());
            }
          } catch {
            parentRefUuids = [];
          }
        }
        return {
          session_id: String(r.session_id || ''),
          saved_parent_session_id: typeof r.saved_parent_session_id === 'string' && r.saved_parent_session_id.trim()
            ? r.saved_parent_session_id.trim()
            : null,
          parent_ref_uuids: parentRefUuids,
          last_modified_ms: toNonNegInt(r.last_modified_ms, 0),
          source_present: Number(r.source_present ?? 1) !== 0,
          exclude_from_totals: Number(r.exclude_from_totals ?? 0) !== 0,
        };
      });
    } catch {
      return [];
    }
  }

  function getAllTtlObservations({ activeSessionIdSet = null, includeExcluded = false } = {}) {
    const out = [];
    try {
      const rows = stmtGetAllTtlObservations.all();
      for (const r of rows) {
        if (!includeExcluded && Number(r.exclude_from_totals ?? 0) !== 0) continue;
        if (activeSessionIdSet instanceof Set && !activeSessionIdSet.has(String(r.session_id))) continue;
        if (typeof r.obs_json !== 'string' || !r.obs_json.trim()) continue;
        try {
          const parsed = JSON.parse(r.obs_json);
          if (Array.isArray(parsed)) {
            for (const obs of parsed) out.push(obs);
          }
        } catch {
          // Ignore malformed observation payload.
        }
      }
    } catch {
      return [];
    }
    return out;
  }

  function getLedgerAccountModelAggregates() {
    if (!stmtGetLedgerAccountModelAgg) return [];
    try {
      return stmtGetLedgerAccountModelAgg.all();
    } catch {
      return [];
    }
  }

  function getLedgerSessionAccountPairs() {
    if (!stmtGetLedgerUnattributedSessions) return [];
    try {
      return stmtGetLedgerUnattributedSessions.all();
    } catch {
      return [];
    }
  }

  function getEmptySessionsMeta() {
    if (!stmtGetEmptySessionIds) return [];
    try {
      return stmtGetEmptySessionIds.all();
    } catch {
      return [];
    }
  }

  function getLedgerStepsForAccount(accountId) {
    if (!stmtGetLedgerStepsForAccount || !accountId) return [];
    try {
      return stmtGetLedgerStepsForAccount.all(String(accountId));
    } catch {
      return [];
    }
  }

  function getLedgerRecentSpeedRows(sinceMs) {
    if (!stmtGetLedgerRecentSpeedRows) return [];
    try {
      const cutoff = Number.isFinite(Number(sinceMs)) ? Math.floor(Number(sinceMs)) : 0;
      return stmtGetLedgerRecentSpeedRows.all(cutoff);
    } catch {
      return [];
    }
  }

  function getLedgerLatestValidSpeedRows(limit = 20) {
    if (!stmtGetLedgerLatestValidSpeedRows) return [];
    try {
      const lim = Math.max(1, Math.min(200, Math.trunc(Number(limit) || 20)));
      return stmtGetLedgerLatestValidSpeedRows.all(lim);
    } catch {
      return [];
    }
  }

  /**
   * Upsert a step into the authoritative `ledger_steps` table.
   * CRITICAL: `ON CONFLICT(session_id, step_idx)` NEVER overwrites `account_id`, `fp_hash`, or `attr_source`.
   */
  function upsertLedgerStep(row) {
    if (readOnly || !row || !row.session_id) return;
    const freshInput = toNonNegInt(row.fresh_input, 0);
    const cacheWrite = toNonNegInt(row.cache_write, 0);
    const cacheRead = toNonNegInt(row.cache_read, 0);
    const thinking = toNonNegInt(row.thinking, 0);
    const rawBilled = toNonNegInt(row.billed_output, 0);
    const visibleOutput = row.visible_output !== undefined && row.visible_output !== null
      ? toNonNegInt(row.visible_output, 0)
      : Math.max(0, rawBilled - Math.min(thinking, rawBilled));
    const billedOutput = rawBilled > 0 ? rawBilled : (visibleOutput + thinking);
    const totalTokens = row.total_tokens !== undefined && row.total_tokens !== null
      ? toNonNegInt(row.total_tokens, freshInput + cacheWrite + cacheRead + visibleOutput + thinking)
      : (freshInput + cacheWrite + cacheRead + visibleOutput + thinking);
    const contextTokens = row.context_tokens !== undefined && row.context_tokens !== null
      ? toNonNegInt(row.context_tokens, freshInput + cacheWrite + cacheRead)
      : (freshInput + cacheWrite + cacheRead);
    const cacheHitRate = toFiniteOrNull(row.cache_hit_rate) ?? computeCacheHitRate(freshInput, cacheWrite, cacheRead);
    const stepIdx = toNonNegInt(row.step_idx ?? row.step_index ?? row.idx, 0);
    const accId = typeof row.account_id === 'string' && row.account_id.trim()
      ? row.account_id.trim()
      : 'unattributed';
    const fpHash = typeof row.fp_hash === 'string' && row.fp_hash.trim()
      ? row.fp_hash.trim().toLowerCase()
      : null;
    const attrSource = typeof row.attr_source === 'string' && row.attr_source.trim()
      ? row.attr_source.trim()
      : 'historical_unattributed';

    stmtUpsertLedgerStep.run(
      String(row.session_id),
      stepIdx,
      toNonNegInt(row.ts_ms, 0),
      String(row.model_id || 'unknown'),
      String(row.model_display || 'Unknown'),
      typeof row.model_effort === 'string' ? row.model_effort.trim().toLowerCase() : '',
      typeof row.orchestrator_role === 'string' ? row.orchestrator_role.trim().toLowerCase() : '',
      freshInput,
      cacheWrite,
      cacheRead,
      visibleOutput,
      thinking,
      billedOutput,
      totalTokens,
      contextTokens,
      toSignedInt(row.delta_context, 0),
      cacheHitRate,
      toFiniteOrNull(row.ttft_ms),
      toFiniteOrNull(row.decode_ms),
      toFiniteOrNull(row.latency_ms),
      toFiniteOrNull(row.tps_e2e),
      toFiniteOrNull(row.tps_decode),
      typeof row.speed_regime_used === 'string' && row.speed_regime_used ? row.speed_regime_used : null,
      typeof row.filter_reason === 'string' && row.filter_reason ? row.filter_reason : null,
      typeof row.cache_event === 'string' && row.cache_event ? row.cache_event : null,
      row.compacted ? 1 : 0,
      row.is_fork_deduped ? 1 : 0,
      accId,
      fpHash,
      attrSource,
      Math.max(0, Number(row.cost_usd_est || 0) || 0),
      Math.max(0, Number(row.cache_saved_usd_est || 0) || 0),
      toNonNegInt(row.wasted_tokens_est, 0),
    );
  }

  function updateStepCost(sessionId, stepIdx, costUsd, cacheSavedUsd) {
    if (readOnly || !sessionId) return 0;
    const res = stmtUpdateStepCost.run(
      Math.max(0, Number(costUsd || 0) || 0),
      Math.max(0, Number(cacheSavedUsd || 0) || 0),
      String(sessionId),
      toNonNegInt(stepIdx, 0),
    );
    return Number(res?.changes || 0);
  }

  function assignSessionStepsAccount(sessionId, accountId, attrSource = 'manual') {
    if (readOnly || !sessionId) return 0;
    const cleanAcc = typeof accountId === 'string' && accountId.trim() ? accountId.trim() : 'unattributed';
    const cleanSrc = typeof attrSource === 'string' && attrSource.trim() ? attrSource.trim() : 'manual';
    const res = stmtAssignSessionSteps.run(cleanAcc, cleanSrc, String(sessionId));
    return Number(res?.changes || 0);
  }

  function assignStepRangeAccount(sessionId, startStepIdx, endStepIdx, accountId, attrSource = 'manual') {
    if (readOnly || !sessionId) return 0;
    const s = toSignedInt(startStepIdx, 0);
    const e = toSignedInt(endStepIdx, 0);
    const lo = Math.min(s, e);
    const hi = Math.max(s, e);
    const cleanAcc = typeof accountId === 'string' && accountId.trim() ? accountId.trim() : 'unattributed';
    const cleanSrc = typeof attrSource === 'string' && attrSource.trim() ? attrSource.trim() : 'manual';
    const res = stmtAssignStepRange.run(cleanAcc, cleanSrc, String(sessionId), lo, hi);
    return Number(res?.changes || 0);
  }

  function batchAssignStepsAccount({
    accountId,
    sessionIds = null,
    fromMs = null,
    toMs = null,
    onlyUnattributed = true,
  } = {}) {
    if (readOnly) return { updated_sessions: 0, updated_steps: 0, session_ids: [] };
    const cleanAcc = typeof accountId === 'string' && accountId.trim() ? accountId.trim() : 'unattributed';
    const clauses = [];
    const params = [];

    let hasFilter = false;
    if (Array.isArray(sessionIds)) {
      if (sessionIds.length === 0) {
        return { updated_sessions: 0, updated_steps: 0, session_ids: [] };
      }
      const placeholders = sessionIds.map(() => '?').join(', ');
      clauses.push(`session_id IN (${placeholders})`);
      for (const sid of sessionIds) params.push(String(sid));
      hasFilter = true;
    }
    if (fromMs !== null && fromMs !== undefined && Number.isFinite(Number(fromMs))) {
      clauses.push('ts_ms >= ?');
      params.push(Math.trunc(Number(fromMs)));
      hasFilter = true;
    }
    if (toMs !== null && toMs !== undefined && Number.isFinite(Number(toMs))) {
      clauses.push('ts_ms <= ?');
      params.push(Math.trunc(Number(toMs)));
      hasFilter = true;
    }
    if (!hasFilter) {
      return { updated_sessions: 0, updated_steps: 0, session_ids: [] };
    }
    if (onlyUnattributed !== false) {
      clauses.push("account_id = 'unattributed'");
    }

    const whereSql = clauses.join(' AND ');
    const matchedRows = db.prepare(`SELECT DISTINCT session_id FROM ledger_steps WHERE ${whereSql}`).all(...params);
    const matchedIds = matchedRows.map(r => String(r.session_id));
    if (matchedIds.length === 0) {
      return { updated_sessions: 0, updated_steps: 0, session_ids: [] };
    }
    const updRes = db.prepare(`UPDATE ledger_steps SET account_id = ?, attr_source = 'manual' WHERE ${whereSql}`)
      .run(cleanAcc, ...params);
    return {
      updated_sessions: matchedIds.length,
      updated_steps: Number(updRes?.changes || 0),
      session_ids: matchedIds,
    };
  }

  function claimFingerprintSteps(fpHash, accountId) {
    if (readOnly) return { updated_sessions: 0, updated_steps: 0, session_ids: [] };
    const cleanFp = typeof fpHash === 'string' ? fpHash.trim().toLowerCase() : '';
    const cleanAcc = typeof accountId === 'string' ? accountId.trim() : '';
    if (!cleanFp || !cleanAcc) {
      return { updated_sessions: 0, updated_steps: 0, session_ids: [] };
    }
    const draftId = `draft:${cleanFp.slice(0, 8)}`;
    const matchedRows = db.prepare(`
      SELECT DISTINCT session_id
      FROM ledger_steps
      WHERE (fp_hash = ? AND (account_id = ? OR attr_source = 'draft_fp'))
         OR account_id = ?
    `).all(cleanFp, draftId, draftId);
    const matchedIds = matchedRows.map(r => String(r.session_id));
    if (matchedIds.length === 0) {
      return { updated_sessions: 0, updated_steps: 0, session_ids: [] };
    }
    const countRow = stmtCountDistinctClaim.get(cleanFp, draftId, draftId);
    const updRes = stmtClaimFingerprint.run(cleanAcc, cleanFp, cleanFp, draftId, draftId);
    return {
      updated_sessions: toNonNegInt(countRow?.cnt, matchedIds.length),
      updated_steps: Number(updRes?.changes || 0),
      session_ids: matchedIds,
    };
  }

  function healMisattributedHistoricalSteps(firstLedgerEnableMs) {
    if (readOnly) return { updated_sessions: 0, updated_steps: 0, session_ids: [] };
    const baseline = Number(firstLedgerEnableMs);
    if (!Number.isFinite(baseline) || baseline <= 0) {
      return { updated_sessions: 0, updated_steps: 0, session_ids: [] };
    }
    const cutoff = Math.floor(baseline);
    const matchedRows = db.prepare(`
      SELECT DISTINCT session_id
      FROM ledger_steps
      WHERE attr_source IN ('auto_fp', 'draft_fp')
        AND ts_ms > 0
        AND ts_ms < ?
    `).all(cutoff);
    const matchedIds = matchedRows.map(r => String(r.session_id));
    if (matchedIds.length === 0) {
      return { updated_sessions: 0, updated_steps: 0, session_ids: [] };
    }
    const updRes = db.prepare(`
      UPDATE ledger_steps
      SET account_id = 'unattributed',
          fp_hash = NULL,
          attr_source = 'historical_unattributed'
      WHERE attr_source IN ('auto_fp', 'draft_fp')
        AND ts_ms > 0
        AND ts_ms < ?
    `).run(cutoff);
    return {
      updated_sessions: matchedIds.length,
      updated_steps: Number(updRes?.changes || 0),
      session_ids: matchedIds,
    };
  }

  function orphanDeletedAccountSteps(validAccountIds) {
    if (readOnly || !(validAccountIds instanceof Set)) {
      return { updated_sessions: 0, updated_steps: 0, session_ids: [] };
    }
    const rows = stmtDistinctNonDraftAccounts.all();
    const orphanedIds = rows
      .map(r => String(r.account_id || ''))
      .filter(id => id && id !== 'unattributed' && !id.startsWith('draft:') && !validAccountIds.has(id));
    if (orphanedIds.length === 0) {
      return { updated_sessions: 0, updated_steps: 0, session_ids: [] };
    }
    const placeholders = orphanedIds.map(() => '?').join(', ');
    const matchedRows = db.prepare(
      `SELECT DISTINCT session_id FROM ledger_steps WHERE account_id IN (${placeholders})`,
    ).all(...orphanedIds);
    const matchedIds = matchedRows.map(r => String(r.session_id));
    const updRes = db.prepare(
      `UPDATE ledger_steps SET account_id = 'unattributed', attr_source = 'orphaned' WHERE account_id IN (${placeholders})`,
    ).run(...orphanedIds);
    return {
      updated_sessions: matchedIds.length,
      updated_steps: Number(updRes?.changes || 0),
      session_ids: matchedIds,
    };
  }

  function orphanDeletedAccountAttributions(validAccountIds) {
    if (readOnly || !(validAccountIds instanceof Set)) return 0;
    const rows = stmtGetAllAttr.all();
    let updated = 0;
    for (const row of rows) {
      const accId = String(row.account_id || '');
      if (accId && accId !== 'unattributed' && !accId.startsWith('draft:') && !validAccountIds.has(accId)) {
        stmtUpsertAttr.run(row.session_id, 'unattributed', 'orphaned', Number(row.first_seen_ms) || 0);
        updated += 1;
      }
    }
    return updated;
  }

  function getAllAnnotations() {
    const map = new Map();
    if (!stmtGetAllAnnotations) return map;
    let rows = [];
    try {
      rows = stmtGetAllAnnotations.all();
    } catch {
      return map;
    }
    for (const row of rows) {
      map.set(String(row.session_id), normalizeAnnotationRow(row));
    }
    return map;
  }

  function getAnnotation(sessionId) {
    if (!stmtGetAnnotation || !sessionId) {
      return normalizeAnnotationRow(null);
    }
    try {
      const row = stmtGetAnnotation.get(String(sessionId));
      return normalizeAnnotationRow(row || null);
    } catch {
      return normalizeAnnotationRow(null);
    }
  }

  function upsertAnnotation(sessionId, patch = {}, nowMs = Date.now()) {
    if (readOnly || !sessionId) return normalizeAnnotationRow(null);
    const existing = getAnnotation(sessionId);
    const tags = patch.tags !== undefined ? patch.tags : existing.tags;
    const note = patch.note !== undefined ? String(patch.note) : existing.note;
    const pinned = patch.pinned !== undefined ? Boolean(patch.pinned) : existing.pinned;
    const excludeFromTotals = patch.exclude_from_totals !== undefined
      ? Boolean(patch.exclude_from_totals)
      : existing.exclude_from_totals;
    const updatedAtMs = toNonNegInt(nowMs, Date.now());
    stmtUpsertAnnotation.run(
      String(sessionId),
      JSON.stringify(Array.isArray(tags) ? tags : []),
      note,
      pinned ? 1 : 0,
      excludeFromTotals ? 1 : 0,
      updatedAtMs,
    );
    return {
      tags: Array.isArray(tags) ? tags.slice() : [],
      note,
      pinned,
      exclude_from_totals: excludeFromTotals,
      updated_at_ms: updatedAtMs,
    };
  }

  function getAllAttributions() {
    const map = new Map();
    let rows = [];
    try {
      rows = stmtGetAllAttr.all();
    } catch {
      return map;
    }
    for (const row of rows) {
      map.set(row.session_id, row);
    }
    return map;
  }

  function getAttribution(sessionId) {
    try {
      return stmtGetAttr.get(sessionId) || null;
    } catch {
      return null;
    }
  }

  /**
   * Honest local-opt account attribution (`决策008` §2):
   * 1. Manual overrides in `ledger.session_accounts[session_id]` ALWAYS win.
   * 2. Existing historical sessions (`mtime_ms < first_ledger_enable_ms`, or pre-existing on very first build)
   *    are recorded as `"unattributed"` and NEVER retroactively reassigned when `active_account_id` is enabled later.
   * 3. Already-attributed incremental sessions keep their recorded account when `active_account_id` changes later.
   * 4. Newly created sessions (or newly modified non-historical sessions created after `active_account_id` was set)
   *    while `active_account_id` is non-empty are attributed incrementally to `active_account_id`.
   */
  function resolveAndPersistAttribution({
    sessionId,
    dbMtimeMs,
    activeAccountId,
    activeAccountSinceMs = 0,
    ledgerSessionAccounts = null,
    validAccountIds = null,
    firstLedgerEnableMs,
    isFirstBuild = false,
    wasModified = false,
    nowMs = Date.now(),
  }) {
    const hasValidSet = validAccountIds instanceof Set;
    const rawActive = typeof activeAccountId === 'string' ? activeAccountId.trim() : '';
    const cleanActive = rawActive && (!hasValidSet || validAccountIds.has(rawActive)) ? rawActive : '';
    const existing = getAttribution(sessionId);
    const manualMap = ledgerSessionAccounts && typeof ledgerSessionAccounts === 'object' ? ledgerSessionAccounts : null;
    const hasManual = Boolean(
      manualMap &&
      Object.prototype.hasOwnProperty.call(manualMap, sessionId) &&
      typeof manualMap[sessionId] === 'string'
    );

    if (hasManual) {
      const rawManualId = manualMap[sessionId].trim() || 'unattributed';
      const firstSeen = existing ? (Number(existing.first_seen_ms) || Math.floor(nowMs)) : Math.floor(nowMs);
      if (rawManualId !== 'unattributed' && hasValidSet && !validAccountIds.has(rawManualId)) {
        if (!readOnly && (!existing || existing.account_id !== 'unattributed' || existing.source !== 'orphaned')) {
          stmtUpsertAttr.run(sessionId, 'unattributed', 'orphaned', firstSeen);
        }
        return { account_id: 'unattributed', source: 'orphaned', first_seen_ms: firstSeen };
      }
      if (!readOnly && (!existing || existing.account_id !== rawManualId || existing.source !== 'manual')) {
        stmtUpsertAttr.run(sessionId, rawManualId, 'manual', firstSeen);
      }
      return { account_id: rawManualId, source: 'manual', first_seen_ms: firstSeen };
    }

    if (existing) {
      if (existing.source === 'manual') {
        const firstSeen = Number(existing.first_seen_ms) || Math.floor(nowMs);
        if (!readOnly) {
          stmtUpsertAttr.run(sessionId, 'unattributed', 'unattributed', firstSeen);
        }
        return { account_id: 'unattributed', source: 'unattributed', first_seen_ms: firstSeen };
      }

      if (existing.account_id && existing.account_id !== 'unattributed') {
        if (hasValidSet && !validAccountIds.has(existing.account_id)) {
          const firstSeen = Number(existing.first_seen_ms) || Math.floor(nowMs);
          if (!readOnly) {
            stmtUpsertAttr.run(sessionId, 'unattributed', 'orphaned', firstSeen);
          }
          return { account_id: 'unattributed', source: 'orphaned', first_seen_ms: firstSeen };
        }
        return {
          account_id: existing.account_id,
          source: existing.source,
          first_seen_ms: Number(existing.first_seen_ms),
        };
      }

      // Existing unattributed row: NEVER retroactively reassign historical or orphaned sessions.
      if (
        existing.source !== 'historical' &&
        existing.source !== 'orphaned' &&
        cleanActive !== '' &&
        wasModified &&
        activeAccountSinceMs > 0 &&
        Number(existing.first_seen_ms) >= activeAccountSinceMs &&
        dbMtimeMs >= activeAccountSinceMs
      ) {
        const firstSeen = Number(existing.first_seen_ms) || Math.floor(nowMs);
        if (!readOnly) {
          stmtUpsertAttr.run(sessionId, cleanActive, 'incremental', firstSeen);
        }
        return { account_id: cleanActive, source: 'incremental', first_seen_ms: firstSeen };
      }

      return {
        account_id: 'unattributed',
        source: existing.source || 'unattributed',
        first_seen_ms: Number(existing.first_seen_ms),
      };
    }

    // First time observing this session_id in session_attribution.
    const isHistorical = isFirstBuild
      ? (dbMtimeMs <= firstLedgerEnableMs)
      : (dbMtimeMs < firstLedgerEnableMs);

    const firstSeen = Math.floor(nowMs);
    if (isHistorical || !cleanActive) {
      const source = isHistorical ? 'historical' : 'unattributed';
      if (!readOnly) {
        stmtUpsertAttr.run(sessionId, 'unattributed', source, firstSeen);
      }
      return { account_id: 'unattributed', source, first_seen_ms: firstSeen };
    }

    if (!readOnly) {
      stmtUpsertAttr.run(sessionId, cleanActive, 'incremental', firstSeen);
    }
    return { account_id: cleanActive, source: 'incremental', first_seen_ms: firstSeen };
  }

  function resolveAttributionReadOnly(sessionId, attrMap, ledgerSessionAccounts = null, validAccountIds = null) {
    const hasValidSet = validAccountIds instanceof Set;
    const normalizeValid = (id) => {
      const clean = typeof id === 'string' ? id.trim() : '';
      if (!clean || clean === 'unattributed') return 'unattributed';
      if (hasValidSet && !validAccountIds.has(clean)) return 'unattributed';
      return clean;
    };
    if (
      ledgerSessionAccounts &&
      typeof ledgerSessionAccounts === 'object' &&
      Object.prototype.hasOwnProperty.call(ledgerSessionAccounts, sessionId) &&
      typeof ledgerSessionAccounts[sessionId] === 'string'
    ) {
      return normalizeValid(ledgerSessionAccounts[sessionId]);
    }
    const existing = attrMap ? attrMap.get(sessionId) : getAttribution(sessionId);
    if (existing && existing.account_id) {
      return normalizeValid(existing.account_id);
    }
    return 'unattributed';
  }

  function setAttributionDirect(sessionId, accountId, source, firstSeenMs) {
    if (readOnly || !sessionId) return;
    const existing = getAttribution(sessionId);
    const fsMs = firstSeenMs !== undefined && firstSeenMs !== null
      ? toNonNegInt(firstSeenMs, Date.now())
      : (existing ? toNonNegInt(existing.first_seen_ms, Date.now()) : toNonNegInt(Date.now(), 0));
    stmtUpsertAttr.run(String(sessionId), String(accountId || 'unattributed'), String(source || 'manual'), fsMs);
  }

  function beginTransaction() {
    if (!readOnly) db.exec('BEGIN IMMEDIATE');
  }

  function commitTransaction() {
    if (!readOnly) db.exec('COMMIT');
  }

  function rollbackTransaction() {
    if (!readOnly) {
      try { db.exec('ROLLBACK'); } catch { /* ignore */ }
    }
  }

  function close() {
    try { db.close(); } catch { /* ignore */ }
  }

  return {
    db,
    readOnly,
    indexPath,
    getMeta,
    setMeta,
    ensureLedgerBaseline,
    syncActiveAccountMeta,
    getAllCachedMeta,
    getCachedSessionMeta,
    getAllCachedSessions,
    getCachedSession,
    getCachedSessionParentMeta,
    getAllTtlObservations,
    upsertCachedSession,
    updateCachedSessionLifecycle,
    markMissingSessionsDeleted,
    invalidatePresentCachedSessions,
    countArchivedSessions,
    clearCachedSessions,
    getAllLedgerSteps,
    getSessionLedgerSteps,
    getLedgerAccountModelAggregates,
    getLedgerSessionAccountPairs,
    getEmptySessionsMeta,
    getLedgerStepsForAccount,
    getLedgerRecentSpeedRows,
    getLedgerLatestValidSpeedRows,
    upsertLedgerStep,
    updateStepCost,
    assignSessionStepsAccount,
    assignStepRangeAccount,
    batchAssignStepsAccount,
    claimFingerprintSteps,
    healMisattributedHistoricalSteps,
    orphanDeletedAccountSteps,
    orphanDeletedAccountAttributions,
    recordSessionEvent,
    getSessionEvents,
    replaceSessionAccountSwitchEvents,
    replaceSessionModelSwitchEvents,
    getAllAnnotations,
    getAnnotation,
    upsertAnnotation,
    getAllAttributions,
    getAttribution,
    setAttributionDirect,
    resolveAndPersistAttribution,
    resolveAttributionReadOnly,
    beginTransaction,
    commitTransaction,
    rollbackTransaction,
    close,
  };
}
