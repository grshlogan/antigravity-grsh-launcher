// Load the pinned upstream injector without its global discovery/autostart service.
// Also manages the physically isolated Antigravity Usage Overlay lifecycle & snapshot refresh.
import { execFile } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const settingsIndex = process.argv.indexOf('--settings');
if (settingsIndex < 0 || !process.argv[settingsIndex + 1]) throw Error('An owned --settings snapshot is required');

function owned(value) {
  if (typeof value !== 'string') throw Error('Invalid settings path');
  const resolved = path.resolve(root, value);
  if (!resolved.toLowerCase().startsWith((root + path.sep).toLowerCase())) throw Error('Settings paths must stay in this project');
  return resolved;
}

function validateTiming(cfg) {
  const t = cfg?.langpack;
  for (const key of ['http_timeout_ms', 'command_timeout_ms', 'connect_timeout_ms', 'poll_interval_ms', 'stop_timeout_ms']) {
    if (!Number.isSafeInteger(t?.[key]) || t[key] < 50 || t[key] > 300000) throw Error('Invalid localization timing settings');
  }
  if (!Number.isSafeInteger(t.failure_limit) || t.failure_limit < 1 || t.failure_limit > 100) throw Error('Invalid localization failure limit');
  return t;
}

const settingsPath = owned(process.argv[settingsIndex + 1]);
let settingsMtimeMs = -1;
try { settingsMtimeMs = fs.statSync(settingsPath).mtimeMs; } catch { /* validated by read below */ }
const initialSnapshot = JSON.parse(fs.readFileSync(settingsPath, 'utf8').replace(/^\uFEFF/, ''));
let currentSettings = initialSnapshot.settings;
const timing = validateTiming(currentSettings);
const stateDir = owned(currentSettings.paths.state);
const targetFile = path.join(stateDir, 'langpack-target.json');
const stateFile = path.join(stateDir, 'langpack-status.json');
const stopFile = path.join(stateDir, 'langpack.stop');
const logFile = path.join(owned(currentSettings.paths.logs), 'langpack.stderr.log');

process.on('uncaughtExceptionMonitor', error => {
  try { fs.appendFileSync(logFile, `${new Date().toISOString()} ${error?.message || 'Localization host failed'}\n`); } catch { /* Logging must not alter process cleanup. */ }
});

const { createPayloadBuilder } = await import(pathToFileURL(path.join(owned(timing.directory), 'src/paths.mjs')).href);
if (process.argv.includes('--check-settings')) {
  console.log(JSON.stringify({ valid: true }));
  process.exit(0);
}

const target = JSON.parse(fs.readFileSync(targetFile, 'utf8').replace(/^\uFEFF/, ''));
if (!Number.isInteger(target.port) || target.port < 1 || target.port > 65535 || !Number.isInteger(target.pid) || target.pid < 1) throw Error('Invalid owned target');
const base = `http://127.0.0.1:${target.port}`;
const sessions = new Map();
const builder = createPayloadBuilder();
let lastError = '';
let exitRequested = false;
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));

// --- Usage overlay state (completely isolated from langpack runtime) ---
const OVERLAY_DEFAULT_SLOTS = ['ctx_pct', 'cache_pct', 'tps', 'ttft', 'account', 'family_share'];
const OVERLAY_MAX_SNAPSHOT_BYTES = 32 * 1024;
const overlayScriptPath = path.join(root, 'script/usage/overlay.js');
const usageIndexPath = path.join(root, 'script/usage/index.mjs');

let overlayAssetCache = { mtimeMs: -1, source: '', buildId: 'ag-usage-overlay-v1' };
let usageIndexModule = null;
let overlayRefreshing = false;
let overlayRefreshPending = false;
let overlayRefreshChain = Promise.resolve();
let lastOverlayConfigKey = '';
let lastFocusedSessionId = '';

// --- Background official quota auto-probe scheduler (Contract v1.6 §2, isolated from langpack & overlay) ---
const AUTO_PROBE_DEFAULT_INTERVAL_MIN = 5;
const AUTO_PROBE_TIMEOUT_MS = 35_000;
const AUTO_PROBE_MAX_BUFFER_BYTES = 2 * 1024 * 1024;
const AUTO_PROBE_MAX_BACKOFF_MIN = 30;
let autoProbeInFlight = false;
let autoProbeNextDueMs = 0;
let autoProbeConsecutiveFailures = 0;
let lastAutoProbeConfigKey = '';

function logAutoProbe(message) {
  try {
    const safe = String(message || 'Auto quota probe failed').replace(/[\r\n]+/g, ' ').slice(0, 160);
    fs.appendFileSync(logFile, `${new Date().toISOString()} [usage-auto-probe] ${safe}\n`);
  } catch { /* Logging must not affect host behavior. */ }
}

function getAutoQuotaProbeIntervalMin() {
  if (currentSettings?.modules?.usage === false) return 0;
  const usage = getUsageConfig();
  if (!usage || usage.enabled === false || usage.quota_auto_cli !== true) return 0;
  const raw = usage.quota_probe_interval_min;
  if (raw === undefined || raw === null) return AUTO_PROBE_DEFAULT_INTERVAL_MIN;
  if (Number.isInteger(raw) && raw >= 0 && raw <= 60) return raw;
  return AUTO_PROBE_DEFAULT_INTERVAL_MIN;
}

function resolveOwnedControlExe() {
  try {
    const candidate = owned('Antigravity-Control.exe');
    const st = fs.lstatSync(candidate);
    if (st.isSymbolicLink() || !st.isFile()) return null;
    const real = fs.realpathSync(candidate);
    const realRoot = fs.realpathSync(root);
    if (!real.toLowerCase().startsWith((realRoot + path.sep).toLowerCase())) return null;
    return real;
  } catch {
    return null;
  }
}

function computeAutoProbeBackoffMin(intervalMin, consecutiveFailures) {
  const mult = consecutiveFailures <= 1 ? 1 : (consecutiveFailures === 2 ? 2 : 4);
  const capMin = Math.max(AUTO_PROBE_MAX_BACKOFF_MIN, intervalMin);
  return Math.min(capMin, intervalMin * mult);
}

function triggerAutoQuotaProbeIfNeeded() {
  if (exitRequested || autoProbeInFlight) return;
  const intervalMin = getAutoQuotaProbeIntervalMin();
  const cfgKey = `${intervalMin}:${Boolean(getUsageConfig()?.quota_auto_cli)}:${getUsageConfig()?.enabled !== false}:${currentSettings?.modules?.usage !== false}`;
  if (cfgKey !== lastAutoProbeConfigKey) {
    lastAutoProbeConfigKey = cfgKey;
    autoProbeConsecutiveFailures = 0;
    autoProbeNextDueMs = 0;
  }
  if (intervalMin < 1) return;
  const nowMs = Date.now();
  if (nowMs < autoProbeNextDueMs) return;
  const controlExe = resolveOwnedControlExe();
  if (!controlExe) {
    autoProbeConsecutiveFailures += 1;
    logAutoProbe('owned Antigravity-Control.exe not found');
    autoProbeNextDueMs = nowMs + computeAutoProbeBackoffMin(intervalMin, autoProbeConsecutiveFailures) * 60_000;
    return;
  }
  autoProbeInFlight = true;
  execFile(
    controlExe,
    ['--action', 'RunAutoUsageQuotaProbe', '{}'],
    {
      cwd: root,
      windowsHide: true,
      timeout: AUTO_PROBE_TIMEOUT_MS,
      maxBuffer: AUTO_PROBE_MAX_BUFFER_BYTES,
    },
    (error, stdout) => {
      autoProbeInFlight = false;
      const doneMs = Date.now();
      let succeeded = false;
      let shouldRefreshOverlay = false;
      if (!error && typeof stdout === 'string' && stdout.trim()) {
        try {
          const env = JSON.parse(stdout.trim().replace(/^\uFEFF/, ''));
          if (env && env.ok === true) {
            succeeded = true;
            shouldRefreshOverlay = Boolean(env.data && env.data.skipped === false);
          } else if (env?.error?.code) {
            logAutoProbe(`skipped/error code=${String(env.error.code).slice(0, 48)}`);
          }
        } catch {
          logAutoProbe('invalid JSON envelope from RunAutoUsageQuotaProbe');
        }
      } else if (error) {
        logAutoProbe(error.killed ? 'RunAutoUsageQuotaProbe timed out' : (error.code || 'exec failed'));
      }
      if (succeeded) {
        autoProbeConsecutiveFailures = 0;
        autoProbeNextDueMs = doneMs + intervalMin * 60_000;
        if (shouldRefreshOverlay) {
          try { triggerOverlaySnapshotRefreshIfNeeded(true); } catch { /* ignore */ }
        }
      } else {
        autoProbeConsecutiveFailures += 1;
        autoProbeNextDueMs = doneMs + computeAutoProbeBackoffMin(intervalMin, autoProbeConsecutiveFailures) * 60_000;
      }
    },
  );
}

const SESSION_UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const SESSION_ROUTE_UUID_RE = /\/c\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})(?:[/?#]|$)/i;
const OVERLAY_PROBE_EXPR = `(() => {
  const u = window.__AG_USAGE_OVERLAY__;
  const info = u ? { buildId: u.buildId, mounted: Boolean(u.isMounted?.()) } : null;
  let sid = '';
  const re = /\\/c\\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})(?:[/?#]|$)/i;
  const pm = String(location.pathname || '').match(re) || String(location.hash || '').match(re);
  if (pm) sid = pm[1].toLowerCase();
  if (!sid) {
    const sel = document.querySelector('[data-testid="conversation-row-sidebar"][data-selected="true"]');
    const raw = sel?.getAttribute?.('data-cascade-id') || sel?.querySelector?.('a[href*="/c/"]')?.getAttribute?.('href') || '';
    const dm = String(raw).match(/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})/i);
    if (dm) sid = dm[1].toLowerCase();
  }
  return { info, sid };
})()`;

function normalizeSessionUuid(raw) {
  if (typeof raw !== 'string') return '';
  const trimmed = raw.trim().toLowerCase();
  return SESSION_UUID_RE.test(trimmed) ? trimmed : '';
}

function extractSessionIdFromUrl(rawUrl) {
  if (typeof rawUrl !== 'string' || !rawUrl.trim()) return '';
  try {
    const parsed = new URL(rawUrl, 'http://127.0.0.1');
    const pathMatch = parsed.pathname.match(SESSION_ROUTE_UUID_RE);
    if (pathMatch) return pathMatch[1].toLowerCase();
    const hashMatch = parsed.hash.match(SESSION_ROUTE_UUID_RE);
    if (hashMatch) return hashMatch[1].toLowerCase();
    const q = parsed.searchParams.get('conversationId') || parsed.searchParams.get('sessionId') || '';
    const qNorm = normalizeSessionUuid(q);
    if (qNorm) return qNorm;
  } catch {
    const m = rawUrl.match(SESSION_ROUTE_UUID_RE);
    if (m) return m[1].toLowerCase();
  }
  return '';
}

function resolvePrimaryActiveSessionId() {
  if (lastFocusedSessionId) {
    for (const s of sessions.values()) {
      if (!s.closed && s.activeSessionId === lastFocusedSessionId) return lastFocusedSessionId;
    }
  }
  for (const s of sessions.values()) {
    if (!s.closed && s.activeSessionId) return s.activeSessionId;
  }
  return '';
}

function enqueueOverlayRefresh(task) {
  const run = overlayRefreshChain.then(task, task);
  overlayRefreshChain = run.catch(() => {});
  return run;
}

async function computeOverlaySnapshotForSession(sessionId, { writeFile = true } = {}) {
  const usage = getUsageConfig();
  const dataDir = resolveUsageDataDir();
  if (!usage || !dataDir || !fs.existsSync(usageIndexPath)) return null;
  const portableHome = resolvePortableHomeDir();
  const defaultConvDir = portableHome ? path.join(portableHome, '.gemini', 'antigravity', 'conversations') : '';
  const defaultBrainDir = portableHome ? path.join(portableHome, '.gemini', 'antigravity', 'brain') : '';
  const appStateDir = process.env.AG_USAGE_APP_STATE_DIR && process.env.AG_USAGE_APP_STATE_DIR.trim()
    ? process.env.AG_USAGE_APP_STATE_DIR.trim()
    : (portableHome ? path.join(portableHome, 'AppData', 'Roaming', 'Antigravity') : '');
  return enqueueOverlayRefresh(async () => {
    if (!usageIndexModule) {
      usageIndexModule = await import(pathToFileURL(usageIndexPath).href);
    }
    if (typeof usageIndexModule?.refreshOverlaySnapshot !== 'function') return null;
    const cleanSid = normalizeSessionUuid(sessionId);
    return usageIndexModule.refreshOverlaySnapshot({
      stateDir: dataDir,
      convDir: typeof usage.conversations_dir === 'string' && usage.conversations_dir.trim() ? usage.conversations_dir : defaultConvDir,
      brainDir: typeof usage.brain_dir === 'string' && usage.brain_dir.trim() ? usage.brain_dir : defaultBrainDir,
      appStateDir,
      portableHomeDir: portableHome || '',
      config: { ...usage, portable: currentSettings?.portable || null },
      sessionId: cleanSid,
      strictSessionMatch: Boolean(cleanSid),
      writeFile,
      keepStoreOpen: true
    });
  });
}

function logOverlayError(message) {
  try {
    const safe = String(message || 'Usage overlay refresh failed').replace(/[\r\n]+/g, ' ').slice(0, 160);
    fs.appendFileSync(logFile, `${new Date().toISOString()} [usage-overlay] ${safe}\n`);
  } catch { /* Logging must not alter host behavior. */ }
}

function reloadSettingsIfNeeded() {
  try {
    const stat = fs.statSync(settingsPath);
    if (stat.mtimeMs === settingsMtimeMs) return;
    const parsed = JSON.parse(fs.readFileSync(settingsPath, 'utf8').replace(/^\uFEFF/, ''));
    const next = parsed?.settings;
    if (!next || typeof next !== 'object') return;
    validateTiming(next);
    currentSettings = next;
    settingsMtimeMs = stat.mtimeMs;
  } catch { /* Keep last valid settings snapshot on transient write/parse errors. */ }
}

function getUsageConfig() {
  return currentSettings?.usage && typeof currentSettings.usage === 'object' ? currentSettings.usage : null;
}

function isUsageSyncEnabled() {
  if (currentSettings?.modules?.usage === false) return false;
  const usage = currentSettings?.usage;
  return Boolean(usage && usage.enabled !== false);
}

function isOverlayEnabled() {
  const usage = currentSettings?.usage;
  return Boolean(isUsageSyncEnabled() && usage.overlay_enabled === true);
}

function resolvePortableHomeDir() {
  const portable = currentSettings?.portable;
  if (!portable || portable.enabled !== true) return null;
  const rel = typeof portable.home_dir === 'string' && portable.home_dir.trim() ? portable.home_dir.trim() : 'data/antigravity-home';
  try {
    return owned(rel);
  } catch {
    return null;
  }
}

function resolveUsageDataDir() {
  const usage = getUsageConfig();
  const rel = typeof usage?.data_dir === 'string' && usage.data_dir.trim() ? usage.data_dir.trim() : 'data/usage';
  try {
    return owned(rel);
  } catch {
    return null;
  }
}

function getRefreshIntervalMs() {
  const raw = getUsageConfig()?.refresh_interval_ms;
  if (Number.isFinite(raw) && raw >= 1000 && raw <= 300000) return Math.round(raw);
  return 5000;
}

function getOverlayConfigKey() {
  const usage = getUsageConfig() || {};
  return JSON.stringify({
    overlay_enabled: Boolean(usage.overlay_enabled),
    active_account_id: typeof usage.active_account_id === 'string' ? usage.active_account_id : '',
    overlay_slots: Array.isArray(usage.overlay_slots) ? usage.overlay_slots : OVERLAY_DEFAULT_SLOTS,
    overlay_speed_mode: usage.overlay_speed_mode === 'decode' ? 'decode' : 'e2e',
    compact_warn_pct: Number.isFinite(usage.compact_warn_pct) ? usage.compact_warn_pct : 75,
    ttl_warn_sec: Number.isFinite(usage.ttl_warn_sec) ? usage.ttl_warn_sec : 300,
    ttl_override_sec: Number.isFinite(usage.ttl_override_sec) ? usage.ttl_override_sec : 0
  });
}

function loadOverlayAsset() {
  try {
    const stat = fs.statSync(overlayScriptPath);
    if (stat.mtimeMs !== overlayAssetCache.mtimeMs || !overlayAssetCache.source) {
      const source = fs.readFileSync(overlayScriptPath, 'utf8');
      const match = source.match(/const\s+BUILD_ID\s*=\s*['"]([^'"]+)['"]/);
      overlayAssetCache = {
        mtimeMs: stat.mtimeMs,
        source,
        buildId: match ? match[1] : 'ag-usage-overlay-v1'
      };
    }
    return overlayAssetCache;
  } catch {
    return null;
  }
}

function buildOverlayPayload(baseSnapshotOverride = null) {
  const usage = getUsageConfig() || {};
  let baseObj = baseSnapshotOverride && typeof baseSnapshotOverride === 'object' && !Array.isArray(baseSnapshotOverride)
    ? baseSnapshotOverride
    : null;
  if (!baseObj) {
    const dataDir = resolveUsageDataDir();
    if (dataDir) {
      const snapshotPath = path.join(dataDir, 'overlay-snapshot.json');
      try {
        const stat = fs.statSync(snapshotPath);
        if (stat.size > 0 && stat.size < OVERLAY_MAX_SNAPSHOT_BYTES) {
          const parsed = JSON.parse(fs.readFileSync(snapshotPath, 'utf8').replace(/^\uFEFF/, ''));
          if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) baseObj = parsed;
        }
      } catch { /* Snapshot may not exist yet or be mid-write. */ }
    }
  }
  const merged = baseObj ? { ...baseObj } : { schema_version: 1, capsule: {}, popover: {} };
  merged.enabled = true;
  if (Array.isArray(usage.overlay_slots) && usage.overlay_slots.length > 0) {
    merged.overlay_slots = usage.overlay_slots;
  } else if (!Array.isArray(merged.overlay_slots)) {
    merged.overlay_slots = OVERLAY_DEFAULT_SLOTS;
  }
  merged.speed_mode = usage.overlay_speed_mode === 'decode' ? 'decode' : (usage.overlay_speed_mode === 'e2e' ? 'e2e' : (merged.speed_mode || 'e2e'));
  if (Number.isFinite(usage.compact_warn_pct)) merged.compact_warn_pct = usage.compact_warn_pct;
  if (Number.isFinite(usage.ttl_warn_sec)) merged.ttl_warn_sec = usage.ttl_warn_sec;
  if (Number.isFinite(usage.ttl_override_sec)) merged.ttl_override_sec = usage.ttl_override_sec;
  return merged;
}

function triggerOverlaySnapshotRefreshIfNeeded(force = false) {
  if (!isUsageSyncEnabled()) return;
  if (overlayRefreshing) {
    if (force) overlayRefreshPending = true;
    return;
  }
  const dataDir = resolveUsageDataDir();
  if (!dataDir) return;
  const configKey = getOverlayConfigKey();
  const configChanged = configKey !== lastOverlayConfigKey;
  const snapshotPath = path.join(dataDir, 'overlay-snapshot.json');
  let snapshotMtimeMs = null;
  try { snapshotMtimeMs = fs.statSync(snapshotPath).mtimeMs; } catch { snapshotMtimeMs = null; }
  const intervalMs = getRefreshIntervalMs();
  if (!force && !configChanged && snapshotMtimeMs !== null && Date.now() - snapshotMtimeMs < intervalMs) return;
  if (!fs.existsSync(usageIndexPath)) return;

  lastOverlayConfigKey = configKey;
  overlayRefreshing = true;
  (async () => {
    try {
      const primarySid = resolvePrimaryActiveSessionId();
      const primarySnap = await computeOverlaySnapshotForSession(primarySid, { writeFile: true });
      const refreshedAt = Date.now();
      if (primarySnap) {
        for (const s of sessions.values()) {
          if (s.closed) continue;
          if (s.activeSessionId === primarySid) {
            s.overlaySnapshotObj = primarySnap;
            s.overlaySnapshotSessionId = primarySid;
            s.overlaySnapshotAtMs = refreshedAt;
            if (isOverlayEnabled() && s.overlayMounted) void s.pushOverlayPayload();
          }
        }
      }
      const secondarySids = new Set();
      for (const s of sessions.values()) {
        if (!s.closed && s.activeSessionId && s.activeSessionId !== primarySid) {
          secondarySids.add(s.activeSessionId);
        }
      }
      for (const secSid of secondarySids) {
        const secSnap = await computeOverlaySnapshotForSession(secSid, { writeFile: false });
        if (!secSnap) continue;
        const secAt = Date.now();
        for (const s of sessions.values()) {
          if (!s.closed && s.activeSessionId === secSid) {
            s.overlaySnapshotObj = secSnap;
            s.overlaySnapshotSessionId = secSid;
            s.overlaySnapshotAtMs = secAt;
            if (isOverlayEnabled() && s.overlayMounted) void s.pushOverlayPayload();
          }
        }
      }
    } catch (error) {
      logOverlayError(error?.message);
    } finally {
      overlayRefreshing = false;
      if (overlayRefreshPending && !exitRequested) {
        overlayRefreshPending = false;
        triggerOverlaySnapshotRefreshIfNeeded(true);
      }
    }
  })();
}

function writeStatus() {
  const attached = [...sessions.values()].filter(session => session.mounted).length;
  const current = builder.getCurrent();
  const status = { pid: process.pid, app_pid: target.pid, attached_targets: attached, locale: current.config.locale || 'zh-CN', build_id: current.buildId, heartbeat: new Date().toISOString(), error: lastError };
  const temporary = `${stateFile}.${process.pid}.tmp`;
  fs.writeFileSync(temporary, JSON.stringify(status), 'utf8');
  fs.renameSync(temporary, stateFile);
}

function validSocket(value) {
  try { const u = new URL(value); return u.protocol === 'ws:' && u.hostname === '127.0.0.1' && Number(u.port) === target.port && u.pathname.startsWith('/devtools/'); } catch { return false; }
}

async function get(route) {
  const response = await fetch(base + route, { signal: AbortSignal.timeout(timing.http_timeout_ms), redirect: 'error' });
  if (!response.ok) throw Error('Owned debugging endpoint unavailable');
  return response.json();
}

function openSession(page) {
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  let sequence = 0;
  const callbacks = new Map();
  const initialSessionId = extractSessionIdFromUrl(page.url || '');
  if (initialSessionId && !lastFocusedSessionId) {
    lastFocusedSessionId = initialSessionId;
  }
  const session = {
    mounted: false,
    buildId: '',
    ws,
    scriptId: '',
    overlayScriptId: '',
    overlayScriptMtime: -1,
    overlayInjectedMtime: -1,
    overlayMounted: false,
    overlayClean: false,
    overlayLastPushJson: '',
    activeSessionId: initialSessionId,
    overlaySnapshotObj: null,
    overlaySnapshotSessionId: '',
    overlaySnapshotAtMs: 0,
    overlaySwitchInFlight: false,
    overlaySwitchPending: false,
    closed: false
  };

  function call(method, params = {}, timeoutOverrideMs) {
    if (ws.readyState !== WebSocket.OPEN) return Promise.resolve(null);
    const timeoutMs = Number.isFinite(timeoutOverrideMs) && timeoutOverrideMs > 0 ? timeoutOverrideMs : timing.command_timeout_ms;
    return new Promise(resolve => {
      const id = ++sequence;
      const timer = setTimeout(() => { callbacks.delete(id); resolve(null); }, timeoutMs);
      callbacks.set(id, message => { clearTimeout(timer); resolve(message); });
      try { ws.send(JSON.stringify({ id, method, params })); } catch { clearTimeout(timer); callbacks.delete(id); resolve(null); }
    });
  }

  session.teardownOverlay = async (timeoutOverrideMs) => {
    try {
      if (session.overlayScriptId) {
        await call('Page.removeScriptToEvaluateOnNewDocument', { identifier: session.overlayScriptId }, timeoutOverrideMs);
        session.overlayScriptId = '';
        session.overlayScriptMtime = -1;
      }
      await call('Runtime.evaluate', { expression: 'window.__AG_USAGE_OVERLAY__?.teardown?.()', returnByValue: true }, timeoutOverrideMs);
      session.overlayInjectedMtime = -1;
      session.overlayMounted = false;
      session.overlayLastPushJson = '';
      session.overlayClean = true;
    } catch { /* Teardown must never break langpack shutdown. */ }
  };

  session.pushOverlayPayload = async () => {
    if (session.closed || !session.overlayMounted) return;
    const baseSnap = session.overlaySnapshotSessionId === session.activeSessionId
      ? session.overlaySnapshotObj
      : null;
    const payloadJson = JSON.stringify(buildOverlayPayload(baseSnap));
    if (payloadJson !== session.overlayLastPushJson) {
      const pushed = await call('Runtime.evaluate', {
        expression: `window.__AG_USAGE_OVERLAY__?.update(${payloadJson})`,
        returnByValue: true
      });
      if (pushed && !pushed.result?.exceptionDetails) {
        session.overlayLastPushJson = payloadJson;
      }
    }
  };

  session.syncActiveConversationOverlay = async (pushImmediately = false) => {
    if (!isUsageSyncEnabled() || session.closed) return;
    if (session.overlaySwitchInFlight) {
      session.overlaySwitchPending = true;
      return;
    }
    session.overlaySwitchInFlight = true;
    try {
      while (!session.closed) {
        session.overlaySwitchPending = false;
        const targetSid = session.activeSessionId;
        const primarySid = resolvePrimaryActiveSessionId();
        const isPrimary = !primarySid || targetSid === primarySid;
        const snap = await computeOverlaySnapshotForSession(targetSid, { writeFile: isPrimary });
        if (snap && !session.closed && session.activeSessionId === targetSid) {
          session.overlaySnapshotObj = snap;
          session.overlaySnapshotSessionId = targetSid;
          session.overlaySnapshotAtMs = Date.now();
          if (pushImmediately && isOverlayEnabled() && session.overlayMounted) {
            await session.pushOverlayPayload();
          }
        }
        if (!session.overlaySwitchPending) break;
      }
    } catch (error) {
      logOverlayError(error?.message);
    } finally {
      session.overlaySwitchInFlight = false;
    }
  };

  session.refreshOverlay = async () => {
    if (!isOverlayEnabled()) {
      if (!session.overlayClean || session.overlayScriptId || session.overlayMounted) {
        await session.teardownOverlay();
      }
      return;
    }
    const asset = loadOverlayAsset();
    if (!asset) return;

    session.overlayClean = false;
    if (!session.overlayScriptId || session.overlayScriptMtime !== asset.mtimeMs) {
      if (session.overlayScriptId) {
        await call('Page.removeScriptToEvaluateOnNewDocument', { identifier: session.overlayScriptId });
      }
      const added = await call('Page.addScriptToEvaluateOnNewDocument', { source: asset.source });
      session.overlayScriptId = added?.result?.identifier || '';
      session.overlayScriptMtime = asset.mtimeMs;
      session.overlayLastPushJson = '';
    }

    const probe = await call('Runtime.evaluate', {
      expression: OVERLAY_PROBE_EXPR,
      returnByValue: true
    });
    const probeVal = probe?.result?.result?.value;
    const info = probeVal?.info || null;
    const liveSid = normalizeSessionUuid(probeVal?.sid || '');
    if (liveSid !== session.activeSessionId) {
      session.activeSessionId = liveSid;
      if (liveSid) lastFocusedSessionId = liveSid;
      session.overlaySnapshotObj = null;
      session.overlaySnapshotSessionId = '';
      session.overlaySnapshotAtMs = 0;
    }

    const needReinject = !info || info.buildId !== asset.buildId || info.mounted !== true || session.overlayInjectedMtime !== asset.mtimeMs;
    if (needReinject) {
      if (info && info.mounted) {
        await call('Runtime.evaluate', { expression: 'window.__AG_USAGE_OVERLAY__?.teardown?.()', returnByValue: true });
      }
      const injected = await call('Runtime.evaluate', { expression: asset.source, returnByValue: true });
      session.overlayMounted = injected?.result?.result?.value === true && !injected?.result?.exceptionDetails;
      session.overlayInjectedMtime = session.overlayMounted ? asset.mtimeMs : -1;
      session.overlayLastPushJson = '';
      if (!session.overlayMounted) return;
    } else {
      session.overlayMounted = true;
    }

    if (session.activeSessionId && (session.overlaySnapshotSessionId !== session.activeSessionId || !session.overlaySnapshotObj)) {
      await session.syncActiveConversationOverlay(false);
    }

    await session.pushOverlayPayload();
  };

  session.refresh = async () => {
    const current = builder.refreshIfNeeded();
    const probe = await call('Runtime.evaluate', { expression: 'window.__AGI18N_RUNTIME__?.buildId || ""', returnByValue: true });
    if (probe?.result?.result?.value === current.buildId) {
      session.mounted = true;
    } else {
      if (session.scriptId) await call('Page.removeScriptToEvaluateOnNewDocument', { identifier: session.scriptId });
      const added = await call('Page.addScriptToEvaluateOnNewDocument', { source: current.script });
      session.scriptId = added?.result?.identifier || '';
      const result = await call('Runtime.evaluate', { expression: `${current.script}\n;window.__AGI18N_RUNTIME__?.buildId === ${JSON.stringify(current.buildId)}`, returnByValue: true });
      session.mounted = result?.result?.result?.value === true && !result?.result?.exceptionDetails;
      session.buildId = current.buildId;
    }
    // Keep usage overlay refresh fully isolated so any failure never affects langpack.
    try { await session.refreshOverlay(); } catch (error) { logOverlayError(error?.message); }
  };

  ws.addEventListener('message', event => {
    try {
      const message = JSON.parse(String(event.data));
      if (message.id && callbacks.has(message.id)) { callbacks.get(message.id)(message); callbacks.delete(message.id); }
      if (message.method === 'Page.navigatedWithinDocument') {
        const nextSid = extractSessionIdFromUrl(message.params?.url || '');
        if (nextSid !== session.activeSessionId) {
          session.activeSessionId = nextSid;
          if (nextSid) lastFocusedSessionId = nextSid;
          session.overlaySnapshotObj = null;
          session.overlaySnapshotSessionId = '';
          session.overlaySnapshotAtMs = 0;
          void session.syncActiveConversationOverlay(true);
        }
      }
      if (message.method === 'Page.frameNavigated') {
        if (!message.params?.frame?.parentId && typeof message.params?.frame?.url === 'string') {
          const nextSid = extractSessionIdFromUrl(message.params.frame.url);
          session.activeSessionId = nextSid;
          if (nextSid) lastFocusedSessionId = nextSid;
          session.overlaySnapshotObj = null;
          session.overlaySnapshotSessionId = '';
          session.overlaySnapshotAtMs = 0;
        }
        session.mounted = false;
        session.overlayMounted = false;
        session.overlayInjectedMtime = -1;
        session.overlayClean = false;
        session.overlayLastPushJson = '';
      }
    } catch { /* No page content or account information is logged. */ }
  });
  ws.addEventListener('error', () => { session.mounted = false; session.overlayMounted = false; });
  ws.addEventListener('close', () => { session.closed = true; session.mounted = false; session.overlayMounted = false; });

  session.ready = new Promise(resolve => {
    const timer = setTimeout(() => resolve(false), timing.connect_timeout_ms);
    ws.addEventListener('open', async () => {
      clearTimeout(timer);
      await call('Page.enable');
      const eligible = await call('Runtime.evaluate', { expression: 'Boolean(window.electronNative || document.body?.hasAttribute("data-agy-theme") || document.body?.hasAttribute("data-newux-theme") || /^(vscode-file:|app:)/.test(location.protocol) || /^https?:\\/\\/(127\\.0\\.0\\.1|localhost):\\d+\\//.test(location.href))', returnByValue: true });
      if (eligible?.result?.result?.value !== true) { ws.close(); resolve(false); return; }
      await session.refresh();
      resolve(true);
    }, { once: true });
  });
  return session;
}

async function closeBrowser() {
  if (!validSocket(target.browser_ws)) throw Error('Invalid owned browser identity');
  const version = await get('/json/version');
  if (version.webSocketDebuggerUrl !== target.browser_ws) throw Error('Owned browser identity changed');
  const ws = new WebSocket(target.browser_ws);
  await new Promise(resolve => {
    const timer = setTimeout(() => { ws.close(); resolve(); }, timing.stop_timeout_ms);
    ws.addEventListener('open', () => ws.send(JSON.stringify({ id: 1, method: 'Browser.close' })));
    ws.addEventListener('close', () => { clearTimeout(timer); resolve(); });
    ws.addEventListener('error', () => { clearTimeout(timer); resolve(); });
  });
}

process.on('SIGTERM', () => { exitRequested = true; });
if (process.argv.includes('--close')) {
  await closeBrowser();
} else {
  let failed = 0;
  try {
    while (!exitRequested && !fs.existsSync(stopFile)) {
      reloadSettingsIfNeeded();
      triggerOverlaySnapshotRefreshIfNeeded();
      try { triggerAutoQuotaProbeIfNeeded(); } catch (error) { logAutoProbe(error?.message); }
      try {
        const version = await get('/json/version');
        if (version.webSocketDebuggerUrl !== target.browser_ws) break;
        const pages = await get('/json/list');
        const eligible = pages.filter(page => ['page', 'iframe', 'webview'].includes(page.type) && validSocket(page.webSocketDebuggerUrl) && !/^(devtools:|https:\/\/(?!localhost|127\.0\.0\.1))/.test(page.url || ''));
        const active = new Set(eligible.map(page => page.id));
        for (const [id, session] of sessions) {
          if (!active.has(id) || session.closed) { session.ws.close(); sessions.delete(id); }
        }
        for (const page of eligible) {
          if (!sessions.has(page.id)) {
            const session = openSession(page);
            sessions.set(page.id, session);
            await session.ready;
          } else {
            await sessions.get(page.id).refresh();
          }
        }
        failed = 0;
        lastError = '';
      } catch {
        lastError = 'Owned App debugging endpoint unavailable';
        if (++failed >= timing.failure_limit) break;
      }
      writeStatus();
      const nextPoll = Date.now() + timing.poll_interval_ms;
      while (Date.now() < nextPoll && !exitRequested && !fs.existsSync(stopFile)) await delay(Math.min(500, nextPoll - Date.now()));
    }
  } finally {
    const teardownTimeout = Math.min(800, timing.stop_timeout_ms);
    await Promise.allSettled([...sessions.values()].filter(s => !s.closed).map(s => s.teardownOverlay(teardownTimeout)));
    for (const session of sessions.values()) session.ws.close();
    sessions.clear();
    if (typeof usageIndexModule?.closeUsageStore === 'function') {
      try { usageIndexModule.closeUsageStore(); } catch { /* ignore shutdown cleanup error */ }
    }
    lastError = 'stopped';
    writeStatus();
  }
}
