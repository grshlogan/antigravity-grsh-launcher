import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(__dirname, '..', '..', '..');
const overlayPath = path.join(root, 'script', 'usage', 'overlay.js');
const langpackHostPath = path.join(root, 'script', 'langpack-host.mjs');
const overlaySource = fs.readFileSync(overlayPath, 'utf8');

// --- Minimal DOM & Browser Environment Harness ---

function matchesSingleSelector(el, sel) {
  if (!el || el.nodeType !== 1) return false;
  let rest = sel.trim();
  if (!rest) return false;

  const tagMatch = rest.match(/^[a-zA-Z][a-zA-Z0-9-]*/);
  if (tagMatch) {
    if (el.tagName.toLowerCase() !== tagMatch[0].toLowerCase()) return false;
    rest = rest.slice(tagMatch[0].length);
  }

  while (rest.length > 0) {
    if (rest.startsWith('#')) {
      const m = rest.match(/^#([^\s.#[]+)/);
      if (!m || el.id !== m[1]) return false;
      rest = rest.slice(m[0].length);
    } else if (rest.startsWith('.')) {
      const m = rest.match(/^\.([^\s.#[]+)/);
      if (!m || !el.classList.contains(m[1])) return false;
      rest = rest.slice(m[0].length);
    } else if (rest.startsWith('[')) {
      const m = rest.match(/^\[([^=\]^$]+)(?:(\^=|=)(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\]/);
      if (!m) return false;
      const attr = m[1].trim();
      const op = m[2];
      const expected = m[3] ?? m[4] ?? m[5];
      const actual = el.getAttribute(attr);
      if (!op) {
        if (actual === null) return false;
      } else if (op === '=') {
        if (actual !== expected) return false;
      } else if (op === '^=') {
        if (typeof actual !== 'string' || !actual.startsWith(expected)) return false;
      }
      rest = rest.slice(m[0].length);
    } else {
      return false;
    }
  }
  return true;
}

function matchesCompoundChain(el, chain) {
  const parts = chain.trim().split(/\s+/).filter(Boolean);
  if (parts.length === 0) return false;
  if (!matchesSingleSelector(el, parts[parts.length - 1])) return false;
  let cur = el.parentElement;
  for (let i = parts.length - 2; i >= 0; i -= 1) {
    while (cur && !matchesSingleSelector(cur, parts[i])) {
      cur = cur.parentElement;
    }
    if (!cur) return false;
    cur = cur.parentElement;
  }
  return true;
}

function matchesSelector(el, selector) {
  return String(selector)
    .split(',')
    .map(s => s.trim())
    .some(part => matchesCompoundChain(el, part));
}

function collectDescendants(node, out = []) {
  for (const child of node.childNodes) {
    if (child.nodeType === 1) {
      out.push(child);
      collectDescendants(child, out);
    }
  }
  return out;
}

class MockClassList {
  constructor(el) {
    this._el = el;
  }
  _set() {
    const raw = String(this._el._attrs.get('class') || '').trim();
    return new Set(raw ? raw.split(/\s+/) : []);
  }
  _save(set) {
    this._el._attrs.set('class', [...set].join(' '));
  }
  contains(cls) {
    return this._set().has(cls);
  }
  add(...names) {
    const s = this._set();
    for (const n of names) if (n) s.add(n);
    this._save(s);
  }
  remove(...names) {
    const s = this._set();
    for (const n of names) s.delete(n);
    this._save(s);
  }
  toggle(name, force) {
    const s = this._set();
    const shouldAdd = force === undefined ? !s.has(name) : Boolean(force);
    if (shouldAdd) s.add(name);
    else s.delete(name);
    this._save(s);
    return shouldAdd;
  }
}

class MockEventTarget {
  constructor() {
    this._listeners = new Map();
  }
  addEventListener(type, fn, options) {
    if (!this._listeners.has(type)) this._listeners.set(type, []);
    this._listeners.get(type).push({ fn, once: Boolean(options && options.once) });
  }
  removeEventListener(type, fn) {
    const arr = this._listeners.get(type);
    if (!arr) return;
    this._listeners.set(type, arr.filter(entry => entry.fn !== fn));
  }
  dispatchEvent(ev) {
    const event = {
      type: ev.type,
      target: ev.target ?? this,
      button: ev.button ?? 0,
      clientX: ev.clientX ?? 0,
      clientY: ev.clientY ?? 0,
      key: ev.key ?? '',
      preventDefault() { this.defaultPrevented = true; },
      stopPropagation() {},
      composedPath: ev.composedPath ?? (() => [this]),
      ...ev
    };
    const arr = (this._listeners.get(event.type) || []).slice();
    for (const entry of arr) {
      if (entry.once) this.removeEventListener(event.type, entry.fn);
      entry.fn.call(this, event);
    }
    return !event.defaultPrevented;
  }
  listenerCount() {
    let total = 0;
    for (const arr of this._listeners.values()) total += arr.length;
    return total;
  }
}

class MockElement extends MockEventTarget {
  constructor(tagName, ownerDocument) {
    super();
    this.nodeType = 1;
    this.tagName = String(tagName).toUpperCase();
    this.ownerDocument = ownerDocument;
    this.parentNode = null;
    this.childNodes = [];
    this._attrs = new Map();
    this._text = '';
    this.style = {};
    this.hidden = false;
    this.shadowRoot = null;
    this.classList = new MockClassList(this);
    this._rect = { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 };
  }
  get parentElement() {
    return this.parentNode && this.parentNode.nodeType === 1 ? this.parentNode : null;
  }
  get id() {
    return this._attrs.get('id') || '';
  }
  set id(val) {
    this._attrs.set('id', String(val));
  }
  get className() {
    return this._attrs.get('class') || '';
  }
  set className(val) {
    this._attrs.set('class', String(val));
  }
  get firstChild() {
    return this.childNodes[0] || null;
  }
  get textContent() {
    if (this.childNodes.length === 0) return this._text;
    return this.childNodes.map(c => c.textContent).join('');
  }
  set textContent(val) {
    this.childNodes = [];
    this._text = String(val ?? '');
  }
  setAttribute(name, val) {
    this._attrs.set(String(name), String(val));
  }
  getAttribute(name) {
    return this._attrs.has(name) ? this._attrs.get(name) : null;
  }
  hasAttribute(name) {
    return this._attrs.has(name);
  }
  removeAttribute(name) {
    this._attrs.delete(name);
  }
  appendChild(child) {
    if (child.parentNode) child.parentNode.removeChild(child);
    child.parentNode = this;
    this.childNodes.push(child);
    if (this.onAppendChild) this.onAppendChild(child);
    return child;
  }
  removeChild(child) {
    const idx = this.childNodes.indexOf(child);
    if (idx >= 0) {
      this.childNodes.splice(idx, 1);
      child.parentNode = null;
    }
    return child;
  }
  contains(other) {
    let cur = other;
    while (cur) {
      if (cur === this) return true;
      cur = cur.parentNode;
    }
    return false;
  }
  closest(selector) {
    let cur = this;
    while (cur && cur.nodeType === 1) {
      if (matchesSelector(cur, selector)) return cur;
      cur = cur.parentElement;
    }
    return null;
  }
  querySelectorAll(selector) {
    return collectDescendants(this).filter(node => matchesSelector(node, selector));
  }
  querySelector(selector) {
    return this.querySelectorAll(selector)[0] || null;
  }
  attachShadow(init) {
    const sr = new MockShadowRoot(this, init?.mode || 'open');
    this.shadowRoot = sr;
    return sr;
  }
  getBoundingClientRect() {
    return { ...this._rect };
  }
  click() {
    this.dispatchEvent({ type: 'click', target: this });
  }
}

class MockShadowRoot extends MockEventTarget {
  constructor(host, mode) {
    super();
    this.nodeType = 11;
    this.host = host;
    this.mode = mode;
    this.childNodes = [];
  }
  get firstChild() {
    return this.childNodes[0] || null;
  }
  appendChild(child) {
    if (child.parentNode) child.parentNode.removeChild(child);
    child.parentNode = this;
    this.childNodes.push(child);
    return child;
  }
  removeChild(child) {
    const idx = this.childNodes.indexOf(child);
    if (idx >= 0) {
      this.childNodes.splice(idx, 1);
      child.parentNode = null;
    }
    return child;
  }
  querySelectorAll(selector) {
    return collectDescendants(this).filter(node => matchesSelector(node, selector));
  }
  querySelector(selector) {
    return this.querySelectorAll(selector)[0] || null;
  }
}

function createMockEnvironment(opts = {}) {
  const storageMap = new Map(Object.entries(opts.storage || {}));
  const localStorage = {
    getItem: key => (storageMap.has(key) ? storageMap.get(key) : null),
    setItem: (key, val) => storageMap.set(String(key), String(val)),
    removeItem: key => storageMap.delete(String(key)),
    _map: storageMap
  };

  const doc = new MockEventTarget();
  doc.title = opts.title ?? 'Antigravity';
  doc.documentElement = new MockElement('html', doc);
  doc.body = opts.noBody ? null : new MockElement('body', doc);
  if (doc.body) doc.documentElement.appendChild(doc.body);
  doc.createElement = tag => new MockElement(tag, doc);
  doc.getElementById = id => {
    const all = collectDescendants(doc.documentElement);
    return all.find(n => n.id === id) || null;
  };
  doc.querySelectorAll = sel => collectDescendants(doc.documentElement).filter(n => matchesSelector(n, sel));
  doc.querySelector = sel => doc.querySelectorAll(sel)[0] || null;

  const appendSnapshots = [];
  if (doc.body) {
    doc.body.onAppendChild = child => {
      if (child.id === 'ag-control-usage-host') {
        appendSnapshots.push({
          ignoreAttrAtAppend: child.getAttribute('data-agi18n-ignore'),
          roleAtAppend: child.getAttribute('role'),
          ariaHaspopupAtAppend: child.getAttribute('aria-haspopup')
        });
      }
    };
  }

  const mutationObservers = [];
  class MockMutationObserver {
    constructor(cb) {
      this.cb = cb;
      this.disconnected = false;
      this.observed = [];
      mutationObservers.push(this);
    }
    observe(target, config) {
      this.observed.push({ target, config });
    }
    disconnect() {
      this.disconnected = true;
    }
    trigger(records) {
      if (!this.disconnected) this.cb(records);
    }
  }

  const resizeObservers = [];
  class MockResizeObserver {
    constructor(cb) {
      this.cb = cb;
      this.disconnected = false;
      this.targets = [];
      resizeObservers.push(this);
    }
    observe(target) {
      this.targets.push(target);
    }
    disconnect() {
      this.disconnected = true;
      this.targets = [];
    }
  }

  const activeIntervals = new Map();
  let nextTimerId = 1;
  const pendingRafs = new Map();
  let nextRafId = 1;

  const win = new MockEventTarget();
  win.innerWidth = opts.width ?? 1280;
  win.innerHeight = opts.height ?? 720;
  win.top = opts.subframe ? {} : win;
  win.getComputedStyle = el => el?.style || {};
  win.matchMedia = () => ({ matches: false });
  win.requestAnimationFrame = fn => {
    const id = nextRafId++;
    pendingRafs.set(id, fn);
    return id;
  };
  win.cancelAnimationFrame = id => {
    pendingRafs.delete(id);
  };

  let langpackAccesses = 0;
  Object.defineProperty(win, '__AGI18N_RUNTIME__', {
    configurable: true,
    get() {
      langpackAccesses += 1;
      throw new Error('FORBIDDEN read of window.__AGI18N_RUNTIME__');
    },
    set() {
      langpackAccesses += 1;
      throw new Error('FORBIDDEN write of window.__AGI18N_RUNTIME__');
    }
  });
  Object.defineProperty(win, '__AGI18N_BOOT__', {
    configurable: true,
    get() {
      langpackAccesses += 1;
      throw new Error('FORBIDDEN read of window.__AGI18N_BOOT__');
    },
    set() {
      langpackAccesses += 1;
      throw new Error('FORBIDDEN write of window.__AGI18N_BOOT__');
    }
  });

  const sandbox = {
    window: win,
    document: doc,
    location: { href: opts.href ?? 'vscode-file://vscode-app/index.html' },
    localStorage,
    MutationObserver: MockMutationObserver,
    ResizeObserver: MockResizeObserver,
    fetch: () => { throw new Error('FORBIDDEN network fetch in overlay.js'); },
    WebSocket: class { constructor() { throw new Error('FORBIDDEN WebSocket in overlay.js'); } },
    XMLHttpRequest: class { constructor() { throw new Error('FORBIDDEN XHR in overlay.js'); } },
    setInterval: (fn, ms) => {
      const id = nextTimerId++;
      activeIntervals.set(id, { fn, ms });
      return id;
    },
    clearInterval: id => activeIntervals.delete(id),
    setTimeout: (fn) => {
      const id = nextTimerId++;
      activeIntervals.set(id, { fn, ms: 0, timeout: true });
      return id;
    },
    clearTimeout: id => activeIntervals.delete(id),
    Date,
    Math,
    JSON,
    Set,
    Map,
    Array,
    Number,
    String,
    Boolean,
    Object,
    RegExp,
    parseFloat
  };
  win.document = doc;
  win.localStorage = localStorage;

  const context = vm.createContext(sandbox);
  function runOverlay() {
    return vm.runInContext(overlaySource, context, { filename: 'overlay.js' });
  }
  function flushRaf() {
    const callbacks = [...pendingRafs.values()];
    pendingRafs.clear();
    for (const cb of callbacks) cb();
  }

  return {
    win,
    doc,
    localStorage,
    appendSnapshots,
    mutationObservers,
    resizeObservers,
    activeIntervals,
    pendingRafs,
    getLangpackAccesses: () => langpackAccesses,
    runOverlay,
    flushRaf
  };
}

function sampleSnapshot(overrides = {}) {
  return {
    schema_version: 1,
    updated_at_ms: Date.now(),
    enabled: true,
    overlay_slots: ['ctx_pct', 'cache_pct', 'tps', 'ttft', 'account', 'family_share'],
    speed_mode: 'e2e',
    compact_warn_pct: 75,
    ttl_warn_sec: 300,
    capsule: {
      ctx_pct: 81.4,
      ctx_tokens: 208400,
      ctx_limit: 256000,
      cache_hit_rate: 87.5,
      ttl_remaining_sec: 120,
      tps_e2e: 42.3,
      tps_decode: 88.6,
      ttft_ms: 640,
      account_id: 'fam-1',
      account_label: 'Ultra 家庭',
      family_my_pct: 28.4,
      family_budget_pct: 33.3,
      family_level: 'warn',
      ...(overrides.capsule || {})
    },
    popover: {
      context: {
        session_id: 'sess-123456',
        model_id: 'gemini-3-pro',
        model_display: 'Gemini 3 Pro',
        current_tokens: 208400,
        effective_limit: 256000,
        limit_source: 'default',
        fill_pct: 81.4,
        categories: {
          systemPrompt: 12000,
          mcpTools: 15000,
          skills: 8000,
          userMessages: 14000,
          assistant: 42000,
          thinking: 28000,
          files: 35000,
          terminal: 19000,
          web: 7400,
          summary: 9000,
          unexposedBaseline: 19000
        },
        top_hogs: [
          { label: 'Hog 1', detail: 'cmd output', tool: 'run_command', category: 'terminal', tokens_est: 24000 },
          { label: 'Hog 2', detail: 'large file', tool: 'read_file', category: 'files', tokens_est: 18000 },
          { label: 'Hog 3', detail: 'mcp tool', tool: 'mcp', category: 'mcpTools', tokens_est: 12000 },
          { label: 'Hog 4', detail: 'diff text', tool: 'edit_file', category: 'files', tokens_est: 9000 },
          { label: 'Hog 5', detail: 'search res', tool: 'grep', category: 'files', tokens_est: 6000 },
          { label: 'Hog 6 should be truncated', detail: 'extra', tool: 'other', category: 'web', tokens_est: 2000 }
        ],
        ttl_remaining_sec: 120,
        compact_roi: {
          events_count: 1,
          avg_freed_pct: 48.0,
          growth_per_turn: 9500,
          est_turns_left: 5,
          recommend_compact: true
        }
      },
      speed: {
        ttft_p50_ms: 520,
        ttft_p95_ms: 1420,
        tps_e2e: 42.3,
        tps_decode: 88.6,
        recent_15m_tps_e2e: 45.1,
        recent_15m_tps_decode: 91.2,
        cache_diagnostics: {
          ttl_expired: 2,
          likely_ttl_expired: 1,
          evicted: 3,
          prefix_mutated: 1,
          unknown: 0,
          wasted_tokens_est: 54000,
          survival_curve: [
            { bin: '0-1m', hit_rate: 96.0, samples: 20 },
            { bin: '1-5m', hit_rate: 84.0, samples: 15 },
            { bin: '5-15m', hit_rate: 35.0, samples: 10 }
          ]
        }
      },
      session: {
        session_id: 'sess-123456',
        title: 'Debugging overlay sk-secret1234567890 user@example.com ' + 'X'.repeat(50),
        turns_count: 12,
        recent_turns: Array.from({ length: 10 }, (_, idx) => ({
          turn_number: idx + 1,
          prompt_title: `Turn ${idx + 1}`,
          total_tokens: 1000 * (idx + 1),
          delta_context: 500 * (idx + 1),
          tps_e2e: 40 + idx,
          tps_decode: 80 + idx,
          ttft_ms: 400 + idx * 20
        }))
      },
      ledger: {
        active_account_id: 'fam-1',
        accounts: [
          {
            id: 'fam-1',
            label: 'Ultra 家庭',
            tier: 'ultra',
            is_family_pool: true,
            share_budget_pct: 33.3,
            attributed_tokens_total: 420000,
            attributed_cost_usd_est: 3.45,
            latest_quota_5h: { remaining_pct: 62.0 },
            latest_quota_weekly: { remaining_pct: 41.5 },
            family_share: {
              window: '5h',
              pool_used_delta_pct: 45.0,
              my_est_pct: 28.4,
              others_est_pct: 16.6,
              budget_pct: 33.3,
              level: 'warn',
              precision: 'estimated'
            }
          }
        ],
        family_summary: [
          {
            window: '5h',
            pool_used_delta_pct: 45.0,
            my_est_pct: 28.4,
            others_est_pct: 16.6,
            budget_pct: 33.3,
            level: 'warn',
            precision: 'estimated'
          }
        ]
      },
      ...(overrides.popover || {})
    },
    ...overrides
  };
}

// --- Tests ---

test('syntax checks pass for langpack-host.mjs and overlay.js', () => {
  execFileSync(process.execPath, ['--check', langpackHostPath], { stdio: 'pipe' });
  execFileSync(process.execPath, ['--check', overlayPath], { stdio: 'pipe' });
});

test('langpack-host.mjs --check-settings succeeds for legacy and new usage settings', () => {
  const tmpDir = fs.mkdtempSync(path.join(__dirname, '.tmp-s4-'));
  try {
    const mockLangpackDir = path.join(tmpDir, 'mock-langpack');
    fs.mkdirSync(path.join(mockLangpackDir, 'src'), { recursive: true });
    fs.writeFileSync(path.join(mockLangpackDir, 'src', 'paths.mjs'), 'export function createPayloadBuilder() { return {}; }\n', 'utf8');
    const relLangpackDir = path.relative(root, mockLangpackDir);
    const baseSettings = {
      paths: {
        state: 'data/state',
        logs: 'logs'
      },
      langpack: {
        directory: relLangpackDir,
        http_timeout_ms: 2000,
        command_timeout_ms: 2000,
        connect_timeout_ms: 2000,
        poll_interval_ms: 2000,
        stop_timeout_ms: 2000,
        failure_limit: 3
      }
    };

    const legacyFile = path.join(tmpDir, 'legacy.json');
    fs.writeFileSync(legacyFile, JSON.stringify({ settings: baseSettings }), 'utf8');
    const legacyOut = execFileSync(process.execPath, [langpackHostPath, '--settings', legacyFile, '--check-settings'], { encoding: 'utf8' });
    assert.deepEqual(JSON.parse(legacyOut.trim()), { valid: true });

    const newFile = path.join(tmpDir, 'with-usage.json');
    fs.writeFileSync(newFile, JSON.stringify({
      settings: {
        ...baseSettings,
        usage: {
          enabled: true,
          overlay_enabled: true,
          overlay_slots: ['ctx_pct', 'cache_pct', 'tps', 'ttft', 'account', 'family_share'],
          overlay_speed_mode: 'decode',
          refresh_interval_ms: 5000,
          compact_warn_pct: 75,
          ttl_warn_sec: 300,
          usd_cny_rate: 7.2,
          quota_auto_cli: false,
          active_account_id: 'fam-1',
          conversations_dir: '',
          brain_dir: '',
          data_dir: 'proxy/runtime/state/usage',
          accounts: [],
          pricing_overrides: []
        }
      }
    }), 'utf8');
    const newOut = execFileSync(process.execPath, [langpackHostPath, '--settings', newFile, '--check-settings'], { encoding: 'utf8' });
    assert.deepEqual(JSON.parse(newOut.trim()), { valid: true });
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('overlay.js static audit enforces zero network, zero innerHTML, and langpack isolation', () => {
  assert.doesNotMatch(overlaySource, /__AGI18N_RUNTIME__/);
  assert.doesNotMatch(overlaySource, /__AGI18N_BOOT__/);
  assert.doesNotMatch(overlaySource, /\bfetch\s*\(/);
  assert.doesNotMatch(overlaySource, /\bWebSocket\b/);
  assert.doesNotMatch(overlaySource, /\bXMLHttpRequest\b/);
  assert.doesNotMatch(overlaySource, /https?:\/\//i);
  assert.doesNotMatch(overlaySource, /\.innerHTML\b/);

  const agi18nTokens = overlaySource.match(/agi18n-[a-z-]+/gi) || [];
  for (const tok of agi18nTokens) {
    assert.ok(tok === 'agi18n-ignore' || tok === 'agi18n-orig-aria-label', `Unexpected langpack token: ${tok}`);
  }
});

test('overlay mounts isolated Shadow DOM host before touching langpack globals and is idempotent', () => {
  const env = createMockEnvironment();
  assert.equal(env.runOverlay(), true);
  assert.equal(env.getLangpackAccesses(), 0);

  assert.equal(env.appendSnapshots.length, 1);
  assert.equal(env.appendSnapshots[0].ignoreAttrAtAppend, 'true');
  assert.equal(env.appendSnapshots[0].roleAtAppend, null);
  assert.equal(env.appendSnapshots[0].ariaHaspopupAtAppend, null);

  const host = env.doc.getElementById('ag-control-usage-host');
  assert.ok(host);
  assert.equal(host.getAttribute('data-agi18n-ignore'), 'true');
  assert.equal(host.getAttribute('role'), null);
  assert.equal(host.getAttribute('aria-haspopup'), null);
  assert.ok(host.shadowRoot);
  assert.equal(env.win.__AG_USAGE_OVERLAY__.buildId, 'ag-usage-overlay-v1');
  assert.equal(env.win.__AG_USAGE_OVERLAY__.isMounted(), true);

  // Repeated evaluation stays idempotent
  assert.equal(env.runOverlay(), true);
  assert.equal(env.doc.querySelectorAll('#ag-control-usage-host').length, 1);
  assert.equal(env.getLangpackAccesses(), 0);

  env.win.__AG_USAGE_OVERLAY__.teardown();
});

test('frame eligibility guard skips Launchpad, devtools/about/data/plugin URLs, and bare subframes', () => {
  for (const opts of [
    { title: 'Antigravity Launchpad' },
    { href: 'devtools://devtools/bundled/inspector.html' },
    { href: 'about:blank' },
    { href: 'data:text/html,<h1>x</h1>' },
    { href: 'plugin://swarm--panel/index.html' },
    { subframe: true }
  ]) {
    const env = createMockEnvironment(opts);
    assert.equal(env.runOverlay(), false);
    assert.equal(env.doc.getElementById('ag-control-usage-host'), null);
    assert.equal(env.win.__AG_USAGE_OVERLAY__, undefined);
  }

  // Subframe WITH Agent UI selector mounts cleanly
  const agentSubframe = createMockEnvironment({ subframe: true });
  const composer = agentSubframe.doc.createElement('div');
  composer.id = 'antigravity.agentSidePanelInputBox';
  composer._rect = { left: 100, top: 400, right: 800, bottom: 520, width: 700, height: 120 };
  agentSubframe.doc.body.appendChild(composer);
  assert.equal(agentSubframe.runOverlay(), true);
  assert.ok(agentSubframe.doc.getElementById('ag-control-usage-host'));
  agentSubframe.win.__AG_USAGE_OVERLAY__.teardown();
});

test('capsule renders e2e vs decode TPS, warns on ctx/ttl, and uses "--" for null metrics', () => {
  const env = createMockEnvironment();
  env.runOverlay();
  const host = env.doc.getElementById('ag-control-usage-host');
  const sr = host.shadowRoot;

  env.win.__AG_USAGE_OVERLAY__.update(sampleSnapshot({ speed_mode: 'e2e' }));
  assert.equal(sr.querySelector('[data-slot="tps"]').textContent.includes('42'), true);
  assert.equal(sr.querySelector('[data-slot="tps"]').textContent.includes('89'), false);
  assert.equal(sr.querySelector('[data-slot="ctx_pct"]').classList.contains('ag-pill-warn'), true);
  assert.ok(sr.querySelector('[data-slot="cache_pct"] .ag-dot-warn'));
  assert.equal(sr.querySelector('[data-slot="cache_pct"]').textContent.includes('87.5%'), true);
  assert.equal(sr.querySelector('[data-slot="ttft"]').textContent.includes('640ms'), true);
  assert.equal(sr.querySelector('[data-slot="family_share"]').textContent.includes('28.4%/33.3%'), true);

  // Switch to decode mode + subset slots
  env.win.__AG_USAGE_OVERLAY__.update(sampleSnapshot({
    speed_mode: 'decode',
    overlay_slots: ['tps', 'account']
  }));
  const pills = sr.querySelectorAll('.ag-pill');
  assert.equal(pills.length, 2);
  assert.equal(pills[0].getAttribute('data-slot'), 'tps');
  assert.equal(pills[0].textContent.includes('89'), true);
  assert.equal(pills[0].textContent.includes('42'), false);
  assert.equal(pills[1].getAttribute('data-slot'), 'account');

  // Null values render "--", never "0"
  env.win.__AG_USAGE_OVERLAY__.update({
    enabled: true,
    overlay_slots: ['ctx_pct', 'cache_pct', 'tps', 'ttft', 'account', 'family_share'],
    speed_mode: 'e2e',
    capsule: {
      ctx_pct: null,
      cache_hit_rate: null,
      ttl_remaining_sec: null,
      tps_e2e: null,
      tps_decode: null,
      ttft_ms: null,
      account_label: '',
      family_my_pct: null,
      family_budget_pct: null,
      family_level: null
    }
  });
  for (const slot of ['ctx_pct', 'cache_pct', 'tps', 'ttft', 'family_share']) {
    const txt = sr.querySelector(`[data-slot="${slot}"]`).textContent;
    assert.ok(txt.includes('--'), `Expected "--" in slot ${slot}, got: ${txt}`);
    assert.ok(!txt.includes('0%'), `Unexpected "0%" in slot ${slot}: ${txt}`);
    assert.ok(!txt.includes('0ms'), `Unexpected "0ms" in slot ${slot}: ${txt}`);
  }
  assert.ok(sr.querySelector('[data-slot="account"]').textContent.includes('未归属'));

  env.win.__AG_USAGE_OVERLAY__.teardown();
});

test('4-tab popover toggles, renders all sections cleanly, sanitizes text, and closes on Escape', () => {
  const env = createMockEnvironment();
  env.runOverlay();
  env.win.__AG_USAGE_OVERLAY__.update(sampleSnapshot());

  const sr = env.doc.getElementById('ag-control-usage-host').shadowRoot;
  const toggle = sr.querySelector('[data-role="capsule-toggle"]');
  const popover = sr.querySelector('[data-role="popover"]');
  const body = sr.querySelector('[data-role="popover-body"]');

  assert.equal(popover.hidden, true);
  toggle.click();
  assert.equal(popover.hidden, false);

  // Tab 1: Context
  assert.equal(sr.querySelectorAll('.ag-tab').length, 4);
  assert.equal(sr.querySelectorAll('.ag-stack-seg').length, 11);
  assert.ok(body.textContent.includes('未暴露基线'));
  assert.ok(body.textContent.includes('/compact'));
  assert.equal(sr.querySelectorAll('.ag-row').length, 5); // Top Hogs capped at 5

  // Tab 2: Speed & Cache
  sr.querySelector('[data-tab="speed"]').click();
  assert.ok(body.textContent.includes('E2E TPS'));
  assert.ok(body.textContent.includes('Decode TPS'));
  assert.ok(body.textContent.includes('TTL 过期'));
  assert.ok(body.textContent.includes('54.0K'));
  assert.ok(sr.querySelector('[data-role="survival-curve"]'));

  // Tab 3: Session (capped at 8 rows + secrets/email stripped + <= 64 chars)
  sr.querySelector('[data-tab="session"]').click();
  const turnRows = sr.querySelectorAll('[data-role="recent-turns"] .ag-row');
  assert.equal(turnRows.length, 8);
  const titleText = sr.querySelector('.ag-hero-main').textContent;
  assert.ok(!titleText.includes('sk-secret1234567890'));
  assert.ok(!titleText.includes('user@example.com'));
  assert.ok(titleText.length <= 64);

  // Tab 4: Account & Family
  sr.querySelector('[data-tab="account"]').click();
  assert.ok(body.textContent.includes('Ultra 家庭'));
  assert.ok(body.textContent.includes('33.3%'));
  assert.ok(sr.querySelector('[data-role="family-share-bar"]'));

  // Escape closes popover
  env.win.dispatchEvent({ type: 'keydown', key: 'Escape' });
  assert.equal(popover.hidden, true);

  env.win.__AG_USAGE_OVERLAY__.teardown();
});

test('smart docking to Composer, automatic fallback on missing anchor, drag persistence, and re-dock', () => {
  const env = createMockEnvironment({ width: 1280, height: 720 });
  const dialog = env.doc.createElement('div');
  dialog.setAttribute('role', 'dialog');
  const excludedComposer = env.doc.createElement('div');
  excludedComposer.id = 'antigravity.agentSidePanelInputBox';
  excludedComposer._rect = { left: 10, top: 10, right: 500, bottom: 100, width: 490, height: 90 };
  dialog.appendChild(excludedComposer);
  env.doc.body.appendChild(dialog);

  const realComposer = env.doc.createElement('div');
  realComposer.id = 'antigravity.agentSidePanelInputBox';
  realComposer._rect = { left: 200, top: 500, right: 900, bottom: 680, width: 700, height: 180 };
  env.doc.body.appendChild(realComposer);

  env.runOverlay();
  const host = env.doc.getElementById('ag-control-usage-host');
  assert.equal(host.getAttribute('data-dock-mode'), 'docked');
  assert.equal(host.style.right, '380px');
  assert.equal(host.style.bottom, '228px');

  // Removing real composer triggers fallback to bottom-right (dialog composer must be ignored)
  env.doc.body.removeChild(realComposer);
  env.mutationObservers[0].trigger([{ type: 'childList', target: env.doc.body }]);
  env.flushRaf();
  assert.equal(host.getAttribute('data-dock-mode'), 'fallback');
  assert.equal(host.style.right, '16px');
  assert.equal(host.style.bottom, '16px');

  // Dragging persists custom position in localStorage
  const handle = host.shadowRoot.querySelector('[data-role="drag-handle"]');
  handle.dispatchEvent({ type: 'pointerdown', button: 0, clientX: 1200, clientY: 700 });
  env.win.dispatchEvent({ type: 'pointermove', clientX: 1100, clientY: 620 });
  env.win.dispatchEvent({ type: 'pointerup' });
  assert.equal(host.getAttribute('data-dock-mode'), 'dragged');
  const saved = JSON.parse(env.localStorage.getItem('ag_usage_overlay_pos'));
  assert.equal(saved.right, 116);
  assert.equal(saved.bottom, 96);

  // Re-attach composer and mount fresh env with persisted position -> stays dragged until reset
  const env2 = createMockEnvironment({
    width: 1280,
    height: 720,
    storage: { ag_usage_overlay_pos: JSON.stringify(saved) }
  });
  const c2 = env2.doc.createElement('div');
  c2.id = 'antigravity.agentSidePanelInputBox';
  c2._rect = { left: 200, top: 500, right: 900, bottom: 680, width: 700, height: 180 };
  env2.doc.body.appendChild(c2);
  env2.runOverlay();
  const host2 = env2.doc.getElementById('ag-control-usage-host');
  assert.equal(host2.getAttribute('data-dock-mode'), 'dragged');
  assert.equal(host2.style.right, '116px');

  // Double-click drag handle clears saved pos and re-docks
  host2.shadowRoot.querySelector('[data-role="drag-handle"]').dispatchEvent({ type: 'dblclick' });
  assert.equal(env2.localStorage.getItem('ag_usage_overlay_pos'), null);
  assert.equal(host2.getAttribute('data-dock-mode'), 'docked');
  assert.equal(host2.style.right, '380px');

  env.win.__AG_USAGE_OVERLAY__.teardown();
  env2.win.__AG_USAGE_OVERLAY__.teardown();
});

test('theme sync and complete cleanup on update({ enabled: false }) and teardown()', () => {
  const env = createMockEnvironment();
  env.doc.body.setAttribute('data-agy-theme', 'light');
  env.runOverlay();
  const host = env.doc.getElementById('ag-control-usage-host');
  assert.equal(host.getAttribute('data-ag-theme'), 'light');

  env.doc.body.setAttribute('data-agy-theme', 'dark');
  env.mutationObservers[0].trigger([{ type: 'attributes', attributeName: 'data-agy-theme', target: env.doc.body }]);
  assert.equal(host.getAttribute('data-ag-theme'), 'dark');

  env.win.__AG_USAGE_OVERLAY__.update(sampleSnapshot());
  assert.ok(env.activeIntervals.size >= 1);

  env.win.__AG_USAGE_OVERLAY__.update({ enabled: false });
  assert.equal(env.doc.getElementById('ag-control-usage-host'), null);
  assert.equal(env.win.__AG_USAGE_OVERLAY__, undefined);
  assert.equal(env.activeIntervals.size, 0);
  assert.equal(env.pendingRafs.size, 0);
  assert.ok(env.mutationObservers.every(o => o.disconnected));
  assert.ok(env.resizeObservers.every(o => o.disconnected));
  assert.equal(env.win.listenerCount(), 0);
  assert.equal(env.doc.listenerCount(), 0);
  assert.equal(env.getLangpackAccesses(), 0);
});

test('low cache hit rates (0 < rate <= 1) render in percentage units without 100x scaling', () => {
  const env = createMockEnvironment();
  env.runOverlay();
  const sr = env.doc.getElementById('ag-control-usage-host').shadowRoot;

  env.win.__AG_USAGE_OVERLAY__.update(sampleSnapshot({
    capsule: { cache_hit_rate: 0.5 },
    popover: {
      speed: {
        cache_diagnostics: {
          survival_curve: [
            { bin: '0-1m', hit_rate: 0.5, samples: 10 },
            { bin: '1-5m', hit_rate: 1.0, samples: 10 }
          ]
        }
      }
    }
  }));
  const cacheTextHalf = sr.querySelector('[data-slot="cache_pct"]').textContent;
  assert.ok(cacheTextHalf.includes('0.5%'), `Expected "0.5%", got: ${cacheTextHalf}`);
  assert.ok(!cacheTextHalf.includes('50%'), `Unexpected 100x scaling in: ${cacheTextHalf}`);

  // Open Speed tab and verify survival curve bars use direct 0..100 percentages
  sr.querySelector('[data-role="capsule-toggle"]').click();
  sr.querySelector('[data-tab="speed"]').click();
  const bars = sr.querySelectorAll('.ag-curve-bar');
  assert.equal(bars.length, 2);
  assert.equal(bars[0].style.height, '4%');
  assert.ok(bars[0].getAttribute('title').includes('1%'));
  assert.ok(!bars[0].getAttribute('title').includes('50%'));
  assert.equal(bars[1].style.height, '4%');
  assert.ok(bars[1].getAttribute('title').includes('1%'));
  assert.ok(!bars[1].getAttribute('title').includes('100%'));

  env.win.__AG_USAGE_OVERLAY__.update(sampleSnapshot({
    capsule: { cache_hit_rate: 1.0 }
  }));
  const cacheTextOne = sr.querySelector('[data-slot="cache_pct"]').textContent;
  assert.ok(cacheTextOne.includes('1%'), `Expected "1%", got: ${cacheTextOne}`);
  assert.ok(!cacheTextOne.includes('100%'), `Unexpected 100x scaling in: ${cacheTextOne}`);

  env.win.__AG_USAGE_OVERLAY__.teardown();
});

test('sanitizer redacts ya29, GitHub tokens, JWT, Basic auth, AWS key, and URL userinfo', () => {
  const env = createMockEnvironment();
  env.runOverlay();
  const sr = env.doc.getElementById('ag-control-usage-host').shadowRoot;
  const body = sr.querySelector('[data-role="popover-body"]');

  const secrets = [
    ['ya29.a0AfH6SMBx-123456', 'a0AfH6SMBx'],
    ['ghp_abc123XYZ789', 'abc123XYZ789'],
    ['gho_def456UVW123', 'def456UVW123'],
    ['github_pat_11ABCDEFG_012345', '11ABCDEFG_012345'],
    ['eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U', 'eyJhbGciOiJIUzI1NiJ9'],
    ['Basic dXNlcjpwYXNzMTIz', 'dXNlcjpwYXNzMTIz'],
    ['AKIAIOSFODNN7EXAMPLE', 'AKIAIOSFODNN7EXAMPLE'],
    ['ftp://alice:s3cr3t@example.com/file', 's3cr3t']
  ];

  env.win.__AG_USAGE_OVERLAY__.update(sampleSnapshot({
    popover: {
      session: {
        session_id: 'sess-redact',
        title: 'Secret check',
        turns_count: secrets.length,
        recent_turns: secrets.map(([sample], idx) => ({
          turn_number: idx + 1,
          prompt_title: sample,
          total_tokens: 100,
          delta_context: 50,
          tps_e2e: 10,
          tps_decode: 20,
          ttft_ms: 100
        }))
      }
    }
  }));

  sr.querySelector('[data-role="capsule-toggle"]').click();
  sr.querySelector('[data-tab="session"]').click();
  const text = body.textContent;
  for (const [, leak] of secrets) {
    assert.ok(!text.includes(leak), `Secret leaked in session tab: ${leak}`);
  }
  assert.ok(text.includes('[redacted]'));

  env.win.__AG_USAGE_OVERLAY__.teardown();
});

test('DOMContentLoaded re-checks frame eligibility so document_start injection skips Launchpad', () => {
  const env = createMockEnvironment({ noBody: true, title: '' });
  assert.equal(env.runOverlay(), true);
  assert.equal(env.doc.getElementById('ag-control-usage-host'), null);

  // Simulate <title>Launchpad</title> and <body> appearing before DOMContentLoaded
  env.doc.title = 'Antigravity Launchpad';
  env.doc.body = env.doc.createElement('body');
  env.doc.documentElement.appendChild(env.doc.body);
  env.doc.dispatchEvent({ type: 'DOMContentLoaded' });

  assert.equal(env.doc.getElementById('ag-control-usage-host'), null);
  env.win.__AG_USAGE_OVERLAY__.update(sampleSnapshot());
  assert.equal(env.doc.getElementById('ag-control-usage-host'), null);
  env.win.__AG_USAGE_OVERLAY__.teardown();

  // Eligible page injected at document_start still mounts on DOMContentLoaded
  const eligibleEnv = createMockEnvironment({ noBody: true, title: '' });
  assert.equal(eligibleEnv.runOverlay(), true);
  eligibleEnv.doc.title = 'Antigravity';
  eligibleEnv.doc.body = eligibleEnv.doc.createElement('body');
  eligibleEnv.doc.documentElement.appendChild(eligibleEnv.doc.body);
  eligibleEnv.doc.dispatchEvent({ type: 'DOMContentLoaded' });

  assert.ok(eligibleEnv.doc.getElementById('ag-control-usage-host'));
  eligibleEnv.win.__AG_USAGE_OVERLAY__.teardown();
});

test('TTL countdown uses snapshot.updated_at_ms when valid and falls back on future timestamps', () => {
  const env = createMockEnvironment();
  env.runOverlay();
  const sr = env.doc.getElementById('ag-control-usage-host').shadowRoot;

  const snapPast = sampleSnapshot({
    updated_at_ms: Date.now() - 30_000,
    capsule: { ttl_remaining_sec: 120 }
  });
  env.win.__AG_USAGE_OVERLAY__.update(snapPast);
  const pastTitle = sr.querySelector('[data-slot="cache_pct"]').getAttribute('title');
  assert.match(pastTitle, /TTL 1:(29|30)/);

  const snapFuture = sampleSnapshot({
    updated_at_ms: Date.now() + 60_000,
    capsule: { ttl_remaining_sec: 120 }
  });
  env.win.__AG_USAGE_OVERLAY__.update(snapFuture);
  const futureTitle = sr.querySelector('[data-slot="cache_pct"]').getAttribute('title');
  assert.match(futureTitle, /TTL (2:00|1:59)/);

  env.win.__AG_USAGE_OVERLAY__.teardown();
});

test('langpack-host.mjs only caches overlayLastPushJson after successful CDP push', () => {
  const hostSource = fs.readFileSync(langpackHostPath, 'utf8');
  assert.match(
    hostSource,
    /const pushed = await call\('Runtime\.evaluate',[\s\S]*?if \(pushed && !pushed\.result\?\.exceptionDetails\)\s*\{\s*session\.overlayLastPushJson = payloadJson;/
  );
});

test('visual craft floor: clamps docked width to Composer rect, uses >=12px CSS floor, and avoids Unicode pseudo-icons', () => {
  assert.doesNotMatch(overlaySource, /#6366f1/i);
  assert.doesNotMatch(overlaySource, /[⋮↺]/u);
  const fontSizes = [...overlaySource.matchAll(/font-size:\s*([0-9.]+)px/g)].map(m => Number(m[1]));
  assert.ok(fontSizes.length >= 10);
  for (const px of fontSizes) {
    assert.ok(px >= 12, `Expected font-size >= 12px, found ${px}px`);
  }

  const env = createMockEnvironment({ width: 1280, height: 760 });
  const narrowComposer = env.doc.createElement('div');
  narrowComposer.id = 'antigravity.agentSidePanelInputBox';
  narrowComposer._rect = { left: 816, top: 640, right: 1264, bottom: 744, width: 448, height: 104 };
  env.doc.body.appendChild(narrowComposer);

  env.runOverlay();
  const host = env.doc.getElementById('ag-control-usage-host');
  const sr = host.shadowRoot;
  const capsule = sr.querySelector('[data-role="capsule"]');
  const popover = sr.querySelector('[data-role="popover"]');
  assert.equal(host.getAttribute('data-dock-mode'), 'docked');
  assert.equal(capsule.style.width, '448px');
  assert.equal(capsule.style.maxWidth, '448px');
  assert.equal(popover.style.width, '448px');

  // Fallback clears inline width clamps
  env.doc.body.removeChild(narrowComposer);
  env.mutationObservers[0].trigger([{ type: 'childList', target: env.doc.body }]);
  env.flushRaf();
  assert.equal(host.getAttribute('data-dock-mode'), 'fallback');
  assert.equal(capsule.style.width, '');
  assert.equal(capsule.style.maxWidth, '');
  assert.equal(popover.style.width, '');

  env.win.__AG_USAGE_OVERLAY__.teardown();
});

test('langpack-host.mjs includes isolated non-blocking auto quota probe scheduler with backoff and guards', () => {
  const hostSource = fs.readFileSync(langpackHostPath, 'utf8');
  assert.match(hostSource, /RunAutoUsageQuotaProbe/);
  assert.match(hostSource, /windowsHide:\s*true/);
  assert.match(hostSource, /AUTO_PROBE_TIMEOUT_MS\s*=\s*35_000/);
  assert.match(hostSource, /AUTO_PROBE_MAX_BACKOFF_MIN\s*=\s*30/);
  assert.match(hostSource, /autoProbeInFlight/);
  assert.match(hostSource, /lstatSync\(candidate\)/);
  assert.match(hostSource, /isSymbolicLink\(\)/);
  assert.match(hostSource, /triggerOverlaySnapshotRefreshIfNeeded\(true\)/);
  assert.match(hostSource, /overlayRefreshPending/);
  assert.match(hostSource, /computeAutoProbeBackoffMin/);
  assert.match(hostSource, /try\s*\{\s*triggerAutoQuotaProbeIfNeeded\(\);\s*\}\s*catch/);

  const tmpDir = fs.mkdtempSync(path.join(__dirname, '.tmp-s4-v16-'));
  try {
    const mockLangpackDir = path.join(tmpDir, 'mock-langpack');
    fs.mkdirSync(path.join(mockLangpackDir, 'src'), { recursive: true });
    fs.writeFileSync(path.join(mockLangpackDir, 'src', 'paths.mjs'), 'export function createPayloadBuilder() { return {}; }\n', 'utf8');
    const relLangpackDir = path.relative(root, mockLangpackDir);
    const cfgFile = path.join(tmpDir, 'v16.json');
    fs.writeFileSync(cfgFile, JSON.stringify({
      settings: {
        paths: { state: 'data/state', logs: 'logs' },
        langpack: {
          directory: relLangpackDir,
          http_timeout_ms: 2000,
          command_timeout_ms: 2000,
          connect_timeout_ms: 2000,
          poll_interval_ms: 2000,
          stop_timeout_ms: 2000,
          failure_limit: 3,
        },
        usage: {
          enabled: true,
          overlay_enabled: true,
          quota_auto_cli: true,
          quota_probe_interval_min: 5,
        },
      },
    }), 'utf8');
    const out = execFileSync(process.execPath, [langpackHostPath, '--settings', cfgFile, '--check-settings'], { encoding: 'utf8' });
    assert.deepEqual(JSON.parse(out.trim()), { valid: true });
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});
