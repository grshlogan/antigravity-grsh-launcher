// Integration tests for Antigravity-Control v0.7.0 usage telemetry:
// store.mjs (SQLite incremental cache, index.lock, honest local-opt attribution),
// index.mjs (dashboard, session, overlay, rebuild, export, subagents, family share),
// and cli.mjs (all 5 subcommands via real child process, single-line UTF-8 JSON contract,
// < 8 KB overlay snapshot, zero raw prose/secrets in exports, zero host DB mutation).

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { describe, it, after } from 'node:test';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

import {
  withIndexLock,
  openUsageIndex,
  atomicWriteJson,
  INDEX_FILENAME,
  OVERLAY_SNAPSHOT_FILENAME,
  ACCOUNT_STATS_FILENAME,
} from '../store.mjs';
import {
  resolveAppStateDir,
  isValidFingerprint,
  computeCanonicalFingerprint,
  detectCurrentFingerprint,
} from '../fingerprint.mjs';
import {
  getUsageDashboard,
  getUsageSession,
  refreshOverlaySnapshot,
  rebuildUsageIndex,
  exportUsageData,
  assignUsageSteps,
  restoreUsageSessionAttribution,
  resetUsageLedger,
  batchAssignUsageAccount,
  claimUsageFingerprint,
  saveUsageAnnotation,
} from '../index.mjs';
import { estimateTtlProfile } from '../cache.mjs';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const CLI_PATH = path.resolve(__dirname, '..', 'cli.mjs');

const tempDirs = [];
function makeTempDir(prefix = 'ag-usage-s4-') {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
}

after(() => {
  for (const dir of tempDirs) {
    try {
      fs.rmSync(dir, { recursive: true, force: true });
    } catch {
      // Ignore transient Windows cleanup locks.
    }
  }
});

// --- Minimal protobuf wire encoder for synthetic Antigravity SQLite fixtures ---

function encodeVarint(value) {
  let n = BigInt(value);
  if (n < 0n) n = BigInt.asUintN(64, n);
  const bytes = [];
  while (n >= 0x80n) {
    bytes.push(Number((n & 0x7fn) | 0x80n));
    n >>= 7n;
  }
  bytes.push(Number(n));
  return Buffer.from(bytes);
}

function encodeVarintField(fieldNum, value) {
  const tag = encodeVarint((BigInt(fieldNum) << 3n) | 0n);
  return Buffer.concat([tag, encodeVarint(value)]);
}

function encodeBytesField(fieldNum, buf) {
  const payload = Buffer.isBuffer(buf) ? buf : Buffer.from(String(buf), 'utf8');
  const tag = encodeVarint((BigInt(fieldNum) << 3n) | 2n);
  return Buffer.concat([tag, encodeVarint(payload.length), payload]);
}

function encodeDuration(ms) {
  const secs = Math.floor(ms / 1000);
  const nanos = Math.round((ms % 1000) * 1_000_000);
  const parts = [];
  if (secs > 0) parts.push(encodeVarintField(1, secs));
  if (nanos > 0) parts.push(encodeVarintField(2, nanos));
  return Buffer.concat(parts);
}

function encodeTimestamp(tsMs) {
  const secs = Math.floor(tsMs / 1000);
  const nanos = Math.round((tsMs % 1000) * 1_000_000);
  const parts = [encodeVarintField(1, secs)];
  if (nanos > 0) parts.push(encodeVarintField(2, nanos));
  return Buffer.concat(parts);
}

function encodeStepUsage({
  modelEnum = 1,
  freshInput = 0,
  billedOutput = 0,
  cacheWrite = 0,
  cacheRead = 0,
  thinking = 0,
  visibleOutput = 0,
}) {
  const parts = [encodeVarintField(1, modelEnum)];
  if (freshInput > 0) parts.push(encodeVarintField(2, freshInput));
  if (billedOutput > 0) parts.push(encodeVarintField(3, billedOutput));
  if (cacheWrite > 0) parts.push(encodeVarintField(4, cacheWrite));
  if (cacheRead > 0) parts.push(encodeVarintField(5, cacheRead));
  if (thinking > 0) parts.push(encodeVarintField(9, thinking));
  if (visibleOutput > 0) parts.push(encodeVarintField(10, visibleOutput));
  return Buffer.concat(parts);
}

function encodeGenMetadataRow({
  usage,
  ttftMs = 600,
  decodeMs = 2400,
  baseModel = 'claude-sonnet-4-5',
  tieredModel = 'claude-sonnet-4-5',
  kv = {},
}) {
  const inner = [
    encodeBytesField(4, encodeStepUsage(usage)),
    encodeBytesField(11, encodeDuration(ttftMs)),
    encodeBytesField(12, encodeDuration(decodeMs)),
    encodeBytesField(19, baseModel),
    encodeBytesField(21, tieredModel),
  ];
  for (const [k, v] of Object.entries(kv)) {
    const entry = Buffer.concat([encodeBytesField(1, k), encodeBytesField(2, v)]);
    inner.push(encodeBytesField(20, entry));
  }
  return encodeBytesField(1, Buffer.concat(inner));
}

function encodeStepMetadata({ tsMs, genIdx = 0, sourceSession = '' }) {
  const refParts = [encodeVarintField(3, genIdx)];
  if (sourceSession) refParts.push(encodeBytesField(4, sourceSession));
  const parts = [];
  if (tsMs !== null && tsMs !== undefined) {
    parts.push(encodeBytesField(1, encodeTimestamp(tsMs)));
  }
  parts.push(encodeBytesField(20, Buffer.concat(refParts)));
  return Buffer.concat(parts);
}

function encodeStepPayloadFlags({ hasText = true, hasThinkingSummary = false, hasToolCall = false } = {}) {
  const inner = [];
  if (hasText) inner.push(encodeBytesField(1, 'ok'));
  if (hasThinkingSummary) inner.push(encodeBytesField(3, 'plan'));
  if (hasToolCall) inner.push(encodeBytesField(7, 'tool'));
  return encodeBytesField(20, Buffer.concat(inner));
}

function createSyntheticSessionDb(dbPath, stepsSpec, { mtimeMs = null } = {}) {
  fs.mkdirSync(path.dirname(dbPath), { recursive: true });
  if (fs.existsSync(dbPath)) {
    fs.unlinkSync(dbPath);
  }
  const db = new DatabaseSync(dbPath);
  try {
    db.exec(`
      CREATE TABLE steps (
        idx INTEGER PRIMARY KEY,
        step_type INTEGER NOT NULL,
        status INTEGER NOT NULL,
        metadata BLOB,
        step_payload BLOB
      );
      CREATE TABLE gen_metadata (
        idx INTEGER PRIMARY KEY,
        data BLOB
      );
    `);

    const insStep = db.prepare(
      'INSERT INTO steps (idx, step_type, status, metadata, step_payload) VALUES (?, ?, ?, ?, ?)',
    );
    const insGen = db.prepare('INSERT INTO gen_metadata (idx, data) VALUES (?, ?)');

    stepsSpec.forEach((spec, i) => {
      const idx = spec.idx ?? (i + 1) * 2;
      const genIdx = spec.genIdx ?? i;
      const genBlob = encodeGenMetadataRow({
        usage: {
          freshInput: spec.freshInput ?? 1000,
          cacheWrite: spec.cacheWrite ?? 200,
          cacheRead: spec.cacheRead ?? 4000,
          visibleOutput: spec.visibleOutput ?? 400,
          thinking: spec.thinking ?? 100,
          billedOutput: spec.billedOutput ?? ((spec.visibleOutput ?? 400) + (spec.thinking ?? 100)),
        },
        ttftMs: spec.ttftMs ?? 700,
        decodeMs: spec.decodeMs ?? 5000,
        baseModel: spec.baseModel ?? spec.model ?? 'claude-sonnet-4-5',
        tieredModel: spec.tieredModel ?? spec.model ?? 'claude-sonnet-4-5',
        kv: spec.kv ?? {},
      });
      insGen.run(genIdx, genBlob);
      const metaBlob = encodeStepMetadata({
        tsMs: spec.tsMs,
        genIdx,
        sourceSession: spec.sourceSession ?? '',
      });
      const payloadBlob = encodeStepPayloadFlags(spec.payloadFlags ?? { hasText: true });
      insStep.run(idx, 15, spec.status ?? 3, metaBlob, payloadBlob);
    });
  } finally {
    db.close();
  }

  if (mtimeMs !== null) {
    const dt = new Date(mtimeMs);
    fs.utimesSync(dbPath, dt, dt);
  }
}

function makeEmptyAppStateDir(root) {
  const dir = path.join(root, 'empty-app-state');
  fs.mkdirSync(dir, { recursive: true });
  return dir;
}

function writeAppState(appStateDir, { username = null, scope = null } = {}) {
  fs.mkdirSync(appStateDir, { recursive: true });
  const storagePath = path.join(appStateDir, 'app_storage.json');
  const scopePath = path.join(appStateDir, 'credential-user-scope');
  if (username !== null) {
    fs.writeFileSync(
      storagePath,
      JSON.stringify({ 'agy.onboarding.lastLoginUsername': username }),
      'utf8',
    );
  } else if (fs.existsSync(storagePath)) {
    fs.unlinkSync(storagePath);
  }
  if (scope !== null) {
    fs.writeFileSync(scopePath, scope, 'utf8');
  } else if (fs.existsSync(scopePath)) {
    fs.unlinkSync(scopePath);
  }
  return appStateDir;
}

function createSyntheticSummariesDb(summariesDbPath, rows, { ftsRows = null, extendedCols = false } = {}) {
  fs.mkdirSync(path.dirname(summariesDbPath), { recursive: true });
  if (fs.existsSync(summariesDbPath)) {
    fs.unlinkSync(summariesDbPath);
  }
  const db = new DatabaseSync(summariesDbPath);
  try {
    if (extendedCols) {
      db.exec(`
        CREATE TABLE conversation_summaries (
          conversation_id TEXT PRIMARY KEY,
          title TEXT,
          workspace_uris TEXT,
          agent_name TEXT,
          parent_conversation_id TEXT,
          nesting_depth INTEGER,
          step_count INTEGER,
          last_modified_time INTEGER,
          project_id TEXT,
          status TEXT,
          killed INTEGER,
          not_fully_idle INTEGER
        );
      `);
      const ins = db.prepare(`
        INSERT INTO conversation_summaries (
          conversation_id, title, workspace_uris, agent_name,
          parent_conversation_id, nesting_depth, step_count, last_modified_time,
          project_id, status, killed, not_fully_idle
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      `);
      for (const r of rows) {
        ins.run(
          r.id,
          r.title ?? '',
          r.workspaceUris ?? '',
          r.agentName ?? '',
          r.parentId ?? null,
          r.nestingDepth ?? 0,
          r.stepCount ?? 1,
          r.lastModifiedMs ?? Date.now(),
          r.projectId ?? '',
          r.status ?? '',
          r.killed ? 1 : 0,
          r.notFullyIdle ? 1 : 0,
        );
      }
    } else {
      db.exec(`
        CREATE TABLE conversation_summaries (
          conversation_id TEXT PRIMARY KEY,
          title TEXT,
          workspace_uris TEXT,
          agent_name TEXT,
          parent_conversation_id TEXT,
          nesting_depth INTEGER,
          step_count INTEGER,
          last_modified_time INTEGER
        );
      `);
      const ins = db.prepare(`
        INSERT INTO conversation_summaries (
          conversation_id, title, workspace_uris, agent_name,
          parent_conversation_id, nesting_depth, step_count, last_modified_time
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
      `);
      for (const r of rows) {
        ins.run(
          r.id,
          r.title ?? '',
          r.workspaceUris ?? '',
          r.agentName ?? '',
          r.parentId ?? null,
          r.nestingDepth ?? 0,
          r.stepCount ?? 1,
          r.lastModifiedMs ?? Date.now(),
        );
      }
    }
    if (Array.isArray(ftsRows)) {
      db.exec(`
        CREATE TABLE conversations_fts (
          conversation_id TEXT,
          archived INTEGER,
          project TEXT,
          workspace TEXT
        );
      `);
      const insFts = db.prepare(`
        INSERT INTO conversations_fts (conversation_id, archived, project, workspace)
        VALUES (?, ?, ?, ?)
      `);
      for (const f of ftsRows) {
        insFts.run(f.id, f.archived ? 1 : 0, f.project ?? '', f.workspace ?? '');
      }
    }
  } finally {
    db.close();
  }
}

function writeTranscript(brainDir, sessionId, entries) {
  const filePath = path.join(brainDir, sessionId, '.system_generated', 'logs', 'transcript.jsonl');
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  const content = entries.map(e => JSON.stringify(e)).join('\n') + '\n';
  fs.writeFileSync(filePath, content, 'utf8');
  return filePath;
}

function sha256File(filePath) {
  return crypto.createHash('sha256').update(fs.readFileSync(filePath)).digest('hex');
}

function runCliSubprocess(args) {
  let stdout = '';
  let exitCode = 0;
  try {
    stdout = execFileSync(process.execPath, ['--no-warnings', CLI_PATH, ...args], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
    });
  } catch (err) {
    exitCode = typeof err.status === 'number' ? err.status : 1;
    stdout = typeof err.stdout === 'string' ? err.stdout : String(err.stdout || '');
  }
  const trimmed = stdout.replace(/\r?\n$/, '');
  const lines = trimmed ? trimmed.split(/\r?\n/) : [];
  assert.equal(lines.length, 1, `CLI stdout must be a single line, got ${lines.length} lines: ${stdout}`);
  const parsed = JSON.parse(lines[0]);
  return { exitCode, parsed, raw: lines[0] };
}

describe('S4b store.mjs + index.mjs + cli.mjs integration', () => {
  it('caches parsed sessions incrementally in usage-index.sqlite and invalidates on mtime/size/pricing change', async () => {
    const root = makeTempDir('ag-s4-cache-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    fs.mkdirSync(brainDir, { recursive: true });

    const nowMs = Date.now();
    const sid = '11111111-1111-4111-8111-111111111111';
    const dbPath = path.join(convDir, `${sid}.db`);
    createSyntheticSessionDb(
      dbPath,
      [
        {
          idx: 2,
          tsMs: nowMs - 120_000,
          freshInput: 2000,
          cacheWrite: 500,
          cacheRead: 8000,
          visibleOutput: 400,
          thinking: 100,
          ttftMs: 500,
          decodeMs: 5000,
          model: 'claude-sonnet-4-5',
        },
      ],
      { mtimeMs: nowMs - 60_000 },
    );

    const d1 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      nowMs,
      query: { range: '7d' },
    });
    assert.equal(d1.index_stale, false);
    assert.equal(d1.kpis.sessions_count, 1);
    assert.equal(d1.kpis.requests_count, 1);
    assert.equal(d1.kpis.total_tokens, 2000 + 500 + 8000 + 400 + 100);

    const readCachedRow = () => {
      const st = openUsageIndex(stateDir, { readOnly: true });
      try {
        return st.getCachedSession(sid);
      } finally {
        st.close();
      }
    };

    const row1 = readCachedRow();
    assert.ok(row1, 'cached_sessions row should exist after first dashboard build');
    const updatedAt1 = row1.updated_at_ms;
    const pricingSig1 = row1.pricing_sig;

    // Second call with later nowMs but unchanged .db -> cache HIT (updated_at_ms unchanged).
    const d2 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      nowMs: nowMs + 10_000,
      query: { range: '7d' },
    });
    assert.equal(d2.kpis.total_tokens, d1.kpis.total_tokens);
    const row2 = readCachedRow();
    assert.equal(row2.updated_at_ms, updatedAt1, 'unchanged .db must hit incremental cache');

    // Modify .db (add 2nd step + bump mtime/size) -> cache MISS and re-parse.
    createSyntheticSessionDb(
      dbPath,
      [
        {
          idx: 2,
          tsMs: nowMs - 120_000,
          freshInput: 2000,
          cacheWrite: 500,
          cacheRead: 8000,
          visibleOutput: 400,
          thinking: 100,
          ttftMs: 500,
          decodeMs: 5000,
          model: 'claude-sonnet-4-5',
        },
        {
          idx: 4,
          tsMs: nowMs - 30_000,
          freshInput: 1000,
          cacheWrite: 0,
          cacheRead: 10000,
          visibleOutput: 300,
          thinking: 200,
          ttftMs: 400,
          decodeMs: 4000,
          model: 'claude-sonnet-4-5',
        },
      ],
      { mtimeMs: nowMs - 5_000 },
    );

    const d3 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      nowMs: nowMs + 20_000,
      query: { range: '7d' },
    });
    assert.equal(d3.kpis.requests_count, 2);
    assert.equal(d3.kpis.total_tokens, 11000 + 11500);
    const row3 = readCachedRow();
    assert.ok(row3.updated_at_ms > updatedAt1, 'modified .db must invalidate incremental cache');

    // Change pricing_overrides -> pricing_sig changes and triggers re-parse with custom cost.
    const d4 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      nowMs: nowMs + 30_000,
      config: {
        pricing_overrides: [
          {
            model_pattern: 'claude-sonnet',
            input_per_m: 10,
            cache_write_per_m: 10,
            cache_read_per_m: 1,
            output_per_m: 50,
          },
        ],
      },
      query: { range: '7d' },
    });
    const row4 = readCachedRow();
    assert.notEqual(row4.pricing_sig, pricingSig1);
    assert.ok(d4.kpis.cost_usd_est > d3.kpis.cost_usd_est);
  });

  it('serializes concurrent index.lock writers, breaks dead/stale locks, and falls back to stale read when busy', async () => {
    const root = makeTempDir('ag-s4-lock-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    fs.mkdirSync(stateDir, { recursive: true });
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    // 1. Concurrent writers serialize cleanly without overlap.
    const trace = [];
    await Promise.all([
      withIndexLock(stateDir, async () => {
        trace.push('A-enter');
        await new Promise(r => setTimeout(r, 80));
        trace.push('A-exit');
      }),
      (async () => {
        await new Promise(r => setTimeout(r, 15));
        await withIndexLock(stateDir, async () => {
          trace.push('B-enter');
          await new Promise(r => setTimeout(r, 20));
          trace.push('B-exit');
        });
      })(),
    ]);
    assert.deepEqual(trace, ['A-enter', 'A-exit', 'B-enter', 'B-exit']);

    // 2. Dead PID lock is safely broken and acquired.
    const lockPath = path.join(stateDir, 'index.lock');
    fs.writeFileSync(lockPath, JSON.stringify({ pid: 9999999, ts: Date.now() }), 'utf8');
    let ranDead = false;
    await withIndexLock(stateDir, () => {
      ranDead = true;
    });
    assert.equal(ranDead, true);
    assert.equal(fs.existsSync(lockPath), false);

    // 3. Stale lock (> 30s) even with live PID is safely broken.
    fs.writeFileSync(lockPath, JSON.stringify({ pid: process.pid, ts: Date.now() - 45_000 }), 'utf8');
    let ranStale = false;
    await withIndexLock(stateDir, () => {
      ranStale = true;
    });
    assert.equal(ranStale, true);

    // 4. Busy lock fallback: seed index first, then hold live lock and call dashboard with !forceRefresh.
    const nowMs = Date.now();
    const sid = '22222222-2222-4222-8222-222222222222';
    createSyntheticSessionDb(
      path.join(convDir, `${sid}.db`),
      [{ idx: 2, tsMs: nowMs - 10_000, freshInput: 500, cacheWrite: 0, cacheRead: 1500, visibleOutput: 200, thinking: 0 }],
      { mtimeMs: nowMs - 10_000 },
    );
    await getUsageDashboard({ stateDir, convDir, brainDir, nowMs, query: { range: '7d' } });

    fs.writeFileSync(lockPath, JSON.stringify({ pid: process.pid, ts: Date.now(), nonce: 'held' }), 'utf8');
    try {
      const staleDash = await getUsageDashboard({
        stateDir,
        convDir,
        brainDir,
        nowMs,
        lockTimeoutMs: 60,
        query: { range: '7d', force_refresh: false },
      });
      assert.equal(staleDash.index_stale, true);
      assert.equal(staleDash.kpis.sessions_count, 1);
      assert.equal(staleDash.kpis.total_tokens, 2200);
    } finally {
      try { fs.unlinkSync(lockPath); } catch { /* ignore */ }
    }
  });

  it('enforces honest local-opt account attribution, manual overrides, rebuild preservation, and family share math', async () => {
    const root = makeTempDir('ag-s4-attr-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const appStateDir = makeEmptyAppStateDir(root);
    fs.mkdirSync(stateDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const baseNow = Date.now();
    const histId = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';
    const newId = 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb';
    const thirdId = 'cccccccc-cccc-4ccc-8ccc-cccccccccccc';

    // Historical session pre-dating index creation.
    createSyntheticSessionDb(
      path.join(convDir, `${histId}.db`),
      [{ idx: 2, tsMs: baseNow - 3_600_000, freshInput: 1000, cacheRead: 3000, visibleOutput: 500, thinking: 0 }],
      { mtimeMs: baseNow - 3_600_000 },
    );

    const accounts = [
      { id: 'pro-solo', label: 'Pro 独享', tier: 'pro', is_family_pool: false, share_budget_pct: 100.0 },
      { id: 'ultra-family', label: 'Ultra 家庭组', tier: 'ultra', is_family_pool: true, share_budget_pct: 33.3 },
    ];

    // Step 1: First index build with active_account_id = "" -> historical session is "unattributed".
    const d1 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: baseNow,
      config: { active_account_id: '', accounts },
      query: { range: 'all' },
    });
    assert.equal(d1.sessions.find(s => s.session_id === histId).account_id, 'unattributed');
    assert.equal(d1.ledger.unattributed_sessions, 1);

    // Step 2: Activate "ultra-family" and create a brand-new session AFTER first_ledger_enable_ms.
    const t2 = baseNow + 10_000;
    createSyntheticSessionDb(
      path.join(convDir, `${newId}.db`),
      [
        {
          idx: 2,
          tsMs: t2 - 1_000,
          freshInput: 500_000,
          cacheWrite: 0,
          cacheRead: 2_000_000,
          visibleOutput: 200_000,
          thinking: 100_000,
          ttftMs: 800,
          decodeMs: 6000,
          model: 'claude-opus-4-6',
        },
      ],
      { mtimeMs: t2 },
    );

    const ledgerWithFamily = {
      quota_snapshots: [
        {
          id: 'q-1',
          account_id: 'ultra-family',
          bucket: 'gemini',
          window: '5h',
          remaining_pct: 90.0,
          reset_time_iso: new Date(t2 + 4 * 3_600_000).toISOString(),
          recorded_at_ms: t2 - 60_000,
          source: 'manual',
        },
        {
          id: 'q-2',
          account_id: 'ultra-family',
          bucket: 'gemini',
          window: '5h',
          remaining_pct: 60.0,
          reset_time_iso: new Date(t2 + 4 * 3_600_000).toISOString(),
          recorded_at_ms: t2,
          source: 'manual',
        },
      ],
      snapshot_baselines: {
        'q-1': { tokens: 0, cost_usd: 0.0 },
        'q-2': { tokens: 2_800_000, cost_usd: 11.0 },
      },
      session_accounts: {},
    };
    atomicWriteJson(path.join(stateDir, 'usage-ledger.json'), ledgerWithFamily);

    const d2 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: t2 + 1_000,
      config: { active_account_id: 'ultra-family', accounts },
      query: { range: 'all' },
    });

    // Historical MUST stay unattributed; new session MUST attribute to ultra-family!
    assert.equal(d2.sessions.find(s => s.session_id === histId).account_id, 'unattributed');
    assert.equal(d2.sessions.find(s => s.session_id === newId).account_id, 'ultra-family');

    // Family share math verified on ultra-family account!
    const famAcc = d2.ledger.accounts.find(a => a.id === 'ultra-family');
    assert.ok(famAcc.latest_quota_5h, 'latest_quota_5h should be populated');
    assert.equal(famAcc.latest_quota_5h.remaining_pct, 60.0);
    assert.ok(famAcc.family_share, 'family_share should be non-null with >= 2 snapshots');
    assert.equal(famAcc.family_share.window, '5h');
    assert.equal(famAcc.family_share.pool_used_delta_pct, 30.0);
    assert.equal(famAcc.family_share.precision, 'estimated');
    assert.ok(famAcc.family_share.my_est_pct > 0 && famAcc.family_share.my_est_pct <= 30.0);
    assert.equal(
      Number((famAcc.family_share.my_est_pct + famAcc.family_share.others_est_pct).toFixed(1)),
      30.0,
    );

    // Step 3: Switch active account to "pro-solo", create 3rd session, and manually override histId -> "pro-solo".
    const t3 = baseNow + 20_000;
    createSyntheticSessionDb(
      path.join(convDir, `${thirdId}.db`),
      [{ idx: 2, tsMs: t3, freshInput: 300, cacheRead: 700, visibleOutput: 200, thinking: 0 }],
      { mtimeMs: t3 },
    );
    ledgerWithFamily.session_accounts = { [histId]: 'pro-solo' };
    atomicWriteJson(path.join(stateDir, 'usage-ledger.json'), ledgerWithFamily);

    const d3 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: t3 + 1_000,
      config: { active_account_id: 'pro-solo', accounts },
      query: { range: 'all' },
    });
    assert.equal(d3.sessions.find(s => s.session_id === histId).account_id, 'pro-solo', 'manual override wins');
    assert.equal(d3.sessions.find(s => s.session_id === newId).account_id, 'ultra-family', 'prior incremental stays');
    assert.equal(d3.sessions.find(s => s.session_id === thirdId).account_id, 'pro-solo', 'new incremental attributes');

    // Step 4: rebuildUsageIndex preserves session_attribution & ledger_steps!
    const rebuildRes = await rebuildUsageIndex({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: t3 + 2_000,
      config: { active_account_id: 'pro-solo', accounts },
    });
    assert.equal(rebuildRes.indexed_sessions, 3);
    assert.equal(rebuildRes.preserved_archived, 0);
    assert.ok(rebuildRes.duration_ms >= 0);

    const d4 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: t3 + 3_000,
      config: { active_account_id: 'pro-solo', accounts },
      query: { range: 'all' },
    });
    assert.equal(d4.sessions.find(s => s.session_id === newId).account_id, 'ultra-family');
    assert.equal(d4.sessions.find(s => s.session_id === histId).account_id, 'pro-solo');
  });

  it('executes all 5 cli.mjs subcommands end-to-end, enforces schemas, <8KB overlay, sanitized exports, subagent isolation, and zero host DB writes', async () => {
    const root = makeTempDir('ag-s4-cli-');
    const stateDir = path.join(root, 'state');
    const antigravityDir = path.join(root, 'host-antigravity');
    const convDir = path.join(antigravityDir, 'conversations');
    const brainDir = path.join(antigravityDir, 'brain');
    const summariesDbPath = path.join(antigravityDir, 'conversation_summaries.db');
    fs.mkdirSync(stateDir, { recursive: true });
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const nowMs = Date.now();
    const parentId = '33333333-3333-4333-8333-333333333333';
    const childId = '44444444-4444-4444-8444-444444444444';
    const parentDbPath = path.join(convDir, `${parentId}.db`);
    const childDbPath = path.join(convDir, `${childId}.db`);

    // Parent DB has 2 own steps + 1 forked step from another session (must be skipped!).
    createSyntheticSessionDb(
      parentDbPath,
      [
        {
          idx: 2,
          tsMs: nowMs - 180_000,
          freshInput: 4000,
          cacheWrite: 1000,
          cacheRead: 0,
          visibleOutput: 300,
          thinking: 150,
          ttftMs: 900,
          decodeMs: 4500,
          model: 'claude-sonnet-4-5',
        },
        {
          idx: 4,
          tsMs: nowMs - 60_000,
          freshInput: 500,
          cacheWrite: 0,
          cacheRead: 5000,
          visibleOutput: 350,
          thinking: 100,
          ttftMs: 650,
          decodeMs: 5000,
          model: 'claude-sonnet-4-5',
        },
        {
          idx: 6,
          tsMs: nowMs - 30_000,
          freshInput: 99999,
          cacheWrite: 0,
          cacheRead: 0,
          visibleOutput: 9999,
          thinking: 0,
          sourceSession: '99999999-9999-4999-8999-999999999999',
        },
      ],
      { mtimeMs: nowMs - 20_000 },
    );

    // Subagent DB linked to parent via conversation_summaries.db
    createSyntheticSessionDb(
      childDbPath,
      [
        {
          idx: 2,
          tsMs: nowMs - 50_000,
          freshInput: 1000,
          cacheWrite: 0,
          cacheRead: 2000,
          visibleOutput: 250,
          thinking: 50,
          ttftMs: 550,
          decodeMs: 4200,
          model: 'gemini-2.5-pro',
        },
      ],
      { mtimeMs: nowMs - 15_000 },
    );

    createSyntheticSummariesDb(summariesDbPath, [
      {
        id: parentId,
        title: 'Inspect Bearer super_secret_tok_999 for alice@example.com',
        workspaceUris: JSON.stringify(['file:///C:/tmp/workspace/antigravity']),
        agentName: '',
        parentId: null,
        nestingDepth: 0,
        stepCount: 2,
        lastModifiedMs: nowMs - 20_000,
      },
      {
        id: childId,
        title: 'Subagent worker',
        workspaceUris: JSON.stringify(['file:///C:/tmp/workspace/antigravity']),
        agentName: 'researcher',
        parentId: parentId,
        nestingDepth: 1,
        stepCount: 1,
        lastModifiedMs: nowMs - 15_000,
      },
    ]);

    // Transcript with sensitive prose, tool outputs, tokens, emails, and private paths
    // (must NEVER leak raw into exports or dashboard!).
    writeTranscript(brainDir, parentId, [
      {
        step_index: 1,
        source: 'USER_EXPLICIT',
        type: 'USER_INPUT',
        created_at: new Date(nowMs - 185_000).toISOString(),
        content:
          'Fix parser sk-live-secret987654 alice@example.com C:\\Users\\SecretUser\\private\\key.pem ' +
          'with long context description padding padding padding padding SUPER_PRIVATE_PROSE_BODY_XYZ',
      },
      {
        step_index: 2,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(nowMs - 180_000).toISOString(),
        model: 'claude-sonnet-4-5',
        input_tokens: 4000,
        cache_write_tokens: 1000,
        cache_read_tokens: 0,
        output_tokens: 450,
        thinking_tokens: 150,
        content: 'CONFIDENTIAL_ASSISTANT_BODY_TEXT_12345',
        tool_calls: [{ name: 'view_file', args: { AbsolutePath: 'C:\\Users\\SecretUser\\private\\notes.txt' } }],
      },
      {
        step_index: 3,
        type: 'TOOL_RESULT',
        created_at: new Date(nowMs - 175_000).toISOString(),
        content: 'RAW_TOOL_OUTPUT_SECRET_CONTENT_99999 '.repeat(80),
      },
      {
        step_index: 4,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(nowMs - 60_000).toISOString(),
        model: 'claude-sonnet-4-5',
        input_tokens: 500,
        cache_read_tokens: 5000,
        output_tokens: 450,
        thinking_tokens: 100,
        content: 'SECOND_TURN_SECRET_PROSE_67890',
      },
    ]);

    // Record hashes & mtimes of all host DBs BEFORE running any CLI command!
    const beforeHashes = {
      parent: { hash: sha256File(parentDbPath), mtime: fs.statSync(parentDbPath).mtimeMs },
      child: { hash: sha256File(childDbPath), mtime: fs.statSync(childDbPath).mtimeMs },
      summaries: { hash: sha256File(summariesDbPath), mtime: fs.statSync(summariesDbPath).mtimeMs },
    };

    const configPath = path.join(root, 'config.json');
    const queryPath = path.join(root, 'query.json');
    fs.writeFileSync(
      configPath,
      JSON.stringify({
        enabled: true,
        overlay_enabled: true,
        overlay_slots: ['ctx_pct', 'cache_pct', 'tps', 'ttft', 'account', 'family_share'],
        overlay_speed_mode: 'e2e',
        compact_warn_pct: 75,
        ttl_warn_sec: 300,
        usd_cny_rate: 7.2,
        active_account_id: '',
        accounts: [
          { id: 'pro-solo', label: 'Pro 独享', tier: 'pro', is_family_pool: false, share_budget_pct: 100.0 },
        ],
        pricing_overrides: [],
      }),
      'utf8',
    );
    fs.writeFileSync(queryPath, JSON.stringify({ range: '7d', speed_mode: 'e2e' }), 'utf8');

    const commonArgs = [
      '--state-dir', stateDir,
      '--conv-dir', convDir,
      '--brain-dir', brainDir,
      '--app-state-dir', makeEmptyAppStateDir(root),
      '--config-json', configPath,
      '--query-json', queryPath,
      '--ledger-json', path.join(stateDir, 'usage-ledger.json'), // Intentionally non-existent yet!
    ];

    // 1. CLI: dashboard
    const dashRes = runCliSubprocess(['dashboard', ...commonArgs]);
    assert.equal(dashRes.exitCode, 0);
    assert.equal(dashRes.parsed.ok, true);
    const dash = dashRes.parsed.data;

    // Verify exact §4.1 root keys
    for (const k of [
      'schema_version', 'generated_at_ms', 'index_stale', 'speed_mode', 'filters',
      'kpis', 'active_context', 'cache_diagnostics', 'models', 'series',
      'congestion_radar', 'heatmap_52w', 'sessions', 'available_models',
      'available_workspaces', 'ledger',
    ]) {
      assert.ok(Object.prototype.hasOwnProperty.call(dash, k), `UsageDashboard missing key: ${k}`);
    }

    // Verify exact §4.1 kpis keys & values (parent=11400, child=3300, forked step skipped!)
    const parentOwnTokens = (4000 + 1000 + 0 + 300 + 150) + (500 + 0 + 5000 + 350 + 100);
    const childOwnTokens = 1000 + 0 + 2000 + 250 + 50;
    assert.equal(dash.kpis.precision_tokens, 'exact');
    assert.equal(dash.kpis.precision_cost, 'estimated');
    assert.equal(dash.kpis.sessions_count, 2);
    assert.equal(dash.kpis.requests_count, 3);
    assert.equal(dash.kpis.total_tokens, parentOwnTokens + childOwnTokens);
    assert.ok(dash.kpis.ttft_latest_ms !== null);
    assert.ok(dash.kpis.ttft_p50_ms !== null);
    assert.ok(dash.kpis.ttft_p95_ms !== null);
    assert.ok(dash.kpis.tps_e2e_weighted !== null);
    assert.equal(dash.heatmap_52w.length, 364);
    assert.equal(dash.series.length, 7);
    assert.ok(dash.available_workspaces.includes('antigravity'));

    // Verify subagent hierarchy & zero double-counting
    const pRow = dash.sessions.find(s => s.session_id === parentId);
    const cRow = dash.sessions.find(s => s.session_id === childId);
    assert.equal(pRow.parent_session_id, null);
    assert.equal(pRow.subagent_count, 1);
    assert.equal(pRow.total_tokens, parentOwnTokens, 'parent must NOT double-count subagent tokens');
    assert.equal(pRow.is_fork_deduped, true, 'parent must record fork dedup flag');
    assert.equal(cRow.parent_session_id, parentId);
    assert.equal(cRow.total_tokens, childOwnTokens);
    assert.ok(!pRow.title.includes('super_secret_tok_999'), 'title must strip Bearer tokens');
    assert.ok(!pRow.title.includes('alice@example.com'), 'title must strip email addresses');
    assert.ok(pRow.title.length <= 64);

    // 2. CLI: session (existing + missing)
    const sessRes = runCliSubprocess(['session', '--session-id', parentId, ...commonArgs]);
    assert.equal(sessRes.exitCode, 0);
    assert.equal(sessRes.parsed.ok, true);
    const sess = sessRes.parsed.data;
    assert.equal(sess.session_id, parentId);
    assert.equal(sess.total_tokens, parentOwnTokens);
    assert.equal(sess.subagents.length, 1);
    assert.equal(sess.subagents[0].session_id, childId);
    assert.equal(sess.subagents[0].role, 'researcher');
    assert.equal(sess.subagents[0].total_tokens, childOwnTokens);
    assert.ok(Array.isArray(sess.turns) && sess.turns.length >= 1);
    assert.ok(Array.isArray(sess.compactions));
    assert.ok(sess.context_breakdown && sess.context_breakdown.categories);

    const missingRes = runCliSubprocess(['session', '--session-id', 'does-not-exist', ...commonArgs]);
    assert.equal(missingRes.parsed.ok, false);
    assert.equal(missingRes.parsed.error.code, 'USAGE_SESSION_NOT_FOUND');

    // 3. CLI: overlay (< 8 KB atomic snapshot)
    const ovRes = runCliSubprocess(['overlay', ...commonArgs]);
    assert.equal(ovRes.exitCode, 0);
    assert.equal(ovRes.parsed.ok, true);
    const overlayFilePath = path.join(stateDir, OVERLAY_SNAPSHOT_FILENAME);
    assert.equal(fs.existsSync(overlayFilePath), true);
    const overlayBytes = fs.statSync(overlayFilePath).size;
    assert.ok(overlayBytes > 0 && overlayBytes < 8192, `overlay-snapshot.json must be < 8 KB, got ${overlayBytes} bytes`);
    const ov = JSON.parse(fs.readFileSync(overlayFilePath, 'utf8'));
    assert.equal(ov.schema_version, 1);
    assert.ok(ov.capsule && ov.popover && ov.popover.context && ov.popover.speed && ov.popover.session && ov.popover.ledger);
    assert.ok(ov.popover.session.recent_turns.length <= 8);
    assert.ok(ov.popover.context.top_hogs.length <= 5);

    // 4. CLI: rebuild
    const rebRes = runCliSubprocess(['rebuild', ...commonArgs]);
    assert.equal(rebRes.exitCode, 0);
    assert.equal(rebRes.parsed.ok, true);
    assert.equal(rebRes.parsed.data.indexed_sessions, 2);
    assert.ok(typeof rebRes.parsed.data.duration_ms === 'number');

    // 5. CLI: export JSON & CSV (strictly sanitized — zero raw prose/secrets/paths!)
    const jsonOut = path.join(stateDir, 'exports', 'out.json');
    const csvOut = path.join(stateDir, 'exports', 'out.csv');
    const expJsonRes = runCliSubprocess(['export', '--format', 'json', '--out', jsonOut, ...commonArgs]);
    assert.equal(expJsonRes.exitCode, 0);
    assert.equal(expJsonRes.parsed.ok, true);
    assert.equal(expJsonRes.parsed.data.format, 'json');
    assert.equal(expJsonRes.parsed.data.rows, 3);

    const expCsvRes = runCliSubprocess(['export', '--format', 'csv', '--out', csvOut, ...commonArgs]);
    assert.equal(expCsvRes.exitCode, 0);
    assert.equal(expCsvRes.parsed.ok, true);
    assert.equal(expCsvRes.parsed.data.format, 'csv');
    assert.equal(expCsvRes.parsed.data.rows, 3);

    const exportedTexts = [
      fs.readFileSync(jsonOut, 'utf8'),
      fs.readFileSync(csvOut, 'utf8'),
      dashRes.raw,
      sessRes.raw,
      ovRes.raw,
    ];
    const forbiddenSubstrings = [
      'SUPER_PRIVATE_PROSE_BODY_XYZ',
      'CONFIDENTIAL_ASSISTANT_BODY_TEXT_12345',
      'RAW_TOOL_OUTPUT_SECRET_CONTENT_99999',
      'SECOND_TURN_SECRET_PROSE_67890',
      'super_secret_tok_999',
      'sk-live-secret987654',
      'alice@example.com',
      'SecretUser',
    ];
    for (const blob of exportedTexts) {
      for (const secret of forbiddenSubstrings) {
        assert.ok(!blob.includes(secret), `Sanitized output leaked forbidden content: ${secret}`);
      }
    }

    // Verify CSV header & row count
    const csvLines = fs.readFileSync(csvOut, 'utf8').trim().split(/\r?\n/);
    assert.equal(csvLines.length, 4, 'CSV should contain 1 header + 3 step rows');

    // Verify multi-dimensional filters via dashboard (model, search, workspace, speed_mode)
    const filteredDash = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      nowMs,
      query: {
        range: '24h',
        model: 'gemini',
        workspace: 'antigravity',
        search: 'Subagent',
        speed_mode: 'decode',
      },
    });
    assert.equal(filteredDash.speed_mode, 'decode');
    assert.equal(filteredDash.series.length, 24);
    assert.equal(filteredDash.kpis.sessions_count, 1);
    assert.equal(filteredDash.kpis.total_tokens, childOwnTokens);
    assert.equal(filteredDash.sessions[0].session_id, childId);

    // Verify ZERO modification to source host SQLite files and ZERO -wal/-shm sidecars created!
    assert.equal(sha256File(parentDbPath), beforeHashes.parent.hash, 'parent .db must never be modified');
    assert.equal(fs.statSync(parentDbPath).mtimeMs, beforeHashes.parent.mtime, 'parent .db mtime unchanged');
    assert.equal(sha256File(childDbPath), beforeHashes.child.hash, 'child .db must never be modified');
    assert.equal(fs.statSync(childDbPath).mtimeMs, beforeHashes.child.mtime, 'child .db mtime unchanged');
    assert.equal(sha256File(summariesDbPath), beforeHashes.summaries.hash, 'summaries .db must never be modified');
    assert.equal(fs.existsSync(`${parentDbPath}-wal`), false, 'must not create -wal on host DB');
    assert.equal(fs.existsSync(`${parentDbPath}-shm`), false, 'must not create -shm on host DB');
    assert.equal(fs.existsSync(`${summariesDbPath}-wal`), false, 'must not create -wal on summaries DB');
    assert.equal(fs.existsSync(path.join(stateDir, INDEX_FILENAME)), true);
  });

  it('returns null for missing metrics (never 0) on empty conversations directory', async () => {
    const root = makeTempDir('ag-s4-empty-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'empty-conv');
    const brainDir = path.join(root, 'empty-brain');
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const dash = await getUsageDashboard({ stateDir, convDir, brainDir, query: { range: '24h' } });
    assert.equal(dash.kpis.sessions_count, 0);
    assert.equal(dash.kpis.requests_count, 0);
    assert.equal(dash.kpis.ttft_latest_ms, null);
    assert.equal(dash.kpis.ttft_p50_ms, null);
    assert.equal(dash.kpis.ttft_p95_ms, null);
    assert.equal(dash.kpis.latency_p50_ms, null);
    assert.equal(dash.kpis.tps_e2e_weighted, null);
    assert.equal(dash.kpis.tps_decode_weighted, null);
    assert.equal(dash.kpis.recent_15m_tps_e2e, null);
    assert.equal(dash.kpis.recent_15m_tps_decode, null);
    assert.equal(dash.active_context.ttl_remaining_sec, null);
    assert.equal(dash.active_context.compact_roi.est_turns_left, null);
    assert.equal(dash.series.length, 24);
    assert.equal(dash.heatmap_52w.length, 364);
  });

  it('enforces <8KB overlay budget under heavy payload, skips corrupt DBs gracefully, and emits single-line JSON errors on bad CLI args', async () => {
    const root = makeTempDir('ag-s4-edge-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const appStateDir = makeEmptyAppStateDir(root);
    fs.mkdirSync(stateDir, { recursive: true });
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const nowMs = Date.now();
    const heavyId = '55555555-5555-4555-8555-555555555555';
    const corruptId = '66666666-6666-4666-8666-666666666666';

    // Write a corrupt/truncated non-SQLite .db file alongside a valid 20-step session.
    fs.writeFileSync(path.join(convDir, `${corruptId}.db`), 'NOT_A_VALID_SQLITE_HEADER', 'utf8');

    const heavySteps = [];
    const heavyTranscript = [];
    for (let i = 0; i < 16; i += 1) {
      const ts = nowMs - (16 - i) * 30_000;
      const stepIdx = (i + 1) * 3;
      heavySteps.push({
        idx: stepIdx,
        genIdx: i,
        tsMs: ts,
        freshInput: 1500,
        cacheWrite: 0,
        cacheRead: 4000 + i * 500,
        visibleOutput: 300,
        thinking: 100,
        ttftMs: 600,
        decodeMs: 4200,
        model: 'claude-opus-4-6',
      });
      heavyTranscript.push(
        {
          step_index: stepIdx - 2,
          source: 'USER_EXPLICIT',
          type: 'USER_INPUT',
          created_at: new Date(ts - 2000).toISOString(),
          content: `Turn ${i + 1} refactor module component_${i} with detailed validation checks`,
        },
        {
          step_index: stepIdx - 1,
          type: 'TOOL_RESULT',
          tool_name: 'view_file',
          tool_args: { AbsolutePath: `src/module_${i}.rs` },
          created_at: new Date(ts - 1000).toISOString(),
          content: 'x'.repeat(2000),
        },
        {
          step_index: stepIdx,
          type: 'PLANNER_RESPONSE',
          status: 'DONE',
          created_at: new Date(ts).toISOString(),
          model: 'claude-opus-4-6',
          input_tokens: 1500,
          cache_read_tokens: 4000 + i * 500,
          output_tokens: 400,
          thinking_tokens: 100,
          tool_calls: [{ name: 'view_file', args: { AbsolutePath: `src/module_${i}.rs` } }],
        },
      );
    }
    createSyntheticSessionDb(path.join(convDir, `${heavyId}.db`), heavySteps, { mtimeMs: nowMs - 5000 });
    writeTranscript(brainDir, heavyId, heavyTranscript);

    const manyAccounts = Array.from({ length: 15 }, (_, idx) => ({
      id: `acct-${idx + 1}`,
      label: `Account Profile Label Number ${idx + 1}`,
      tier: idx % 2 === 0 ? 'ultra' : 'pro',
      is_family_pool: idx === 0,
      share_budget_pct: idx === 0 ? 33.3 : 100.0,
    }));

    // Corrupt DB must be skipped gracefully without throwing, marking index_stale: true.
    const dash = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs,
      config: { active_account_id: 'acct-1', accounts: manyAccounts },
      query: { range: '7d' },
    });
    assert.equal(dash.index_stale, true);
    assert.equal(dash.kpis.sessions_count, 1);
    assert.equal(dash.kpis.requests_count, 16);

    // Overlay snapshot must stay strictly < 8192 bytes even under heavy turns/hogs/accounts.
    const ov = await refreshOverlaySnapshot({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs,
      config: { active_account_id: 'acct-1', accounts: manyAccounts },
    });
    const ovBytes = Buffer.byteLength(JSON.stringify(ov), 'utf8');
    assert.ok(ovBytes < 8192, `heavy overlay snapshot exceeded 8KB: ${ovBytes} bytes`);
    assert.ok(ov.popover.session.recent_turns.length <= 8);
    assert.ok(ov.popover.context.top_hogs.length <= 5);

    // Export with account filter works and returns 0 rows when filtering non-matching account.
    const filteredOut = path.join(stateDir, 'exports', 'filtered.json');
    const expFiltered = await exportUsageData({
      stateDir,
      convDir,
      brainDir,
      nowMs,
      format: 'json',
      outPath: filteredOut,
      account_id: 'acct-999',
    });
    assert.equal(expFiltered.rows, 0);

    // CLI error envelopes must be strict single-line UTF-8 JSON.
    const badCmd = runCliSubprocess(['unknown-cmd', '--state-dir', stateDir]);
    assert.equal(badCmd.parsed.ok, false);
    assert.equal(badCmd.parsed.error.code, 'USAGE_INVALID_COMMAND');

    const badFmt = runCliSubprocess([
      'export', '--format', 'xml', '--state-dir', stateDir, '--conv-dir', convDir, '--brain-dir', brainDir,
    ]);
    assert.equal(badFmt.parsed.ok, false);
    assert.equal(badFmt.parsed.error.code, 'USAGE_INVALID_FORMAT');

    const badArg = runCliSubprocess(['dashboard', '--state-dir']);
    assert.equal(badArg.parsed.ok, false);
    assert.equal(badArg.parsed.error.code, 'USAGE_INVALID_ARGS');
  });

  it('writes atomic account-stats.json and returns deleted-account orphan attributions cleanly to unattributed without token loss', async () => {
    const root = makeTempDir('ag-s4-orphan-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const appStateDir = makeEmptyAppStateDir(root);
    fs.mkdirSync(stateDir, { recursive: true });
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const t0 = Date.now() - 60_000;
    const histId = '10101010-1010-4010-8010-101010101010';
    const delId = '20202020-2020-4020-8020-202020202020';
    const keepId = '30303030-3030-4030-8030-303030303030';
    const manualId = '40404040-4040-4040-8040-404040404040';

    // Historical session predating baseline.
    createSyntheticSessionDb(
      path.join(convDir, `${histId}.db`),
      [{ idx: 2, tsMs: t0 - 120_000, freshInput: 1000, cacheWrite: 0, cacheRead: 0, visibleOutput: 200, thinking: 0 }],
      { mtimeMs: t0 - 120_000 },
    );

    const accountsBoth = [
      { id: 'acct-del', label: 'Deleted Pool', tier: 'pro', is_family_pool: false, share_budget_pct: 100.0 },
      { id: 'acct-keep', label: 'Active Pool', tier: 'ultra', is_family_pool: false, share_budget_pct: 100.0 },
    ];

    // Establish baseline at t0 with active_account_id = ""
    await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: t0,
      config: { active_account_id: '', accounts: accountsBoth },
      query: { range: 'all' },
    });

    // Incremental session attributed to acct-del (including a forked step that must be excluded!)
    const t1 = t0 + 10_000;
    createSyntheticSessionDb(
      path.join(convDir, `${delId}.db`),
      [
        { idx: 2, tsMs: t1 - 1000, freshInput: 3000, cacheWrite: 0, cacheRead: 2000, visibleOutput: 400, thinking: 100 },
        {
          idx: 4,
          tsMs: t1 - 500,
          freshInput: 50000,
          cacheWrite: 0,
          cacheRead: 0,
          visibleOutput: 5000,
          thinking: 0,
          sourceSession: '99999999-9999-4999-8999-999999999999',
        },
      ],
      { mtimeMs: t1 },
    );
    // Manual override session mapped to acct-del in usage-ledger.json
    createSyntheticSessionDb(
      path.join(convDir, `${manualId}.db`),
      [{ idx: 2, tsMs: t0 - 60_000, freshInput: 1500, cacheWrite: 0, cacheRead: 500, visibleOutput: 300, thinking: 0 }],
      { mtimeMs: t0 - 60_000 },
    );
    atomicWriteJson(path.join(stateDir, 'usage-ledger.json'), {
      session_accounts: { [manualId]: 'acct-del' },
    });

    const d1 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: t1 + 1000,
      config: { active_account_id: 'acct-del', accounts: accountsBoth },
      query: { range: 'all' },
    });
    assert.equal(d1.sessions.find(s => s.session_id === delId).account_id, 'acct-del');
    assert.equal(d1.sessions.find(s => s.session_id === manualId).account_id, 'acct-del');

    // Incremental session attributed to acct-keep
    const t2 = t0 + 20_000;
    createSyntheticSessionDb(
      path.join(convDir, `${keepId}.db`),
      [{ idx: 2, tsMs: t2 - 500, freshInput: 4000, cacheWrite: 0, cacheRead: 6000, visibleOutput: 500, thinking: 500 }],
      { mtimeMs: t2 },
    );
    const d2 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: t2 + 1000,
      config: { active_account_id: 'acct-keep', accounts: accountsBoth },
      query: { range: 'all' },
    });
    assert.equal(d2.sessions.find(s => s.session_id === keepId).account_id, 'acct-keep');

    const histTokens = 1200;
    const delTokens = 5500; // fork step excluded!
    const manualTokens = 2300;
    const keepTokens = 11000;

    // Verify account-stats.json sidecar matches exact totals (schema_version = 2)!
    const statsPath = path.join(stateDir, ACCOUNT_STATS_FILENAME);
    assert.equal(fs.existsSync(statsPath), true, 'account-stats.json must be written after sync');
    const statsBefore = JSON.parse(fs.readFileSync(statsPath, 'utf8'));
    assert.equal(statsBefore.schema_version, 2);
    assert.deepEqual(statsBefore.unclaimed_fingerprints, []);
    assert.equal(statsBefore.updated_at_ms, t2 + 1000);
    assert.equal(statsBefore.account_totals['acct-del'].attributed_tokens_total, delTokens + manualTokens);
    assert.ok(statsBefore.account_totals['acct-del'].attributed_cost_usd_est > 0);
    assert.equal(statsBefore.account_totals['acct-keep'].attributed_tokens_total, keepTokens);
    assert.equal(statsBefore.unattributed_sessions, 1);
    assert.equal(statsBefore.unattributed_tokens, histTokens);

    // Record original first_seen_ms of delId before deleting acct-del
    let origDelFirstSeen = 0;
    {
      const ro = openUsageIndex(stateDir, { readOnly: true });
      try {
        origDelFirstSeen = ro.getAttribution(delId).first_seen_ms;
      } finally {
        ro.close();
      }
    }
    assert.ok(origDelFirstSeen > 0);

    // Delete acct-del from config.accounts while acct-keep stays active!
    const t3 = t0 + 30_000;
    const accountsOnlyKeep = [accountsBoth[1]];
    const d3 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: t3,
      config: { active_account_id: 'acct-keep', accounts: accountsOnlyKeep },
      query: { range: 'all' },
    });

    // Both delId (stored in SQLite) and manualId (orphaned in usage-ledger.json) MUST return to unattributed!
    assert.equal(d3.sessions.find(s => s.session_id === delId).account_id, 'unattributed');
    assert.equal(d3.sessions.find(s => s.session_id === manualId).account_id, 'unattributed');
    assert.equal(d3.sessions.find(s => s.session_id === histId).account_id, 'unattributed');
    assert.equal(d3.sessions.find(s => s.session_id === keepId).account_id, 'acct-keep');
    assert.equal(d3.ledger.unattributed_sessions, 3);
    assert.equal(d3.ledger.unattributed_tokens, histTokens + delTokens + manualTokens);

    // SQLite session_attribution updated to 'unattributed' AND preserved original first_seen_ms!
    {
      const ro = openUsageIndex(stateDir, { readOnly: true });
      try {
        const attrRow = ro.getAttribution(delId);
        assert.equal(attrRow.account_id, 'unattributed');
        assert.equal(attrRow.first_seen_ms, origDelFirstSeen);
      } finally {
        ro.close();
      }
    }

    // account-stats.json updated cleanly without deleted account and without losing tokens!
    const statsAfter = JSON.parse(fs.readFileSync(statsPath, 'utf8'));
    assert.equal(Object.prototype.hasOwnProperty.call(statsAfter.account_totals, 'acct-del'), false);
    assert.equal(statsAfter.account_totals['acct-keep'].attributed_tokens_total, keepTokens);
    assert.equal(statsAfter.unattributed_sessions, 3);
    assert.equal(statsAfter.unattributed_tokens, histTokens + delTokens + manualTokens);

    // Modifying delId later while acct-keep is active MUST NOT falsely re-attribute delId to acct-keep!
    const t4 = t0 + 40_000;
    createSyntheticSessionDb(
      path.join(convDir, `${delId}.db`),
      [
        { idx: 2, tsMs: t1 - 1000, freshInput: 3000, cacheWrite: 0, cacheRead: 2000, visibleOutput: 400, thinking: 100 },
        { idx: 4, tsMs: t4 - 100, freshInput: 500, cacheWrite: 0, cacheRead: 4000, visibleOutput: 200, thinking: 0 },
      ],
      { mtimeMs: t4 },
    );
    const d4 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: t4 + 1000,
      config: { active_account_id: 'acct-keep', accounts: accountsOnlyKeep },
      query: { range: 'all' },
    });
    assert.equal(
      d4.sessions.find(s => s.session_id === delId).account_id,
      'unattributed',
      'orphaned session must NOT be re-attributed to another active account when modified',
    );

    // Busy-lock read-only fallback also treats orphaned manual attribution as unattributed and never fails!
    const lockPath = path.join(stateDir, 'index.lock');
    fs.writeFileSync(lockPath, JSON.stringify({ pid: process.pid, ts: Date.now(), nonce: 'orphan-ro' }), 'utf8');
    try {
      const staleDash = await getUsageDashboard({
        stateDir,
        convDir,
        brainDir,
        appStateDir,
        nowMs: t4 + 2000,
        lockTimeoutMs: 50,
        config: { active_account_id: 'acct-keep', accounts: accountsOnlyKeep },
        query: { range: 'all', force_refresh: false },
      });
      assert.equal(staleDash.index_stale, true);
      assert.equal(staleDash.sessions.find(s => s.session_id === manualId).account_id, 'unattributed');
      assert.equal(staleDash.ledger.unattributed_sessions, 3);
    } finally {
      try { fs.unlinkSync(lockPath); } catch { /* ignore */ }
    }

    // rebuildUsageIndex also refreshes account-stats.json cleanly.
    const t5 = t0 + 50_000;
    await rebuildUsageIndex({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: t5,
      config: { active_account_id: 'acct-keep', accounts: accountsOnlyKeep },
    });
    const statsRebuild = JSON.parse(fs.readFileSync(statsPath, 'utf8'));
    assert.equal(statsRebuild.updated_at_ms, t5);
    // v1.1 step-level attribution: delId's orphaned step 2 (5500) stays unattributed while
    // brand-new step 4 (4700) created at t4 while acct-keep was active attributes to acct-keep.
    assert.equal(statsRebuild.account_totals['acct-keep'].attributed_tokens_total, keepTokens + 4700);
    assert.equal(statsRebuild.unattributed_sessions, 3);
  });

  it('preserves 0-15s rapid turns in 0-1m survival_curve, filters wasted_tokens_est, detects DB effort_switch, reconciles null ts_ms, clamps series boundaries, breaks family ties, and redacts JWT/ghp_ titles', async () => {
    const root = makeTempDir('ag-s4-seams-');
    const stateDir = path.join(root, 'state');
    const antigravityDir = path.join(root, 'host');
    const convDir = path.join(antigravityDir, 'conversations');
    const brainDir = path.join(antigravityDir, 'brain');
    const summariesDbPath = path.join(antigravityDir, 'conversation_summaries.db');
    fs.mkdirSync(stateDir, { recursive: true });
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    // Choose a mid-day local timestamp so 24h & 7d boundary steps fall before the first seeded bucket!
    const nowDate = new Date(2026, 11, 20, 14, 30, 0, 0);
    const nowMs = nowDate.getTime();

    const rapidId = '61616161-6161-4161-8161-616161616161';
    const multiWeekId = '62626262-6262-4262-8262-626262626262';
    const effortId = '63636363-6363-4363-8363-636363636363';
    const nullTsId = '64646464-6464-4464-8464-646464646464';

    // 1. Rapid 5s warm turn (0-15s gap) in '0-1m' survival_curve bin + boundary step at exact start of 24h!
    createSyntheticSessionDb(
      path.join(convDir, `${rapidId}.db`),
      [
        {
          idx: 2,
          tsMs: nowMs - 24 * 3_600_000, // Exact start of 24h range -> must clamp into first seeded bucket!
          freshInput: 10_000,
          cacheWrite: 0,
          cacheRead: 0,
          visibleOutput: 200,
          thinking: 0,
          model: 'claude-sonnet-4-6',
        },
        {
          idx: 4,
          tsMs: nowMs - 24 * 3_600_000 + 5_000, // 5s rapid warm hit (0-15s!)
          freshInput: 500,
          cacheWrite: 0,
          cacheRead: 9_800,
          visibleOutput: 200,
          thinking: 0,
          model: 'claude-sonnet-4-6',
        },
      ],
      { mtimeMs: nowMs - 10_000 },
    );

    // 2. Multi-week session: 10 days ago had a 20k TTL expiry bust (>15s so populates pooledObs!);
    //    7d exact boundary and 1h ago steps switch models so they add 0 busts in 7d/24h ranges!
    const tenDaysAgo = nowMs - 10 * 86_400_000;
    createSyntheticSessionDb(
      path.join(convDir, `${multiWeekId}.db`),
      [
        {
          idx: 2,
          tsMs: tenDaysAgo - 400_000,
          freshInput: 20_000,
          cacheWrite: 0,
          cacheRead: 0,
          visibleOutput: 200,
          thinking: 0,
          model: 'claude-opus-4-6',
        },
        {
          idx: 4,
          tsMs: tenDaysAgo, // 400s gap -> ttl_expired (wasted = 20_000), >15s so populates pooledObs!
          freshInput: 21_000,
          cacheWrite: 0,
          cacheRead: 0,
          visibleOutput: 200,
          thinking: 0,
          model: 'claude-opus-4-6',
        },
        {
          idx: 6,
          tsMs: nowMs - 7 * 86_400_000, // Exact start of 7d range -> must clamp into first seeded bucket!
          freshInput: 10_000,
          cacheWrite: 0,
          cacheRead: 0,
          visibleOutput: 200,
          thinking: 0,
          model: 'claude-sonnet-4-6',
        },
        {
          idx: 8,
          tsMs: nowMs - 3_600_000, // 1h ago (in 24h & 7d range, 0 busts!)
          freshInput: 10_000,
          cacheWrite: 0,
          cacheRead: 0,
          visibleOutput: 200,
          thinking: 0,
          model: 'gemini-2.5-pro',
        },
      ],
      { mtimeMs: nowMs - 3_600_000 },
    );

    // 3. DB steps with effort switch: gemini-4-carbon-high -> gemini-4-carbon-xhigh
    createSyntheticSessionDb(
      path.join(convDir, `${effortId}.db`),
      [
        {
          idx: 2,
          tsMs: nowMs - 120_000,
          freshInput: 15_000,
          cacheWrite: 0,
          cacheRead: 0,
          visibleOutput: 250,
          thinking: 50,
          model: 'gemini-4-carbon-high',
        },
        {
          idx: 4,
          tsMs: nowMs - 90_000,
          freshInput: 16_000,
          cacheWrite: 0,
          cacheRead: 0,
          visibleOutput: 250,
          thinking: 50,
          model: 'gemini-4-carbon-xhigh',
        },
      ],
      { mtimeMs: nowMs - 85_000 },
    );

    // 4. DB steps with null ts_ms reconciled from transcript.jsonl created_at timestamps
    const trT0 = nowMs - 50_000;
    const trT1 = nowMs - 40_000;
    createSyntheticSessionDb(
      path.join(convDir, `${nullTsId}.db`),
      [
        {
          idx: 2,
          tsMs: null,
          freshInput: 12_000,
          cacheWrite: 0,
          cacheRead: 0,
          visibleOutput: 200,
          thinking: 0,
          model: 'gemini-2.5-pro',
        },
        {
          idx: 4,
          tsMs: null,
          freshInput: 500,
          cacheWrite: 0,
          cacheRead: 11_800,
          visibleOutput: 200,
          thinking: 0,
          model: 'gemini-2.5-pro',
        },
      ],
      { mtimeMs: nowMs - 1_000 },
    );
    writeTranscript(brainDir, nullTsId, [
      { step_index: 1, type: 'USER_INPUT', created_at: new Date(trT0 - 1000).toISOString(), content: 'Check timestamps' },
      {
        step_index: 2,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(trT0).toISOString(),
        model: 'gemini-2.5-pro',
        input_tokens: 12_000,
        cache_read_tokens: 0,
        output_tokens: 200,
      },
      {
        step_index: 4,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(trT1).toISOString(),
        model: 'gemini-2.5-pro',
        input_tokens: 500,
        cache_read_tokens: 11_800,
        output_tokens: 200,
      },
    ]);

    // 5. Summary titles containing JWT, ghp_, github_pat_, ya29., Basic, AKIA, and ://user:pass@
    const fakeJwt = 'eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.sig123456';
    createSyntheticSummariesDb(summariesDbPath, [
      {
        id: rapidId,
        title: `Auth ${fakeJwt} ghp_abcdef123456`,
        workspaceUris: JSON.stringify(['file:///C:/tmp/workspace/antigravity']),
        lastModifiedMs: nowMs - 10_000,
      },
      {
        id: multiWeekId,
        title: 'Key ya29.a0AfH6SMxyz github_pat_1234567890abcd',
        workspaceUris: JSON.stringify(['file:///C:/tmp/workspace/antigravity']),
        lastModifiedMs: nowMs - 3_600_000,
      },
      {
        id: effortId,
        title: 'Basic dXNlcjpwYXNzMTIz AKIA1234567890ABCD https://alice:topsecret@proxy.local/v1',
        workspaceUris: JSON.stringify(['file:///C:/tmp/workspace/antigravity']),
        lastModifiedMs: nowMs - 85_000,
      },
    ]);

    // 6. Family share tie-breaker: equal recorded_at_ms on gemini (delta 30%) vs 3p (delta 5%) -> gemini (30%) wins!
    const famAccount = {
      id: 'fam-tie',
      label: 'Family Tie',
      tier: 'ultra',
      is_family_pool: true,
      share_budget_pct: 33.3,
    };
    const resetIso = new Date(nowMs + 4 * 3_600_000).toISOString();
    const ledgerTie = {
      quota_snapshots: [
        { id: 'g1', account_id: 'fam-tie', bucket: 'gemini', window: '5h', remaining_pct: 90, reset_time_iso: resetIso, recorded_at_ms: nowMs - 60_000, source: 'manual' },
        { id: 'g2', account_id: 'fam-tie', bucket: 'gemini', window: '5h', remaining_pct: 60, reset_time_iso: resetIso, recorded_at_ms: nowMs - 10_000, source: 'manual' },
        { id: 'p1', account_id: 'fam-tie', bucket: '3p', window: '5h', remaining_pct: 95, reset_time_iso: resetIso, recorded_at_ms: nowMs - 60_000, source: 'manual' },
        { id: 'p2', account_id: 'fam-tie', bucket: '3p', window: '5h', remaining_pct: 90, reset_time_iso: resetIso, recorded_at_ms: nowMs - 10_000, source: 'manual' },
      ],
      snapshot_baselines: {},
      session_accounts: {},
    };

    const commonOpts = {
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir: makeEmptyAppStateDir(root),
      nowMs,
      config: { active_account_id: '', accounts: [famAccount], ttl_warn_sec: 60 },
      ledger: ledgerTie,
    };

    // Check 24h dashboard:
    const dash24 = await getUsageDashboard({ ...commonOpts, query: { range: '24h' } });
    // Exact 24 hourly buckets (step at nowMs - 24h clamped into first bucket, no 25th bucket!)
    assert.equal(dash24.series.length, 24);
    assert.ok(dash24.series[0].requests >= 1, 'boundary step at exact start of 24h must land in first bucket');

    // Exact 8-bin survival curve with 0-15s rapid warm turns preserved in '0-1m' (even though pooledObs > 0!)
    assert.deepEqual(
      dash24.cache_diagnostics.survival_curve.map(b => b.bin),
      ['0-1m', '1-2m', '2-3m', '3-4m', '4-5m', '5-10m', '10-15m', '>15m'],
    );
    const bin01m = dash24.cache_diagnostics.survival_curve[0];
    assert.ok(bin01m.samples >= 2, `expected >= 2 rapid 0-15s samples in '0-1m', got ${bin01m.samples}`);
    assert.equal(bin01m.hit_rate, 100);

    // Filtered wasted_tokens_est in 24h MUST NOT leak the 10-day-old 20k TTL expiry bust!
    assert.equal(dash24.cache_diagnostics.ttl_expired, 0);
    assert.equal(dash24.cache_diagnostics.wasted_tokens_est, 0);
    assert.equal(dash24.kpis.cache_wasted_tokens_est, 0);

    // Check 7d dashboard: exact 7 daily buckets (boundary step at nowMs - 7d clamped into first bucket!)
    const dash7d = await getUsageDashboard({ ...commonOpts, query: { range: '7d' } });
    assert.equal(dash7d.series.length, 7);
    assert.ok(dash7d.series[0].requests >= 1, 'boundary step at exact start of 7d must land in first bucket');

    // Check 'all' range DOES see the 10-day-old TTL expiry bust (20_000 wasted tokens)!
    const dashAll = await getUsageDashboard({ ...commonOpts, query: { range: 'all' } });
    assert.equal(dashAll.cache_diagnostics.ttl_expired, 1);
    assert.equal(dashAll.cache_diagnostics.wasted_tokens_est, 20_000);

    // Check family-share tie-breaker: gemini (delta 30%) beats 3p (delta 5%) on equal recorded_at_ms!
    const famRes = dashAll.ledger.accounts.find(a => a.id === 'fam-tie');
    assert.ok(famRes && famRes.family_share);
    assert.equal(famRes.family_share.pool_used_delta_pct, 30.0);

    // Check end-to-end DB effort_switch detection via getUsageSession!
    const effortSess = await getUsageSession({ ...commonOpts, sessionId: effortId });
    const effortSteps = effortSess.turns.flatMap(t => t.steps);
    assert.equal(effortSteps.length, 2);
    assert.equal(effortSteps[1].cache_event, 'effort_switch');

    // Check end-to-end null DB ts_ms reconciled from transcript.jsonl created_at (NOT dbMtimeMs)!
    const nullTsSess = await getUsageSession({ ...commonOpts, sessionId: nullTsId });
    const nullTsSteps = nullTsSess.turns.flatMap(t => t.steps);
    assert.equal(nullTsSteps.length, 2);
    assert.equal(nullTsSteps[0].ts_ms, trT0);
    assert.equal(nullTsSteps[1].ts_ms, trT1);

    // Check JWT / ghp_ / github_pat_ / ya29. / Basic / AKIA / userinfo redaction in summary titles!
    const allTitles = dashAll.sessions.map(s => s.title).join(' | ');
    for (const secret of [
      'eyJhbGci',
      'sig123456',
      'ghp_abcdef123456',
      'ya29.a0AfH6SMxyz',
      'github_pat_1234567890abcd',
      'dXNlcjpwYXNzMTIz',
      'AKIA1234567890ABCD',
      'alice:topsecret',
    ]) {
      assert.equal(allTitles.includes(secret), false, `Summary title leaked secret: ${secret} in "${allTitles}"`);
    }

    // Check CLI error sanitizer redacts JWT, ghp_, Basic, AKIA, and ://user:pass@
    const cliErrRes = runCliSubprocess([
      `bad-${fakeJwt}-ghp_abcdef123456-AKIA1234567890ABCD-https://bob:pw99@host.test/x`,
    ]);
    assert.equal(cliErrRes.parsed.ok, false);
    const errMsg = cliErrRes.parsed.error.message;
    for (const secret of ['eyJhbGci', 'sig123456', 'ghp_abcdef123456', 'AKIA1234567890ABCD', 'bob:pw99']) {
      assert.equal(errMsg.includes(secret), false, `CLI error message leaked secret: ${secret} in "${errMsg}"`);
    }
  });
});

describe('Contract v1.1 permanent ledger, SHA-256 fingerprint, 5-state lifecycle, annotations & multi-segment CLI', () => {
  it('computes exact cross-language SHA-256 fingerprints with zero plaintext leakage', async () => {
    const root = makeTempDir('ag-v11-fp-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const appStateDir = path.join(root, 'app-state');
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const vec1Expected = crypto.createHash('sha256').update(Buffer.from('v1:u:alice@example.com|s:scope-123', 'utf8')).digest('hex').slice(0, 16);
    const vec2Expected = crypto.createHash('sha256').update(Buffer.from('v1:u:bob@example.com', 'utf8')).digest('hex').slice(0, 16);
    const vec3Expected = crypto.createHash('sha256').update(Buffer.from('v1:s:scope-only', 'utf8')).digest('hex').slice(0, 16);

    assert.equal(computeCanonicalFingerprint('Alice@Example.COM ', ' scope-123\n'), vec1Expected);
    assert.equal(computeCanonicalFingerprint('Bob@Example.com', ''), vec2Expected);
    assert.equal(computeCanonicalFingerprint('', 'scope-only'), vec3Expected);
    assert.equal(computeCanonicalFingerprint('   ', '\n\t'), null);
    assert.equal(isValidFingerprint(vec1Expected), true);
    assert.equal(isValidFingerprint(vec1Expected.toUpperCase()), false);
    assert.equal(isValidFingerprint('short'), false);

    // Missing / empty dir -> null
    const emptyDir = makeEmptyAppStateDir(root);
    assert.equal(detectCurrentFingerprint({ appStateDir: emptyDir }), null);
    assert.equal(detectCurrentFingerprint({ appStateDir: path.join(root, 'nonexistent') }), null);
    assert.equal(resolveAppStateDir(emptyDir), path.resolve(emptyDir));

    // UTF-8 BOM + whitespace normalization via real files
    fs.mkdirSync(appStateDir, { recursive: true });
    fs.writeFileSync(
      path.join(appStateDir, 'app_storage.json'),
      '\uFEFF' + JSON.stringify({ 'agy.onboarding.lastLoginUsername': 'Alice@Example.COM ' }),
      'utf8',
    );
    fs.writeFileSync(path.join(appStateDir, 'credential-user-scope'), '\uFEFF scope-123\n', 'utf8');
    assert.equal(detectCurrentFingerprint({ appStateDir }), vec1Expected);

    // Verify raw email/scope/canonical NEVER appear in sqlite, sidecar, dashboard, session, or exports.
    const t0 = Date.now() - 60_000;
    const sid = 'f1f1f1f1-f1f1-41f1-81f1-f1f1f1f1f1f1';
    await getUsageDashboard({ stateDir, convDir, brainDir, appStateDir: emptyDir, nowMs: t0, query: { range: 'all' } });

    createSyntheticSessionDb(
      path.join(convDir, `${sid}.db`),
      [{ idx: 2, tsMs: t0 + 10_000, freshInput: 1000, cacheRead: 2000, visibleOutput: 200, thinking: 0 }],
      { mtimeMs: t0 + 10_000 },
    );
    const dash = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: t0 + 15_000,
      config: { active_account_id: '', accounts: [] },
      query: { range: 'all' },
    });
    assert.equal(dash.ledger.detected_fingerprint, vec1Expected);
    assert.equal(dash.ledger.detected_account_id, null);
    assert.equal(dash.ledger.unclaimed_fingerprints.length, 1);
    assert.equal(dash.ledger.unclaimed_fingerprints[0].fp_hash, vec1Expected);
    assert.equal(dash.ledger.unclaimed_fingerprints[0].draft_id, `draft:${vec1Expected.slice(0, 8)}`);

    const sess = await getUsageSession({ stateDir, convDir, brainDir, appStateDir, sessionId: sid, nowMs: t0 + 15_000 });
    const jsonOut = path.join(stateDir, 'exports', 'fp.json');
    const csvOut = path.join(stateDir, 'exports', 'fp.csv');
    await exportUsageData({ stateDir, convDir, brainDir, appStateDir, format: 'json', outPath: jsonOut, nowMs: t0 + 15_000 });
    await exportUsageData({ stateDir, convDir, brainDir, appStateDir, format: 'csv', outPath: csvOut, nowMs: t0 + 15_000 });

    const blobs = [
      JSON.stringify(dash),
      JSON.stringify(sess),
      fs.readFileSync(path.join(stateDir, ACCOUNT_STATS_FILENAME), 'utf8'),
      fs.readFileSync(jsonOut, 'utf8'),
      fs.readFileSync(csvOut, 'utf8'),
      fs.readFileSync(path.join(stateDir, INDEX_FILENAME)).toString('latin1'),
    ];
    for (const secret of ['Alice@Example.COM', 'alice@example.com', 'scope-123', 'v1:u:']) {
      for (const blob of blobs) {
        assert.equal(blob.includes(secret), false, `Fingerprint plaintext leaked: ${secret}`);
      }
    }
  });

  it('migrates real v1 SQLite database losslessly to schema_version=2 and backfills ledger_steps', () => {
    const root = makeTempDir('ag-v11-mig-');
    const stateDir = path.join(root, 'state');
    fs.mkdirSync(stateDir, { recursive: true });
    const dbPath = path.join(stateDir, INDEX_FILENAME);

    const sidHist = '01010101-0101-4101-8101-010101010101';
    const sidManual = '02020202-0202-4202-8202-020202020202';
    const sidInc = '03030303-0303-4303-8303-030303030303';

    // Construct an exact v1 SQLite schema without v2 columns or ledger_steps/events/annotations tables.
    const v1 = new DatabaseSync(dbPath);
    try {
      v1.exec(`
        CREATE TABLE index_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE cached_sessions (
          session_id TEXT PRIMARY KEY,
          db_mtime_ms REAL NOT NULL,
          db_size_bytes INTEGER NOT NULL,
          transcript_mtime_ms REAL NOT NULL,
          transcript_size_bytes INTEGER NOT NULL,
          pricing_sig TEXT NOT NULL,
          parser_version TEXT NOT NULL,
          session_json TEXT NOT NULL,
          steps_json TEXT NOT NULL,
          context_json TEXT NOT NULL,
          updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE session_attribution (
          session_id TEXT PRIMARY KEY,
          account_id TEXT NOT NULL,
          source TEXT NOT NULL,
          first_seen_ms INTEGER NOT NULL
        );
      `);
      v1.prepare('INSERT INTO index_meta VALUES (?, ?)').run('schema_version', '1');
      const insC = v1.prepare('INSERT INTO cached_sessions VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)');
      const insA = v1.prepare('INSERT INTO session_attribution VALUES (?, ?, ?, ?)');

      const mkStep = (idx, fresh, read, out) => JSON.stringify([{
        step_index: idx,
        ts_ms: 1_760_000_000_000 + idx * 1000,
        model_id: 'claude-sonnet-4-5',
        model_display: 'Claude Sonnet 4.5',
        fresh_input: fresh,
        cache_write: 0,
        cache_read: read,
        visible_output: out,
        thinking: 0,
        billed_output: out,
        total_tokens: fresh + read + out,
        context_tokens: fresh + read,
        delta_context: fresh + read,
        cost_usd_est: 0.05,
        cache_saved_usd_est: 0.01,
      }]);

      insC.run(sidHist, 1000, 100, 0, 0, 'sig1', 'v0.7.0-1', '{}', mkStep(2, 1000, 3000, 200), '{}', 1000);
      insA.run(sidHist, 'unattributed', 'historical', 1000);

      insC.run(sidManual, 2000, 200, 0, 0, 'sig1', 'v0.7.0-1', '{}', mkStep(4, 2000, 6000, 400), '{}', 2000);
      insA.run(sidManual, 'acc-a', 'manual', 2000);

      insC.run(sidInc, 3000, 300, 0, 0, 'sig1', 'v0.7.0-1', '{}', mkStep(6, 500, 1500, 100), '{}', 3000);
      insA.run(sidInc, 'acc-b', 'incremental', 3000);
    } finally {
      v1.close();
    }

    const store = openUsageIndex(stateDir, { readOnly: false });
    try {
      assert.equal(store.getMeta('schema_version'), '2');
      const allSteps = store.getAllLedgerSteps();
      assert.equal(allSteps.length, 3);

      const hStep = store.getSessionLedgerSteps(sidHist)[0];
      assert.equal(hStep.account_id, 'unattributed');
      assert.equal(hStep.attr_source, 'historical_unattributed');
      assert.equal(hStep.cache_hit_rate, 75);

      const mStep = store.getSessionLedgerSteps(sidManual)[0];
      assert.equal(mStep.account_id, 'acc-a');
      assert.equal(mStep.attr_source, 'manual');

      const iStep = store.getSessionLedgerSteps(sidInc)[0];
      assert.equal(iStep.account_id, 'acc-b');
      assert.equal(iStep.attr_source, 'manual_active');

      const cachedHist = store.getCachedSession(sidHist);
      assert.equal(cachedHist.source_present, 1);
      assert.equal(cachedHist.lifecycle_state, 'idle');
      assert.equal(cachedHist.project_id, '');
    } finally {
      store.close();
    }
  });

  it('soft-archives deleted host DBs, preserves history/attributions/events/annotations across rebuild, and supports 5-state lifecycle + restore + event dedup', async () => {
    const root = makeTempDir('ag-v11-life-');
    const stateDir = path.join(root, 'state');
    const hostDir = path.join(root, 'host');
    const convDir = path.join(hostDir, 'conversations');
    const brainDir = path.join(hostDir, 'brain');
    const summariesDbPath = path.join(hostDir, 'conversation_summaries.db');
    const appStateDir = makeEmptyAppStateDir(root);
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const t0 = Date.now() - 120_000;
    const sActive = '11110000-0000-4000-8000-000000000001';
    const sIdle = '11110000-0000-4000-8000-000000000002';
    const sKilled = '11110000-0000-4000-8000-000000000003';
    const sArchived = '11110000-0000-4000-8000-000000000004';
    const sDeleted = '11110000-0000-4000-8000-000000000005';
    const accounts = [{ id: 'acc-1', label: 'Main Account', tier: 'pro', is_family_pool: false, share_budget_pct: 100 }];

    for (const [id, tok] of [[sActive, 1000], [sIdle, 2000], [sKilled, 3000], [sArchived, 4000]]) {
      createSyntheticSessionDb(
        path.join(convDir, `${id}.db`),
        [{ idx: 2, tsMs: t0 - 10_000, freshInput: tok, cacheRead: 0, visibleOutput: 100, thinking: 0 }],
        { mtimeMs: t0 - 10_000 },
      );
    }

    createSyntheticSummariesDb(
      summariesDbPath,
      [
        { id: sActive, title: 'Active task', workspaceUris: 'file:///E:/work/alpha', projectId: 'proj-alpha-1234', status: 'RUNNING', killed: false, notFullyIdle: true, lastModifiedMs: t0 },
        { id: sIdle, title: 'Idle task', workspaceUris: 'file:///E:/work/alpha', projectId: 'proj-alpha-1234', status: 'IDLE', killed: false, notFullyIdle: false, lastModifiedMs: t0 - 1000 },
        { id: sKilled, title: 'Killed task', workspaceUris: 'file:///E:/work/beta', projectId: 'proj-beta-5678', status: 'IDLE', killed: true, notFullyIdle: false, lastModifiedMs: t0 - 2000 },
        { id: sArchived, title: 'Archived task', workspaceUris: 'file:///E:/work/beta', projectId: 'proj-beta-5678', status: 'IDLE', killed: false, notFullyIdle: false, lastModifiedMs: t0 - 3000 },
      ],
      {
        extendedCols: true,
        ftsRows: [
          { id: sActive, archived: false, project: 'Alpha Project', workspace: 'alpha' },
          { id: sArchived, archived: true, project: 'Beta Project', workspace: 'beta' },
        ],
      },
    );

    // Baseline scan
    await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, nowMs: t0, config: { active_account_id: '', accounts }, query: { range: 'all' } });

    // Create sDeleted after baseline so it attributes to acc-1, and save an annotation on it.
    const t1 = t0 + 10_000;
    const deletedDbPath = path.join(convDir, `${sDeleted}.db`);
    createSyntheticSessionDb(
      deletedDbPath,
      [{ idx: 2, tsMs: t1 - 500, freshInput: 5000, cacheWrite: 0, cacheRead: 1000, visibleOutput: 500, thinking: 0 }],
      { mtimeMs: t1 },
    );
    await saveUsageAnnotation({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir,
      sessionId: sDeleted,
      tags: ['keep-me'],
      note: 'PRIVATE_NOTE_MUST_STAY',
      pinned: true,
      nowMs: t1,
    });
    const d1 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir,
      nowMs: t1 + 1000,
      config: { active_account_id: 'acc-1', accounts },
      query: { range: 'all' },
    });
    assert.equal(d1.sessions.find(s => s.session_id === sActive).lifecycle_state, 'active');
    assert.equal(d1.sessions.find(s => s.session_id === sActive).project_id, 'proj-alpha-1234');
    assert.equal(d1.sessions.find(s => s.session_id === sActive).project_label, 'Alpha Project');
    assert.equal(d1.sessions.find(s => s.session_id === sActive).short_code, sActive.slice(0, 8));
    assert.equal(d1.sessions.find(s => s.session_id === sIdle).lifecycle_state, 'idle');
    assert.equal(d1.sessions.find(s => s.session_id === sKilled).lifecycle_state, 'killed');
    assert.equal(d1.sessions.find(s => s.session_id === sArchived).lifecycle_state, 'archived_by_host');
    assert.equal(d1.sessions.find(s => s.session_id === sDeleted).account_id, 'acc-1');
    const totalBeforeDelete = d1.kpis.total_tokens;

    // Delete sDeleted.db from disk! History + account totals MUST remain intact.
    fs.unlinkSync(deletedDbPath);
    const t2 = t0 + 20_000;
    const d2 = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir,
      nowMs: t2,
      config: { active_account_id: 'acc-1', accounts },
      query: { range: 'all' },
    });
    const delRow = d2.sessions.find(s => s.session_id === sDeleted);
    assert.ok(delRow, 'deleted host session must remain in dashboard sessions');
    assert.equal(delRow.source_present, false);
    assert.equal(delRow.lifecycle_state, 'deleted_by_host');
    assert.equal(d2.kpis.total_tokens, totalBeforeDelete, 'soft-archive must NEVER lose tokens');
    assert.equal(d2.ledger.accounts.find(a => a.id === 'acc-1').attributed_tokens_total, 6500);

    // Repeat scan to verify session_events deduplication.
    await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir,
      nowMs: t2 + 1000,
      config: { active_account_id: 'acc-1', accounts },
      query: { range: 'all' },
    });

    // Rebuild index -> preserved_archived === 1, history + attribution + events + annotation preserved!
    const reb = await rebuildUsageIndex({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir,
      nowMs: t2 + 2000,
      config: { active_account_id: 'acc-1', accounts },
    });
    assert.equal(reb.preserved_archived, 1);
    assert.equal(reb.indexed_sessions, 5);

    const delDetail = await getUsageSession({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir,
      sessionId: sDeleted,
      nowMs: t2 + 3000,
      config: { active_account_id: 'acc-1', accounts },
    });
    assert.equal(delDetail.source_present, false);
    assert.equal(delDetail.lifecycle_state, 'deleted_by_host');
    assert.equal(delDetail.account_id, 'acc-1');
    assert.equal(delDetail.total_tokens, 6500);
    assert.deepEqual(delDetail.annotation.tags, ['keep-me']);
    assert.equal(delDetail.annotation.note, 'PRIVATE_NOTE_MUST_STAY');
    assert.equal(delDetail.annotation.pinned, true);
    assert.equal(delDetail.lifecycle_events.filter(e => e.event_type === 'deleted_by_host').length, 1);
    assert.equal(delDetail.lifecycle_events.filter(e => e.event_type === 'created').length, 1);

    // Restore sDeleted.db -> transitions back and emits restored_by_host event.
    createSyntheticSessionDb(
      deletedDbPath,
      [{ idx: 2, tsMs: t1 - 500, freshInput: 5000, cacheWrite: 0, cacheRead: 1000, visibleOutput: 500, thinking: 0 }],
      { mtimeMs: t2 + 4000 },
    );
    const restoredDetail = await getUsageSession({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir,
      sessionId: sDeleted,
      nowMs: t2 + 5000,
      config: { active_account_id: 'acc-1', accounts },
    });
    assert.equal(restoredDetail.source_present, true);
    assert.equal(restoredDetail.lifecycle_state, 'idle');
    assert.equal(restoredDetail.lifecycle_events.filter(e => e.event_type === 'restored_by_host').length, 1);
  });

  it('tracks multi-segment account switching, claim-fingerprint, assign-steps, batch-assign, step_series, and new CLI subcommands', async () => {
    const root = makeTempDir('ag-v11-seg-');
    const stateDir = path.join(root, 'state');
    const hostDir = path.join(root, 'host');
    const convDir = path.join(hostDir, 'conversations');
    const brainDir = path.join(hostDir, 'brain');
    const summariesDbPath = path.join(hostDir, 'conversation_summaries.db');
    const appStateA = writeAppState(path.join(root, 'app-a'), { username: 'acctA@example.com', scope: 'scope-a' });
    const appStateB = writeAppState(path.join(root, 'app-b'), { username: 'acctB@example.com', scope: 'scope-b' });
    const emptyState = makeEmptyAppStateDir(root);
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const fpA = detectCurrentFingerprint({ appStateDir: appStateA });
    const fpB = detectCurrentFingerprint({ appStateDir: appStateB });
    assert.ok(isValidFingerprint(fpA) && isValidFingerprint(fpB) && fpA !== fpB);

    const accounts = [
      { id: 'acc-a', label: 'Account A', tier: 'pro', is_family_pool: false, share_budget_pct: 100, auto_match_fingerprint: fpA },
      { id: 'acc-b', label: 'Account B', tier: 'ultra', is_family_pool: false, share_budget_pct: 100, auto_match_fingerprint: '' },
    ];
    const configPath = path.join(root, 'config.json');
    fs.writeFileSync(configPath, JSON.stringify({ accounts, active_account_id: '' }), 'utf8');

    const t0 = Date.now() - 120_000;
    const multiId = '22220000-0000-4000-8000-000000000001';
    const histId = '22220000-0000-4000-8000-000000000002';

    // Historical unattributed session for batch-assign testing.
    createSyntheticSessionDb(
      path.join(convDir, `${histId}.db`),
      [{ idx: 2, tsMs: t0 - 20_000, freshInput: 1000, cacheWrite: 0, cacheRead: 0, visibleOutput: 200, thinking: 0 }],
      { mtimeMs: t0 - 20_000 },
    );
    createSyntheticSummariesDb(
      summariesDbPath,
      [
        { id: histId, title: 'Hist proj', workspaceUris: 'file:///E:/work/gamma', projectId: 'proj-gamma', lastModifiedMs: t0 - 20_000 },
        { id: multiId, title: 'Multi segment', workspaceUris: 'file:///E:/work/gamma', projectId: 'proj-gamma', lastModifiedMs: t0 + 10_000 },
      ],
      { extendedCols: true },
    );

    // Baseline scan (histId -> historical_unattributed).
    await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir: emptyState, nowMs: t0, config: { accounts }, query: { range: 'all' } });

    // Steps 2,4 created under fpA (bound to acc-a).
    const multiDbPath = path.join(convDir, `${multiId}.db`);
    createSyntheticSessionDb(
      multiDbPath,
      [
        { idx: 2, tsMs: t0 + 5_000, freshInput: 1000, cacheWrite: 0, cacheRead: 0, visibleOutput: 300, thinking: 0, ttftMs: 500, decodeMs: 5000 },
        { idx: 4, tsMs: t0 + 10_000, freshInput: 200, cacheWrite: 0, cacheRead: 1000, visibleOutput: 300, thinking: 0, ttftMs: 450, decodeMs: 5000 },
      ],
      { mtimeMs: t0 + 10_000 },
    );
    await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir: appStateA, nowMs: t0 + 11_000, config: { accounts }, query: { range: 'all' } });

    // Steps 6,8 appended under fpB (unbound -> draft:<fpB8>).
    createSyntheticSessionDb(
      multiDbPath,
      [
        { idx: 2, tsMs: t0 + 5_000, freshInput: 1000, cacheWrite: 0, cacheRead: 0, visibleOutput: 300, thinking: 0, ttftMs: 500, decodeMs: 5000 },
        { idx: 4, tsMs: t0 + 10_000, freshInput: 200, cacheWrite: 0, cacheRead: 1000, visibleOutput: 300, thinking: 0, ttftMs: 450, decodeMs: 5000 },
        { idx: 6, tsMs: t0 + 20_000, freshInput: 300, cacheWrite: 0, cacheRead: 1200, visibleOutput: 400, thinking: 100, ttftMs: 600, decodeMs: 5000 },
        { idx: 8, tsMs: t0 + 30_000, freshInput: 100, cacheWrite: 0, cacheRead: 1500, visibleOutput: 400, thinking: 100, ttftMs: 550, decodeMs: 5000 },
      ],
      { mtimeMs: t0 + 30_000 },
    );
    const dashBeforeClaim = await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir: appStateB, nowMs: t0 + 31_000, config: { accounts }, query: { range: 'all' } });
    assert.equal(dashBeforeClaim.ledger.unclaimed_fingerprints.length, 1);
    assert.equal(dashBeforeClaim.ledger.unclaimed_fingerprints[0].fp_hash, fpB);
    assert.equal(dashBeforeClaim.ledger.unclaimed_fingerprints[0].steps_count, 2);
    assert.equal(dashBeforeClaim.ledger.unattributed_tokens, 1200, 'draft steps must NOT pollute unattributed');

    // Claim fpB via CLI subprocess `claim-fingerprint`!
    const claimCli = runCliSubprocess([
      'claim-fingerprint',
      '--state-dir', stateDir,
      '--conv-dir', convDir,
      '--brain-dir', brainDir,
      '--summaries-db', summariesDbPath,
      '--app-state-dir', appStateB,
      '--config-json', configPath,
      '--fp-hash', fpB,
      '--account-id', 'acc-b',
    ]);
    assert.equal(claimCli.exitCode, 0);
    assert.equal(claimCli.parsed.ok, true);
    assert.equal(claimCli.parsed.data.updated_sessions, 1);
    assert.equal(claimCli.parsed.data.updated_steps, 2);
    assert.equal(claimCli.parsed.data.ledger.unclaimed_fingerprints.length, 0);

    // Verify 2 clean account_segments, step_series 3 curves, and account_switched event!
    const detail = await getUsageSession({ stateDir, convDir, brainDir, summariesDbPath, appStateDir: appStateB, sessionId: multiId, nowMs: t0 + 32_000, config: { accounts } });
    assert.equal(detail.account_segments.length, 2);
    assert.equal(detail.account_segments[0].account_id, 'acc-a');
    assert.equal(detail.account_segments[0].start_step_idx, 2);
    assert.equal(detail.account_segments[0].end_step_idx, 4);
    assert.equal(detail.account_segments[0].fp_short, fpA.slice(0, 8));
    assert.equal(detail.account_segments[1].account_id, 'acc-b');
    assert.equal(detail.account_segments[1].start_step_idx, 6);
    assert.equal(detail.account_segments[1].end_step_idx, 8);
    assert.equal(detail.account_segments[1].fp_short, fpB.slice(0, 8));
    assert.equal(detail.step_series.length, 4);
    assert.ok(detail.step_series[0].context_tokens > 0);
    assert.ok(typeof detail.step_series[1].cache_hit_rate === 'number' && detail.step_series[1].cache_hit_rate > 0);
    assert.ok(detail.step_series[0].tps_e2e !== null || detail.step_series[0].tps_decode !== null);
    assert.equal(detail.turns.flatMap(t => t.steps).every(st => Boolean(st.account_id) && Boolean(st.fp_short)), true);
    assert.ok(detail.lifecycle_events.some(e => e.event_type === 'account_switched' && e.step_idx === 6 && typeof e.summary === 'string' && e.summary.includes('账号切换')));
    assert.ok(detail.lifecycle_events.every(e => typeof e.summary === 'string' && e.summary.length > 0 && (e.step_idx === null || e.step_idx >= 0) && e.detail && typeof e.detail === 'object'));

    // Step-level account filter splits multi-segment session cleanly!
    const dashOnlyA = await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir: appStateB, nowMs: t0 + 32_000, config: { accounts }, query: { range: 'all', account_id: 'acc-a' } });
    assert.equal(dashOnlyA.kpis.requests_count, 2);
    assert.equal(dashOnlyA.kpis.total_tokens, (1000 + 300) + (200 + 1000 + 300));
    assert.equal(dashOnlyA.sessions[0].account_segments.length, 1);

    // Re-tag segment [2, 4] via CLI `assign-steps` to acc-b -> merges into 1 segment!
    const assignCli = runCliSubprocess([
      'assign-steps',
      '--state-dir', stateDir,
      '--conv-dir', convDir,
      '--brain-dir', brainDir,
      '--summaries-db', summariesDbPath,
      '--app-state-dir', appStateB,
      '--config-json', configPath,
      '--session-id', multiId,
      '--start-step', '2',
      '--end-step', '4',
      '--account-id', 'acc-b',
    ]);
    assert.equal(assignCli.exitCode, 0);
    assert.equal(assignCli.parsed.ok, true);
    assert.equal(assignCli.parsed.data.updated_steps, 2);

    const detailMerged = await getUsageSession({ stateDir, convDir, brainDir, summariesDbPath, appStateDir: appStateB, sessionId: multiId, nowMs: t0 + 33_000, config: { accounts } });
    assert.equal(detailMerged.account_segments.length, 1);
    assert.equal(detailMerged.account_segments[0].account_id, 'acc-b');

    // `batch-assign` without filters fails with CONFIG_INVALID; with project_id + only_unattributed=true updates ONLY histId!
    const badBatch = runCliSubprocess([
      'batch-assign',
      '--state-dir', stateDir,
      '--config-json', configPath,
      '--account-id', 'acc-a',
      '--query-json', JSON.stringify({}),
    ]);
    assert.equal(badBatch.parsed.ok, false);
    assert.equal(badBatch.parsed.error.code, 'CONFIG_INVALID');

    const batchCli = runCliSubprocess([
      'batch-assign',
      '--state-dir', stateDir,
      '--conv-dir', convDir,
      '--brain-dir', brainDir,
      '--summaries-db', summariesDbPath,
      '--app-state-dir', appStateB,
      '--config-json', configPath,
      '--account-id', 'acc-a',
      '--query-json', JSON.stringify({ project_id: 'proj-gamma', only_unattributed: true }),
    ]);
    assert.equal(batchCli.exitCode, 0);
    assert.equal(batchCli.parsed.ok, true);
    assert.equal(batchCli.parsed.data.updated_sessions, 1);
    assert.equal(batchCli.parsed.data.updated_steps, 1);
    assert.equal(batchCli.parsed.data.ledger.unattributed_sessions, 0);
  });

  it('handles save-annotation, dashboard lifecycle/tag/exclude filters, pinned sort, and sanitized v1.1 export without notes', async () => {
    const root = makeTempDir('ag-v11-ann-');
    const stateDir = path.join(root, 'state');
    const hostDir = path.join(root, 'host');
    const convDir = path.join(hostDir, 'conversations');
    const brainDir = path.join(hostDir, 'brain');
    const summariesDbPath = path.join(hostDir, 'conversation_summaries.db');
    const appStateDir = writeAppState(path.join(root, 'app'), { username: 'priv@example.com', scope: 'priv-scope' });
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const fp = detectCurrentFingerprint({ appStateDir });
    const accounts = [{ id: 'acc-x', label: 'Acct X', tier: 'pro', is_family_pool: false, share_budget_pct: 100, auto_match_fingerprint: fp }];
    const configPath = path.join(root, 'config.json');
    fs.writeFileSync(configPath, JSON.stringify({ accounts }), 'utf8');

    const t0 = Date.now() - 60_000;
    const sKeep = '33330000-0000-4000-8000-000000000001';
    const sPin = '33330000-0000-4000-8000-000000000002';
    const sExcl = '33330000-0000-4000-8000-000000000003';

    await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir: makeEmptyAppStateDir(root), nowMs: t0, config: { accounts }, query: { range: 'all' } });

    createSyntheticSessionDb(path.join(convDir, `${sKeep}.db`), [{ idx: 2, tsMs: t0 + 15_000, freshInput: 1000, cacheWrite: 0, cacheRead: 0, visibleOutput: 200, thinking: 0 }], { mtimeMs: t0 + 15_000 });
    createSyntheticSessionDb(path.join(convDir, `${sPin}.db`), [{ idx: 2, tsMs: t0 + 5_000, freshInput: 2000, cacheWrite: 0, cacheRead: 0, visibleOutput: 300, thinking: 0 }], { mtimeMs: t0 + 5_000 });
    createSyntheticSessionDb(path.join(convDir, `${sExcl}.db`), [{ idx: 2, tsMs: t0 + 20_000, freshInput: 90000, cacheWrite: 0, cacheRead: 0, visibleOutput: 9000, thinking: 0 }], { mtimeMs: t0 + 20_000 });
    createSyntheticSummariesDb(
      summariesDbPath,
      [
        { id: sKeep, title: 'Keep session', workspaceUris: 'file:///E:/work/z', projectId: 'proj-z', status: 'IDLE', lastModifiedMs: t0 + 15_000 },
        { id: sPin, title: 'Pinned session', workspaceUris: 'file:///E:/work/z', projectId: 'proj-z', status: 'RUNNING', notFullyIdle: true, lastModifiedMs: t0 + 5_000 },
        { id: sExcl, title: 'Excluded noisy', workspaceUris: 'file:///E:/work/z', projectId: 'proj-z', status: 'IDLE', lastModifiedMs: t0 + 20_000 },
      ],
      { extendedCols: true },
    );

    // Save annotations via CLI `save-annotation` (partial patch check + validation check).
    const ann1 = runCliSubprocess([
      'save-annotation',
      '--state-dir', stateDir,
      '--conv-dir', convDir,
      '--brain-dir', brainDir,
      '--summaries-db', summariesDbPath,
      '--app-state-dir', appStateDir,
      '--config-json', configPath,
      '--session-id', sPin,
      '--query-json', JSON.stringify({ tags: ['milestone', 'v07'], note: 'SUPER_SECRET_ANNOTATION_NOTE_777', pinned: true }),
    ]);
    assert.equal(ann1.exitCode, 0);
    assert.equal(ann1.parsed.ok, true);
    assert.deepEqual(ann1.parsed.data.annotation.tags, ['milestone', 'v07']);
    assert.equal(ann1.parsed.data.annotation.pinned, true);

    const annExcl = runCliSubprocess([
      'save-annotation',
      '--state-dir', stateDir,
      '--conv-dir', convDir,
      '--brain-dir', brainDir,
      '--summaries-db', summariesDbPath,
      '--app-state-dir', appStateDir,
      '--config-json', configPath,
      '--session-id', sExcl,
      '--query-json', JSON.stringify({ exclude_from_totals: true, tags: ['scratch'] }),
    ]);
    assert.equal(annExcl.exitCode, 0);

    // Validation errors: too many tags, tag too long, note too long
    const badTags = runCliSubprocess([
      'save-annotation',
      '--state-dir', stateDir,
      '--session-id', sKeep,
      '--query-json', JSON.stringify({ tags: Array.from({ length: 17 }, (_, i) => `t${i}`) }),
    ]);
    assert.equal(badTags.parsed.ok, false);
    assert.equal(badTags.parsed.error.code, 'CONFIG_INVALID');

    const badNote = runCliSubprocess([
      'save-annotation',
      '--state-dir', stateDir,
      '--session-id', sKeep,
      '--query-json', JSON.stringify({ note: 'x'.repeat(501) }),
    ]);
    assert.equal(badNote.parsed.ok, false);
    assert.equal(badNote.parsed.error.code, 'CONFIG_INVALID');

    // Dashboard default: excluded session omitted from sessions[] AND totals; pinned comes first!
    const dDefault = await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, nowMs: t0 + 25_000, config: { accounts }, query: { range: 'all' } });
    assert.equal(dDefault.kpis.sessions_count, 2);
    assert.equal(dDefault.kpis.total_tokens, 1200 + 2300);
    assert.equal(dDefault.sessions.length, 2);
    assert.equal(dDefault.sessions[0].session_id, sPin, 'pinned session must sort first');
    assert.deepEqual(dDefault.available_tags, ['milestone', 'scratch', 'v07']);
    assert.equal(dDefault.available_projects.length, 1);
    assert.equal(dDefault.available_projects[0].project_id, 'proj-z');

    // include_excluded: true shows sExcl in sessions[] while STILL excluding from KPIs & ledger totals!
    const dIncl = await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, nowMs: t0 + 25_000, config: { accounts }, query: { range: 'all', include_excluded: true } });
    assert.equal(dIncl.sessions.length, 3);
    assert.equal(dIncl.kpis.sessions_count, 2);
    assert.equal(dIncl.kpis.total_tokens, 3500);
    assert.equal(dIncl.ledger.accounts.find(a => a.id === 'acc-x').attributed_tokens_total, 3500);

    // Filter by tag and lifecycle_state
    const dTag = await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, nowMs: t0 + 25_000, config: { accounts }, query: { range: 'all', tag: 'milestone' } });
    assert.equal(dTag.sessions.length, 1);
    assert.equal(dTag.sessions[0].session_id, sPin);

    const dActive = await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, nowMs: t0 + 25_000, config: { accounts }, query: { range: 'all', lifecycle_state: 'active' } });
    assert.equal(dActive.sessions.length, 1);
    assert.equal(dActive.sessions[0].session_id, sPin);

    // Export JSON & CSV: contain account_segments/lifecycle_state/tags/fp_short, NEVER note or email/scope!
    const jsonOut = path.join(stateDir, 'exports', 'v11.json');
    const csvOut = path.join(stateDir, 'exports', 'v11.csv');
    await exportUsageData({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, config: { accounts }, format: 'json', outPath: jsonOut, nowMs: t0 + 25_000 });
    await exportUsageData({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, config: { accounts }, format: 'csv', outPath: csvOut, nowMs: t0 + 25_000 });

    const jsonText = fs.readFileSync(jsonOut, 'utf8');
    const csvText = fs.readFileSync(csvOut, 'utf8');
    const jsonObj = JSON.parse(jsonText);
    const pinExp = jsonObj.sessions.find(s => s.session_id === sPin);
    assert.ok(pinExp);
    assert.equal(pinExp.lifecycle_state, 'active');
    assert.ok(Array.isArray(pinExp.account_segments) && pinExp.account_segments.length === 1);
    assert.deepEqual(pinExp.tags, ['milestone', 'v07']);
    assert.equal(Object.prototype.hasOwnProperty.call(pinExp, 'annotation'), false);
    assert.equal(jsonObj.steps.every(st => st.account_id === 'acc-x' && st.fp_short === fp.slice(0, 8)), true);
    assert.ok(csvText.includes('milestone;v07'));
    assert.ok(csvText.includes(fp.slice(0, 8)));

    for (const forbidden of ['SUPER_SECRET_ANNOTATION_NOTE_777', 'priv@example.com', 'priv-scope']) {
      assert.equal(jsonText.includes(forbidden), false, `JSON export leaked: ${forbidden}`);
      assert.equal(csvText.includes(forbidden), false, `CSV export leaked: ${forbidden}`);
    }
  });

  it('fixes cross-language seam audit regressions: null annotation patches, batch updated_session_ids, auto-claim draft_fp, summaries/FTS lock preservation, empty export range, invalid step ranges, invalid UTF-8 fingerprint, and cold lock busy', async () => {
    const root = makeTempDir('ag-v11-audit-');
    const stateDir = path.join(root, 'state');
    const hostDir = path.join(root, 'host');
    const convDir = path.join(hostDir, 'conversations');
    const brainDir = path.join(hostDir, 'brain');
    const summariesDbPath = path.join(hostDir, 'conversation_summaries.db');
    const emptyState = makeEmptyAppStateDir(root);
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    // 1. Invalid UTF-8 bytes in fingerprint files -> returns null cleanly (parity with Rust str::from_utf8).
    const badUtf8Dir = path.join(root, 'bad-utf8-app');
    fs.mkdirSync(badUtf8Dir, { recursive: true });
    fs.writeFileSync(path.join(badUtf8Dir, 'credential-user-scope'), Buffer.from([0xff, 0xfe, 0xfd]));
    assert.equal(detectCurrentFingerprint({ appStateDir: badUtf8Dir }), null);
    fs.writeFileSync(path.join(badUtf8Dir, 'app_storage.json'), Buffer.from([0x7b, 0xff, 0x7d]));
    assert.equal(detectCurrentFingerprint({ appStateDir: badUtf8Dir }), null);

    // 2. Cold INDEX_LOCK_BUSY with no index DB yet must NOT write an all-zero account-stats.json.
    const coldState = path.join(root, 'cold-state');
    fs.mkdirSync(coldState, { recursive: true });
    const coldLock = path.join(coldState, 'index.lock');
    fs.writeFileSync(coldLock, JSON.stringify({ pid: process.pid, ts: Date.now(), nonce: 'cold' }), 'utf8');
    try {
      const coldDash = await getUsageDashboard({
        stateDir: coldState,
        convDir,
        brainDir,
        summariesDbPath,
        appStateDir: emptyState,
        lockTimeoutMs: 40,
        query: { range: 'all', force_refresh: false },
      });
      assert.equal(coldDash.index_stale, true);
      assert.equal(fs.existsSync(path.join(coldState, ACCOUNT_STATS_FILENAME)), false);
    } finally {
      try { fs.unlinkSync(coldLock); } catch { /* ignore */ }
    }

    // 3. saveUsageAnnotation with explicit JSON null omitted fields preserves existing tags/note/pinned/exclude_from_totals.
    const t0 = Date.now() - 15 * 86_400_000;
    const sidArch = '44440000-0000-4000-8000-000000000001';
    const sidDraft = '44440000-0000-4000-8000-000000000002';
    const sidOld = '44440000-0000-4000-8000-000000000003';
    const appDraft = writeAppState(path.join(root, 'app-draft'), { username: 'draft@example.com', scope: 'scope-draft' });
    const fpDraft = detectCurrentFingerprint({ appStateDir: appDraft });
    const accountsUnbound = [{ id: 'acc-bound', label: 'Bound', tier: 'pro', is_family_pool: false, share_budget_pct: 100, auto_match_fingerprint: '' }];
    const accountsBound = [{ id: 'acc-bound', label: 'Bound', tier: 'pro', is_family_pool: false, share_budget_pct: 100, auto_match_fingerprint: fpDraft }];
    const configUnboundPath = path.join(root, 'cfg-unbound.json');
    fs.writeFileSync(configUnboundPath, JSON.stringify({ accounts: accountsUnbound }), 'utf8');

    createSyntheticSessionDb(
      path.join(convDir, `${sidArch}.db`),
      [{ idx: 2, tsMs: t0 - 10_000, freshInput: 1000, cacheWrite: 0, cacheRead: 0, visibleOutput: 200, thinking: 0 }],
      { mtimeMs: t0 - 10_000 },
    );
    createSyntheticSessionDb(
      path.join(convDir, `${sidOld}.db`),
      [{ idx: 2, tsMs: t0 - 10 * 86_400_000, freshInput: 800, cacheWrite: 0, cacheRead: 0, visibleOutput: 100, thinking: 0 }],
      { mtimeMs: t0 - 10 * 86_400_000 },
    );
    createSyntheticSummariesDb(
      summariesDbPath,
      [
        { id: sidArch, title: 'Archived keep', workspaceUris: '', projectId: 'proj-arch', status: 'IDLE', lastModifiedMs: t0 },
        { id: sidOld, title: 'Old export', workspaceUris: 'file:///E:/work/old', projectId: 'proj-old', status: 'IDLE', lastModifiedMs: t0 - 10 * 86_400_000 },
      ],
      {
        extendedCols: true,
        ftsRows: [
          { id: sidArch, archived: true, project: 'ArchProj', workspace: 'file:///E:/work/fts-ws' },
        ],
      },
    );

    // Baseline scan with readable summaries + FTS (sidArch -> archived_by_host, workspace populated from FTS).
    const baseDash = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir: emptyState,
      nowMs: t0,
      config: { accounts: accountsUnbound },
      query: { range: 'all' },
    });
    const archInitial = baseDash.sessions.find(s => s.session_id === sidArch);
    assert.equal(archInitial.lifecycle_state, 'archived_by_host');
    assert.equal(archInitial.workspace, 'fts-ws');

    // Seed annotation then send partial patch with explicit JSON nulls via CLI and direct API.
    await saveUsageAnnotation({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir: emptyState,
      sessionId: sidArch,
      tags: ['keep-tag'],
      note: 'Keep this note',
      pinned: true,
      exclude_from_totals: false,
      nowMs: t0 + 1000,
    });
    const nullPatchRes = runCliSubprocess([
      'save-annotation',
      '--state-dir', stateDir,
      '--conv-dir', convDir,
      '--brain-dir', brainDir,
      '--summaries-db', summariesDbPath,
      '--app-state-dir', emptyState,
      '--config-json', configUnboundPath,
      '--session-id', sidArch,
      '--query-json', JSON.stringify({ tags: null, note: null, pinned: null, exclude_from_totals: true }),
    ]);
    assert.equal(nullPatchRes.exitCode, 0);
    assert.equal(nullPatchRes.parsed.ok, true);
    assert.deepEqual(nullPatchRes.parsed.data.annotation.tags, ['keep-tag']);
    assert.equal(nullPatchRes.parsed.data.annotation.note, 'Keep this note');
    assert.equal(nullPatchRes.parsed.data.annotation.pinned, true);
    assert.equal(nullPatchRes.parsed.data.annotation.exclude_from_totals, true);
    // Un-exclude sidArch so it remains in totals for later checks.
    await saveUsageAnnotation({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir: emptyState,
      sessionId: sidArch,
      tags: null,
      note: null,
      pinned: null,
      exclude_from_totals: false,
      nowMs: t0 + 2000,
    });

    // 4. Missing/removed conversation_summaries.db AND summariesOk && !ftsOk both preserve archived_by_host without restored_by_host!
    fs.unlinkSync(summariesDbPath);
    const missingSumDash = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir: emptyState,
      nowMs: t0 + 3000,
      config: { accounts: accountsUnbound },
      query: { range: 'all' },
    });
    assert.equal(missingSumDash.sessions.find(s => s.session_id === sidArch).lifecycle_state, 'archived_by_host');

    // Recreate summaries DB without conversations_fts table (summariesOk=true, ftsOk=false).
    createSyntheticSummariesDb(
      summariesDbPath,
      [{ id: sidArch, title: 'Archived keep', workspaceUris: '', projectId: 'proj-arch', status: 'IDLE', lastModifiedMs: t0 }],
      { extendedCols: true, ftsRows: null },
    );
    const noFtsDash = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir: emptyState,
      nowMs: t0 + 4000,
      config: { accounts: accountsUnbound },
      query: { range: 'all' },
    });
    assert.equal(noFtsDash.sessions.find(s => s.session_id === sidArch).lifecycle_state, 'archived_by_host');
    const archDetail = await getUsageSession({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir: emptyState,
      sessionId: sidArch,
      nowMs: t0 + 4000,
      config: { accounts: accountsUnbound },
    });
    assert.equal(archDetail.lifecycle_events.filter(e => e.event_type === 'restored_by_host').length, 0);

    // 5. Deferred draft_fp steps auto-claimed during writable sync when auto_match_fingerprint is configured.
    createSyntheticSessionDb(
      path.join(convDir, `${sidDraft}.db`),
      [
        { idx: 2, tsMs: t0 + 5000, freshInput: 500, cacheWrite: 0, cacheRead: 1000, visibleOutput: 200, thinking: 0 },
        { idx: 4, tsMs: t0 + 6000, freshInput: 500, cacheWrite: 0, cacheRead: 1000, visibleOutput: 200, thinking: 0 },
      ],
      { mtimeMs: t0 + 6000 },
    );
    const draftDash = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir: appDraft,
      nowMs: t0 + 7000,
      config: { accounts: accountsUnbound },
      query: { range: 'all' },
    });
    assert.equal(draftDash.ledger.unclaimed_fingerprints.length, 1);
    assert.equal(draftDash.ledger.unclaimed_fingerprints[0].fp_hash, fpDraft);

    // Now sync with fpDraft bound to acc-bound (no explicit claim-fingerprint call) -> auto-claimed!
    const autoClaimDash = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir: emptyState,
      nowMs: t0 + 8000,
      config: { accounts: accountsBound },
      query: { range: 'all' },
    });
    assert.equal(autoClaimDash.ledger.unclaimed_fingerprints.length, 0);
    assert.equal(autoClaimDash.ledger.accounts.find(a => a.id === 'acc-bound').attributed_tokens_total, 3400);

    // 6. batchAssignUsageAccount returns updated_session_ids and clears applied_manual_session_accounts.
    const batchRes = await batchAssignUsageAccount({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir: emptyState,
      nowMs: t0 + 9000,
      config: { accounts: accountsBound },
      accountId: 'acc-bound',
      projectId: 'proj-old',
      onlyUnattributed: true,
    });
    assert.equal(batchRes.updated_sessions, 1);
    assert.deepEqual(batchRes.updated_session_ids, [sidOld]);

    // 7. assignUsageSteps rejects start > end and negative step indices with CONFIG_INVALID.
    await assert.rejects(
      () => assignUsageSteps({
        stateDir,
        convDir,
        brainDir,
        summariesDbPath,
        appStateDir: emptyState,
        config: { accounts: accountsBound },
        sessionId: sidDraft,
        accountId: 'acc-bound',
        startStepIdx: 4,
        endStepIdx: 2,
      }),
      err => err && err.code === 'CONFIG_INVALID',
    );
    await assert.rejects(
      () => assignUsageSteps({
        stateDir,
        convDir,
        brainDir,
        summariesDbPath,
        appStateDir: emptyState,
        config: { accounts: accountsBound },
        sessionId: sidDraft,
        accountId: 'acc-bound',
        startStepIdx: -1,
        endStepIdx: 2,
      }),
      err => err && err.code === 'CONFIG_INVALID',
    );

    // 8. exportUsageData({ range: '' }) and CLI --range "" default to 'all' (includes 25-day-old sidOld).
    const emptyRangeOut = path.join(stateDir, 'exports', 'empty-range.json');
    const expRes = await exportUsageData({
      stateDir,
      convDir,
      brainDir,
      summariesDbPath,
      appStateDir: emptyState,
      config: { accounts: accountsBound },
      format: 'json',
      range: '',
      outPath: emptyRangeOut,
      nowMs: Date.now(),
    });
    assert.equal(expRes.rows, 4);
    const expObj = JSON.parse(fs.readFileSync(emptyRangeOut, 'utf8'));
    assert.equal(expObj.filters.range, 'all');
    assert.ok(expObj.sessions.some(s => s.session_id === sidOld));
  });

  it('computes pure-display recursive rollup_* without double-counting and handles cascade_subagents for assign-steps and save-annotation', async () => {
    const root = makeTempDir('ag-v11-rollup-');
    const stateDir = path.join(root, 'state');
    const hostDir = path.join(root, 'host');
    const convDir = path.join(hostDir, 'conversations');
    const brainDir = path.join(hostDir, 'brain');
    const summariesDbPath = path.join(hostDir, 'conversation_summaries.db');
    const appStateDir = makeEmptyAppStateDir(root);
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const accounts = [
      { id: 'acc-p1', label: 'Pool 1', tier: 'pro', is_family_pool: false, share_budget_pct: 100 },
      { id: 'acc-p2', label: 'Pool 2', tier: 'ultra', is_family_pool: false, share_budget_pct: 100 },
    ];
    const configPath = path.join(root, 'config.json');
    fs.writeFileSync(configPath, JSON.stringify({ accounts, active_account_id: 'acc-p1' }), 'utf8');

    const t0 = Date.now() - 60_000;
    const parentId = '55550000-0000-4000-8000-000000000001';
    const childId = '55550000-0000-4000-8000-000000000002';
    const grandId = '55550000-0000-4000-8000-000000000003';
    const leafId = '55550000-0000-4000-8000-000000000004';

    // Baseline scan first so all 4 new sessions attribute to acc-p1.
    await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, nowMs: t0, config: { accounts, active_account_id: '' }, query: { range: 'all' } });

    const specs = [
      [parentId, 1000, 200],  // 1200
      [childId, 2000, 300],   // 2300
      [grandId, 4000, 500],   // 4500
      [leafId, 600, 100],     // 700
    ];
    for (const [id, fresh, out] of specs) {
      createSyntheticSessionDb(
        path.join(convDir, `${id}.db`),
        [{ idx: 2, tsMs: t0 + 5_000, freshInput: fresh, cacheWrite: 0, cacheRead: 0, visibleOutput: out, thinking: 0, model: 'claude-sonnet-4-5' }],
        { mtimeMs: t0 + 5_000 },
      );
    }
    createSyntheticSummariesDb(
      summariesDbPath,
      [
        { id: parentId, title: 'Parent', workspaceUris: 'file:///E:/work/r', projectId: 'proj-r', parentId: null, lastModifiedMs: t0 + 5_000 },
        { id: childId, title: 'Child', workspaceUris: 'file:///E:/work/r', projectId: 'proj-r', parentId: parentId, nestingDepth: 1, lastModifiedMs: t0 + 5_000 },
        { id: grandId, title: 'Grandchild', workspaceUris: 'file:///E:/work/r', projectId: 'proj-r', parentId: childId, nestingDepth: 2, lastModifiedMs: t0 + 5_000 },
        { id: leafId, title: 'Leaf', workspaceUris: 'file:///E:/work/r', projectId: 'proj-r', parentId: null, lastModifiedMs: t0 + 5_000 },
      ],
      { extendedCols: true },
    );

    const d1 = await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, nowMs: t0 + 10_000, config: { accounts, active_account_id: 'acc-p1' }, query: { range: 'all' } });
    const pRow = d1.sessions.find(s => s.session_id === parentId);
    const cRow = d1.sessions.find(s => s.session_id === childId);
    const gRow = d1.sessions.find(s => s.session_id === grandId);
    const lRow = d1.sessions.find(s => s.session_id === leafId);

    // 1. Recursive rollup_* on dashboard matches exact sum of self + descendants; leaf equals self.
    assert.equal(pRow.rollup_total_tokens, 1200 + 2300 + 4500);
    assert.equal(pRow.rollup_cost_usd_est, Number((pRow.cost_usd_est + cRow.cost_usd_est + gRow.cost_usd_est).toFixed(6)));
    assert.equal(cRow.rollup_total_tokens, 2300 + 4500);
    assert.equal(gRow.rollup_total_tokens, 4500);
    assert.equal(lRow.rollup_total_tokens, 700);
    assert.equal(lRow.rollup_cost_usd_est, lRow.cost_usd_est);

    // Global KPIs & ledger totals MUST NOT double-count rollup_*!
    assert.equal(d1.kpis.total_tokens, 1200 + 2300 + 4500 + 700);
    assert.equal(d1.ledger.accounts.find(a => a.id === 'acc-p1').attributed_tokens_total, 8700);

    // Recursive rollup_* on getUsageSession(parent) matches dashboard.
    const pDetail = await getUsageSession({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, sessionId: parentId, nowMs: t0 + 10_000, config: { accounts, active_account_id: 'acc-p1' } });
    assert.equal(pDetail.rollup_total_tokens, 8000);
    assert.equal(pDetail.rollup_cost_usd_est, pRow.rollup_cost_usd_est);

    // 2. Seed pre-existing annotation on child, then test save-annotation cascade_subagents.
    await saveUsageAnnotation({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      sessionId: childId,
      tags: ['child-own-tag'],
      note: 'CHILD_PRIVATE_NOTE',
      pinned: true,
      exclude_from_totals: false,
      nowMs: t0 + 11_000,
    });

    // Exclude grandchild alone first -> parent rollup drops grandchild (1200 + 2300 = 3500)!
    await saveUsageAnnotation({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      sessionId: grandId,
      exclude_from_totals: true,
      nowMs: t0 + 12_000,
    });
    const dExclGrand = await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, nowMs: t0 + 12_000, config: { accounts, active_account_id: 'acc-p1' }, query: { range: 'all' } });
    assert.equal(dExclGrand.sessions.find(s => s.session_id === parentId).rollup_total_tokens, 1200 + 2300);
    assert.equal(dExclGrand.kpis.total_tokens, 1200 + 2300 + 700);

    // Restore grandchild, then test default cascade_subagents=false leaves child untouched.
    await saveUsageAnnotation({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      sessionId: grandId,
      exclude_from_totals: false,
      nowMs: t0 + 13_000,
    });
    await saveUsageAnnotation({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      sessionId: parentId,
      tags: ['parent-tag'],
      note: 'PARENT_NOTE',
      pinned: true,
      exclude_from_totals: true,
      nowMs: t0 + 14_000,
    });
    let childCheck = await getUsageSession({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, sessionId: childId, nowMs: t0 + 14_000, config: { accounts } });
    assert.equal(childCheck.annotation.exclude_from_totals, false);

    // Now cascade_subagents: true + exclude_from_totals: true via CLI -> cascades ONLY exclude_from_totals!
    const annCascTrue = runCliSubprocess([
      'save-annotation',
      '--state-dir', stateDir,
      '--conv-dir', convDir,
      '--brain-dir', brainDir,
      '--summaries-db', summariesDbPath,
      '--app-state-dir', appStateDir,
      '--config-json', configPath,
      '--session-id', parentId,
      '--cascade-subagents', 'true',
      '--query-json', JSON.stringify({ tags: ['parent-tag-2'], note: 'PARENT_NOTE_2', pinned: false, exclude_from_totals: true }),
    ]);
    assert.equal(annCascTrue.exitCode, 0);
    assert.equal(annCascTrue.parsed.ok, true);

    childCheck = await getUsageSession({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, sessionId: childId, nowMs: t0 + 15_000, config: { accounts } });
    const grandCheck = await getUsageSession({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, sessionId: grandId, nowMs: t0 + 15_000, config: { accounts } });
    assert.equal(childCheck.annotation.exclude_from_totals, true);
    assert.deepEqual(childCheck.annotation.tags, ['child-own-tag']);
    assert.equal(childCheck.annotation.note, 'CHILD_PRIVATE_NOTE');
    assert.equal(childCheck.annotation.pinned, true);
    assert.equal(grandCheck.annotation.exclude_from_totals, true);
    const statsAfterCascExcl = JSON.parse(fs.readFileSync(path.join(stateDir, ACCOUNT_STATS_FILENAME), 'utf8'));
    assert.equal(statsAfterCascExcl.account_totals['acc-p1'].attributed_tokens_total, 700);

    // Restore via cascade_subagents: true + exclude_from_totals: false.
    await saveUsageAnnotation({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      sessionId: parentId,
      exclude_from_totals: false,
      cascade_subagents: true,
      nowMs: t0 + 16_000,
    });
    const dRestored = await getUsageDashboard({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, nowMs: t0 + 16_000, config: { accounts }, query: { range: 'all' } });
    assert.equal(dRestored.kpis.total_tokens, 8700);
    assert.equal(dRestored.sessions.find(s => s.session_id === childId).annotation.exclude_from_totals, false);
    assert.equal(dRestored.sessions.find(s => s.session_id === grandId).annotation.exclude_from_totals, false);

    // 3. assignUsageSteps whole-session cascade_subagents default true updates parent + child + grandchild;
    //    --no-cascade-subagents / false updates ONLY parent!
    const assignCasc = await assignUsageSteps({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      config: { accounts },
      sessionId: parentId,
      accountId: 'acc-p2',
      nowMs: t0 + 17_000,
    });
    assert.equal(assignCasc.updated_steps, 3);
    assert.deepEqual(assignCasc.updated_session_ids.slice().sort(), [parentId, childId, grandId].sort());
    assert.equal(assignCasc.ledger.accounts.find(a => a.id === 'acc-p2').attributed_tokens_total, 8000);
    assert.equal(assignCasc.ledger.accounts.find(a => a.id === 'acc-p1').attributed_tokens_total, 700);

    // Re-assign parent ONLY back to acc-p1 with CLI --no-cascade-subagents.
    const assignNoCascCli = runCliSubprocess([
      'assign-steps',
      '--state-dir', stateDir,
      '--conv-dir', convDir,
      '--brain-dir', brainDir,
      '--summaries-db', summariesDbPath,
      '--app-state-dir', appStateDir,
      '--config-json', configPath,
      '--session-id', parentId,
      '--account-id', 'acc-p1',
      '--no-cascade-subagents',
    ]);
    assert.equal(assignNoCascCli.exitCode, 0);
    assert.equal(assignNoCascCli.parsed.ok, true);
    assert.equal(assignNoCascCli.parsed.data.updated_steps, 1);
    assert.deepEqual(assignNoCascCli.parsed.data.updated_session_ids, [parentId]);
    assert.equal(assignNoCascCli.parsed.data.ledger.accounts.find(a => a.id === 'acc-p1').attributed_tokens_total, 1200 + 700);
    assert.equal(assignNoCascCli.parsed.data.ledger.accounts.find(a => a.id === 'acc-p2').attributed_tokens_total, 2300 + 4500);
  });
});

describe('Contract v1.2 (v0.7.1) safe TTL, fingerprint capsule fallback, dual quota pools, z-index yielding & host sync decoupling', () => {
  it('uses safeTtlMs in refreshActiveContextTtl instead of raw ttlMs', async () => {
    const root = makeTempDir('ag-v12-ttl-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const appStateDir = makeEmptyAppStateDir(root);
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const nowMs = Date.now();
    const sid = '71710000-0000-4000-8000-000000000001';
    const gapSpecs = [
      { gapFromPrev: 0, cacheRead: 0, freshInput: 10_000 },
      { gapFromPrev: 300_000, cacheRead: 9_000, freshInput: 1_500 }, // warm 5m
      { gapFromPrev: 420_000, cacheRead: 9_500, freshInput: 1_200 }, // warm 7m
      { gapFromPrev: 540_000, cacheRead: 9_800, freshInput: 1_000 }, // warm 9m
      { gapFromPrev: 720_000, cacheRead: 0, freshInput: 12_000 },    // cold 12m
      { gapFromPrev: 900_000, cacheRead: 0, freshInput: 13_000 },    // cold 15m
    ];
    let tsCursor = nowMs - 3_600_000;
    const steps = gapSpecs.map((g, i) => {
      tsCursor += g.gapFromPrev;
      return {
        idx: (i + 1) * 2,
        genIdx: i,
        tsMs: tsCursor,
        freshInput: g.freshInput,
        cacheRead: g.cacheRead,
        visibleOutput: 200,
        thinking: 0,
        model: 'claude-sonnet-4-5',
      };
    });
    const lastTs = steps[steps.length - 1].tsMs;
    const evalNow = lastTs + 60_000;
    createSyntheticSessionDb(path.join(convDir, `${sid}.db`), steps, { mtimeMs: lastTs });

    const dash = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir,
      nowMs: evalNow,
      query: { range: 'all' },
    });
    const store = openUsageIndex(stateDir, { readOnly: true });
    let obs = [];
    try {
      const ctxJson = JSON.parse(store.getCachedSession(sid).context_json || '{}');
      obs = ctxJson.ttl_observations || [];
    } finally {
      store.close();
    }
    const profile = estimateTtlProfile(obs, { nowMs: evalNow });
    assert.equal(profile.source, 'learned');
    assert.ok(profile.safeTtlMs < profile.ttlMs, `expected safeTtlMs (${profile.safeTtlMs}) < ttlMs (${profile.ttlMs})`);

    const expectedSafeSec = Math.max(0, Math.ceil((profile.safeTtlMs - 60_000) / 1000));
    const rawSec = Math.max(0, Math.ceil((profile.ttlMs - 60_000) / 1000));
    assert.equal(dash.active_context.ttl_source, 'learned');
    assert.equal(dash.active_context.ttl_remaining_sec, expectedSafeSec);
    assert.ok(dash.active_context.ttl_remaining_sec < rawSec);
  });

  it('resolves capsule fingerprint fallback, dual quota pools with gemini tie-break, dual-window family share, strict endpoint alignment, and <8KB overlay budget', async () => {
    const root = makeTempDir('ag-v12-ledger-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    fs.mkdirSync(stateDir, { recursive: true });
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const appFpDir = writeAppState(path.join(root, 'app-fp'), { username: 'fp-user@example.com', scope: 'scope-fp-12' });
    const fpHash = detectCurrentFingerprint({ appStateDir: appFpDir });
    const nowMs = Date.now();
    const sid = '72720000-0000-4000-8000-000000000001';

    // Baseline scan first so subsequent steps attribute to acc-fp
    const accounts = [
      {
        id: 'acc-fp',
        label: 'FP Family',
        tier: 'ultra',
        is_family_pool: true,
        share_budget_pct: 33.3,
        auto_match_fingerprint: fpHash,
      },
      ...Array.from({ length: 10 }, (_, idx) => ({
        id: `acc-other-${idx + 1}`,
        label: `Other Account ${idx + 1}`,
        tier: 'pro',
        is_family_pool: false,
        share_budget_pct: 100,
        auto_match_fingerprint: '',
      })),
    ];
    await getUsageDashboard({ stateDir, convDir, brainDir, appStateDir: appFpDir, nowMs: nowMs - 120_000, config: { active_account_id: '', accounts }, query: { range: 'all' } });

    // Create session with huge post-probe step (must NOT inflate family share when curr_stats is present!)
    createSyntheticSessionDb(
      path.join(convDir, `${sid}.db`),
      [
        { idx: 2, tsMs: nowMs - 50_000, freshInput: 1_000_000, cacheRead: 0, visibleOutput: 200_000, thinking: 0, model: 'claude-opus-4-6' },
        { idx: 4, tsMs: nowMs - 10_000, freshInput: 5_000_000, cacheRead: 0, visibleOutput: 1_000_000, thinking: 0, model: 'claude-opus-4-6' },
      ],
      { mtimeMs: nowMs - 10_000 },
    );

    const reset5h = new Date(nowMs + 4 * 3_600_000).toISOString();
    const resetWeekly = new Date(nowMs + 5 * 86_400_000).toISOString();
    const snapTs = nowMs - 30_000;
    const ledger = {
      quota_snapshots: [
        // Older baseline snaps for both 5h (gemini) and weekly (3p)
        { id: 'g5-0', account_id: 'acc-fp', bucket: 'gemini', window: '5h', remaining_pct: 90.0, reset_time_iso: reset5h, recorded_at_ms: snapTs - 60_000, source: 'cli' },
        { id: 'g5-1', account_id: 'acc-fp', bucket: 'gemini', window: '5h', remaining_pct: 60.0, reset_time_iso: reset5h, recorded_at_ms: snapTs, source: 'cli' },
        // Put 3p AFTER gemini at exact same recorded_at_ms -> compat latest_quota_5h MUST still prefer gemini!
        { id: 'p5-1', account_id: 'acc-fp', bucket: '3p', window: '5h', remaining_pct: 42.0, reset_time_iso: reset5h, recorded_at_ms: snapTs, source: 'cli' },
        { id: 'gw-1', account_id: 'acc-fp', bucket: 'gemini', window: 'weekly', remaining_pct: 77.0, reset_time_iso: resetWeekly, recorded_at_ms: snapTs, source: 'cli' },
        { id: 'pw-0', account_id: 'acc-fp', bucket: '3p', window: 'weekly', remaining_pct: 80.0, reset_time_iso: resetWeekly, recorded_at_ms: snapTs - 60_000, source: 'cli' },
        { id: 'pw-1', account_id: 'acc-fp', bucket: '3p', window: 'weekly', remaining_pct: 55.0, reset_time_iso: resetWeekly, recorded_at_ms: snapTs, source: 'cli' },
      ],
      snapshot_baselines: {
        // Strict endpoint alignment: recorded cost_usd delta = 5.0 (5% of $100 ultra 5h), NOT inflated by huge live step!
        'g5-0': { tokens: 100_000, cost_usd: 1.0 },
        'g5-1': { tokens: 200_000, cost_usd: 6.0 },
        // Missing curr_stats for pw-1 -> falls back to live cost/tokens
        'pw-0': { tokens: 0, cost_usd: 0.0 },
      },
      session_accounts: {},
    };

    const dash = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir: appFpDir,
      nowMs,
      config: { active_account_id: '', accounts },
      ledger,
      query: { range: 'all' },
    });
    const acc = dash.ledger.accounts.find(a => a.id === 'acc-fp');
    assert.equal(acc.latest_quota_gemini_5h.remaining_pct, 60.0);
    assert.equal(acc.latest_quota_gemini_weekly.remaining_pct, 77.0);
    assert.equal(acc.latest_quota_3p_5h.remaining_pct, 42.0);
    assert.equal(acc.latest_quota_3p_weekly.remaining_pct, 55.0);
    // Equal recorded_at_ms tie-break prefers gemini over 3p regardless of input ordering!
    assert.equal(acc.latest_quota_5h.bucket, 'gemini');
    assert.equal(acc.latest_quota_5h.remaining_pct, 60.0);
    assert.equal(acc.latest_quota_weekly.bucket, 'gemini');
    assert.equal(acc.latest_quota_weekly.remaining_pct, 77.0);

    // Dual-window family share + *_bucket + strict [base_stats, curr_stats] alignment
    assert.equal(acc.family_share_5h_bucket, 'gemini');
    assert.equal(acc.family_share_5h.pool_used_delta_pct, 30.0);
    assert.equal(acc.family_share_5h.my_est_pct, 5.0);
    assert.equal(acc.family_share_5h.others_est_pct, 25.0);
    assert.equal(acc.family_share_weekly_bucket, '3p');
    assert.equal(acc.family_share_weekly.pool_used_delta_pct, 25.0);
    // For legacy v1.2 fixtures without third_party_* fields, missing curr_stats for 3p MUST fall back to 0 (no Gemini bleed!).
    assert.equal(acc.family_share_weekly.my_est_pct, 0.0, 'legacy 3p baseline without third_party_* must not pull Gemini live cost');
    assert.equal(acc.family_share_weekly.others_est_pct, 25.0);
    assert.deepEqual(acc.family_share, acc.family_share_5h);

    // 3. Test base_stats missing strict [baseline.recorded_at_ms, latest.recorded_at_ms] boundary (ignores step at nowMs - 10_000 > snapTs)
    const dashNoBase = await getUsageDashboard({
      stateDir,
      convDir,
      brainDir,
      appStateDir: appFpDir,
      nowMs,
      config: { active_account_id: '', accounts },
      ledger: {
        ...ledger,
        snapshot_baselines: {},
      },
      query: { range: 'all' },
    });
    const accNoBase = dashNoBase.ledger.accounts.find(a => a.id === 'acc-fp');
    // Only step idx 2 (ts = nowMs - 50_000, model = claude-opus-4-6 [3p], inside [snapTs - 60_000, snapTs]) is counted,
    // NOT step idx 4 (nowMs - 10_000)! Under v1.6 strict pool separation:
    // - gemini 5h pair (g5-0 -> g5-1) MUST NOT count 3p claude-opus-4-6 steps => 0.0%
    // - 3p weekly pair (pw-0 -> pw-1, $400 ultra weekly capacity) counts $10 / $400 => 2.5%
    assert.equal(accNoBase.family_share_5h.my_est_pct, 0.0);
    assert.equal(accNoBase.family_share_weekly.my_est_pct, 2.5);

    // Overlay snapshot resolves active account via detected_account_id & stays strictly < 8192 bytes
    const ov = await refreshOverlaySnapshot({
      stateDir,
      convDir,
      brainDir,
      appStateDir: appFpDir,
      nowMs,
      config: { active_account_id: '', accounts },
      ledger,
    });
    const ovBytes = Buffer.byteLength(JSON.stringify(ov), 'utf8');
    assert.ok(ovBytes < 8192, `overlay-snapshot.json exceeded 8KB: ${ovBytes} bytes`);
    assert.equal(ov.capsule.account_id, 'acc-fp');
    assert.equal(ov.capsule.account_label, 'FP Family');
    assert.equal(ov.popover.ledger.detected_account_id, 'acc-fp');
    assert.equal(ov.popover.ledger.family_summary.length, 2);
    assert.equal(ov.popover.ledger.family_summary[0].window, '5h');
    assert.equal(ov.popover.ledger.family_summary[0].bucket, 'gemini');
    assert.equal(ov.popover.ledger.family_summary[1].window, 'weekly');
    assert.equal(ov.popover.ledger.family_summary[1].bucket, '3p');
    assert.equal(ov.popover.ledger.accounts[0].latest_quota_gemini_5h.remaining_pct, 60.0);
    assert.equal(ov.popover.ledger.accounts[0].latest_quota_3p_weekly.remaining_pct, 55.0);
  });

  it('verifies overlay.js z-index yielding, safe TTL label, dual quota pools & family share, and langpack-host sync decoupling', () => {
    const overlaySrc = fs.readFileSync(path.resolve(__dirname, '..', 'overlay.js'), 'utf8');
    const hostSrc = fs.readFileSync(path.resolve(__dirname, '..', '..', 'langpack-host.mjs'), 'utf8');

    // Minimal DOM harness for overlay.js VM execution
    const matchesSel = (node, sel) => {
      if (!node || node.nodeType !== 1) return false;
      const parts = sel.trim().split(/\s+/);
      const checkOne = (el, s) => {
        if (!el || el.nodeType !== 1) return false;
        let rest = s;
        while (rest.length > 0) {
          if (rest.startsWith('#')) {
            const m = rest.match(/^#([^\s.#[]+)/);
            if (!m || el.id !== m[1]) return false;
            rest = rest.slice(m[0].length);
          } else if (rest.startsWith('.')) {
            const m = rest.match(/^\.([^\s.#[]+)/);
            if (!m || !String(el._attrs.get('class') || '').split(/\s+/).includes(m[1])) return false;
            rest = rest.slice(m[0].length);
          } else if (rest.startsWith('[')) {
            const m = rest.match(/^\[([^=\]]+)="([^"]*)"\]/);
            if (!m || el.getAttribute(m[1]) !== m[2]) return false;
            rest = rest.slice(m[0].length);
          } else {
            return false;
          }
        }
        return true;
      };
      if (!checkOne(node, parts[parts.length - 1])) return false;
      let cur = node.parentNode;
      for (let i = parts.length - 2; i >= 0; i -= 1) {
        while (cur && !checkOne(cur, parts[i])) cur = cur.parentNode;
        if (!cur) return false;
        cur = cur.parentNode;
      }
      return true;
    };
    const walk = (n, out = []) => {
      for (const c of n.childNodes || []) {
        if (c.nodeType === 1) { out.push(c); walk(c, out); }
      }
      return out;
    };
    class Target {
      constructor() { this._l = new Map(); }
      addEventListener(t, fn) { if (!this._l.has(t)) this._l.set(t, []); this._l.get(t).push(fn); }
      removeEventListener(t, fn) { this._l.set(t, (this._l.get(t) || []).filter(f => f !== fn)); }
      dispatchEvent(ev) { for (const fn of (this._l.get(ev.type) || []).slice()) fn.call(this, { target: this, button: 0, clientX: 0, clientY: 0, preventDefault() {}, composedPath: () => [this], ...ev }); }
    }
    class El extends Target {
      constructor(tag) {
        super();
        this.nodeType = 1; this.tagName = tag.toUpperCase(); this.parentNode = null; this.childNodes = [];
        this._attrs = new Map(); this._text = ''; this.style = {}; this.hidden = false; this.shadowRoot = null;
        this.classList = {
          _set: () => new Set(String(this._attrs.get('class') || '').trim().split(/\s+/).filter(Boolean)),
          _save: s => this._attrs.set('class', [...s].join(' ')),
          contains: cls => this.classList._set().has(cls),
          add: (...names) => { const s = this.classList._set(); for (const n of names) if (n) s.add(n); this.classList._save(s); },
          remove: (...names) => { const s = this.classList._set(); for (const n of names) s.delete(n); this.classList._save(s); },
          toggle: (name, force) => {
            const s = this.classList._set();
            const on = force === undefined ? !s.has(name) : Boolean(force);
            if (on) s.add(name); else s.delete(name);
            this.classList._save(s);
            return on;
          },
        };
      }
      querySelectorAll(s) { return walk(this).filter(x => matchesSel(x, s)); }
      querySelector(s) { return this.querySelectorAll(s)[0] || null; }
      get id() { return this._attrs.get('id') || ''; }
      set id(v) { this._attrs.set('id', String(v)); }
      get className() { return this._attrs.get('class') || ''; }
      set className(v) { this._attrs.set('class', String(v)); }
      get firstChild() { return this.childNodes[0] || null; }
      get textContent() { return this.childNodes.length ? this.childNodes.map(c => c.textContent).join('') : this._text; }
      set textContent(v) { this.childNodes = []; this._text = String(v ?? ''); }
      setAttribute(k, v) { this._attrs.set(k, String(v)); }
      getAttribute(k) { return this._attrs.has(k) ? this._attrs.get(k) : null; }
      removeAttribute(k) { this._attrs.delete(k); }
      appendChild(c) { if (c.parentNode) c.parentNode.removeChild(c); c.parentNode = this; this.childNodes.push(c); return c; }
      removeChild(c) { const i = this.childNodes.indexOf(c); if (i >= 0) { this.childNodes.splice(i, 1); c.parentNode = null; } return c; }
      attachShadow() {
        const sr = new Target();
        sr.nodeType = 11; sr.childNodes = [];
        sr.appendChild = c => { c.parentNode = sr; sr.childNodes.push(c); return c; };
        sr.removeChild = c => { const i = sr.childNodes.indexOf(c); if (i >= 0) sr.childNodes.splice(i, 1); return c; };
        sr.querySelectorAll = s => walk(sr).filter(x => matchesSel(x, s));
        sr.querySelector = s => sr.querySelectorAll(s)[0] || null;
        this.shadowRoot = sr;
        return sr;
      }
      getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 }; }
      click() { this.dispatchEvent({ type: 'click', target: this }); }
    }
    const doc = new Target();
    doc.title = 'Antigravity';
    doc.documentElement = new El('html');
    doc.body = new El('body');
    doc.documentElement.appendChild(doc.body);
    doc.createElement = tag => new El(tag);
    doc.getElementById = id => walk(doc.documentElement).find(x => x.id === id) || null;
    doc.querySelectorAll = s => walk(doc.documentElement).filter(x => matchesSel(x, s));
    doc.querySelector = s => doc.querySelectorAll(s)[0] || null;

    const win = new Target();
    win.innerWidth = 1280; win.innerHeight = 720; win.top = win;
    win.getComputedStyle = e => e?.style || {};
    win.requestAnimationFrame = () => 1;
    win.cancelAnimationFrame = () => {};

    const ctx = vm.createContext({
      window: win, document: doc, location: { href: 'vscode-file://vscode-app/index.html' },
      setInterval: () => 1, clearInterval: () => {}, setTimeout: () => 1, clearTimeout: () => {},
      Date, Math, JSON, Set, Map, Array, Number, String, Boolean, Object, RegExp, parseFloat,
    });
    vm.runInContext(overlaySrc, ctx, { filename: 'overlay.js' });

    const host = doc.getElementById('ag-control-usage-host');
    const sr = host.shadowRoot;
    assert.equal(host.style.zIndex, '35');
    assert.match(overlaySrc, /:host\s*\{[^}]*z-index:\s*35;/);

    const toggle = sr.querySelector('[data-role="capsule-toggle"]');
    const handle = sr.querySelector('[data-role="drag-handle"]');
    const body = sr.querySelector('[data-role="popover-body"]');

    const resetSoon = new Date(Date.now() + 2 * 3_600_000).toISOString();
    const resetWeek = new Date(Date.now() + 4 * 86_400_000).toISOString();
    win.__AG_USAGE_OVERLAY__.update({
      enabled: true,
      updated_at_ms: Date.now(),
      ttl_warn_sec: 120,
      capsule: { ttl_remaining_sec: 420, account_id: '', account_label: 'FP Family' },
      popover: {
        context: { ttl_remaining_sec: 420 },
        speed: { tps_e2e: 40, tps_decode: 80, cache_diagnostics: { survival_curve: [] } },
        session: { recent_turns: [] },
        ledger: {
          active_account_id: '',
          detected_account_id: 'acc-fp',
          accounts: [
            {
              id: 'acc-fp',
              label: 'FP Family',
              tier: 'ultra',
              is_family_pool: true,
              share_budget_pct: 33.3,
              attributed_tokens_total: 123_000,
              attributed_cost_usd_est: 1.5,
              latest_quota_gemini_5h: { bucket: 'gemini', window: '5h', remaining_pct: 62, reset_time_iso: resetSoon },
              latest_quota_gemini_weekly: { bucket: 'gemini', window: 'weekly', remaining_pct: 78, reset_time_iso: resetWeek },
              latest_quota_3p_5h: { bucket: '3p', window: '5h', remaining_pct: 45, reset_time_iso: resetSoon },
              latest_quota_3p_weekly: { bucket: '3p', window: 'weekly', remaining_pct: 55, reset_time_iso: resetWeek },
            },
          ],
          family_summary: [
            { window: '5h', bucket: 'gemini', pool_used_delta_pct: 30, my_est_pct: 5, others_est_pct: 25, budget_pct: 33.3, level: 'ok' },
            { window: 'weekly', bucket: '3p', pool_used_delta_pct: 20, my_est_pct: 12, others_est_pct: 8, budget_pct: 33.3, level: 'ok' },
          ],
        },
      },
    });

    // Z-index yielding: open -> 45, close -> 35, drag start -> 45, drag end -> 35, open+drag end -> stays 45
    toggle.click();
    assert.equal(host.style.zIndex, '45');
    toggle.click();
    assert.equal(host.style.zIndex, '35');
    handle.dispatchEvent({ type: 'pointerdown', button: 0, clientX: 100, clientY: 100 });
    assert.equal(host.style.zIndex, '45');
    win.dispatchEvent({ type: 'pointerup' });
    assert.equal(host.style.zIndex, '35');

    toggle.click();
    assert.equal(host.style.zIndex, '45');
    handle.dispatchEvent({ type: 'pointerdown', button: 0, clientX: 100, clientY: 100 });
    win.dispatchEvent({ type: 'pointerup' });
    assert.equal(host.style.zIndex, '45');

    // Tab 2 Speed & Cache: healthy TTL vs warning TTL
    sr.querySelector('[data-tab="speed"]').click();
    assert.ok(body.textContent.includes('安全估算 · 动态缓存'));
    assert.equal(body.textContent.includes('即将过期'), false);
    win.__AG_USAGE_OVERLAY__.update({
      enabled: true,
      updated_at_ms: Date.now(),
      ttl_warn_sec: 300,
      capsule: { ttl_remaining_sec: 90 },
      popover: { context: { ttl_remaining_sec: 90 }, speed: {}, session: {}, ledger: {} },
    });
    assert.ok(body.textContent.includes('即将过期'));

    // Tab 4 Account & Share: fingerprint fallback + dual quota pools + reset times + dual-window family share
    win.__AG_USAGE_OVERLAY__.update({
      enabled: true,
      updated_at_ms: Date.now(),
      ttl_warn_sec: 120,
      capsule: { ttl_remaining_sec: 420, account_id: '', account_label: '未归属' },
      popover: {
        ledger: {
          active_account_id: '',
          detected_account_id: 'acc-fp',
          accounts: [
            {
              id: 'acc-fp',
              label: 'FP Family',
              tier: 'ultra',
              is_family_pool: true,
              share_budget_pct: 33.3,
              attributed_tokens_total: 123_000,
              attributed_cost_usd_est: 1.5,
              latest_quota_gemini_5h: { bucket: 'gemini', window: '5h', remaining_pct: 62, reset_time_iso: resetSoon },
              latest_quota_gemini_weekly: { bucket: 'gemini', window: 'weekly', remaining_pct: 78, reset_time_iso: resetWeek },
              latest_quota_3p_5h: { bucket: '3p', window: '5h', remaining_pct: 45, reset_time_iso: resetSoon },
              latest_quota_3p_weekly: { bucket: '3p', window: 'weekly', remaining_pct: 55, reset_time_iso: resetWeek },
            },
          ],
          family_summary: [
            { window: '5h', bucket: 'gemini', pool_used_delta_pct: 30, my_est_pct: 5, others_est_pct: 25, budget_pct: 33.3, level: 'ok' },
            { window: 'weekly', bucket: '3p', pool_used_delta_pct: 20, my_est_pct: 12, others_est_pct: 8, budget_pct: 33.3, level: 'ok' },
          ],
        },
      },
    });
    sr.querySelector('[data-tab="account"]').click();
    assert.ok(body.textContent.includes('FP Family'));
    assert.ok(body.textContent.includes('Gemini 模型'));
    assert.ok(body.textContent.includes('Claude & GPT (3P)'));
    assert.equal(body.querySelectorAll('[data-quota-pool="gemini"] .ag-quota-group').length, 2);
    assert.equal(body.querySelectorAll('[data-quota-pool="3p"] .ag-quota-group').length, 2);
    assert.ok(body.textContent.includes('重置 '));
    assert.ok(body.textContent.includes('Gemini · 5h 窗口'));
    assert.ok(body.textContent.includes('3P · 周窗口'));
    assert.equal(body.querySelectorAll('[data-role="family-share-bar"]').length, 2);

    win.__AG_USAGE_OVERLAY__.teardown();

    // langpack-host.mjs decoupling checks
    assert.match(hostSrc, /function isUsageSyncEnabled\(\)\s*\{[\s\S]*?usage\.enabled !== false/);
    assert.match(hostSrc, /function isOverlayEnabled\(\)\s*\{[\s\S]*?isUsageSyncEnabled\(\) && usage\.overlay_enabled === true/);
    assert.match(hostSrc, /function getOverlayConfigKey\(\)\s*\{[\s\S]*?overlay_enabled:\s*Boolean\(usage\.overlay_enabled\)/);
    assert.match(hostSrc, /function triggerOverlaySnapshotRefreshIfNeeded\(force = false\)\s*\{\s*if \(!isUsageSyncEnabled\(\)\) return;\s*if \(overlayRefreshing\) \{\s*if \(force\) overlayRefreshPending = true;\s*return;\s*\}/);
    assert.match(hostSrc, /session\.refreshOverlay = async \(\) => \{\s*if \(!isOverlayEnabled\(\)\)/);
  });

  it('supports usage.ttl_override_sec manual TTL across dashboard, session detail, overlay snapshot, and overlay.js without mutating survival_curve', async () => {
    const root = makeTempDir('ag-v13-manual-ttl-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const appStateDir = makeEmptyAppStateDir(root);
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const nowMs = 1_760_100_000_000;
    const sid = '11112222-3333-4444-5555-666677778888';
    const lastStepTs = nowMs - 120_000; // 2 minutes ago
    const stepTimes = [
      lastStepTs - 900_000,
      lastStepTs - 600_000, // 5m warm
      lastStepTs - 120_000, // 8m cold
      lastStepTs,           // 2m warm
    ];
    createSyntheticSessionDb(
      path.join(convDir, `${sid}.db`),
      [
        { idx: 1, tsMs: stepTimes[0], model: 'gemini-4-neon', freshInput: 50_000, cacheWrite: 50_000, cacheRead: 0, visibleOutput: 1_000, thinking: 0 },
        { idx: 2, tsMs: stepTimes[1], model: 'gemini-4-neon', freshInput: 2_000, cacheWrite: 3_000, cacheRead: 95_000, visibleOutput: 1_000, thinking: 0 },
        { idx: 3, tsMs: stepTimes[2], model: 'gemini-4-neon', freshInput: 95_000, cacheWrite: 5_000, cacheRead: 0, visibleOutput: 1_000, thinking: 0 },
        { idx: 4, tsMs: stepTimes[3], model: 'gemini-4-neon', freshInput: 2_000, cacheWrite: 3_000, cacheRead: 95_000, visibleOutput: 1_000, thinking: 0 },
      ],
      { mtimeMs: lastStepTs },
    );

    const autoDash = await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir, nowMs,
      config: { ttl_override_sec: 0 },
      query: { range: 'all' },
    });
    assert.notEqual(autoDash.active_context.ttl_source, 'manual');

    const manualDash = await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir, nowMs,
      config: { ttl_override_sec: 600 },
      query: { range: 'all' },
    });
    assert.equal(manualDash.active_context.ttl_source, 'manual');
    assert.equal(manualDash.active_context.ttl_remaining_sec, 480); // 600 - 120, no 75% discount
    assert.deepEqual(manualDash.cache_diagnostics.survival_curve, autoDash.cache_diagnostics.survival_curve);

    const manualSession = await getUsageSession({
      stateDir, convDir, brainDir, appStateDir, nowMs,
      sessionId: sid,
      config: { ttl_override_sec: 600 },
    });
    assert.equal(manualSession.context_breakdown.ttl_source, 'manual');
    assert.equal(manualSession.context_breakdown.ttl_remaining_sec, 480);

    const manualSnap = await refreshOverlaySnapshot({
      stateDir, convDir, brainDir, appStateDir, nowMs,
      config: { ttl_override_sec: 600 },
    });
    assert.equal(manualSnap.ttl_override_sec, 600);
    assert.equal(manualSnap.capsule.ttl_remaining_sec, 480);
    assert.equal(manualSnap.popover.context.ttl_source, 'manual');

    // Verify overlay.js Speed tab displays custom TTL label and preserves warning override
    const overlaySrc = fs.readFileSync(path.resolve(__dirname, '..', 'overlay.js'), 'utf8');
    class El {
      constructor(tag) {
        this.tagName = String(tag).toUpperCase();
        this.children = [];
        this.attrs = new Map();
        this.style = {};
        this.listeners = new Map();
        this._text = '';
        this.hidden = false;
        this.parentNode = null;
        this.classList = {
          toggle: (name, force) => {
            const set = new Set(String(this.attrs.get('class') || '').split(/\s+/).filter(Boolean));
            const add = force === undefined ? !set.has(name) : Boolean(force);
            if (add) set.add(name); else set.delete(name);
            this.attrs.set('class', [...set].join(' '));
          },
          add: name => this.classList.toggle(name, true),
          remove: name => this.classList.toggle(name, false),
          contains: name => String(this.attrs.get('class') || '').split(/\s+/).includes(name),
        };
      }
      get id() { return this.attrs.get('id') || ''; }
      set id(v) { this.attrs.set('id', String(v)); }
      get className() { return this.attrs.get('class') || ''; }
      set className(v) { this.attrs.set('class', String(v)); }
      get firstChild() { return this.children[0] || null; }
      get textContent() { return this.children.length ? this.children.map(c => c.textContent).join('') : this._text; }
      set textContent(v) { this.children = []; this._text = String(v ?? ''); }
      setAttribute(k, v) { this.attrs.set(String(k), String(v)); }
      getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
      appendChild(c) { c.parentNode = this; this.children.push(c); return c; }
      removeChild(c) { const i = this.children.indexOf(c); if (i >= 0) this.children.splice(i, 1); c.parentNode = null; return c; }
      addEventListener(t, fn) { if (!this.listeners.has(t)) this.listeners.set(t, []); this.listeners.get(t).push(fn); }
      removeEventListener(t, fn) { this.listeners.set(t, (this.listeners.get(t) || []).filter(f => f !== fn)); }
      dispatchEvent(ev) { for (const fn of (this.listeners.get(ev.type) || []).slice()) fn({ preventDefault() {}, ...ev }); }
      click() { this.dispatchEvent({ type: 'click', target: this }); }
      getBoundingClientRect() { return { left: 0, top: 0, right: 200, bottom: 30, width: 200, height: 30 }; }
      attachShadow() { this.shadowRoot = new El('#shadow'); return this.shadowRoot; }
      querySelectorAll(sel) {
        const res = [];
        const walk = n => {
          for (const ch of n.children) {
            const m = sel.match(/^\[([^=]+)="([^"]+)"\]$/);
            if (m && ch.getAttribute(m[1]) === m[2]) res.push(ch);
            walk(ch);
          }
        };
        walk(this);
        return res;
      }
      querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
    }
    const doc = {
      title: 'Antigravity',
      documentElement: new El('html'),
      body: new El('body'),
      createElement: tag => new El(tag),
      getElementById: id => doc.body.children.find(c => c.id === id) || null,
      querySelectorAll: () => [],
      querySelector: () => null,
      addEventListener: () => {},
      removeEventListener: () => {},
    };
    const win = {
      innerWidth: 1280, innerHeight: 720, document: doc,
      getComputedStyle: () => ({}),
      requestAnimationFrame: fn => { fn(); return 1; },
      cancelAnimationFrame: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
    };
    win.top = win;
    const ctx = vm.createContext({
      window: win, document: doc, location: { href: 'http://127.0.0.1:57777/c/' + sid },
      setInterval: () => 1, clearInterval: () => {}, setTimeout: () => 1, clearTimeout: () => {},
      Date, Math, JSON, Set, Map, Array, Number, String, Boolean, Object, RegExp, parseFloat,
    });
    vm.runInContext(overlaySrc, ctx, { filename: 'overlay.js' });
    win.__AG_USAGE_OVERLAY__.update({
      enabled: true,
      updated_at_ms: Date.now(),
      ttl_warn_sec: 120,
      ttl_override_sec: 600,
      capsule: { ttl_remaining_sec: 480 },
      popover: { context: { ttl_remaining_sec: 480, ttl_source: 'manual' }, speed: {}, session: {}, ledger: {} },
    });
    const sr = doc.getElementById('ag-control-usage-host').shadowRoot;
    const body = sr.querySelector('[data-role="popover-body"]');
    sr.querySelector('[data-role="capsule-toggle"]').click();
    sr.querySelector('[data-tab="speed"]').click();
    assert.ok(body.textContent.includes('自定义 TTL · 10分钟'));
    assert.equal(body.textContent.includes('安全估算 · 动态缓存'), false);

    // Non-minute multiple displays seconds cleanly
    win.__AG_USAGE_OVERLAY__.update({
      enabled: true,
      updated_at_ms: Date.now(),
      ttl_warn_sec: 60,
      ttl_override_sec: 90,
      capsule: { ttl_remaining_sec: 85 },
      popover: { context: { ttl_remaining_sec: 85, ttl_source: 'manual' }, speed: {}, session: {}, ledger: {} },
    });
    assert.ok(body.textContent.includes('自定义 TTL · 90秒'));

    // Warning threshold still overrides subtitle
    win.__AG_USAGE_OVERLAY__.update({
      enabled: true,
      updated_at_ms: Date.now(),
      ttl_warn_sec: 120,
      ttl_override_sec: 600,
      capsule: { ttl_remaining_sec: 90 },
      popover: { context: { ttl_remaining_sec: 90, ttl_source: 'manual' }, speed: {}, session: {}, ledger: {} },
    });
    assert.ok(body.textContent.includes('即将过期'));
    win.__AG_USAGE_OVERLAY__.teardown();
  });

  it('switches overlay snapshot per active conversation UUID with strictSessionMatch, writeFile=false, and langpack-host SPA event wiring', async () => {
    const root = makeTempDir('ag-v13-session-switch-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const appStateDir = makeEmptyAppStateDir(root);
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const nowMs = 1_760_200_000_000;
    const sidOld = 'aaaa0000-1111-4222-8333-444455556666';
    const sidNew = 'bbbb0000-1111-4222-8333-444455556666';
    const sidBrandNew = 'cccc0000-1111-4222-8333-444455556666';

    createSyntheticSessionDb(
      path.join(convDir, `${sidOld}.db`),
      [{ idx: 1, tsMs: nowMs - 600_000, model: 'gemini-4-neon', freshInput: 60_000, cacheWrite: 0, cacheRead: 60_000, visibleOutput: 1_000, thinking: 0 }],
      { mtimeMs: nowMs - 600_000 },
    );
    createSyntheticSessionDb(
      path.join(convDir, `${sidNew}.db`),
      [{ idx: 1, tsMs: nowMs - 5_000, model: 'gemini-4-neon', freshInput: 100_000, cacheWrite: 0, cacheRead: 150_000, visibleOutput: 1_000, thinking: 0 }],
      { mtimeMs: nowMs - 5_000 },
    );

    // Default (no sessionId) picks newest mtime session (sidNew = 250k tokens)
    const defaultSnap = await refreshOverlaySnapshot({ stateDir, convDir, brainDir, appStateDir, nowMs });
    assert.equal(defaultSnap.popover.session.session_id, sidNew);
    assert.equal(defaultSnap.capsule.ctx_tokens, 250_000);

    // Explicit switch to older sidOld immediately returns sidOld (120k tokens) and updates overlay-snapshot.json
    const oldSnap = await refreshOverlaySnapshot({
      stateDir, convDir, brainDir, appStateDir, nowMs,
      sessionId: sidOld,
      strictSessionMatch: true,
    });
    assert.equal(oldSnap.popover.session.session_id, sidOld);
    assert.equal(oldSnap.capsule.ctx_tokens, 120_000);
    const diskSnap = JSON.parse(fs.readFileSync(path.join(stateDir, OVERLAY_SNAPSHOT_FILENAME), 'utf8'));
    assert.equal(diskSnap.popover.session.session_id, sidOld);

    // Brand-new unindexed UUID with strictSessionMatch + writeFile=false yields null ctx_pct without clobbering disk snapshot
    const brandNewSnap = await refreshOverlaySnapshot({
      stateDir, convDir, brainDir, appStateDir, nowMs,
      sessionId: sidBrandNew,
      strictSessionMatch: true,
      writeFile: false,
    });
    assert.equal(brandNewSnap.popover.session.session_id, sidBrandNew);
    assert.equal(brandNewSnap.capsule.ctx_pct, null);
    assert.equal(brandNewSnap.capsule.ctx_tokens, 0);
    assert.equal(brandNewSnap.capsule.tps_e2e, null);
    const diskSnapAfter = JSON.parse(fs.readFileSync(path.join(stateDir, OVERLAY_SNAPSHOT_FILENAME), 'utf8'));
    assert.equal(diskSnapAfter.popover.session.session_id, sidOld);

    // Verify langpack-host.mjs SPA live switch + sidebar fallback + ttl_override_sec wiring
    const hostSrc = fs.readFileSync(path.resolve(__dirname, '..', '..', 'langpack-host.mjs'), 'utf8');
    assert.match(hostSrc, /Page\.navigatedWithinDocument/);
    assert.match(hostSrc, /function extractSessionIdFromUrl\(/);
    assert.match(hostSrc, /\[data-testid="conversation-row-sidebar"\]\[data-selected="true"\]/);
    assert.match(hostSrc, /data-cascade-id/);
    assert.match(hostSrc, /strictSessionMatch:\s*Boolean\(cleanSid\)/);
    assert.match(hostSrc, /ttl_override_sec:\s*Number\.isFinite\(usage\.ttl_override_sec\)/);
  });

  it('restores session attribution from original fp_hash and baseline across all 4 cases with subagent cascade (API + CLI)', async () => {
    const root = makeTempDir('ag-v14-restore-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const summariesDbPath = path.join(root, 'conversation_summaries.db');
    const appStateDir = path.join(root, 'app-state');
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });
    fs.mkdirSync(appStateDir, { recursive: true });

    const boundFp = computeCanonicalFingerprint('bound@example.com', 'scope-bound');
    const unboundFp = computeCanonicalFingerprint('unbound@example.com', 'scope-unbound');
    assert.ok(isValidFingerprint(boundFp));
    assert.ok(isValidFingerprint(unboundFp));
    assert.notEqual(boundFp, unboundFp);

    const accounts = [
      { id: 'acc-a', label: 'Account A', tier: 'pro', is_family_pool: false, auto_match_fingerprint: boundFp },
      { id: 'acc-b', label: 'Account B', tier: 'pro', is_family_pool: false },
    ];
    const baseNow = 1_760_300_000_000;
    const parentId = '1111aaaa-2222-4333-8444-555566667777';
    const childId = '2222bbbb-2222-4333-8444-555566667777';
    const parentDbPath = path.join(convDir, `${parentId}.db`);
    const childDbPath = path.join(convDir, `${childId}.db`);

    createSyntheticSummariesDb(summariesDbPath, [
      { id: parentId, title: 'Parent Restore', nestingDepth: 0, lastModifiedMs: baseNow },
      { id: childId, title: 'Child Restore', parentId, nestingDepth: 1, lastModifiedMs: baseNow + 40_000 },
    ]);

    const step1 = { idx: 1, tsMs: baseNow - 60_000, freshInput: 1000, cacheRead: 1000, visibleOutput: 100 };
    const step2 = { idx: 2, tsMs: baseNow + 10_000, freshInput: 2000, cacheRead: 1000, visibleOutput: 100 };
    const step3 = { idx: 3, tsMs: baseNow + 20_000, freshInput: 3000, cacheRead: 1000, visibleOutput: 100 };
    const step4 = { idx: 4, tsMs: baseNow + 30_000, freshInput: 4000, cacheRead: 1000, visibleOutput: 100 };
    const childStep1 = { idx: 1, tsMs: baseNow + 40_000, freshInput: 500, cacheRead: 500, visibleOutput: 100 };

    // 1) Initial build sets first_ledger_enable_ms = baseNow; step 1 has null fp_hash & historical_unattributed
    createSyntheticSessionDb(parentDbPath, [step1], { mtimeMs: baseNow - 60_000 });
    await getUsageDashboard({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      nowMs: baseNow,
      config: { active_account_id: '', accounts },
      query: { range: 'all' },
    });

    // 2) Step 2 arrives under boundFp -> auto_fp (acc-a)
    writeAppState(appStateDir, { username: 'bound@example.com', scope: 'scope-bound' });
    createSyntheticSessionDb(parentDbPath, [step1, step2], { mtimeMs: baseNow + 10_000 });
    await getUsageDashboard({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      nowMs: baseNow + 10_500,
      config: { active_account_id: '', accounts },
      query: { range: 'all' },
    });

    // 3) Step 3 arrives under unboundFp -> draft:<fp8>, draft_fp
    writeAppState(appStateDir, { username: 'unbound@example.com', scope: 'scope-unbound' });
    createSyntheticSessionDb(parentDbPath, [step1, step2, step3], { mtimeMs: baseNow + 20_000 });
    await getUsageDashboard({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      nowMs: baseNow + 20_500,
      config: { active_account_id: '', accounts },
      query: { range: 'all' },
    });

    // 4) Step 4 arrives with empty appState & active_account_id='acc-a' -> null fp_hash, manual_active (ts >= baseline)
    writeAppState(appStateDir, { username: null, scope: null });
    createSyntheticSessionDb(parentDbPath, [step1, step2, step3, step4], { mtimeMs: baseNow + 30_000 });
    await getUsageDashboard({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      nowMs: baseNow + 30_500,
      config: { active_account_id: 'acc-a', accounts },
      query: { range: 'all' },
    });

    // 5) Child session arrives under boundFp -> auto_fp (acc-a)
    writeAppState(appStateDir, { username: 'bound@example.com', scope: 'scope-bound' });
    createSyntheticSessionDb(childDbPath, [childStep1], { mtimeMs: baseNow + 40_000 });
    await getUsageDashboard({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      nowMs: baseNow + 40_500,
      config: { active_account_id: '', accounts },
      query: { range: 'all' },
    });

    // Missing session_id rejected cleanly
    await assert.rejects(
      () => restoreUsageSessionAttribution({ stateDir, convDir, brainDir, summariesDbPath, appStateDir, config: { accounts } }),
      err => err && err.code === 'CONFIG_INVALID',
    );

    // Manually overwrite both parent & child to acc-b
    await assignUsageSteps({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      nowMs: baseNow + 50_000,
      sessionId: parentId,
      accountId: 'acc-b',
      cascade_subagents: true,
      config: { active_account_id: '', accounts },
    });

    const readState = () => {
      const st = openUsageIndex(stateDir, { readOnly: true });
      try {
        return {
          parentSteps: st.getSessionLedgerSteps(parentId),
          childSteps: st.getSessionLedgerSteps(childId),
          parentAttr: st.getAttribution(parentId),
          childAttr: st.getAttribution(childId),
          appliedManual: JSON.parse(st.getMeta('applied_manual_session_accounts') || '{}'),
          parentSwitches: st.getSessionEvents(parentId).filter(e => e.event_type === 'account_switched'),
        };
      } finally {
        st.close();
      }
    };

    const afterManual = readState();
    assert.ok(afterManual.parentSteps.every(r => r.account_id === 'acc-b' && r.attr_source === 'manual'));
    assert.ok(afterManual.childSteps.every(r => r.account_id === 'acc-b' && r.attr_source === 'manual'));
    assert.equal(afterManual.appliedManual[parentId], 'acc-b');
    assert.equal(afterManual.appliedManual[childId], 'acc-b');
    assert.equal(afterManual.parentSwitches.length, 0);

    // Restore parent ONLY (cascade_subagents: false) with stale ledger.session_accounts passed in
    const staleLedger = {
      session_accounts: { [parentId]: 'acc-b', [childId]: 'acc-b' },
      solo_claimed_snapshot_ids: ['snap-solo-1', '  ', 123],
    };
    const restoreParentOnly = await restoreUsageSessionAttribution({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      nowMs: baseNow + 60_000,
      sessionId: parentId,
      cascade_subagents: false,
      config: { active_account_id: '', accounts },
      ledger: staleLedger,
    });
    assert.equal(restoreParentOnly.updated_steps, 4);
    assert.deepEqual(restoreParentOnly.updated_session_ids, [parentId]);
    assert.deepEqual(restoreParentOnly.ledger.solo_claimed_snapshot_ids, ['snap-solo-1']);

    const afterParentRestore = readState();
    const expectedParent = [
      { idx: 1, account_id: 'unattributed', attr_source: 'historical_unattributed' },
      { idx: 2, account_id: 'acc-a', attr_source: 'auto_fp' },
      { idx: 3, account_id: `draft:${unboundFp.slice(0, 8)}`, attr_source: 'draft_fp' },
      { idx: 4, account_id: 'unattributed', attr_source: 'unattributed' },
    ];
    assert.deepEqual(
      afterParentRestore.parentSteps.map(r => ({ idx: r.step_idx, account_id: r.account_id, attr_source: r.attr_source })),
      expectedParent,
    );
    assert.equal(afterParentRestore.parentAttr, null);
    assert.equal(Object.prototype.hasOwnProperty.call(afterParentRestore.appliedManual, parentId), false);
    // Child remains untouched
    assert.equal(afterParentRestore.childSteps[0].account_id, 'acc-b');
    assert.equal(afterParentRestore.childSteps[0].attr_source, 'manual');
    assert.equal(afterParentRestore.childAttr.account_id, 'acc-b');
    assert.equal(afterParentRestore.appliedManual[childId], 'acc-b');
    // account_switched events rebuilt on parent (unattributed -> acc-a -> draft -> unattributed)
    assert.equal(afterParentRestore.parentSwitches.length, 3);

    // Re-assign parent and test CLI `restore-attribution` with cascade_subagents = true (default)
    await assignUsageSteps({
      stateDir, convDir, brainDir, summariesDbPath, appStateDir,
      nowMs: baseNow + 65_000,
      sessionId: parentId,
      accountId: 'acc-b',
      cascade_subagents: true,
      config: { active_account_id: '', accounts },
    });
    const configPath = path.join(root, 'config.json');
    const ledgerPath = path.join(root, 'ledger.json');
    fs.writeFileSync(configPath, JSON.stringify({ active_account_id: '', accounts }), 'utf8');
    fs.writeFileSync(ledgerPath, JSON.stringify(staleLedger), 'utf8');

    const cliRes = runCliSubprocess([
      'restore-attribution',
      '--state-dir', stateDir,
      '--conv-dir', convDir,
      '--brain-dir', brainDir,
      '--summaries-db', summariesDbPath,
      '--app-state-dir', appStateDir,
      '--config-json', configPath,
      '--ledger-json', ledgerPath,
      '--session-id', parentId,
      '--cascade-subagents', 'true',
    ]);
    assert.equal(cliRes.exitCode, 0, cliRes.raw);
    assert.equal(cliRes.parsed.ok, true);
    assert.equal(cliRes.parsed.data.updated_steps, 5);
    assert.deepEqual(cliRes.parsed.data.updated_session_ids.sort(), [parentId, childId].sort());

    const afterCascade = readState();
    assert.deepEqual(
      afterCascade.parentSteps.map(r => ({ idx: r.step_idx, account_id: r.account_id, attr_source: r.attr_source })),
      expectedParent,
    );
    assert.equal(afterCascade.childSteps[0].account_id, 'acc-a');
    assert.equal(afterCascade.childSteps[0].attr_source, 'auto_fp');
    assert.equal(afterCascade.parentAttr, null);
    assert.equal(afterCascade.childAttr, null);
    assert.deepEqual(afterCascade.appliedManual, {});

    // account-stats.json reflects restored totals (createSyntheticSessionDb defaults cacheWrite=200, thinking=100)
    // acc-a = step2 (3400) + childStep1 (1400) = 4800; acc-b = 0; unattributed = step1 (2400) + step4 (5400) = 7800; draft = step3 (4400)
    const stats = JSON.parse(fs.readFileSync(path.join(stateDir, ACCOUNT_STATS_FILENAME), 'utf8'));
    assert.equal(stats.account_totals['acc-a'].attributed_tokens_total, 4800);
    assert.equal(stats.account_totals['acc-b'].attributed_tokens_total, 0);
    assert.equal(stats.unattributed_tokens, 2400 + 5400);
    assert.equal(stats.unclaimed_fingerprints.length, 1);
    assert.equal(stats.unclaimed_fingerprints[0].total_tokens, 4400);
  });

  it('resets local ledger tables cleanly, re-baselines existing steps as historical_unattributed, and auto-attributes new steps (API + CLI)', async () => {
    const root = makeTempDir('ag-v14-reset-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const appStateDir = path.join(root, 'app-state');
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });
    fs.mkdirSync(appStateDir, { recursive: true });

    const boundFp = computeCanonicalFingerprint('owner@example.com', 'scope-owner');
    const accounts = [
      { id: 'acc-a', label: 'Owner A', tier: 'ultra', is_family_pool: false, auto_match_fingerprint: boundFp },
      { id: 'acc-b', label: 'Other B', tier: 'pro', is_family_pool: false },
    ];
    const baseNow = 1_760_400_000_000;
    const sidLive1 = 'aaaa1111-1111-4111-8111-111111111111';
    const sidLive2 = 'bbbb2222-2222-4222-8222-222222222222';
    const sidDeleted = 'cccc3333-3333-4333-8333-333333333333';
    const live1Path = path.join(convDir, `${sidLive1}.db`);
    const live2Path = path.join(convDir, `${sidLive2}.db`);
    const deletedPath = path.join(convDir, `${sidDeleted}.db`);

    // Seed initial baseline, then create 3 sessions under boundFp / manual override / annotations
    await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir,
      nowMs: baseNow,
      config: { active_account_id: '', accounts },
      query: { range: 'all' },
    });

    writeAppState(appStateDir, { username: 'owner@example.com', scope: 'scope-owner' });
    createSyntheticSessionDb(
      live1Path,
      [
        { idx: 1, tsMs: baseNow + 10_000, freshInput: 1000, cacheRead: 2000, visibleOutput: 200 },
        { idx: 2, tsMs: baseNow + 20_000, freshInput: 1000, cacheRead: 3000, visibleOutput: 300 },
      ],
      { mtimeMs: baseNow + 20_000 },
    );
    createSyntheticSessionDb(
      live2Path,
      [{ idx: 1, tsMs: baseNow + 25_000, freshInput: 800, cacheRead: 1200, visibleOutput: 100 }],
      { mtimeMs: baseNow + 25_000 },
    );
    createSyntheticSessionDb(
      deletedPath,
      [{ idx: 1, tsMs: baseNow + 30_000, freshInput: 500, cacheRead: 500, visibleOutput: 100 }],
      { mtimeMs: baseNow + 30_000 },
    );
    await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir,
      nowMs: baseNow + 35_000,
      config: { active_account_id: '', accounts },
      query: { range: 'all' },
    });

    // Archive deleted session by removing host file, add manual override & annotation
    fs.unlinkSync(deletedPath);
    await assignUsageSteps({
      stateDir, convDir, brainDir, appStateDir,
      nowMs: baseNow + 40_000,
      sessionId: sidLive2,
      accountId: 'acc-b',
      config: { active_account_id: '', accounts },
    });
    await saveUsageAnnotation({
      stateDir, convDir, brainDir, appStateDir,
      nowMs: baseNow + 45_000,
      sessionId: sidLive1,
      tags: ['old-tag'],
      note: 'before reset',
      pinned: true,
      exclude_from_totals: true,
      config: { active_account_id: '', accounts },
    });
    // Sync so deleted session is soft-archived (source_present = 0)
    await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir,
      nowMs: baseNow + 50_000,
      config: { active_account_id: '', accounts },
      query: { range: 'all' },
    });

    // Perform reset via API with explicit resetAtMs and stale session_accounts + solo_claimed_snapshot_ids
    const resetAtMs = baseNow + 100_000;
    const resetRes = await resetUsageLedger({
      stateDir, convDir, brainDir, appStateDir,
      resetAtMs,
      config: { active_account_id: 'acc-b', accounts },
      ledger: {
        session_accounts: { [sidLive2]: 'acc-b' },
        solo_claimed_snapshot_ids: ['solo-snap-a'],
      },
    });
    assert.equal(resetRes.reset_at_ms, resetAtMs);
    assert.equal(resetRes.cleared_sessions, 3);
    assert.equal(resetRes.cleared_steps, 4);
    assert.equal(resetRes.indexed_sessions, 2);
    assert.deepEqual(resetRes.ledger.solo_claimed_snapshot_ids, ['solo-snap-a']);
    assert.equal(resetRes.ledger.accounts.find(a => a.id === 'acc-a').attributed_tokens_total, 0);
    assert.equal(resetRes.ledger.accounts.find(a => a.id === 'acc-b').attributed_tokens_total, 0);
    assert.equal(resetRes.ledger.unattributed_sessions, 2);

    // Verify overlay-snapshot.json refreshed cleanly, stays < 8 KB, and omits solo_claimed_snapshot_ids
    const overlayRaw = fs.readFileSync(path.join(stateDir, OVERLAY_SNAPSHOT_FILENAME), 'utf8');
    assert.ok(Buffer.byteLength(overlayRaw, 'utf8') < 8192);
    const overlayObj = JSON.parse(overlayRaw);
    assert.equal(Object.prototype.hasOwnProperty.call(overlayObj.popover?.ledger || {}, 'solo_claimed_snapshot_ids'), false);

    // Verify SQLite state directly
    {
      const st = openUsageIndex(stateDir, { readOnly: true });
      try {
        assert.equal(st.getMeta('first_ledger_enable_ms'), String(resetAtMs));
        assert.equal(st.getMeta('applied_manual_session_accounts'), null);
        assert.equal(st.getCachedSession(sidDeleted), null);
        assert.equal(st.getAllAnnotations().size, 0);
        assert.equal(st.getAllAttributions().size, 2);
        const allSteps = st.getAllLedgerSteps();
        assert.equal(allSteps.length, 3);
        assert.ok(allSteps.every(r =>
          r.account_id === 'unattributed'
          && r.fp_hash === null
          && r.attr_source === 'historical_unattributed'));
      } finally {
        st.close();
      }
    }

    // Subsequent new step arriving after resetAtMs IS auto-attributed cleanly via boundFp
    createSyntheticSessionDb(
      live1Path,
      [
        { idx: 1, tsMs: baseNow + 10_000, freshInput: 1000, cacheRead: 2000, visibleOutput: 200 },
        { idx: 2, tsMs: baseNow + 20_000, freshInput: 1000, cacheRead: 3000, visibleOutput: 300 },
        { idx: 3, tsMs: resetAtMs + 5_000, freshInput: 1500, cacheRead: 2500, visibleOutput: 500 },
      ],
      { mtimeMs: resetAtMs + 5_000 },
    );
    const postResetDash = await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir,
      nowMs: resetAtMs + 6_000,
      config: { active_account_id: '', accounts },
      query: { range: 'all' },
    });
    assert.equal(postResetDash.ledger.accounts.find(a => a.id === 'acc-a').attributed_tokens_total, 4800);
    {
      const st = openUsageIndex(stateDir, { readOnly: true });
      try {
        const rows = st.getSessionLedgerSteps(sidLive1);
        assert.equal(rows[0].attr_source, 'historical_unattributed');
        assert.equal(rows[1].attr_source, 'historical_unattributed');
        assert.equal(rows[2].account_id, 'acc-a');
        assert.equal(rows[2].fp_hash, boundFp);
        assert.equal(rows[2].attr_source, 'auto_fp');
      } finally {
        st.close();
      }
    }

    // Also test CLI `reset-ledger` subcommand
    const cliResetAt = resetAtMs + 50_000;
    const configPath = path.join(root, 'reset-config.json');
    fs.writeFileSync(configPath, JSON.stringify({ active_account_id: '', accounts }), 'utf8');
    const cliReset = runCliSubprocess([
      'reset-ledger',
      '--state-dir', stateDir,
      '--conv-dir', convDir,
      '--brain-dir', brainDir,
      '--app-state-dir', appStateDir,
      '--config-json', configPath,
      '--query-json', JSON.stringify({ reset_at_ms: cliResetAt }),
    ]);
    assert.equal(cliReset.exitCode, 0, cliReset.raw);
    assert.equal(cliReset.parsed.ok, true);
    assert.equal(cliReset.parsed.data.reset_at_ms, cliResetAt);
    assert.equal(cliReset.parsed.data.cleared_sessions, 2);
    assert.equal(cliReset.parsed.data.cleared_steps, 4);
    assert.equal(cliReset.parsed.data.indexed_sessions, 2);
    assert.equal(cliReset.parsed.data.ledger.accounts.find(a => a.id === 'acc-a').attributed_tokens_total, 0);
  });
});

describe('Contract v1.5 (§12.2 & §12.3) model/effort normalization, idempotent migration, orchestrator handoff & alias merging', () => {
  it('idempotently migrates existing v2 ledger_steps missing model_effort/orchestrator_role without losing attribution, archive, or annotations', async () => {
    const root = makeTempDir('ag-v15-mig-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const appStateDir = makeEmptyAppStateDir(root);
    fs.mkdirSync(stateDir, { recursive: true });
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const nowMs = 1_760_500_000_000;
    const liveId = '12121212-1212-4212-8212-121212121212';
    const deletedId = '34343434-3434-4434-8434-343434343434';
    const dbPath = path.join(stateDir, INDEX_FILENAME);

    createSyntheticSessionDb(
      path.join(convDir, `${liveId}.db`),
      [
        {
          idx: 2,
          tsMs: nowMs - 20_000,
          baseModel: 'Gemini 4 Neon (High)',
          tieredModel: 'Gemini 4 Neon (High)',
          freshInput: 1000,
          cacheWrite: 0,
          cacheRead: 2000,
          visibleOutput: 200,
          thinking: 0,
        },
        {
          idx: 4,
          tsMs: nowMs - 10_000,
          baseModel: 'Gemini Neon (XHigh)',
          tieredModel: 'Gemini Neon (XHigh)',
          freshInput: 1200,
          cacheWrite: 0,
          cacheRead: 3000,
          visibleOutput: 300,
          thinking: 0,
        },
      ],
      { mtimeMs: nowMs - 10_000 },
    );

    // Seed an authentic pre-v0.7.2 v2 schema WITHOUT model_effort & orchestrator_role columns.
    const oldDb = new DatabaseSync(dbPath);
    try {
      oldDb.exec(`
        CREATE TABLE index_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE cached_sessions (
          session_id TEXT PRIMARY KEY,
          db_mtime_ms REAL NOT NULL,
          db_size_bytes INTEGER NOT NULL,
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
        CREATE TABLE session_attribution (
          session_id TEXT PRIMARY KEY,
          account_id TEXT NOT NULL,
          source TEXT NOT NULL,
          first_seen_ms INTEGER NOT NULL
        );
        CREATE TABLE ledger_steps (
          session_id TEXT NOT NULL,
          step_idx INTEGER NOT NULL,
          ts_ms INTEGER NOT NULL,
          model_id TEXT NOT NULL,
          model_display TEXT NOT NULL,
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
        CREATE TABLE session_events (
          id INTEGER PRIMARY KEY AUTOINCREMENT,
          session_id TEXT NOT NULL,
          event_type TEXT NOT NULL,
          ts_ms INTEGER NOT NULL,
          step_idx INTEGER NOT NULL DEFAULT -1,
          event_key TEXT NOT NULL DEFAULT '',
          detail_json TEXT NOT NULL DEFAULT '{}',
          UNIQUE (session_id, event_type, step_idx, event_key)
        );
        CREATE TABLE session_annotations (
          session_id TEXT PRIMARY KEY,
          tags_json TEXT NOT NULL DEFAULT '[]',
          note TEXT NOT NULL DEFAULT '',
          pinned INTEGER NOT NULL DEFAULT 0,
          exclude_from_totals INTEGER NOT NULL DEFAULT 0,
          updated_at_ms INTEGER NOT NULL
        );
      `);
      oldDb.prepare('INSERT INTO index_meta VALUES (?, ?)').run('schema_version', '2');
      oldDb.prepare('INSERT INTO index_meta VALUES (?, ?)').run('first_ledger_enable_ms', String(nowMs - 60_000));
      oldDb.prepare('INSERT INTO index_meta VALUES (?, ?)').run('parser_version', 'v0.7.0-1');

      const liveStat = fs.statSync(path.join(convDir, `${liveId}.db`));
      oldDb.prepare(`
        INSERT INTO cached_sessions VALUES (?, ?, ?, 0, 0, 'old-sig', 'v0.7.0-1', ?, '[]', '{}', ?, 1, 'idle', '', NULL, NULL)
      `).run(
        liveId,
        liveStat.mtimeMs,
        liveStat.size,
        JSON.stringify({ session_id: liveId, model_id: 'Gemini 4 neon (high)', model_display: 'Gemini 4 neon (high)', last_modified_ms: nowMs - 10_000 }),
        nowMs - 10_000,
      );
      oldDb.prepare(`
        INSERT INTO cached_sessions VALUES (?, 1, 100, 0, 0, 'old-sig', 'v0.7.0-1', ?, '[]', '{}', ?, 0, 'deleted_by_host', '', NULL, ?)
      `).run(
        deletedId,
        JSON.stringify({ session_id: deletedId, saved_title: 'Archived Neon', model_id: 'Gemini 4 neon (high)', model_display: 'Gemini 4 neon (high)', last_modified_ms: nowMs - 50_000 }),
        nowMs - 50_000,
        nowMs - 40_000,
      );

      const insLedger = oldDb.prepare(`
        INSERT INTO ledger_steps (
          session_id, step_idx, ts_ms, model_id, model_display,
          fresh_input, cache_write, cache_read, visible_output, thinking,
          billed_output, total_tokens, context_tokens, delta_context, cache_hit_rate,
          account_id, fp_hash, attr_source, cost_usd_est, cache_saved_usd_est, wasted_tokens_est
        ) VALUES (?, ?, ?, ?, ?, ?, 0, ?, ?, 0, ?, ?, ?, ?, ?, ?, ?, ?, 0.01, 0.0, 0)
      `);
      insLedger.run(liveId, 2, nowMs - 20_000, 'Gemini 4 neon (high)', 'Gemini 4 neon (high)', 1000, 2000, 200, 200, 3200, 3000, 3000, 66.67, 'acc-keep', 'abcdef0123456789', 'auto_fp');
      insLedger.run(liveId, 4, nowMs - 10_000, 'Gemini Neon (XHigh)', 'Gemini Neon (XHigh)', 1200, 3000, 300, 300, 4500, 4200, 1200, 71.43, 'acc-keep', 'abcdef0123456789', 'auto_fp');
      insLedger.run(deletedId, 2, nowMs - 50_000, 'Gemini 4 neon (high)', 'Gemini 4 neon (high)', 500, 500, 100, 100, 1100, 1000, 1000, 50.0, 'acc-keep', '1111222233334444', 'manual');

      oldDb.prepare(`
        INSERT INTO session_events (session_id, event_type, ts_ms, step_idx, event_key, detail_json)
        VALUES (?, 'model_switched', ?, 4, 'Gemini 4 neon (high)->Gemini Neon (XHigh)', ?)
      `).run(liveId, nowMs - 10_000, JSON.stringify({ from_model: 'Gemini 4 neon (high)', to_model: 'Gemini Neon (XHigh)' }));

      oldDb.prepare(`
        INSERT INTO session_annotations (session_id, tags_json, note, pinned, exclude_from_totals, updated_at_ms)
        VALUES (?, ?, 'keep note', 1, 0, ?)
      `).run(liveId, JSON.stringify(['keep-tag']), nowMs - 5_000);
    } finally {
      oldDb.close();
    }

    // Open twice to confirm idempotent ALTER TABLE migration.
    const st1 = openUsageIndex(stateDir, { readOnly: false });
    st1.close();
    const st2 = openUsageIndex(stateDir, { readOnly: false });
    try {
      const cols = st2.db.prepare('PRAGMA table_info(ledger_steps)').all().map(c => String(c.name));
      assert.ok(cols.includes('model_effort'));
      assert.ok(cols.includes('orchestrator_role'));
    } finally {
      st2.close();
    }

    const accounts = [{ id: 'acc-keep', label: 'Keep Account', tier: 'ultra', is_family_pool: false }];
    const dash = await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir, nowMs,
      config: { active_account_id: '', accounts },
      query: { range: 'all' },
    });

    // Live session auto-recomputed due to PARSER_VERSION bump -> bogus model_switched removed, attribution & annotation preserved!
    const liveRow = dash.sessions.find(s => s.session_id === liveId);
    assert.ok(liveRow);
    assert.equal(liveRow.model_display, 'Gemini 4 Neon');
    assert.equal(liveRow.distinct_model_count, 1);
    assert.equal(liveRow.annotation.pinned, true);
    assert.deepEqual(liveRow.annotation.tags, ['keep-tag']);
    assert.equal(liveRow.annotation.note, 'keep note');
    assert.equal(liveRow.account_id, 'acc-keep');

    // Soft-archived deleted session preserved & display normalized without leaking 'Gemini 4 neon (high)'
    const delRow = dash.sessions.find(s => s.session_id === deletedId);
    assert.ok(delRow);
    assert.equal(delRow.source_present, false);
    assert.equal(delRow.model_display, 'Gemini 4 Neon');
    assert.equal(delRow.account_id, 'acc-keep');

    const checkStore = openUsageIndex(stateDir, { readOnly: true });
    try {
      const liveLedger = checkStore.getSessionLedgerSteps(liveId);
      assert.deepEqual(liveLedger.map(r => r.model_id), ['gemini-4-neon', 'gemini-4-neon']);
      assert.deepEqual(liveLedger.map(r => r.model_display), ['Gemini 4 Neon', 'Gemini 4 Neon']);
      assert.deepEqual(liveLedger.map(r => r.model_effort), ['high', 'xhigh']);
      assert.ok(liveLedger.every(r => r.account_id === 'acc-keep' && r.fp_hash === 'abcdef0123456789' && r.attr_source === 'auto_fp'));

      const delLedger = checkStore.getSessionLedgerSteps(deletedId);
      assert.equal(delLedger[0].account_id, 'acc-keep');
      assert.equal(delLedger[0].fp_hash, '1111222233334444');
      assert.equal(delLedger[0].attr_source, 'manual');

      const fakeSwitches = checkStore.getSessionEvents(liveId).filter(e => e.event_type === 'model_switched');
      assert.equal(fakeSwitches.length, 0, 'fake alias/effort model_switched event must be cleared on re-parse');
    } finally {
      checkStore.close();
    }
  });

  it('merges 5 Neon aliases into 1 models[] row with efforts_breakdown, tracks orchestrator handoffs, and applies isRefillJump', async () => {
    const root = makeTempDir('ag-v15-orch-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const appStateDir = makeEmptyAppStateDir(root);
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const nowMs = 1_760_600_000_000;
    const neonAliasSid = '55555555-5555-4555-8555-555555555555';
    const orchSid = '66666666-6666-4666-8666-666666666666';

    // Session 1: 5 distinct alias spellings of Gemini 4 Neon (non-orchestrator)
    createSyntheticSessionDb(
      path.join(convDir, `${neonAliasSid}.db`),
      [
        { idx: 1, tsMs: nowMs - 50_000, baseModel: 'Gemini 4 Neon (High)', tieredModel: 'Gemini 4 Neon (High)', freshInput: 1000, cacheWrite: 0, cacheRead: 1000, visibleOutput: 200, thinking: 0 },
        { idx: 2, tsMs: nowMs - 40_000, baseModel: 'Gemini Neon (XHigh)', tieredModel: 'Gemini Neon (XHigh)', freshInput: 2000, cacheWrite: 0, cacheRead: 2000, visibleOutput: 300, thinking: 0 },
        { idx: 3, tsMs: nowMs - 30_000, baseModel: 'gemini-4-neon-s', tieredModel: 'gemini-4-neon-s', freshInput: 500, cacheWrite: 0, cacheRead: 500, visibleOutput: 100, thinking: 0 },
        { idx: 4, tsMs: nowMs - 20_000, baseModel: 'gemini-4-neon-s-high', tieredModel: 'gemini-4-neon-s-high', freshInput: 1000, cacheWrite: 0, cacheRead: 1000, visibleOutput: 200, thinking: 0 },
        { idx: 5, tsMs: nowMs - 10_000, baseModel: 'Gemini 4 Neon (Low)', tieredModel: 'Gemini 4 Neon (Low)', freshInput: 400, cacheWrite: 0, cacheRead: 400, visibleOutput: 100, thinking: 0 },
      ],
      { mtimeMs: nowMs - 10_000 },
    );

    // Session 2: Orchestrator planner <-> executor handoff with an intra-planner alias change (no fake switch!)
    createSyntheticSessionDb(
      path.join(convDir, `${orchSid}.db`),
      [
        { idx: 1, tsMs: nowMs - 40_000, baseModel: 'gemini-pro-orchestrator-neon', tieredModel: 'Gemini 4 Neon (High)', freshInput: 3000, cacheWrite: 0, cacheRead: 1000, visibleOutput: 200, thinking: 0 },
        { idx: 2, tsMs: nowMs - 30_000, baseModel: 'gemini-pro-orchestrator-neon', tieredModel: 'Gemini Neon (XHigh)', freshInput: 1000, cacheWrite: 0, cacheRead: 1000, visibleOutput: 100, thinking: 0 },
        { idx: 3, tsMs: nowMs - 20_000, baseModel: 'gemini-flash-worker-agy', tieredModel: 'Gemini 4 Hydrogen (Medium)', freshInput: 2000, cacheWrite: 0, cacheRead: 2000, visibleOutput: 300, thinking: 0 },
        { idx: 4, tsMs: nowMs - 10_000, baseModel: 'gemini-pro-orchestrator-neon', tieredModel: 'Gemini 4 Neon (High)', freshInput: 1500, cacheWrite: 0, cacheRead: 500, visibleOutput: 150, thinking: 0 },
      ],
      { mtimeMs: nowMs - 10_000 },
    );

    const resetIso = new Date(nowMs + 3 * 3_600_000).toISOString();
    atomicWriteJson(path.join(stateDir, 'usage-ledger.json'), {
      quota_snapshots: [
        // Older pre-refill sample (30% -> 95% is a +65% >= 10% jump -> MUST break)
        { id: 'q-pre', account_id: 'fam-v15', bucket: 'gemini', window: '5h', remaining_pct: 30.0, reset_time_iso: resetIso, recorded_at_ms: nowMs - 90_000, source: 'manual' },
        // Small +2% jitter (60% -> 62% < 10% -> MUST NOT break)
        { id: 'q-b0', account_id: 'fam-v15', bucket: 'gemini', window: '5h', remaining_pct: 60.0, reset_time_iso: resetIso, recorded_at_ms: nowMs - 60_000, source: 'manual' },
        { id: 'q-b1', account_id: 'fam-v15', bucket: 'gemini', window: '5h', remaining_pct: 62.0, reset_time_iso: resetIso, recorded_at_ms: nowMs - 30_000, source: 'manual' },
        { id: 'q-b2', account_id: 'fam-v15', bucket: 'gemini', window: '5h', remaining_pct: 40.0, reset_time_iso: resetIso, recorded_at_ms: nowMs, source: 'manual' },
      ],
      snapshot_baselines: {},
      session_accounts: {},
    });

    const accounts = [{ id: 'fam-v15', label: 'Fam v1.5', tier: 'ultra', is_family_pool: true, share_budget_pct: 33.3 }];
    const dash = await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir, nowMs,
      config: { active_account_id: '', accounts },
      query: { range: 'all' },
    });

    // 5 aliases of Neon MUST collapse into 1 canonical row in models[]
    const neonModelRows = dash.models.filter(m => m.model_id === 'gemini-4-neon');
    assert.equal(neonModelRows.length, 1);
    assert.equal(neonModelRows[0].model_display, 'Gemini 4 Neon');
    assert.equal(neonModelRows[0].requests, 8);
    assert.deepEqual(
      neonModelRows[0].efforts_breakdown.map(e => e.effort),
      ['high', 'xhigh', 'low'],
    );
    assert.equal(neonModelRows[0].efforts_breakdown.find(e => e.effort === 'high').requests, 4);
    assert.equal(neonModelRows[0].efforts_breakdown.find(e => e.effort === 'xhigh').requests, 2);
    assert.equal(neonModelRows[0].efforts_breakdown.find(e => e.effort === 'low').requests, 1);

    // Non-orchestrator 5-alias session row & detail
    const aliasRow = dash.sessions.find(s => s.session_id === neonAliasSid);
    assert.equal(aliasRow.distinct_model_count, 1);
    assert.equal(aliasRow.is_orchestrator, false);
    assert.equal(aliasRow.orchestrator_roles, null);
    assert.equal(aliasRow.models_used.length, 1);
    assert.equal(aliasRow.models_used[0].model_id, 'gemini-4-neon');
    assert.equal(aliasRow.models_used[0].model_display, 'Gemini 4 Neon');
    assert.equal(aliasRow.models_used[0].share_pct, 100);
    assert.deepEqual(aliasRow.models_used[0].efforts, ['low', 'high', 'xhigh']);

    // Orchestrator session row & detail
    const orchRow = dash.sessions.find(s => s.session_id === orchSid);
    assert.equal(orchRow.distinct_model_count, 2);
    assert.equal(orchRow.is_orchestrator, true);
    assert.deepEqual(orchRow.orchestrator_roles, {
      planner_model_id: 'gemini-4-neon',
      planner_model_display: 'Gemini 4 Neon',
      executor_model_id: 'gemini-4-hydrogen',
      executor_model_display: 'Gemini 4 Hydrogen',
    });
    assert.deepEqual(orchRow.models_used.map(m => m.model_id), ['gemini-4-neon', 'gemini-4-hydrogen']);

    // Family share uses isRefillJump: 60% -> 62% jitter kept, 30% -> 60% (+30% >= 10%) broken -> delta = 60 - 40 = 20.0
    const famAcc = dash.ledger.accounts.find(a => a.id === 'fam-v15');
    assert.ok(famAcc.family_share_5h);
    assert.equal(famAcc.family_share_5h.pool_used_delta_pct, 20.0);

    // Seed a bogus fake model_switched event and run rebuildUsageIndex -> wiped cleanly while real handoffs stay!
    const stMut = openUsageIndex(stateDir, { readOnly: false });
    try {
      stMut.recordSessionEvent({
        session_id: orchSid,
        event_type: 'model_switched',
        ts_ms: nowMs - 30_000,
        step_idx: 2,
        event_key: 'stale-alias->neon',
        detail: { from_model: 'Gemini 4 Neon (High)', to_model: 'Gemini Neon (XHigh)' },
      });
    } finally {
      stMut.close();
    }
    await rebuildUsageIndex({
      stateDir, convDir, brainDir, appStateDir, nowMs: nowMs + 1_000,
      config: { active_account_id: '', accounts },
    });

    const orchDetail = await getUsageSession({
      stateDir, convDir, brainDir, appStateDir, nowMs: nowMs + 1_000,
      sessionId: orchSid,
      config: { active_account_id: '', accounts },
    });
    assert.equal(orchDetail.is_orchestrator, true);
    assert.equal(orchDetail.distinct_model_count, 2);
    assert.deepEqual(orchDetail.orchestrator_roles, orchRow.orchestrator_roles);

    const modelSwitches = orchDetail.lifecycle_events.filter(e => e.event_type === 'model_switched');
    assert.equal(modelSwitches.length, 2, 'must keep only real planner<->executor handoffs');
    assert.equal(modelSwitches[0].detail.from_model, 'gemini-4-neon');
    assert.equal(modelSwitches[0].detail.from_display, 'Gemini 4 Neon');
    assert.equal(modelSwitches[0].detail.to_model, 'gemini-4-hydrogen');
    assert.equal(modelSwitches[0].detail.to_display, 'Gemini 4 Hydrogen');
    assert.equal(modelSwitches[0].detail.is_orchestrator_handoff, true);
    assert.equal(modelSwitches[0].detail.from_role, 'planner');
    assert.equal(modelSwitches[0].detail.to_role, 'executor');
    assert.ok(modelSwitches[0].summary.startsWith('编排交接：'));

    assert.equal(modelSwitches[1].detail.from_model, 'gemini-4-hydrogen');
    assert.equal(modelSwitches[1].detail.to_model, 'gemini-4-neon');
    assert.equal(modelSwitches[1].detail.is_orchestrator_handoff, true);
    assert.equal(modelSwitches[1].detail.from_role, 'executor');
    assert.equal(modelSwitches[1].detail.to_role, 'planner');

    // Overlay budget still strictly < 8 KB
    const overlayRaw = fs.readFileSync(path.join(stateDir, OVERLAY_SNAPSHOT_FILENAME), 'utf8');
    assert.ok(Buffer.byteLength(overlayRaw, 'utf8') < 8192);
  });
});

describe('Historical step attribution bugfix (196ccea2)', () => {
  it('classifies backfilled older steps (ts < first_ledger_enable_ms) as historical_unattributed even when dbMtimeMs >= baseline', async () => {
    const root = makeTempDir('ag-hist-backfill-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const appStateA = writeAppState(path.join(root, 'app-a'), { username: 'alice@example.com', scope: 'scope-a' });
    const emptyState = makeEmptyAppStateDir(root);
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const fpA = detectCurrentFingerprint({ appStateDir: appStateA });
    const accounts = [
      { id: 'acc-a', label: 'Account A', tier: 'pro', is_family_pool: false, share_budget_pct: 100, auto_match_fingerprint: fpA },
    ];
    const t0 = Date.now() - 120_000;
    const seedSid = '99000000-0000-4000-8000-000000000001';
    const longSid = '196ccea2-0000-4000-8000-000000000002';

    // 1. Seed initial baseline so first_ledger_enable_ms === t0.
    createSyntheticSessionDb(
      path.join(convDir, `${seedSid}.db`),
      [{ idx: 2, tsMs: t0 - 200_000, freshInput: 500, cacheRead: 500, visibleOutput: 100 }],
      { mtimeMs: t0 - 200_000 },
    );
    await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir: emptyState, nowMs: t0,
      config: { active_account_id: '', accounts }, query: { range: 'all' },
    });

    // 2. Active long session starts with only a pre-enable step (1554) and a post-enable step (3064).
    const longDbPath = path.join(convDir, `${longSid}.db`);
    createSyntheticSessionDb(
      longDbPath,
      [
        { idx: 1554, tsMs: t0 - 50_000, freshInput: 1000, cacheRead: 2000, visibleOutput: 200, model: 'gemini-4-neon' },
        { idx: 3064, tsMs: t0 + 50_000, freshInput: 1200, cacheRead: 3000, visibleOutput: 300, model: 'gemini-4-neon' },
      ],
      { mtimeMs: t0 + 50_000 },
    );
    await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir: appStateA, nowMs: t0 + 51_000,
      config: { active_account_id: 'acc-a', accounts }, query: { range: 'all' },
    });

    // 3. Later re-parse backfills older cleaned status=5 step (idx: 1, ts < t0) while dbMtimeMs >= t0.
    createSyntheticSessionDb(
      longDbPath,
      [
        { idx: 1, status: 5, tsMs: t0 - 100_000, freshInput: 800, cacheRead: 1000, visibleOutput: 150, model: 'gemini-4-neon' },
        { idx: 1554, tsMs: t0 - 50_000, freshInput: 1000, cacheRead: 2000, visibleOutput: 200, model: 'gemini-4-neon' },
        { idx: 3064, tsMs: t0 + 50_000, freshInput: 1200, cacheRead: 3000, visibleOutput: 300, model: 'gemini-4-neon' },
      ],
      { mtimeMs: t0 + 60_000 },
    );
    const detail = await getUsageSession({
      stateDir, convDir, brainDir, appStateDir: appStateA, nowMs: t0 + 61_000,
      sessionId: longSid, config: { active_account_id: 'acc-a', accounts },
    });

    assert.equal(detail.account_segments.length, 2);
    assert.equal(detail.account_segments[0].account_id, 'unattributed');
    assert.equal(detail.account_segments[0].start_step_idx, 1);
    assert.equal(detail.account_segments[0].end_step_idx, 1554);
    assert.equal(detail.account_segments[1].account_id, 'acc-a');
    assert.equal(detail.account_segments[1].start_step_idx, 3064);
    assert.equal(detail.account_segments[1].end_step_idx, 3064);

    const ro = openUsageIndex(stateDir, { readOnly: true });
    try {
      const rows = ro.getSessionLedgerSteps(longSid).map(r => ({
        step_idx: r.step_idx,
        account_id: r.account_id,
        fp_hash: r.fp_hash,
        attr_source: r.attr_source,
      }));
      assert.deepEqual(rows, [
        { step_idx: 1, account_id: 'unattributed', fp_hash: null, attr_source: 'historical_unattributed' },
        { step_idx: 1554, account_id: 'unattributed', fp_hash: null, attr_source: 'historical_unattributed' },
        { step_idx: 3064, account_id: 'acc-a', fp_hash: fpA, attr_source: 'auto_fp' },
      ]);
    } finally {
      ro.close();
    }
  });

  it('self-heals polluted auto_fp/draft_fp historical rows without touching manual rows, and RestoreUsageSessionAttribution clears historical fp_hash', async () => {
    const root = makeTempDir('ag-hist-heal-');
    const stateDir = path.join(root, 'state');
    const convDir = path.join(root, 'conversations');
    const brainDir = path.join(root, 'brain');
    const appStateA = writeAppState(path.join(root, 'app-a'), { username: 'alice@example.com', scope: 'scope-a' });
    const appStateB = writeAppState(path.join(root, 'app-b'), { username: 'bob@example.com', scope: 'scope-b' });
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });

    const fpA = detectCurrentFingerprint({ appStateDir: appStateA });
    const fpB = detectCurrentFingerprint({ appStateDir: appStateB });
    const draftB = `draft:${fpB.slice(0, 8)}`;
    const accounts = [
      { id: 'acc-a', label: 'Account A', tier: 'pro', is_family_pool: false, share_budget_pct: 100, auto_match_fingerprint: fpA },
      { id: 'acc-manual', label: 'Manual Account', tier: 'ultra', is_family_pool: false, share_budget_pct: 100, auto_match_fingerprint: '' },
    ];

    const t0 = Date.now() - 120_000;
    const healSid = '196ccea2-1111-4000-8000-000000000010';
    const restoreSid = '196ccea2-2222-4000-8000-000000000020';

    // 1. Seed baseline and sessions.
    createSyntheticSessionDb(
      path.join(convDir, `${healSid}.db`),
      [
        { idx: 1, status: 5, tsMs: t0 - 100_000, freshInput: 500, cacheRead: 1000, visibleOutput: 100 },
        { idx: 2, status: 5, tsMs: t0 - 90_000, freshInput: 500, cacheRead: 1000, visibleOutput: 100 },
        { idx: 100, status: 5, tsMs: t0 - 80_000, freshInput: 500, cacheRead: 1000, visibleOutput: 100 },
        { idx: 1554, tsMs: t0 - 50_000, freshInput: 500, cacheRead: 1000, visibleOutput: 100 },
        { idx: 3064, tsMs: t0 + 50_000, freshInput: 500, cacheRead: 1000, visibleOutput: 100 },
      ],
      { mtimeMs: t0 + 50_000 },
    );
    createSyntheticSessionDb(
      path.join(convDir, `${restoreSid}.db`),
      [
        { idx: 1, status: 5, tsMs: t0 - 100_000, freshInput: 600, cacheRead: 1200, visibleOutput: 100 },
        { idx: 3061, tsMs: t0 - 10_000, freshInput: 600, cacheRead: 1200, visibleOutput: 100 },
        { idx: 3064, tsMs: t0 + 50_000, freshInput: 600, cacheRead: 1200, visibleOutput: 100 },
      ],
      { mtimeMs: t0 + 50_000 },
    );
    await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir: appStateA, nowMs: t0,
      config: { active_account_id: '', accounts }, query: { range: 'all' },
    });

    // 2. Inject polluted rows mimicking the 196ccea2 bug + stale account_switched events.
    const mut = openUsageIndex(stateDir, { readOnly: false });
    try {
      const upd = mut.db.prepare(
        'UPDATE ledger_steps SET account_id = ?, fp_hash = ?, attr_source = ? WHERE session_id = ? AND step_idx = ?',
      );
      upd.run('acc-a', fpA, 'auto_fp', healSid, 1);
      upd.run(draftB, fpB, 'draft_fp', healSid, 2);
      upd.run('acc-manual', null, 'manual', healSid, 100);
      upd.run('unattributed', null, 'historical_unattributed', healSid, 1554);
      upd.run('acc-a', fpA, 'auto_fp', healSid, 3064);
      mut.replaceSessionAccountSwitchEvents(healSid, [
        { step_idx: 2, ts_ms: t0 - 90_000, event_key: `acc-a->${draftB}`, detail: { from_account_id: 'acc-a', to_account_id: draftB } },
        { step_idx: 1554, ts_ms: t0 - 50_000, event_key: 'acc-manual->unattributed', detail: { from_account_id: 'acc-manual', to_account_id: 'unattributed' } },
      ]);

      // For restoreSid: historical step 1 has polluted fp_hash + manual attr_source (self-heal must skip manual!).
      upd.run('acc-a', fpA, 'manual', restoreSid, 1);
      upd.run('unattributed', null, 'historical_unattributed', restoreSid, 3061);
      upd.run('acc-a', fpA, 'auto_fp', restoreSid, 3064);
    } finally {
      mut.close();
    }

    // 3. Running dashboard triggers idempotent self-healing for auto_fp/draft_fp while preserving manual.
    await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir: appStateA, nowMs: t0 + 60_000,
      config: { active_account_id: 'acc-a', accounts }, query: { range: 'all' },
    });

    const healDetail = await getUsageSession({
      stateDir, convDir, brainDir, appStateDir: appStateA, nowMs: t0 + 61_000,
      sessionId: healSid, config: { active_account_id: 'acc-a', accounts },
    });
    const healSwitches = healDetail.lifecycle_events.filter(e => e.event_type === 'account_switched');
    assert.deepEqual(
      healSwitches.map(e => ({ step_idx: e.step_idx, event_key: e.event_key })),
      [
        { step_idx: 100, event_key: 'unattributed->acc-manual' },
        { step_idx: 1554, event_key: 'acc-manual->unattributed' },
        { step_idx: 3064, event_key: 'unattributed->acc-a' },
      ],
    );

    const ro1 = openUsageIndex(stateDir, { readOnly: true });
    try {
      assert.deepEqual(
        ro1.getSessionLedgerSteps(healSid).map(r => ({
          step_idx: r.step_idx,
          account_id: r.account_id,
          fp_hash: r.fp_hash,
          attr_source: r.attr_source,
        })),
        [
          { step_idx: 1, account_id: 'unattributed', fp_hash: null, attr_source: 'historical_unattributed' },
          { step_idx: 2, account_id: 'unattributed', fp_hash: null, attr_source: 'historical_unattributed' },
          { step_idx: 100, account_id: 'acc-manual', fp_hash: null, attr_source: 'manual' },
          { step_idx: 1554, account_id: 'unattributed', fp_hash: null, attr_source: 'historical_unattributed' },
          { step_idx: 3064, account_id: 'acc-a', fp_hash: fpA, attr_source: 'auto_fp' },
        ],
      );
      // Confirm self-heal left manual row on restoreSid untouched!
      const rStep1Before = ro1.getSessionLedgerSteps(restoreSid).find(r => r.step_idx === 1);
      assert.equal(rStep1Before.account_id, 'acc-a');
      assert.equal(rStep1Before.fp_hash, fpA);
      assert.equal(rStep1Before.attr_source, 'manual');
    } finally {
      ro1.close();
    }

    // Confirm second self-heal call is strictly idempotent (0 changes).
    const idem = openUsageIndex(stateDir, { readOnly: false });
    try {
      assert.deepEqual(idem.healMisattributedHistoricalSteps(t0), {
        updated_sessions: 0,
        updated_steps: 0,
        session_ids: [],
      });
    } finally {
      idem.close();
    }

    // 4. RestoreUsageSessionAttribution washes historical step 1 (even with polluted fp_hash) back to unattributed/null/historical_unattributed.
    await restoreUsageSessionAttribution({
      stateDir, convDir, brainDir, appStateDir: appStateA, nowMs: t0 + 62_000,
      sessionId: restoreSid, cascade_subagents: true,
      config: { active_account_id: 'acc-a', accounts },
    });

    const restoreDetail = await getUsageSession({
      stateDir, convDir, brainDir, appStateDir: appStateA, nowMs: t0 + 63_000,
      sessionId: restoreSid, config: { active_account_id: 'acc-a', accounts },
    });
    assert.equal(restoreDetail.account_segments.length, 2);
    assert.equal(restoreDetail.account_segments[0].account_id, 'unattributed');
    assert.equal(restoreDetail.account_segments[0].start_step_idx, 1);
    assert.equal(restoreDetail.account_segments[0].end_step_idx, 3061);
    assert.equal(restoreDetail.account_segments[1].account_id, 'acc-a');
    assert.equal(restoreDetail.account_segments[1].start_step_idx, 3064);
    assert.equal(restoreDetail.account_segments[1].end_step_idx, 3064);

    const ro2 = openUsageIndex(stateDir, { readOnly: true });
    try {
      assert.deepEqual(
        ro2.getSessionLedgerSteps(restoreSid).map(r => ({
          step_idx: r.step_idx,
          account_id: r.account_id,
          fp_hash: r.fp_hash,
          attr_source: r.attr_source,
        })),
        [
          { step_idx: 1, account_id: 'unattributed', fp_hash: null, attr_source: 'historical_unattributed' },
          { step_idx: 3061, account_id: 'unattributed', fp_hash: null, attr_source: 'historical_unattributed' },
          { step_idx: 3064, account_id: 'acc-a', fp_hash: fpA, attr_source: 'auto_fp' },
        ],
      );
    } finally {
      ro2.close();
    }
  });

  it('v1.6 splits account-stats.json by gemini/3p pools and surfaces formula_id + truncation in ledger & overlay', async () => {
    const tmp = makeTempDir('ag-v16-pools-');
    const stateDir = path.join(tmp, 'state');
    const convDir = path.join(tmp, 'conversations');
    const brainDir = path.join(tmp, 'brain');
    const appStateDir = path.join(tmp, 'app-state');
    fs.mkdirSync(stateDir, { recursive: true });
    fs.mkdirSync(convDir, { recursive: true });
    fs.mkdirSync(brainDir, { recursive: true });
    fs.mkdirSync(appStateDir, { recursive: true });

    const t0 = 1_760_500_000_000;
    const fp = computeCanonicalFingerprint('pool@example.com', 'scope-v16');
    fs.writeFileSync(path.join(appStateDir, 'app_storage.json'), JSON.stringify({
      'agy.onboarding.lastLoginUsername': 'pool@example.com',
    }));
    fs.writeFileSync(path.join(appStateDir, 'credential-user-scope'), 'scope-v16');

    const sid = '66666666-6666-4666-8666-666666666666';
    createSyntheticSessionDb(path.join(convDir, `${sid}.db`), [
      {
        idx: 1,
        tsMs: t0 + 10_000,
        model: 'gemini-4-neon',
        freshInput: 100_000,
        cacheWrite: 0,
        cacheRead: 0,
        visibleOutput: 10_000,
        thinking: 0,
      },
      {
        idx: 2,
        tsMs: t0 + 20_000,
        model: 'claude-opus-5-5',
        freshInput: 50_000,
        cacheWrite: 0,
        cacheRead: 0,
        visibleOutput: 5_000,
        thinking: 0,
      },
    ]);

    const accounts = [{
      id: 'ultra-fam',
      label: 'Ultra Fam',
      tier: 'ultra',
      is_family_pool: true,
      share_budget_pct: 33.3,
      auto_match_fingerprint: fp,
    }];

    // Prime baseline before t0 + 10_000 by creating an empty initial index.
    const emptyConv = path.join(tmp, 'empty-conv');
    fs.mkdirSync(emptyConv, { recursive: true });
    await getUsageDashboard({
      stateDir, convDir: emptyConv, brainDir, appStateDir, nowMs: t0,
      config: { active_account_id: 'ultra-fam', accounts },
    });

    const ledgerPath = path.join(stateDir, 'usage-ledger.json');
    fs.writeFileSync(ledgerPath, JSON.stringify({
      schema_version: 1,
      quota_snapshots: [
        { id: 'q0', account_id: 'ultra-fam', bucket: 'gemini', window: '5h', remaining_pct: 100, reset_time_iso: '2026-12-20T22:00:00Z', recorded_at_ms: t0, source: 'cli' },
        { id: 'q1', account_id: 'ultra-fam', bucket: 'gemini', window: '5h', remaining_pct: 90, reset_time_iso: '2026-12-20T22:00:00Z', recorded_at_ms: t0 + 30_000, source: 'cli' },
        { id: 'p0', account_id: 'ultra-fam', bucket: '3p', window: '5h', remaining_pct: 100, reset_time_iso: '2026-12-20T22:00:00Z', recorded_at_ms: t0, source: 'cli' },
        { id: 'p1', account_id: 'ultra-fam', bucket: '3p', window: '5h', remaining_pct: 95, reset_time_iso: '2026-12-20T22:00:00Z', recorded_at_ms: t0 + 30_000, source: 'cli' },
      ],
      snapshot_baselines: {
        q0: { tokens: 0, cost_usd: 0, gemini_tokens: 0, gemini_cost_usd: 0, third_party_tokens: 0, third_party_cost_usd: 0 },
        q1: { tokens: 165_000, cost_usd: 25, gemini_tokens: 110_000, gemini_cost_usd: 20, third_party_tokens: 55_000, third_party_cost_usd: 5 },
        p0: { tokens: 0, cost_usd: 0, gemini_tokens: 0, gemini_cost_usd: 0, third_party_tokens: 0, third_party_cost_usd: 0 },
        p1: { tokens: 165_000, cost_usd: 25, gemini_tokens: 110_000, gemini_cost_usd: 20, third_party_tokens: 55_000, third_party_cost_usd: 5 },
      },
      solo_windows: [],
      solo_claimed_snapshot_ids: [],
    }));

    const dash = await getUsageDashboard({
      stateDir, convDir, brainDir, appStateDir, nowMs: t0 + 60_000,
      query: { range: 'all' },
      config: { active_account_id: 'ultra-fam', accounts, quota_probe_interval_min: 5 },
    });

    const stats = JSON.parse(fs.readFileSync(path.join(stateDir, ACCOUNT_STATS_FILENAME), 'utf8'));
    const entry = stats.account_totals['ultra-fam'];
    assert.equal(entry.gemini_tokens_total, 110_000);
    assert.equal(entry.third_party_tokens_total, 55_000);
    assert.equal(entry.attributed_tokens_total, 165_000);
    assert.ok(entry.gemini_cost_usd_est > 0);
    assert.ok(entry.third_party_cost_usd_est > 0);

    const fam5h = dash.ledger.accounts[0].family_share_5h;
    assert.equal(fam5h.formula_id, 'builtin_default');
    assert.equal(fam5h.truncated_by_pool_cap, true); // $20/$100 = 20% > 10% pool drop

    const ov = await refreshOverlaySnapshot({
      stateDir, convDir, brainDir, appStateDir, nowMs: t0 + 61_000,
      config: { active_account_id: 'ultra-fam', accounts },
    });
    const ovBytes = fs.statSync(path.join(stateDir, OVERLAY_SNAPSHOT_FILENAME)).size;
    assert.ok(ovBytes < 8192, `overlay snapshot exceeded 8 KB: ${ovBytes}`);
    assert.equal(ov.popover.ledger.accounts[0].family_share_5h.formula_id, 'builtin_default');
    assert.equal(ov.popover.ledger.accounts[0].family_share_5h.truncated_by_pool_cap, true);
  });

  it('r10: uses per-pool live totals when snapshot_baselines[latest.id] is missing', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'ag-s4-r10-pool-'));
    try {
      const stateDir = path.join(tmp, 'state');
      const convDir = path.join(tmp, 'conversations');
      const brainDir = path.join(tmp, 'brain');
      const appStateDir = path.join(tmp, 'app-state');
      for (const d of [stateDir, convDir, brainDir, appStateDir]) {
        fs.mkdirSync(d, { recursive: true });
      }
      const fp = computeCanonicalFingerprint('r10-synthetic', '');
      const accounts = [{
        id: 'ultra-r10',
        label: 'Ultra R10',
        tier: 'ultra',
        is_family_pool: true,
        share_budget_pct: 50,
        auto_match_fingerprint: fp,
      }];
      const t0 = Date.UTC(2026, 11, 20, 12, 0, 0);
      const emptyConv = path.join(tmp, 'empty-conv');
      fs.mkdirSync(emptyConv, { recursive: true });
      fs.writeFileSync(
        path.join(appStateDir, 'app_storage.json'),
        JSON.stringify({ 'agy.onboarding.lastLoginUsername': 'r10-synthetic' }),
      );
      await getUsageDashboard({
        stateDir, convDir: emptyConv, brainDir, appStateDir, nowMs: t0,
        config: { active_account_id: 'ultra-r10', accounts },
      });
      const dbPath = path.join(convDir, 'aaaa1111-1111-1111-1111-111111111111.db');
      createSyntheticSessionDb(dbPath, [
        {
          idx: 0,
          model: 'claude-sonnet-4-5',
          freshInput: 1_000_000,
          cacheRead: 0,
          visibleOutput: 100_000,
          thinking: 0,
          tsMs: t0 + 10_000,
        },
        {
          idx: 1,
          model: 'gemini-2.5-pro',
          freshInput: 100_000,
          cacheRead: 0,
          visibleOutput: 10_000,
          thinking: 0,
          tsMs: t0 + 20_000,
        },
      ]);
      const ledgerPath = path.join(stateDir, 'usage-ledger.json');
      fs.writeFileSync(ledgerPath, JSON.stringify({
        schema_version: 1,
        quota_snapshots: [
          { id: 'p0', account_id: 'ultra-r10', bucket: '3p', window: '5h', remaining_pct: 100, reset_time_iso: '2026-12-20T17:00:00Z', recorded_at_ms: t0, source: 'cli' },
          { id: 'p1', account_id: 'ultra-r10', bucket: '3p', window: '5h', remaining_pct: 80, reset_time_iso: '2026-12-20T17:00:00Z', recorded_at_ms: t0 + 30_000, source: 'cli' },
        ],
        snapshot_baselines: {
          p0: { tokens: 0, cost_usd: 0, gemini_tokens: 0, gemini_cost_usd: 0, third_party_tokens: 0, third_party_cost_usd: 0 },
          // p1 intentionally omitted to exercise live per-pool fallback
        },
        solo_windows: [],
        solo_claimed_snapshot_ids: [],
      }));
      const dash = await getUsageDashboard({
        stateDir, convDir, brainDir, appStateDir, nowMs: t0 + 60_000,
        query: { range: 'all' },
        config: { active_account_id: 'ultra-r10', accounts },
      });
      const fam3p = dash.ledger.accounts[0].family_share_5h;
      assert.ok(fam3p, 'expected 3p 5h family share');
      assert.equal(dash.ledger.accounts[0].family_share_5h_bucket, '3p');
      assert.ok(fam3p.my_est_pct > 0, `expected non-zero 3p live share when latest baseline missing, got ${fam3p.my_est_pct}`);
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it('F-07: relative portable.home_dir resolves against project root instead of cwd', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'ag-usage-f07-'));
    const otherCwd = path.join(tmp, 'unrelated-cwd');
    const stateDir = path.join(tmp, 'data', 'usage');
    const projectConvDir = path.join(tmp, 'data', 'antigravity-home', '.gemini', 'antigravity', 'conversations');
    const decoyConvDir = path.join(otherCwd, 'data', 'antigravity-home', '.gemini', 'antigravity', 'conversations');
    fs.mkdirSync(stateDir, { recursive: true });
    fs.mkdirSync(projectConvDir, { recursive: true });
    fs.mkdirSync(decoyConvDir, { recursive: true });
    const t0 = Date.UTC(2026, 11, 20, 12, 0, 0);
    const realSid = 'f0700001-1111-4111-8111-111111111111';
    const decoySid = 'f0700002-2222-4222-8222-222222222222';
    createSyntheticSessionDb(path.join(projectConvDir, `${realSid}.db`), [
      { idx: 0, model: 'gemini-2.5-pro', freshInput: 1000, cacheRead: 0, visibleOutput: 200, thinking: 0, tsMs: t0 },
    ]);
    createSyntheticSessionDb(path.join(decoyConvDir, `${decoySid}.db`), [
      { idx: 0, model: 'gemini-2.5-pro', freshInput: 9999, cacheRead: 0, visibleOutput: 999, thinking: 0, tsMs: t0 },
    ]);
    const prevCwd = process.cwd();
    try {
      process.chdir(otherCwd);
      const { getUsageDashboard: loadDash } = await import('../index.mjs');
      const dash = await loadDash({
        stateDir,
        appStateDir: path.join(tmp, 'missing-app-state'),
        portable: { enabled: true, home_dir: 'data/antigravity-home' },
        projectRoot: tmp,
        nowMs: t0 + 60_000,
        query: { range: 'all' },
      });
      assert.equal(dash.sessions.length, 1);
      assert.equal(dash.sessions[0].session_id, realSid);
    } finally {
      process.chdir(prevCwd);
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
