import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

import {
  ACCOUNT_STATS_FILENAME,
  INDEX_FILENAME,
  OVERLAY_SNAPSHOT_FILENAME,
  openUsageIndex,
} from '../store.mjs';
import {
  assignUsageSteps,
  closeUsageStore,
  getUsageDashboard,
  getUsageSession,
  refreshOverlaySnapshot,
  resetOverlayFastCache,
} from '../index.mjs';
import { getPoolDebugStats } from '../overlay_fast.mjs';
import {
  getCachedTtlProfile,
  getPoolDebugStats as getOverlayFastDebugStats,
  getPrevStatsSig,
  storeCachedOverlaySnapshot,
  tryGetIdleOverlaySnapshot,
} from '../overlay_fast.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(__dirname, '..', '..', '..');
const overlaySource = fs.readFileSync(path.join(root, 'script', 'usage', 'overlay.js'), 'utf8');

function createFixtureDir(prefix = 'ag-b10-') {
  return fs.mkdtempSync(path.join(os.tmpdir(), prefix));
}

function writeConversationDb(dbPath, steps) {
  fs.mkdirSync(path.dirname(dbPath), { recursive: true });
  const db = new DatabaseSync(dbPath);
  try {
    db.exec(`
      CREATE TABLE IF NOT EXISTS steps (
        step_index INTEGER PRIMARY KEY,
        step_type TEXT,
        payload TEXT
      );
    `);
    const ins = db.prepare('INSERT INTO steps (step_index, step_type, payload) VALUES (?, ?, ?)');
    for (const st of steps) {
      ins.run(st.step_index, 'CORTEX_STEP_TYPE_PLANNER_RESPONSE', JSON.stringify(st.payload));
    }
  } finally {
    db.close();
  }
}

function createSampleConfig(overrides = {}) {
  return {
    enabled: true,
    overlay_enabled: true,
    overlay_slots: ['ctx_pct', 'cache_pct', 'tps', 'ttft', 'account', 'family_share'],
    overlay_speed_mode: 'e2e',
    compact_warn_pct: 75,
    ttl_warn_sec: 300,
    ttl_override_sec: 0,
    usd_cny_rate: 7.2,
    active_account_id: 'acc-main',
    accounts: [
      { id: 'acc-main', label: 'Main Pool', tier: 'ultra', is_family_pool: true, share_budget_pct: 50, auto_match_fingerprint: '' },
      { id: 'acc-alt', label: 'Alt Account', tier: 'pro', is_family_pool: false, share_budget_pct: 0, auto_match_fingerprint: '' },
    ],
    pricing_overrides: [],
    ...overrides,
  };
}

function seedDirectSession(store, {
  sessionId,
  dbMtimeMs = 1_700_000_000_000,
  dbSizeBytes = 4096,
  walMtimeMs = 0,
  walSizeBytes = 0,
  transcriptMtimeMs = 0,
  transcriptSizeBytes = 0,
  pricingSig = 'sig1',
  accountId = 'acc-main',
  fpHash = null,
  steps = [],
  savedParent = null,
  legacyFullStepsJson = false,
  ttlObservations = [],
  lastStepTsMs = 1_700_000_000_000,
}) {
  const sessionMeta = {
    session_id: sessionId,
    disk_bytes: dbSizeBytes,
    last_modified_ms: lastStepTsMs,
    is_fork_deduped: false,
    model_id: 'gemini-2.5-pro',
    model_display: 'Gemini 2.5 Pro',
    parent_ref_uuids: [],
    turns_count: 1,
    current_context: 12000,
    last_step_ts_ms: lastStepTsMs,
    saved_title: `Session ${sessionId.slice(0, 8)}`,
    saved_workspace: 'demo',
    saved_project_id: 'proj-1',
    saved_project_label: 'demo',
    saved_parent_session_id: savedParent,
  };
  const stepsJson = legacyFullStepsJson
    ? steps
    : steps.map(s => ({ step_index: s.step_index, gen_tokens: (s.visible_output || 0) + (s.thinking || 0) }));
  const contextPayload = {
    context_breakdown: {
      session_id: sessionId,
      model_id: 'gemini-2.5-pro',
      model_display: 'Gemini 2.5 Pro',
      current_tokens: 12000,
      effective_limit: 256000,
      limit_source: 'default',
      fill_pct: 4.69,
      categories: { userMessages: 2000, assistant: 10000 },
      top_hogs: [],
    },
    cache_diagnostics: {
      ttl_expired: 0,
      likely_ttl_expired: 0,
      evicted: 0,
      prefix_mutated: 0,
      unknown: 0,
      wasted_tokens_est: 0,
      survival_curve: [],
    },
    compactions: [],
    turns: [{ turn_number: 1, prompt_title: 'Hello', ts_ms: lastStepTsMs }],
    ttl_observations: ttlObservations,
  };

  store.upsertCachedSession({
    session_id: sessionId,
    db_mtime_ms: dbMtimeMs,
    db_size_bytes: dbSizeBytes,
    wal_mtime_ms: walMtimeMs,
    wal_size_bytes: walSizeBytes,
    transcript_mtime_ms: transcriptMtimeMs,
    transcript_size_bytes: transcriptSizeBytes,
    pricing_sig: pricingSig,
    parser_version: 'v0.7.2-1',
    session_json: JSON.stringify(sessionMeta),
    steps_json: JSON.stringify(stepsJson),
    context_json: JSON.stringify(contextPayload),
    updated_at_ms: lastStepTsMs,
    source_present: 1,
    lifecycle_state: 'idle',
    project_id: 'proj-1',
    archived_at_ms: null,
    deleted_detected_at_ms: null,
  });

  for (const s of steps) {
    store.upsertLedgerStep({
      session_id: sessionId,
      step_idx: s.step_index,
      ts_ms: s.ts_ms,
      model_id: s.model_id || 'gemini-2.5-pro',
      model_display: s.model_display || 'Gemini 2.5 Pro',
      fresh_input: s.fresh_input ?? 1000,
      cache_write: s.cache_write ?? 0,
      cache_read: s.cache_read ?? 5000,
      visible_output: s.visible_output ?? 200,
      thinking: s.thinking ?? 50,
      billed_output: (s.visible_output ?? 200) + (s.thinking ?? 50),
      total_tokens: s.total_tokens ?? 6250,
      context_tokens: s.context_tokens ?? 6000,
      delta_context: s.delta_context ?? 6000,
      ttft_ms: s.ttft_ms ?? 300,
      decode_ms: s.decode_ms ?? 2500,
      latency_ms: s.latency_ms ?? 2800,
      tps_e2e: s.tps_e2e ?? 89.29,
      tps_decode: s.tps_decode ?? 100.0,
      account_id: s.account_id || accountId,
      fp_hash: s.fp_hash ?? fpHash,
      attr_source: s.attr_source || (accountId.startsWith('draft:') ? 'draft_fp' : 'manual'),
      cost_usd_est: s.cost_usd_est ?? 0.05,
      cache_saved_usd_est: s.cache_saved_usd_est ?? 0.01,
      wasted_tokens_est: 0,
      is_fork_deduped: 0,
    });
  }
}

test('lossless SQLite migration adds wal_mtime_ms and wal_size_bytes and metadata-only markMissingSessionsDeleted works', () => {
  const tmp = createFixtureDir('ag-b10-mig-');
  try {
    const dbPath = path.join(tmp, INDEX_FILENAME);
    const legacyDb = new DatabaseSync(dbPath);
    legacyDb.exec(`
      CREATE TABLE index_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
      INSERT INTO index_meta (key, value) VALUES ('schema_version', '2');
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
      INSERT INTO cached_sessions VALUES (
        'sess-old', 1000, 200, 0, 0, 'sig', 'v0.7.2-1',
        '{"session_id":"sess-old"}', '[]', '{}', 1000,
        1, 'idle', '', NULL, NULL
      );
    `);
    legacyDb.close();

    const store = openUsageIndex(tmp, { readOnly: false });
    try {
      const cols = store.db.prepare('PRAGMA table_info(cached_sessions)').all().map(c => c.name);
      assert.ok(cols.includes('wal_mtime_ms'));
      assert.ok(cols.includes('wal_size_bytes'));

      const metaMap = store.getAllCachedMeta();
      assert.equal(metaMap.size, 1);
      const row = metaMap.get('sess-old');
      assert.equal(row.wal_mtime_ms, 0);
      assert.equal(row.wal_size_bytes, 0);
      assert.equal(row.session_json, undefined);
      assert.equal(row.steps_json, undefined);
      assert.equal(row.context_json, undefined);

      const marked = store.markMissingSessionsDeleted(new Set(), 2_000);
      assert.equal(marked, 1);
      assert.equal(store.getCachedSessionMeta('sess-old').source_present, 0);
      assert.equal(store.getCachedSessionMeta('sess-old').lifecycle_state, 'deleted_by_host');
    } finally {
      store.close();
    }
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('refreshOverlaySnapshot detects WAL-only changes and short-circuits idle ticks with zero disk writes', async () => {
  const tmp = createFixtureDir('ag-b10-wal-');
  const stateDir = path.join(tmp, 'state');
  const convDir = path.join(tmp, 'conv');
  const brainDir = path.join(tmp, 'brain');
  fs.mkdirSync(stateDir, { recursive: true });
  fs.mkdirSync(convDir, { recursive: true });
  fs.mkdirSync(brainDir, { recursive: true });
  try {
    const sid = '11111111-1111-4111-8111-111111111111';
    const dbPath = path.join(convDir, `${sid}.db`);
    const walPath = `${dbPath}-wal`;
    const t0 = 1_700_000_100_000;
    writeConversationDb(dbPath, [
      { step_index: 0, payload: { generatorModel: 'gemini-2.5-pro', inputTokens: 1000, outputTokens: 200 } },
    ]);
    const dbTime = new Date(t0 - 30_000);
    fs.utimesSync(dbPath, dbTime, dbTime);
    const origDbStat = fs.statSync(dbPath);
    const config = createSampleConfig();

    // First refresh builds index + writes snapshot & account stats.
    const snap1 = await refreshOverlaySnapshot({
      stateDir,
      convDir,
      brainDir,
      config,
      nowMs: t0,
      keepStoreOpen: true,
    });
    assert.equal(getPoolDebugStats().openStores, 1);
    const snapPath = path.join(stateDir, OVERLAY_SNAPSHOT_FILENAME);
    const statsPath = path.join(stateDir, ACCOUNT_STATS_FILENAME);
    assert.ok(fs.existsSync(snapPath));
    assert.ok(fs.existsSync(statsPath));

    const snapMtime1 = fs.statSync(snapPath).mtimeMs;
    const statsMtime1 = fs.statSync(statsPath).mtimeMs;

    // Consecutive idle tick: zero disk rewrites, TTL advances cleanly without double-subtraction.
    const snapIdle = await refreshOverlaySnapshot({
      stateDir,
      convDir,
      brainDir,
      config,
      nowMs: t0 + 10_000,
      keepStoreOpen: true,
    });
    assert.equal(fs.statSync(snapPath).mtimeMs, snapMtime1);
    assert.equal(fs.statSync(statsPath).mtimeMs, statsMtime1);
    assert.equal(snapIdle.updated_at_ms, t0 + 10_000);
    if (snap1.capsule.ttl_remaining_sec !== null && snap1.capsule.ttl_remaining_sec > 10) {
      assert.ok(snapIdle.capsule.ttl_remaining_sec < snap1.capsule.ttl_remaining_sec);
    }

    // WAL-only change (db file mtime/size stays pinned) must invalidate dirty-check & reparse!
    fs.writeFileSync(walPath, Buffer.alloc(64, 1));
    fs.utimesSync(dbPath, origDbStat.atime, origDbStat.mtime);
    const walStat = fs.statSync(walPath);

    await refreshOverlaySnapshot({
      stateDir,
      convDir,
      brainDir,
      config,
      nowMs: t0 + 20_000,
      keepStoreOpen: true,
    });
    const ro = openUsageIndex(stateDir, { readOnly: true });
    try {
      const meta = ro.getCachedSessionMeta(sid);
      assert.equal(meta.wal_size_bytes, walStat.size);
      assert.ok(meta.wal_mtime_ms > 0);
    } finally {
      ro.close();
    }
  } finally {
    closeUsageStore(stateDir);
    resetOverlayFastCache(stateDir);
    assert.equal(getPoolDebugStats().openStores, 0);
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('fast overlay SQL aggregates match getUsageDashboard parity and legacy full steps_json remains readable', async () => {
  const tmp = createFixtureDir('ag-b10-parity-');
  const stateDir = path.join(tmp, 'state');
  const convDir = path.join(tmp, 'conv');
  const brainDir = path.join(tmp, 'brain');
  fs.mkdirSync(stateDir, { recursive: true });
  fs.mkdirSync(convDir, { recursive: true });
  fs.mkdirSync(brainDir, { recursive: true });
  try {
    const config = createSampleConfig();
    const nowMs = 1_700_001_000_000;
    const store = openUsageIndex(stateDir, { readOnly: false });
    try {
      store.ensureLedgerBaseline(nowMs - 86_400_000);
      seedDirectSession(store, {
        sessionId: 'parent-sess-0001',
        lastStepTsMs: nowMs - 60_000,
        accountId: 'acc-main',
        legacyFullStepsJson: true,
        steps: [
          { step_index: 0, ts_ms: nowMs - 120_000, total_tokens: 4000, visible_output: 300, thinking: 100, decode_ms: 4000, latency_ms: 4500, tps_e2e: 88.89, tps_decode: 100, cost_usd_est: 0.12 },
          { step_index: 1, ts_ms: nowMs - 60_000, total_tokens: 5000, model_id: 'claude-sonnet-4', model_display: 'Claude Sonnet 4', visible_output: 200, thinking: 50, decode_ms: 2500, latency_ms: 3000, tps_e2e: 83.33, tps_decode: 100, cost_usd_est: 0.20 },
        ],
      });
      seedDirectSession(store, {
        sessionId: 'child-sess-0002',
        savedParent: 'parent-sess-0001',
        lastStepTsMs: nowMs - 30_000,
        accountId: 'draft:abcd1234',
        fpHash: 'abcd1234ef567890',
        legacyFullStepsJson: false,
        steps: [
          { step_index: 0, ts_ms: nowMs - 30_000, total_tokens: 2500, visible_output: 150, thinking: 50, decode_ms: 2000, latency_ms: 2400, tps_e2e: 83.33, tps_decode: 100, cost_usd_est: 0.08 },
        ],
      });
      seedDirectSession(store, {
        sessionId: 'unattr-sess-0003',
        lastStepTsMs: nowMs - 3_600_000,
        accountId: 'unattributed',
        steps: [
          { step_index: 0, ts_ms: nowMs - 3_600_000, total_tokens: 1500, cost_usd_est: 0.03 },
        ],
      });
    } finally {
      store.close();
    }

    const dash = await getUsageDashboard({ stateDir, convDir, brainDir, config, nowMs });
    const snap = await refreshOverlaySnapshot({ stateDir, convDir, brainDir, config, nowMs, keepStoreOpen: false });
    const stats = JSON.parse(fs.readFileSync(path.join(stateDir, ACCOUNT_STATS_FILENAME), 'utf8'));

    assert.equal(stats.account_totals['acc-main'].attributed_tokens_total, 9000);
    assert.equal(stats.account_totals['acc-main'].gemini_tokens_total, 4000);
    assert.equal(stats.account_totals['acc-main'].third_party_tokens_total, 5000);
    assert.equal(stats.unattributed_sessions, dash.ledger.unattributed_sessions);
    assert.equal(stats.unattributed_tokens, dash.ledger.unattributed_tokens);
    assert.equal(stats.unclaimed_fingerprints.length, dash.ledger.unclaimed_fingerprints.length);
    assert.equal(stats.unclaimed_fingerprints[0].fp_hash, 'abcd1234ef567890');

    const snapMain = snap.popover.ledger.accounts.find(a => a.id === 'acc-main');
    const dashMain = dash.ledger.accounts.find(a => a.id === 'acc-main');
    assert.equal(snapMain.attributed_tokens_total, dashMain.attributed_tokens_total);
    assert.equal(snapMain.attributed_cost_usd_est, dashMain.attributed_cost_usd_est);
    assert.equal(snap.popover.session.session_id, 'parent-sess-0001');

    // getUsageSession fast path returns parent + child subagent & rollup totals accurately.
    const sess = await getUsageSession({ stateDir, convDir, brainDir, config, sessionId: 'parent-sess-0001', nowMs });
    assert.equal(sess.subagents.length, 1);
    assert.equal(sess.subagents[0].session_id, 'child-sess-0002');
    assert.equal(sess.rollup_total_tokens, 9000 + 2500);

    // Mutation via assignUsageSteps invalidates overlay cache immediately.
    await assignUsageSteps({
      stateDir,
      convDir,
      brainDir,
      config,
      sessionId: 'unattr-sess-0003',
      accountId: 'acc-alt',
      nowMs: nowMs + 1000,
    });
    const snapAfter = await refreshOverlaySnapshot({ stateDir, convDir, brainDir, config, nowMs: nowMs + 2000 });
    const snapAlt = snapAfter.popover.ledger.accounts.find(a => a.id === 'acc-alt');
    assert.equal(snapAlt.attributed_tokens_total, 1500);
  } finally {
    closeUsageStore(stateDir);
    resetOverlayFastCache(stateDir);
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('overlay.js throttles MutationObserver, skips layout while dragged, pauses TTL timer on zero/hidden, and updates TTL in-place', () => {
  let fakeNow = 1_000_000;
  class FakeDate extends Date {
    constructor(...args) {
      if (args.length === 0) super(fakeNow);
      else super(...args);
    }
    static now() { return fakeNow; }
  }

  const makeEl = (tag) => {
    const attrs = new Map();
    const listeners = new Map();
    const el = {
      nodeType: 1,
      tagName: tag.toUpperCase(),
      style: {},
      hidden: false,
      childNodes: [],
      parentNode: null,
      shadowRoot: null,
      _text: '',
      _rect: { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 },
      get id() { return attrs.get('id') || ''; },
      set id(v) { attrs.set('id', String(v)); },
      get className() { return attrs.get('class') || ''; },
      set className(v) { attrs.set('class', String(v)); },
      get firstChild() { return this.childNodes[0] || null; },
      get textContent() { return this.childNodes.length ? this.childNodes.map(c => c.textContent).join('') : this._text; },
      set textContent(v) { this.childNodes = []; this._text = String(v ?? ''); },
      setAttribute: (k, v) => attrs.set(k, String(v)),
      getAttribute: k => (attrs.has(k) ? attrs.get(k) : null),
      removeAttribute: k => attrs.delete(k),
      classList: {
        contains: cls => String(attrs.get('class') || '').split(/\s+/).includes(cls),
        add: (...names) => {
          const s = new Set(String(attrs.get('class') || '').split(/\s+/).filter(Boolean));
          names.forEach(n => s.add(n));
          attrs.set('class', [...s].join(' '));
        },
        remove: (...names) => {
          const s = new Set(String(attrs.get('class') || '').split(/\s+/).filter(Boolean));
          names.forEach(n => s.delete(n));
          attrs.set('class', [...s].join(' '));
        },
        toggle: (name, force) => {
          const s = new Set(String(attrs.get('class') || '').split(/\s+/).filter(Boolean));
          const add = force === undefined ? !s.has(name) : Boolean(force);
          if (add) s.add(name); else s.delete(name);
          attrs.set('class', [...s].join(' '));
          return add;
        },
      },
      appendChild(child) { child.parentNode = el; el.childNodes.push(child); return child; },
      removeChild(child) { el.childNodes = el.childNodes.filter(c => c !== child); child.parentNode = null; return child; },
      contains(other) {
        let cur = other;
        while (cur) { if (cur === el) return true; cur = cur.parentNode; }
        return false;
      },
      closest: () => null,
      attachShadow() {
        const sr = {
          nodeType: 11,
          host: el,
          childNodes: [],
          get firstChild() { return sr.childNodes[0] || null; },
          appendChild(c) { c.parentNode = sr; sr.childNodes.push(c); return c; },
          removeChild(c) { sr.childNodes = sr.childNodes.filter(x => x !== c); c.parentNode = null; return c; },
          querySelectorAll(sel) {
            const out = [];
            const walk = n => {
              for (const c of n.childNodes || []) {
                if (matches(c, sel)) out.push(c);
                walk(c);
              }
            };
            walk(sr);
            return out;
          },
          querySelector(sel) { return sr.querySelectorAll(sel)[0] || null; },
        };
        el.shadowRoot = sr;
        return sr;
      },
      querySelectorAll(sel) {
        const out = [];
        const walk = n => {
          for (const c of n.childNodes || []) {
            if (matches(c, sel)) out.push(c);
            walk(c);
          }
        };
        walk(el);
        return out;
      },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      getBoundingClientRect: () => ({ ...el._rect }),
      addEventListener(t, fn) { if (!listeners.has(t)) listeners.set(t, []); listeners.get(t).push(fn); },
      removeEventListener(t, fn) { if (listeners.has(t)) listeners.set(t, listeners.get(t).filter(f => f !== fn)); },
      dispatchEvent(ev) { (listeners.get(ev.type) || []).slice().forEach(fn => fn({ target: el, preventDefault() {}, stopPropagation() {}, ...ev })); },
    };
    return el;
  };
  const matches = (el, sel) => {
    if (!el || el.nodeType !== 1) return false;
    if (sel.startsWith('#')) return el.id === sel.slice(1);
    if (sel.startsWith('.')) return el.classList.contains(sel.slice(1));
    const m = sel.match(/^\[([^=\]]+)(?:="([^"]*)")?\]$/);
    if (m) return m[2] === undefined ? el.getAttribute(m[1]) !== null : el.getAttribute(m[1]) === m[2];
    return false;
  };

  const docListeners = new Map();
  const doc = {
    title: 'Antigravity',
    hidden: false,
    documentElement: makeEl('html'),
    body: makeEl('body'),
    createElement: makeEl,
    getElementById: id => doc.body.querySelector(`#${id}`),
    querySelectorAll: sel => doc.body.querySelectorAll(sel),
    querySelector: sel => doc.body.querySelector(sel),
    addEventListener(t, fn) { if (!docListeners.has(t)) docListeners.set(t, []); docListeners.get(t).push(fn); },
    removeEventListener(t, fn) { if (docListeners.has(t)) docListeners.set(t, docListeners.get(t).filter(f => f !== fn)); },
    dispatchEvent(ev) { (docListeners.get(ev.type) || []).slice().forEach(fn => fn(ev)); },
  };
  doc.documentElement.appendChild(doc.body);

  const observers = [];
  class MockMO {
    constructor(cb) { this.cb = cb; this.observed = []; this.disconnected = false; observers.push(this); }
    observe(target, cfg) { this.observed.push({ target, cfg }); }
    disconnect() { this.disconnected = true; }
    trigger(recs) { if (!this.disconnected) this.cb(recs); }
  }
  const intervals = new Map();
  const timeouts = new Map();
  let nextId = 1;
  let rafCount = 0;
  const win = {
    document: doc,
    innerWidth: 1280,
    innerHeight: 720,
    getComputedStyle: el => el?.style || {},
    matchMedia: () => ({ matches: false }),
    requestAnimationFrame: fn => { rafCount += 1; const id = nextId++; timeouts.set(id, { fn, raf: true }); return id; },
    cancelAnimationFrame: id => timeouts.delete(id),
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() {},
  };
  win.top = win;
  const storage = new Map();
  const ls = { getItem: k => storage.get(k) ?? null, setItem: (k, v) => storage.set(k, String(v)), removeItem: k => storage.delete(k) };
  win.localStorage = ls;

  const ctx = vm.createContext({
    window: win, document: doc, location: { href: 'vscode-file://vscode-app/index.html' }, localStorage: ls,
    MutationObserver: MockMO,
    setInterval: (fn, ms) => { const id = nextId++; intervals.set(id, { fn, ms }); return id; },
    clearInterval: id => intervals.delete(id),
    setTimeout: (fn, ms) => { const id = nextId++; timeouts.set(id, { fn, ms }); return id; },
    clearTimeout: id => timeouts.delete(id),
    Date: FakeDate, Math, JSON, Set, Map, Array, Number, String, Boolean, Object, RegExp, parseFloat,
  });
  vm.runInContext(overlaySource, ctx, { filename: 'overlay.js' });

  const sr = doc.getElementById('ag-control-usage-host').shadowRoot;
  win.__AG_USAGE_OVERLAY__.update({
    enabled: true,
    updated_at_ms: fakeNow,
    overlay_slots: ['cache_pct'],
    ttl_warn_sec: 120,
    capsule: { cache_hit_rate: 80, ttl_remaining_sec: 2 },
    popover: { context: { ttl_remaining_sec: 2 } },
  });
  const cachePillRef = sr.querySelector('[data-slot="cache_pct"]');
  assert.equal(intervals.size, 1);

  // Drain initial RAF queued by update() before testing MutationObserver leading-edge + burst throttle.
  for (const [id, entry] of [...timeouts.entries()]) {
    if (entry.raf) {
      timeouts.delete(id);
      entry.fn();
    }
  }
  const rafBefore = rafCount;
  const mo = observers[observers.length - 1];
  mo.trigger([{ type: 'childList', target: doc.body }]);
  assert.equal(rafCount, rafBefore + 1);
  // Drain leading-edge RAF so subsequent mutations inside 250ms test the throttle (not rafId dedup).
  for (const [id, entry] of [...timeouts.entries()]) {
    if (entry.raf) {
      timeouts.delete(id);
      entry.fn();
    }
  }
  mo.trigger([{ type: 'childList', target: doc.body }]);
  mo.trigger([{ type: 'childList', target: doc.body }]);
  assert.equal(rafCount, rafBefore + 1);
  assert.ok([...timeouts.values()].some(t => !t.raf && t.ms >= 16));

  // In-place TTL tick keeps the exact same DOM node reference and pauses once TTL hits 0.
  fakeNow += 1000;
  const tickFn = [...intervals.values()][0].fn;
  tickFn();
  assert.equal(sr.querySelector('[data-slot="cache_pct"]'), cachePillRef);
  assert.match(cachePillRef.getAttribute('title'), /TTL 0:01/);
  assert.equal(intervals.size, 1);

  fakeNow += 1000;
  tickFn();
  assert.equal(sr.querySelector('[data-slot="cache_pct"]'), cachePillRef);
  assert.equal(intervals.size, 0, 'TTL timer must pause when reaching 0');

  // Restart with TTL > 0 and pause immediately when document.hidden becomes true.
  win.__AG_USAGE_OVERLAY__.update({
    enabled: true,
    updated_at_ms: fakeNow,
    overlay_slots: ['cache_pct'],
    ttl_warn_sec: 120,
    capsule: { cache_hit_rate: 80, ttl_remaining_sec: 300 },
    popover: { context: { ttl_remaining_sec: 300 } },
  });
  assert.equal(intervals.size, 1);
  doc.hidden = true;
  doc.dispatchEvent({ type: 'visibilitychange' });
  assert.equal(intervals.size, 0, 'TTL timer must pause when document.hidden is true');

  win.__AG_USAGE_OVERLAY__.teardown();
  assert.equal(docListeners.get('visibilitychange')?.length || 0, 0);
});

test('resetOverlayFastCache clears every session snapshot and the TTL entry only for the exact normalized directory', () => {
  const tmp = createFixtureDir('ag-b10-reset-');
  const dirA = path.join(tmp, 'state');
  const dirB = path.join(tmp, 'state-b');
  const dirAPrefix = path.join(tmp, 'state-b', 'nested');
  const dirC = path.join(tmp, 'state-other');
  for (const dir of [dirA, dirB, dirAPrefix, dirC]) {
    fs.mkdirSync(dir, { recursive: true });
  }
  const nowMs = 1_700_002_000_000;
  const signatureOf = (tag) => ({
    fullHash: `full-${tag}`,
    dataHash: `data-${tag}`,
    indexSig: '0:0|0:0',
    statsSig: `stats-${tag}`,
  });
  const entryOf = (tag) => ({
    snapshot: { updated_at_ms: nowMs, capsule: { ttl_remaining_sec: null }, popover: { context: null } },
    lastStepTsMs: nowMs - 5_000,
    effectiveTtlMs: 300_000,
    tag,
  });
  const seedDirectory = (dir, tag, sessionIds) => {
    for (const sessionId of sessionIds) {
      storeCachedOverlaySnapshot(dir, sessionId, signatureOf(`${tag}:${sessionId}`), entryOf(`${tag}:${sessionId}`), true);
    }
  };

  try {
    // Two sibling directories, each with an empty-ID snapshot plus two session snapshots.
    seedDirectory(dirA, 'a', ['', '11111111-1111-4111-8111-111111111111', '22222222-2222-4222-8222-222222222222']);
    seedDirectory(dirB, 'b', ['', '33333333-3333-4333-8333-333333333333']);
    // `dirB` prefixed with `dirA` and an unrelated directory form the prefix-collision guards.
    seedDirectory(dirAPrefix, 'ap', ['']);
    seedDirectory(dirC, 'c', ['']);
    assert.equal(getOverlayFastDebugStats().cachedOverlays, 7);

    resetOverlayFastCache(dirA);

    // Every snapshot key for `dirA` (including the empty session ID) is gone.
    for (const sessionId of ['', '11111111-1111-4111-8111-111111111111', '22222222-2222-4222-8222-222222222222']) {
      assert.equal(tryGetIdleOverlaySnapshot(dirA, signatureOf(`a:${sessionId}`), sessionId, nowMs, false), null);
      assert.equal(getPrevStatsSig(dirA, sessionId), '');
    }
    // Other directories - including ones whose path merely starts with `dirA`, and one that
    // shares the `state` / `state-b` textual prefix - are untouched.
    assert.ok(tryGetIdleOverlaySnapshot(dirB, signatureOf('b:'), '', nowMs, false));
    assert.equal(getPrevStatsSig(dirB, ''), 'stats-b:');
    assert.ok(tryGetIdleOverlaySnapshot(dirB, signatureOf('b:33333333-3333-4333-8333-333333333333'), '33333333-3333-4333-8333-333333333333', nowMs, false));
    assert.ok(tryGetIdleOverlaySnapshot(dirAPrefix, signatureOf('ap:'), '', nowMs, false));
    assert.ok(tryGetIdleOverlaySnapshot(dirC, signatureOf('c:'), '', nowMs, false));
    assert.equal(getOverlayFastDebugStats().cachedOverlays, 4);

    // Resetting a sibling directory clears only its own entries.
    resetOverlayFastCache(dirB);
    assert.equal(getOverlayFastDebugStats().cachedOverlays, 2);
    assert.ok(tryGetIdleOverlaySnapshot(dirAPrefix, signatureOf('ap:'), '', nowMs, false));
    assert.ok(tryGetIdleOverlaySnapshot(dirC, signatureOf('c:'), '', nowMs, false));

    // No stateDir clears every remaining snapshot entry.
    resetOverlayFastCache();
    assert.equal(getOverlayFastDebugStats().cachedOverlays, 0);
    assert.equal(getOverlayFastDebugStats().cachedTtlPools, 0);

    // The TTL profile entry is stored under the bare normalized directory key, so an exact
    // directory reset drops it without touching a prefix-similar directory's entry.
    const store = { getAllTtlObservations: () => [] };
    getCachedTtlProfile(store, dirA, 'gemini-2.5-pro', nowMs, { indexSig: 'sig-a' });
    getCachedTtlProfile(store, dirB, 'gemini-2.5-pro', nowMs, { indexSig: 'sig-b' });
    assert.equal(getOverlayFastDebugStats().cachedTtlPools, 2);
    resetOverlayFastCache(dirA);
    assert.equal(getOverlayFastDebugStats().cachedTtlPools, 1);
    resetOverlayFastCache();
    assert.equal(getOverlayFastDebugStats().cachedTtlPools, 0);
  } finally {
    resetOverlayFastCache();
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});
