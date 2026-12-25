// Self-contained Antigravity Usage Overlay (Shadow DOM capsule + 4-tab popover).
// Physically isolated from langpack: uses ONLY window.__AG_USAGE_OVERLAY__ and #ag-control-usage-host.
// Zero external dependencies, zero network requests, zero innerHTML with dynamic data.
(() => {
  'use strict';

  const BUILD_ID = 'ag-usage-overlay-v1';
  const HOST_ID = 'ag-control-usage-host';
  const POS_STORAGE_KEY = 'ag_usage_overlay_pos';
  const GLOBAL_KEY = '__AG_USAGE_OVERLAY__';
  const DEFAULT_SLOTS = ['ctx_pct', 'cache_pct', 'tps', 'ttft', 'account', 'family_share'];
  const ALLOWED_SLOTS = new Set(DEFAULT_SLOTS);
  const DEFAULT_VIEWPORT_W = 1280;
  const DEFAULT_VIEWPORT_H = 720;
  const FALLBACK_RIGHT = 16;
  const FALLBACK_BOTTOM = 16;
  const EDGE_MARGIN = 8;
  const Z_INDEX_RESTING = '35';
  const Z_INDEX_ACTIVE = '45';

  const CATEGORY_META = [
    ['files', '文件', '#0d9488'],
    ['thinking', '思考链', '#2dd4bf'],
    ['assistant', '助手回复', '#38bdf8'],
    ['terminal', '终端', '#eab308'],
    ['unexposedBaseline', '未暴露基线', '#64748b'],
    ['mcpTools', 'MCP 工具', '#60a5fa'],
    ['userMessages', '用户消息', '#34d399'],
    ['skills', '技能', '#7aa2c4'],
    ['summary', '摘要', '#94a3b8'],
    ['web', '网页', '#f59e0b'],
    ['systemPrompt', '系统提示', '#475569']
  ];

  const TAB_META = [
    ['context', '上下文'],
    ['speed', '速度与缓存'],
    ['session', '当前会话'],
    ['account', '账号与份额']
  ];

  const EXCLUDED_ANCESTOR_SEL = '[role="dialog"], .monaco-editor, .xterm';
  const AGENT_UI_SEL =
    '[id="antigravity.agentSidePanelInputBox"], [data-testid="permissions-selector-trigger"], body[data-agy-theme], body[data-newux-theme]';
  const FALLBACK_ANCHOR_SEL =
    '[data-testid="permissions-selector-trigger"], [data-agi18n-orig-aria-label^="Select model,"], [aria-label^="Select model,"]';

  function isFrameEligible() {
    const title = String(document.title || '');
    if (title.includes('Launchpad')) return false;
    const href = String((typeof location !== 'undefined' && location && location.href) || '');
    if (/^(?:devtools:|about:|data:|plugin:\/\/swarm--)/i.test(href)) return false;
    let isSubframe = false;
    try {
      isSubframe = Boolean(window.top && window.top !== window);
    } catch {
      isSubframe = true;
    }
    if (isSubframe) {
      try {
        if (!document.querySelector(AGENT_UI_SEL)) return false;
      } catch {
        return false;
      }
    }
    return true;
  }

  if (!isFrameEligible()) return false;

  const existing = window[GLOBAL_KEY];
  if (existing && existing.buildId === BUILD_ID) {
    if (typeof existing.isMounted === 'function' && existing.isMounted()) return true;
    if (typeof existing.teardown === 'function') {
      try { existing.teardown(); } catch { /* ignore stale teardown errors */ }
    }
  } else if (existing && typeof existing.teardown === 'function') {
    try { existing.teardown(); } catch { /* ignore stale teardown errors */ }
  }

  // --- Pure formatting & sanitization helpers ---

  function isFiniteNum(value) {
    return typeof value === 'number' && Number.isFinite(value);
  }

  function clamp(num, min, max) {
    if (!Number.isFinite(num)) return min;
    if (max < min) return min;
    return Math.min(max, Math.max(min, num));
  }

  function sanitizeText(value, maxLen = 64) {
    if (value === null || value === undefined) return '';
    let text = String(value)
      .replace(/[\x00-\x1f\x7f]+/g, ' ')
      .replace(/Bearer\s+\S+/gi, '[redacted]')
      .replace(/Basic\s+[A-Za-z0-9+/=]{8,}/gi, '[redacted]')
      .replace(/:\/\/[^/\s:@]+:[^/\s@]+@/g, '://[redacted]@')
      .replace(/\b(?:sk|pk|rk)-[A-Za-z0-9_-]{6,}\b/g, '[redacted]')
      .replace(/ya29\.[A-Za-z0-9._-]{6,}/g, '[redacted]')
      .replace(/\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{6,}\b/g, '[redacted]')
      .replace(/github_pat_[A-Za-z0-9_]{10,}/g, '[redacted]')
      .replace(/\bAKIA[0-9A-Z]{12,}\b/g, '[redacted]')
      .replace(/\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{6,}\b/g, '[redacted]')
      .replace(/\bAIza[0-9A-Za-z_-]{6,}\b/g, '[redacted]')
      .replace(/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g, '[email]')
      .replace(/\b[A-Za-z]:\\(?:[^\\/:*?"<>|\r\n]+\\){2,}[^\\/:*?"<>|\r\n]*/g, '[path]')
      .replace(/\/(?:Users|home|root|var|etc|tmp)\/[^\s'"]{6,}/g, '[path]')
      .replace(/\s+/g, ' ')
      .trim();
    if (text.length > maxLen) {
      text = text.slice(0, Math.max(1, maxLen - 1)) + '…';
    }
    return text;
  }

  function formatTokens(value) {
    if (!isFiniteNum(value)) return '--';
    const abs = Math.abs(value);
    if (abs >= 1_000_000) return `${(value / 1_000_000).toFixed(abs >= 10_000_000 ? 1 : 2)}M`;
    if (abs >= 1_000) return `${(value / 1_000).toFixed(abs >= 100_000 ? 0 : 1)}K`;
    return `${Math.round(value)}`;
  }

  function formatPct(value, digits = 1) {
    if (!isFiniteNum(value)) return '--';
    const fixed = Number(value.toFixed(digits));
    return `${fixed}%`;
  }

  function formatHitRatePct(rate) {
    if (!isFiniteNum(rate)) return '--';
    return formatPct(clamp(rate, 0, 100), 1);
  }

  function normalizeHitRatePct(rate) {
    if (!isFiniteNum(rate)) return null;
    return clamp(rate, 0, 100);
  }

  function formatTps(value) {
    if (!isFiniteNum(value)) return '--';
    return value < 10 ? value.toFixed(1) : `${Math.round(value)}`;
  }

  function formatMs(value) {
    if (!isFiniteNum(value)) return '--';
    if (value >= 1000) return `${(value / 1000).toFixed(2)}s`;
    return `${Math.round(value)}ms`;
  }

  function formatTtl(sec) {
    if (!isFiniteNum(sec)) return '--';
    const s = Math.max(0, Math.round(sec));
    const m = Math.floor(s / 60);
    const rem = s % 60;
    if (m >= 60) {
      const h = Math.floor(m / 60);
      return `${h}h${String(m % 60).padStart(2, '0')}m`;
    }
    return `${m}:${String(rem).padStart(2, '0')}`;
  }

  function formatDelta(value) {
    if (!isFiniteNum(value)) return '--';
    const sign = value > 0 ? '+' : '';
    return `${sign}${formatTokens(value)}`;
  }

  function formatUsd(value) {
    if (!isFiniteNum(value)) return '--';
    return `$${value.toFixed(value >= 10 ? 2 : 3)}`;
  }

  function formatResetShort(iso) {
    if (typeof iso !== 'string' || !iso.trim()) return '';
    const ms = Date.parse(iso.trim());
    if (!Number.isFinite(ms)) return '';
    const d = new Date(ms);
    if (!Number.isFinite(d.getTime())) return '';
    const hh = String(d.getHours()).padStart(2, '0');
    const mm = String(d.getMinutes()).padStart(2, '0');
    const diffMs = ms - Date.now();
    if (diffMs >= -60_000 && diffMs < 86_400_000) {
      return `${hh}:${mm}`;
    }
    const mon = String(d.getMonth() + 1).padStart(2, '0');
    const day = String(d.getDate()).padStart(2, '0');
    return `${mon}-${day} ${hh}:${mm}`;
  }

  function resolveSlots(slots) {
    if (!Array.isArray(slots) || slots.length === 0) return DEFAULT_SLOTS.slice();
    const out = [];
    const seen = new Set();
    for (const s of slots) {
      if (typeof s === 'string' && ALLOWED_SLOTS.has(s) && !seen.has(s)) {
        seen.add(s);
        out.push(s);
      }
    }
    return out.length > 0 ? out : DEFAULT_SLOTS.slice();
  }

  function loadCustomPos() {
    try {
      if (typeof localStorage === 'undefined' || !localStorage) return null;
      const raw = localStorage.getItem(POS_STORAGE_KEY);
      if (!raw) return null;
      const parsed = JSON.parse(raw);
      if (parsed && isFiniteNum(parsed.right) && isFiniteNum(parsed.bottom)) {
        return { right: Math.round(parsed.right), bottom: Math.round(parsed.bottom) };
      }
    } catch { /* ignore storage errors */ }
    return null;
  }

  function saveCustomPos(pos) {
    try {
      if (typeof localStorage === 'undefined' || !localStorage) return;
      if (pos) {
        localStorage.setItem(POS_STORAGE_KEY, JSON.stringify({ right: Math.round(pos.right), bottom: Math.round(pos.bottom) }));
      } else {
        localStorage.removeItem(POS_STORAGE_KEY);
      }
    } catch { /* ignore storage errors */ }
  }

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function clearChildren(node) {
    if (!node) return;
    while (node.firstChild) node.removeChild(node.firstChild);
  }

  function buildCss() {
    return `
:host {
  all: initial;
  position: fixed;
  z-index: 35;
  color-scheme: dark;
  font-family: "Segoe UI Variable Text", "Segoe UI", "Microsoft YaHei UI", "PingFang SC", -apple-system, BlinkMacSystemFont, sans-serif;
  font-size: 12px;
  line-height: 1.45;
  color: var(--ag-fg);
  font-variant-numeric: tabular-nums;
  user-select: none;
  pointer-events: auto;
  --ag-header: #11151c;
  --ag-dock-bg: #131820;
  --ag-bg: #161b24;
  --ag-elevated: #1e2532;
  --ag-surface: rgba(255, 255, 255, 0.038);
  --ag-surface-hover: rgba(255, 255, 255, 0.075);
  --ag-fg: #eef2f7;
  --ag-fg-secondary: #cbd5e1;
  --ag-muted: #8e9bae;
  --ag-hairline: rgba(148, 163, 184, 0.14);
  --ag-border: rgba(148, 163, 184, 0.22);
  --ag-sheen: inset 0 1px 0 rgba(255, 255, 255, 0.065);
  --ag-accent: #2dd4bf;
  --ag-accent-ink: #5eead4;
  --ag-accent-soft: rgba(45, 212, 191, 0.13);
  --ag-ok: #34d399;
  --ag-ok-ink: #6ee7b7;
  --ag-ok-soft: rgba(52, 211, 153, 0.14);
  --ag-warn: #f59e0b;
  --ag-warn-ink: #fcd34d;
  --ag-warn-soft: rgba(245, 158, 11, 0.15);
  --ag-danger: #f87171;
  --ag-danger-ink: #fca5a5;
  --ag-danger-soft: rgba(248, 113, 113, 0.16);
  --ag-shadow: 0 14px 34px -6px rgba(3, 6, 12, 0.62), 0 4px 12px -2px rgba(3, 6, 12, 0.42);
  --ag-dock-shadow: 0 2px 8px rgba(3, 6, 12, 0.34);
}
:host([data-ag-theme="light"]) {
  color-scheme: light;
  --ag-header: #f3f5f8;
  --ag-dock-bg: #f4f6f9;
  --ag-bg: #ffffff;
  --ag-elevated: #e8edf3;
  --ag-surface: rgba(15, 23, 42, 0.035);
  --ag-surface-hover: rgba(15, 23, 42, 0.07);
  --ag-fg: #0f172a;
  --ag-fg-secondary: #1e293b;
  --ag-muted: #526075;
  --ag-hairline: rgba(15, 23, 42, 0.085);
  --ag-border: rgba(15, 23, 42, 0.14);
  --ag-sheen: inset 0 1px 0 rgba(255, 255, 255, 0.92);
  --ag-accent: #0d9488;
  --ag-accent-ink: #0f766e;
  --ag-accent-soft: rgba(13, 148, 136, 0.10);
  --ag-ok: #059669;
  --ag-ok-ink: #065f46;
  --ag-ok-soft: rgba(5, 150, 105, 0.11);
  --ag-warn: #d97706;
  --ag-warn-ink: #92400e;
  --ag-warn-soft: rgba(217, 119, 6, 0.12);
  --ag-danger: #dc2626;
  --ag-danger-ink: #991b1b;
  --ag-danger-soft: rgba(220, 38, 38, 0.11);
  --ag-shadow: 0 14px 32px -6px rgba(15, 23, 42, 0.14), 0 4px 10px -2px rgba(15, 23, 42, 0.07);
  --ag-dock-shadow: 0 2px 6px rgba(15, 23, 42, 0.06);
}
* { box-sizing: border-box; }
::selection {
  background: var(--ag-accent-soft);
  color: var(--ag-fg);
}
button:focus-visible {
  outline: 2px solid var(--ag-accent);
  outline-offset: 1px;
}
.ag-root {
  position: relative;
  display: inline-flex;
  flex-direction: column;
  align-items: flex-end;
  max-width: calc(100vw - 16px);
}
.ag-capsule {
  display: inline-flex;
  align-items: center;
  gap: 1px;
  max-width: calc(100vw - 16px);
  padding: 2px 4px 2px 2px;
  border-radius: 9px;
  background: var(--ag-bg);
  border: 1px solid var(--ag-border);
  box-shadow: var(--ag-shadow), var(--ag-sheen);
}
:host([data-dock-mode="docked"]) .ag-capsule {
  border-radius: 8px;
  background: var(--ag-dock-bg);
  box-shadow: var(--ag-dock-shadow), var(--ag-sheen);
}
.ag-drag-handle {
  appearance: none;
  border: 0;
  background: transparent;
  color: var(--ag-muted);
  cursor: grab;
  padding: 5px 4px;
  border-radius: 5px;
  font-size: 12px;
  line-height: 1;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
}
.ag-drag-handle:hover { background: var(--ag-surface-hover); color: var(--ag-fg); }
.ag-drag-handle:active { cursor: grabbing; }
.ag-grip-icon {
  width: 6px;
  height: 10px;
  display: inline-block;
  background-image: radial-gradient(circle, currentColor 1px, transparent 1.15px);
  background-size: 3px 3.33px;
  background-repeat: repeat;
  opacity: 0.78;
}
.ag-pills-btn {
  appearance: none;
  border: 0;
  background: transparent;
  color: inherit;
  font: inherit;
  flex: 1;
  display: inline-flex;
  flex-wrap: wrap;
  justify-content: flex-start;
  align-items: center;
  row-gap: 2px;
  column-gap: 0;
  min-width: 0;
  padding: 1px 2px;
  cursor: pointer;
  border-radius: 6px;
}
.ag-pills-btn:hover { background: var(--ag-surface); }
.ag-pill-group {
  display: inline-flex;
  align-items: center;
  margin-left: auto;
  max-width: 100%;
}
.ag-pill {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 2px 4.5px;
  border-radius: 5px;
  background: transparent;
  border: 0;
  white-space: nowrap;
}
.ag-pill + .ag-pill::before {
  content: "";
  position: absolute;
  left: 0;
  top: 50%;
  transform: translateY(-50%);
  width: 1px;
  height: 10px;
  background: var(--ag-hairline);
}
.ag-pill-warn + .ag-pill::before,
.ag-pill-danger + .ag-pill::before,
.ag-pill + .ag-pill-warn::before,
.ag-pill + .ag-pill-danger::before {
  display: none;
}
.ag-pill-label {
  font-size: 12px;
  color: var(--ag-muted);
  font-weight: 500;
}
.ag-pill-val {
  font-size: 12px;
  font-weight: 600;
  color: var(--ag-fg);
}
.ag-pill[data-slot="account"] .ag-pill-val {
  max-width: 72px;
  overflow: hidden;
  text-overflow: ellipsis;
}
.ag-pill-warn { background: var(--ag-warn-soft); }
.ag-pill-warn .ag-pill-label,
.ag-pill-warn .ag-pill-val { color: var(--ag-warn-ink); }
.ag-pill-danger { background: var(--ag-danger-soft); }
.ag-pill-danger .ag-pill-label,
.ag-pill-danger .ag-pill-val { color: var(--ag-danger-ink); }
.ag-dot {
  width: 6px;
  height: 6px;
  border-radius: 999px;
  display: inline-block;
  flex: none;
}
.ag-dot-accent { background: var(--ag-accent); }
.ag-dot-ok { background: var(--ag-ok); }
.ag-dot-warn { background: var(--ag-warn); }
.ag-dot-over, .ag-dot-danger { background: var(--ag-danger); }
.ag-dot-muted { background: var(--ag-muted); opacity: 0.55; }
.ag-dot-hidden { display: none; }
.ag-popover {
  position: absolute;
  bottom: calc(100% + 8px);
  right: 0;
  width: 380px;
  max-width: calc(100vw - 16px);
  max-height: min(504px, calc(100vh - 84px));
  display: flex;
  flex-direction: column;
  border-radius: 10px;
  background: var(--ag-bg);
  border: 1px solid var(--ag-border);
  box-shadow: var(--ag-shadow), var(--ag-sheen);
  overflow: hidden;
}
.ag-popover.is-below {
  bottom: auto;
  top: calc(100% + 8px);
}
.ag-popover[hidden] { display: none; }
.ag-pop-header {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 9px 14px 5px;
  background: var(--ag-header);
}
.ag-pop-title {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--ag-fg);
  letter-spacing: -0.01em;
}
.ag-pop-actions { display: inline-flex; align-items: center; gap: 4px; }
.ag-icon-btn {
  appearance: none;
  border: 0;
  background: transparent;
  color: var(--ag-muted);
  font: inherit;
  font-size: 12px;
  font-weight: 500;
  padding: 4px 6px;
  border-radius: 6px;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 4px;
}
.ag-icon-btn[hidden] { display: none; }
.ag-icon-btn:hover { background: var(--ag-surface-hover); color: var(--ag-fg); }
.ag-close-icon {
  position: relative;
  width: 12px;
  height: 12px;
  display: inline-block;
}
.ag-close-icon::before,
.ag-close-icon::after {
  content: "";
  position: absolute;
  left: 1px;
  top: 5.25px;
  width: 10px;
  height: 1.5px;
  border-radius: 1px;
  background: currentColor;
}
.ag-close-icon::before { transform: rotate(45deg); }
.ag-close-icon::after { transform: rotate(-45deg); }
.ag-redock-icon {
  position: relative;
  width: 10px;
  height: 10px;
  display: inline-block;
  border-right: 1.5px solid currentColor;
  border-bottom: 1.5px solid currentColor;
  border-radius: 0 0 2px 0;
}
.ag-redock-icon::before {
  content: "";
  position: absolute;
  left: 1px;
  top: 1px;
  width: 4px;
  height: 4px;
  border-right: 1.5px solid currentColor;
  border-bottom: 1.5px solid currentColor;
}
.ag-tabs {
  flex: none;
  display: grid;
  grid-template-columns: repeat(4, 1fr);
  gap: 0;
  padding: 0 10px;
  background: var(--ag-header);
  border-bottom: 1px solid var(--ag-hairline);
}
.ag-tab {
  appearance: none;
  border: 0;
  border-bottom: 2px solid transparent;
  margin-bottom: -1px;
  background: transparent;
  color: var(--ag-muted);
  font: inherit;
  font-size: 12px;
  font-weight: 500;
  padding: 7px 4px 8px;
  border-radius: 0;
  cursor: pointer;
  white-space: nowrap;
  text-align: center;
  transition: color 120ms ease-out, border-color 120ms ease-out;
}
.ag-tab:hover { color: var(--ag-fg); }
.ag-tab[aria-selected="true"] {
  background: transparent;
  color: var(--ag-fg);
  font-weight: 600;
  border-bottom-color: var(--ag-accent);
}
.ag-body {
  padding: 11px 14px 12px;
  overflow-y: auto;
  overflow-x: hidden;
  display: flex;
  flex-direction: column;
  gap: 8px;
  scrollbar-width: thin;
  scrollbar-color: var(--ag-border) transparent;
}
.ag-body::-webkit-scrollbar { width: 6px; }
.ag-body::-webkit-scrollbar-track { background: transparent; }
.ag-body::-webkit-scrollbar-thumb { background: var(--ag-border); border-radius: 999px; }
.ag-hero {
  flex: none;
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
}
.ag-hero-main {
  font-size: 18px;
  font-weight: 700;
  line-height: 1.25;
  letter-spacing: -0.02em;
  color: var(--ag-fg);
  min-width: 0;
}
.ag-hero-main.is-title {
  font-size: 14.5px;
  font-weight: 600;
  letter-spacing: -0.01em;
  line-height: 1.35;
}
.ag-hero-denom {
  font-size: 13px;
  font-weight: 500;
  letter-spacing: 0;
  color: var(--ag-muted);
}
.ag-hero-sub { font-size: 12px; color: var(--ag-muted); flex: none; }
.ag-badge {
  flex: none;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 12px;
  line-height: 1.3;
  font-weight: 600;
  background: var(--ag-elevated);
  border: 0;
  color: var(--ag-fg-secondary);
}
.ag-badge-accent { color: var(--ag-accent-ink); background: var(--ag-accent-soft); }
.ag-badge-ok { color: var(--ag-ok-ink); background: var(--ag-ok-soft); }
.ag-badge-warn { color: var(--ag-warn-ink); background: var(--ag-warn-soft); }
.ag-badge-over, .ag-badge-danger { color: var(--ag-danger-ink); background: var(--ag-danger-soft); }
.ag-stack-bar {
  flex: none;
  display: flex;
  gap: 2px;
  height: 8px;
  width: 100%;
  border-radius: 4px;
  overflow: hidden;
  background: var(--ag-elevated);
  border: 0;
}
.ag-stack-seg {
  height: 100%;
  min-width: 3px;
  border-radius: 1.5px;
}
.ag-legend {
  flex: none;
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 3px 14px;
  padding: 1px 0 4px;
  border-bottom: 1px solid var(--ag-hairline);
}
.ag-legend-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  font-size: 12px;
  color: var(--ag-muted);
}
.ag-legend-left {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ag-swatch { width: 8px; height: 8px; border-radius: 2px; flex: none; }
.ag-legend-val { color: var(--ag-fg); font-weight: 600; flex: none; }
.ag-section-title {
  flex: none;
  font-size: 12px;
  font-weight: 600;
  color: var(--ag-muted);
  margin-top: 2px;
}
.ag-list {
  flex: none;
  display: flex;
  flex-direction: column;
  gap: 0;
}
.ag-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 2px;
  border-radius: 0;
  background: transparent;
  border: 0;
  border-bottom: 1px solid var(--ag-hairline);
}
.ag-row:last-child { border-bottom: 0; }
.ag-row:hover { background: var(--ag-surface); }
.ag-row-main { min-width: 0; display: flex; flex-direction: column; gap: 1px; }
.ag-row-title {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12.5px;
  font-weight: 500;
  color: var(--ag-fg);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ag-row-sub {
  font-size: 12px;
  color: var(--ag-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ag-row-right {
  text-align: right;
  flex: none;
  font-size: 12.5px;
  color: var(--ag-fg);
  font-weight: 600;
}
.ag-banner {
  flex: none;
  padding: 6px 10px;
  border-radius: 6px;
  background: var(--ag-elevated);
  border: 0;
  font-size: 12px;
  color: var(--ag-fg-secondary);
}
.ag-banner-warn {
  background: var(--ag-warn-soft);
  color: var(--ag-warn-ink);
  font-weight: 500;
}
.ag-readout-grid {
  flex: none;
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  border-bottom: 1px solid var(--ag-hairline);
}
.ag-readout-cell {
  padding: 4px 10px 8px 0;
  min-width: 0;
}
.ag-readout-cell:nth-child(2n) {
  padding-left: 12px;
  padding-right: 0;
  border-left: 1px solid var(--ag-hairline);
}
.ag-readout-cell:nth-child(n+3) {
  padding-top: 8px;
  padding-bottom: 8px;
  border-top: 1px solid var(--ag-hairline);
}
.ag-readout-label { font-size: 12px; color: var(--ag-muted); font-weight: 500; }
.ag-readout-val { font-size: 15px; font-weight: 700; line-height: 1.25; color: var(--ag-fg); margin-top: 2px; }
.ag-readout-sub { font-size: 12px; color: var(--ag-muted); margin-top: 1px; }
.ag-kv-list {
  flex: none;
  display: flex;
  flex-direction: column;
  border-bottom: 1px solid var(--ag-hairline);
  padding-bottom: 2px;
}
.ag-kv-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 5px 0;
  font-size: 12px;
  border-bottom: 1px solid var(--ag-hairline);
}
.ag-kv-row:last-child { border-bottom: 0; }
.ag-kv-label { color: var(--ag-fg-secondary); }
.ag-kv-right { display: inline-flex; align-items: baseline; gap: 6px; flex: none; }
.ag-kv-sub { font-size: 12px; color: var(--ag-muted); font-weight: 400; }
.ag-kv-val { font-size: 12.5px; font-weight: 600; color: var(--ag-fg); }
.ag-curve {
  flex: none;
  display: flex;
  align-items: stretch;
  gap: 3px;
  height: 64px;
  padding: 4px 0 0;
  border-radius: 0;
  background: transparent;
  border: 0;
}
.ag-curve-col {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  align-items: center;
  height: 100%;
  gap: 4px;
}
.ag-curve-plot {
  flex: 1;
  width: 100%;
  min-height: 0;
  display: flex;
  align-items: flex-end;
  justify-content: center;
  border-bottom: 1px solid var(--ag-hairline);
}
.ag-curve-bar {
  width: 76%;
  border-radius: 2px 2px 0 0;
  background: var(--ag-accent);
  min-height: 2px;
}
.ag-curve-lbl {
  flex: none;
  font-size: 12px;
  line-height: 1.15;
  letter-spacing: -0.02em;
  color: var(--ag-muted);
  white-space: nowrap;
}
.ag-quota-pool {
  flex: none;
  display: flex;
  flex-direction: column;
  gap: 5px;
  padding-bottom: 6px;
  border-bottom: 1px solid var(--ag-hairline);
}
.ag-quota-group {
  flex: none;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.ag-progress-track {
  flex: none;
  position: relative;
  height: 6px;
  width: 100%;
  border-radius: 999px;
  background: var(--ag-elevated);
  border: 0;
  overflow: hidden;
}
.ag-progress-fill { height: 100%; border-radius: 999px; background: var(--ag-accent); }
.ag-progress-fill.is-ok { background: var(--ag-accent); }
.ag-progress-fill.is-warn { background: var(--ag-warn); }
.ag-progress-fill.is-over { background: var(--ag-danger); }
.ag-family-section {
  flex: none;
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 6px 0 8px;
  border-bottom: 1px solid var(--ag-hairline);
}
.ag-family-bar {
  flex: none;
  position: relative;
  display: flex;
  height: 8px;
  width: 100%;
  border-radius: 999px;
  background: var(--ag-elevated);
  border: 0;
  overflow: visible;
}
.ag-family-my { height: 100%; border-radius: 999px 0 0 999px; background: var(--ag-accent); }
.ag-family-my.is-warn { background: var(--ag-warn); }
.ag-family-my.is-over { background: var(--ag-danger); }
.ag-family-others { height: 100%; background: rgba(148, 163, 184, 0.45); border-radius: 0 999px 999px 0; }
.ag-family-marker {
  position: absolute;
  top: -3px;
  bottom: -3px;
  width: 2px;
  background: var(--ag-fg);
  border-radius: 1px;
}
.ag-empty { flex: none; font-size: 12px; color: var(--ag-muted); text-align: center; padding: 14px 6px; }
.ag-inline-pair { flex: none; display: flex; justify-content: space-between; align-items: center; gap: 8px; font-size: 12px; color: var(--ag-muted); }
`;
  }

  // --- Runtime state ---
  let host = null;
  let shadow = null;
  let rootEl = null;
  let capsuleEl = null;
  let dragHandleEl = null;
  let pillsBtnEl = null;
  let cachePillEl = null;
  let cacheDotEl = null;
  let speedTtlValEl = null;
  let speedTtlSubEl = null;
  let popoverEl = null;
  let popBodyEl = null;
  let redockBtnEl = null;
  let tabButtons = new Map();

  let snapshot = null;
  let snapshotReceivedAtMs = 0;
  let popoverOpen = false;
  let activeTab = 'context';
  let customPos = loadCustomPos();
  let dockMode = 'fallback';
  let observedAnchor = null;
  let rafId = null;
  let rafIsTimeout = false;
  let layoutDebounceTimer = null;
  let lastLayoutMutationMs = 0;
  const LAYOUT_MUTATION_THROTTLE_MS = 250;
  let ttlTimer = null;
  let mutationObserver = null;
  let observerHasSubtree = null;
  let resizeObserver = null;
  let domReadyListener = null;
  let tornDown = false;

  let dragging = null;
  const boundListeners = [];

  function addListener(target, type, fn, options) {
    if (!target || typeof target.addEventListener !== 'function') return;
    target.addEventListener(type, fn, options);
    boundListeners.push([target, type, fn, options]);
  }

  function removeAllListeners() {
    while (boundListeners.length > 0) {
      const [target, type, fn, options] = boundListeners.pop();
      try { target.removeEventListener(type, fn, options); } catch { /* ignore */ }
    }
    if (domReadyListener && typeof document.removeEventListener === 'function') {
      try { document.removeEventListener('DOMContentLoaded', domReadyListener); } catch { /* ignore */ }
      domReadyListener = null;
    }
  }

  function getViewport() {
    const w = isFiniteNum(window.innerWidth) && window.innerWidth > 0 ? window.innerWidth : DEFAULT_VIEWPORT_W;
    const h = isFiniteNum(window.innerHeight) && window.innerHeight > 0 ? window.innerHeight : DEFAULT_VIEWPORT_H;
    return { w, h };
  }

  function scheduleLayout() {
    if (tornDown || rafId !== null) return;
    const run = () => {
      rafId = null;
      rafIsTimeout = false;
      if (!tornDown && host) updatePosition();
    };
    if (typeof window.requestAnimationFrame === 'function') {
      rafIsTimeout = false;
      rafId = window.requestAnimationFrame(run);
    } else {
      rafIsTimeout = true;
      rafId = setTimeout(run, 16);
    }
  }

  function scheduleLayoutThrottled() {
    if (tornDown || !host || customPos !== null) return;
    const now = Date.now();
    const elapsed = lastLayoutMutationMs > 0 ? now - lastLayoutMutationMs : LAYOUT_MUTATION_THROTTLE_MS;
    if (elapsed >= LAYOUT_MUTATION_THROTTLE_MS) {
      if (layoutDebounceTimer !== null) {
        clearTimeout(layoutDebounceTimer);
        layoutDebounceTimer = null;
      }
      lastLayoutMutationMs = now;
      scheduleLayout();
      return;
    }
    if (layoutDebounceTimer !== null) return;
    const waitMs = Math.max(16, LAYOUT_MUTATION_THROTTLE_MS - elapsed);
    layoutDebounceTimer = setTimeout(() => {
      layoutDebounceTimer = null;
      if (tornDown || !host || customPos !== null) return;
      lastLayoutMutationMs = Date.now();
      scheduleLayout();
    }, waitMs);
  }

  function cancelScheduledLayout() {
    if (layoutDebounceTimer !== null) {
      try { clearTimeout(layoutDebounceTimer); } catch { /* ignore */ }
      layoutDebounceTimer = null;
    }
    if (rafId === null) return;
    try {
      if (rafIsTimeout) clearTimeout(rafId);
      else if (typeof window.cancelAnimationFrame === 'function') window.cancelAnimationFrame(rafId);
    } catch { /* ignore */ }
    rafId = null;
    rafIsTimeout = false;
  }

  function handleMutations(records) {
    if (tornDown || !host) return;
    let themeChanged = false;
    let layoutChanged = false;
    if (Array.isArray(records)) {
      for (const rec of records) {
        const t = rec?.target;
        if (t === host || (host.contains && t && host.contains(t))) continue;
        if (rec?.type === 'attributes') {
          if (t === document.body || t === document.documentElement) {
            if (
              rec.attributeName === 'data-agy-theme' ||
              rec.attributeName === 'data-newux-theme' ||
              rec.attributeName === 'data-vscode-theme-kind' ||
              rec.attributeName === 'class'
            ) {
              themeChanged = true;
            }
          }
        } else if (customPos === null) {
          layoutChanged = true;
        }
      }
    } else {
      themeChanged = true;
      if (customPos === null) layoutChanged = true;
    }
    if (themeChanged) applyTheme();
    if (layoutChanged) scheduleLayoutThrottled();
  }

  function attachMutationObserver() {
    if (tornDown || typeof MutationObserver !== 'function') return;
    const wantSubtree = customPos === null;
    if (mutationObserver && observerHasSubtree === wantSubtree) return;
    if (mutationObserver) {
      try { mutationObserver.disconnect(); } catch { /* ignore */ }
      mutationObserver = null;
    }
    try {
      const obs = new MutationObserver(handleMutations);
      const themeAttrFilter = ['class', 'data-agy-theme', 'data-newux-theme', 'data-vscode-theme-kind'];
      if (document.documentElement) {
        obs.observe(document.documentElement, {
          attributes: true,
          attributeFilter: themeAttrFilter
        });
      }
      if (document.body) {
        const bodyOpts = {
          attributes: true,
          attributeFilter: themeAttrFilter
        };
        if (wantSubtree) {
          bodyOpts.childList = true;
          bodyOpts.subtree = true;
        }
        obs.observe(document.body, bodyOpts);
      }
      mutationObserver = obs;
      observerHasSubtree = wantSubtree;
    } catch {
      mutationObserver = null;
      observerHasSubtree = null;
    }
  }

  function getEffectiveTtlSec() {
    const baseTtl = snapshot?.capsule?.ttl_remaining_sec ?? snapshot?.popover?.context?.ttl_remaining_sec ?? null;
    if (!isFiniteNum(baseTtl)) return null;
    const nowMs = Date.now();
    const updatedAtMs = snapshot?.updated_at_ms;
    const baseMs = (Number.isFinite(updatedAtMs) && updatedAtMs > 0 && updatedAtMs <= nowMs + 1000)
      ? updatedAtMs
      : snapshotReceivedAtMs;
    const elapsedSec = Math.max(0, (nowMs - baseMs) / 1000);
    return Math.max(0, Math.round(baseTtl - elapsedSec));
  }

  function stopTtlTimer() {
    if (ttlTimer !== null) {
      clearInterval(ttlTimer);
      ttlTimer = null;
    }
  }

  function computeTtlSubText(ttlSec) {
    const ttlWarnSec = isFiniteNum(snapshot?.ttl_warn_sec) ? snapshot.ttl_warn_sec : 300;
    const ttlSource = snapshot?.popover?.context?.ttl_source;
    const ttlOverrideSec = snapshot?.ttl_override_sec;
    if (isFiniteNum(ttlSec) && ttlSec <= ttlWarnSec) {
      return '即将过期';
    }
    if (ttlSource === 'manual') {
      if (isFiniteNum(ttlOverrideSec) && ttlOverrideSec >= 60) {
        return ttlOverrideSec % 60 === 0
          ? `自定义 TTL · ${ttlOverrideSec / 60}分钟`
          : `自定义 TTL · ${Math.round(ttlOverrideSec)}秒`;
      }
      return '自定义 TTL';
    }
    return '安全估算 · 动态缓存';
  }

  function updateTtlInPlace() {
    const ttlSec = getEffectiveTtlSec();
    const ttlWarnSec = isFiniteNum(snapshot?.ttl_warn_sec) ? snapshot.ttl_warn_sec : 300;
    const warnTtl = isFiniteNum(ttlSec) && ttlSec <= ttlWarnSec;
    if (cachePillEl) {
      cachePillEl.classList.toggle('ag-pill-warn', warnTtl);
      const tip = isFiniteNum(ttlSec) ? `缓存命中 · TTL ${formatTtl(ttlSec)}` : '缓存命中率';
      cachePillEl.setAttribute('title', tip);
    }
    if (cacheDotEl) {
      cacheDotEl.className = warnTtl
        ? `ag-dot ${ttlSec <= 60 ? 'ag-dot-danger' : 'ag-dot-warn'}`
        : 'ag-dot ag-dot-hidden';
    }
    if (popoverOpen && activeTab === 'speed') {
      if (speedTtlValEl) speedTtlValEl.textContent = formatTtl(ttlSec);
      if (speedTtlSubEl) speedTtlSubEl.textContent = computeTtlSubText(ttlSec);
    }
    return ttlSec;
  }

  function syncTtlTimer() {
    const ttlSec = getEffectiveTtlSec();
    const isHidden = Boolean(document.hidden);
    if (ttlSec === null || ttlSec <= 0 || isHidden || tornDown || !host) {
      stopTtlTimer();
      return;
    }
    if (ttlTimer === null) {
      ttlTimer = setInterval(() => {
        if (tornDown || !host || document.hidden) {
          stopTtlTimer();
          return;
        }
        const remaining = updateTtlInPlace();
        if (remaining === null || remaining <= 0) {
          stopTtlTimer();
        }
      }, 1000);
    }
  }

  function detectTheme() {
    const body = document.body;
    const html = document.documentElement;
    const attrs = [
      body?.getAttribute?.('data-agy-theme'),
      body?.getAttribute?.('data-newux-theme'),
      html?.getAttribute?.('data-agy-theme'),
      html?.getAttribute?.('data-newux-theme')
    ];
    for (const raw of attrs) {
      if (typeof raw === 'string') {
        const lower = raw.toLowerCase();
        if (lower.includes('light')) return 'light';
        if (lower.includes('dark')) return 'dark';
      }
    }
    const classes = [
      body?.className || '',
      html?.className || ''
    ].join(' ').toLowerCase();
    if (/\b(?:vscode-light|theme-light|light)\b/.test(classes) && !/\bdark\b/.test(classes)) return 'light';
    if (/\b(?:vscode-dark|vs-dark|theme-dark|dark)\b/.test(classes)) return 'dark';
    try {
      if (typeof window.matchMedia === 'function' && window.matchMedia('(prefers-color-scheme: light)').matches) {
        return 'light';
      }
    } catch { /* ignore */ }
    return 'dark';
  }

  function applyTheme() {
    if (!host) return;
    host.setAttribute('data-ag-theme', detectTheme());
  }

  function syncHostZIndex() {
    if (!host) return;
    host.style.zIndex = (popoverOpen || Boolean(dragging)) ? Z_INDEX_ACTIVE : Z_INDEX_RESTING;
  }

  function isExcludedElement(node) {
    if (!node) return true;
    if (node === host) return true;
    if (typeof node.closest === 'function') {
      try {
        if (node.closest(EXCLUDED_ANCESTOR_SEL)) return true;
        if (node.closest(`#${HOST_ID}`)) return true;
      } catch { /* ignore selector mismatch in minimal mocks */ }
    }
    // Walk parent chain as fallback for minimal mocks without closest()
    let cur = node;
    while (cur && cur !== document.body && cur !== document.documentElement) {
      if (cur === host || cur.id === HOST_ID) return true;
      if (typeof cur.getAttribute === 'function' && cur.getAttribute('role') === 'dialog') return true;
      const cls = String(cur.className || '');
      if (/\b(?:monaco-editor|xterm)\b/.test(cls)) return true;
      cur = cur.parentElement;
    }
    return false;
  }

  function isVisible(node) {
    if (!node) return false;
    if (node.hidden === true) return false;
    if (typeof window.getComputedStyle === 'function') {
      try {
        const st = window.getComputedStyle(node);
        if (st && (st.display === 'none' || st.visibility === 'hidden' || st.opacity === '0')) return false;
      } catch { /* ignore */ }
    }
    const inlineStyle = node.style;
    if (inlineStyle && (inlineStyle.display === 'none' || inlineStyle.visibility === 'hidden' || inlineStyle.opacity === '0')) {
      return false;
    }
    return true;
  }

  function usableRect(node) {
    if (!node || typeof node.getBoundingClientRect !== 'function') return null;
    if (!isVisible(node)) return null;
    const rect = node.getBoundingClientRect();
    if (!rect || !isFiniteNum(rect.width) || !isFiniteNum(rect.height)) return null;
    if (rect.width < 160 || rect.height < 20) return null;
    return rect;
  }

  function findComposerAnchor() {
    let primary = [];
    try {
      primary = Array.from(document.querySelectorAll('[id="antigravity.agentSidePanelInputBox"]'));
    } catch { primary = []; }
    for (const node of primary) {
      if (!isExcludedElement(node) && usableRect(node)) return node;
    }

    let triggers = [];
    try {
      triggers = Array.from(document.querySelectorAll(FALLBACK_ANCHOR_SEL));
    } catch { triggers = []; }
    for (const trigger of triggers) {
      if (isExcludedElement(trigger)) continue;
      let cur = trigger;
      let steps = 0;
      while (cur && cur !== document.body && cur !== document.documentElement && steps < 7) {
        if (!isExcludedElement(cur) && usableRect(cur)) return cur;
        cur = cur.parentElement;
        steps += 1;
      }
    }
    return null;
  }

  function getHostSize() {
    if (capsuleEl && typeof capsuleEl.getBoundingClientRect === 'function') {
      const r = capsuleEl.getBoundingClientRect();
      if (r && isFiniteNum(r.width) && r.width > 0 && isFiniteNum(r.height) && r.height > 0) {
        return { w: r.width, h: r.height };
      }
    }
    return { w: 260, h: 28 };
  }

  function setObservedAnchor(anchor) {
    if (observedAnchor === anchor) return;
    if (resizeObserver) {
      try { resizeObserver.disconnect(); } catch { /* ignore */ }
    }
    observedAnchor = anchor;
    if (anchor && resizeObserver) {
      try { resizeObserver.observe(anchor); } catch { /* ignore */ }
    }
  }

  function updatePosition() {
    if (!host) return;
    const { w: vw, h: vh } = getViewport();

    if (redockBtnEl) redockBtnEl.hidden = customPos === null;

    if (customPos !== null) {
      dockMode = 'dragged';
      host.setAttribute('data-dock-mode', dockMode);
      setObservedAnchor(null);
      if (capsuleEl) {
        capsuleEl.style.width = '';
        capsuleEl.style.maxWidth = '';
      }
      if (popoverEl) popoverEl.style.width = '';
      const { w: capW, h: capH } = getHostSize();
      const maxRight = Math.max(EDGE_MARGIN, Math.round(vw - capW - EDGE_MARGIN));
      const maxBottom = Math.max(EDGE_MARGIN, Math.round(vh - capH - EDGE_MARGIN));
      const right = clamp(Math.round(customPos.right), EDGE_MARGIN, maxRight);
      const bottom = clamp(Math.round(customPos.bottom), EDGE_MARGIN, maxBottom);
      host.style.left = 'auto';
      host.style.top = 'auto';
      host.style.right = `${right}px`;
      host.style.bottom = `${bottom}px`;
      if (popoverEl) popoverEl.classList.toggle('is-below', vh - bottom - capH < 260);
      return;
    }

    const anchor = findComposerAnchor();
    const rect = anchor ? usableRect(anchor) : null;
    if (anchor && rect) {
      dockMode = 'docked';
      host.setAttribute('data-dock-mode', dockMode);
      setObservedAnchor(anchor);
      const colW = Math.max(220, Math.min(448, Math.round(rect.width), Math.round(vw - EDGE_MARGIN * 2)));
      if (capsuleEl) {
        capsuleEl.style.width = `${colW}px`;
        capsuleEl.style.maxWidth = `${colW}px`;
      }
      if (popoverEl) popoverEl.style.width = `${colW}px`;
      const { w: capW, h: capH } = getHostSize();
      const maxRight = Math.max(EDGE_MARGIN, Math.round(vw - capW - EDGE_MARGIN));
      const maxBottom = Math.max(EDGE_MARGIN, Math.round(vh - capH - EDGE_MARGIN));
      const anchorRight = isFiniteNum(rect.right) ? rect.right : (rect.left || 0) + rect.width;
      const anchorTop = isFiniteNum(rect.top) ? rect.top : 0;
      const anchorBottom = isFiniteNum(rect.bottom) ? rect.bottom : anchorTop + rect.height;
      const right = clamp(Math.round(vw - anchorRight), EDGE_MARGIN, maxRight);
      if (anchorTop < capH + 16) {
        const top = clamp(Math.round(anchorBottom + 8), EDGE_MARGIN, Math.max(EDGE_MARGIN, Math.round(vh - capH - EDGE_MARGIN)));
        host.style.left = 'auto';
        host.style.bottom = 'auto';
        host.style.top = `${top}px`;
        host.style.right = `${right}px`;
        if (popoverEl) popoverEl.classList.add('is-below');
      } else {
        const bottom = clamp(Math.round(vh - anchorTop + 8), EDGE_MARGIN, maxBottom);
        host.style.left = 'auto';
        host.style.top = 'auto';
        host.style.right = `${right}px`;
        host.style.bottom = `${bottom}px`;
        if (popoverEl) popoverEl.classList.toggle('is-below', vh - bottom - capH < 260);
      }
      return;
    }

    dockMode = 'fallback';
    host.setAttribute('data-dock-mode', dockMode);
    setObservedAnchor(null);
    if (capsuleEl) {
      capsuleEl.style.width = '';
      capsuleEl.style.maxWidth = '';
    }
    if (popoverEl) popoverEl.style.width = '';
    const { w: capW, h: capH } = getHostSize();
    const maxRight = Math.max(EDGE_MARGIN, Math.round(vw - capW - EDGE_MARGIN));
    const maxBottom = Math.max(EDGE_MARGIN, Math.round(vh - capH - EDGE_MARGIN));
    const right = clamp(FALLBACK_RIGHT, EDGE_MARGIN, maxRight);
    const bottom = clamp(FALLBACK_BOTTOM, EDGE_MARGIN, maxBottom);
    host.style.left = 'auto';
    host.style.top = 'auto';
    host.style.right = `${right}px`;
    host.style.bottom = `${bottom}px`;
    if (popoverEl) popoverEl.classList.toggle('is-below', vh - bottom - capH < 260);
  }

  // --- Capsule rendering ---

  function makePill(slot, labelText, valueText, extraClass, dotClass, titleText) {
    const pill = el('span', `ag-pill${extraClass ? ' ' + extraClass : ''}`);
    pill.setAttribute('data-slot', slot);
    if (titleText) pill.setAttribute('title', titleText);
    if (dotClass) pill.appendChild(el('span', `ag-dot ${dotClass}`));
    if (labelText) pill.appendChild(el('span', 'ag-pill-label', labelText));
    pill.appendChild(el('span', 'ag-pill-val', valueText));
    return pill;
  }

  function renderCapsule() {
    if (!pillsBtnEl) return;
    clearChildren(pillsBtnEl);
    cachePillEl = null;
    cacheDotEl = null;

    const data = snapshot || {};
    const capsule = data.capsule || {};
    const slots = resolveSlots(data.overlay_slots);
    const speedMode = data.speed_mode === 'decode' ? 'decode' : 'e2e';
    const compactWarnPct = isFiniteNum(data.compact_warn_pct) ? data.compact_warn_pct : 75;
    const ttlWarnSec = isFiniteNum(data.ttl_warn_sec) ? data.ttl_warn_sec : 300;
    const ttlSec = getEffectiveTtlSec();

    let identityGroupEl = null;
    const ensureIdentityGroup = () => {
      if (!identityGroupEl) {
        identityGroupEl = el('span', 'ag-pill-group');
        pillsBtnEl.appendChild(identityGroupEl);
      }
      return identityGroupEl;
    };

    for (const slot of slots) {
      if (slot === 'ctx_pct') {
        const pct = capsule.ctx_pct;
        let cls = '';
        if (isFiniteNum(pct)) {
          if (pct >= Math.min(95, compactWarnPct + 15)) cls = 'ag-pill-danger';
          else if (pct >= compactWarnPct) cls = 'ag-pill-warn';
        }
        const tip = isFiniteNum(capsule.ctx_tokens) && isFiniteNum(capsule.ctx_limit)
          ? `上下文 ${formatTokens(capsule.ctx_tokens)} / ${formatTokens(capsule.ctx_limit)}`
          : '上下文占用';
        pillsBtnEl.appendChild(makePill(slot, 'Ctx', formatPct(pct, 1), cls, '', tip));
      } else if (slot === 'cache_pct') {
        const warnTtl = isFiniteNum(ttlSec) && ttlSec <= ttlWarnSec;
        const dotCls = warnTtl ? (ttlSec <= 60 ? 'ag-dot-danger' : 'ag-dot-warn') : 'ag-dot-hidden';
        const tip = isFiniteNum(ttlSec) ? `缓存命中 · TTL ${formatTtl(ttlSec)}` : '缓存命中率';
        const pill = makePill(slot, 'Hit', formatHitRatePct(capsule.cache_hit_rate), warnTtl ? 'ag-pill-warn' : '', dotCls, tip);
        cachePillEl = pill;
        cacheDotEl = pill.querySelector('.ag-dot');
        pillsBtnEl.appendChild(pill);
      } else if (slot === 'tps') {
        const rawTps = speedMode === 'decode' ? capsule.tps_decode : capsule.tps_e2e;
        const hasTps = isFiniteNum(rawTps);
        const val = hasTps ? `${formatTps(rawTps)} t/s` : '--';
        pillsBtnEl.appendChild(makePill(slot, hasTps ? '' : 'TPS', val, '', '', speedMode === 'decode' ? 'Decode TPS' : 'E2E TPS'));
      } else if (slot === 'ttft') {
        const hasTtft = isFiniteNum(capsule.ttft_ms);
        pillsBtnEl.appendChild(makePill(slot, hasTtft ? '' : 'TTFT', formatMs(capsule.ttft_ms), '', '', '首 Token 延迟 (TTFT)'));
      } else if (slot === 'account') {
        const accLabel = sanitizeText(capsule.account_label, 16) || '未归属';
        ensureIdentityGroup().appendChild(makePill(slot, '', accLabel, '', '', `当前账号: ${accLabel}`));
      } else if (slot === 'family_share') {
        const myPct = capsule.family_my_pct;
        const budgetPct = capsule.family_budget_pct;
        const lvl = capsule.family_level;
        const hasVal = isFiniteNum(myPct);
        const val = hasVal
          ? (isFiniteNum(budgetPct) ? `${formatPct(myPct, 1)}/${formatPct(budgetPct, 1)}` : formatPct(myPct, 1))
          : '--';
        let dotCls = 'ag-dot-muted';
        let pillCls = '';
        if (lvl === 'ok') dotCls = 'ag-dot-ok';
        else if (lvl === 'warn') { dotCls = 'ag-dot-warn'; pillCls = 'ag-pill-warn'; }
        else if (lvl === 'over') { dotCls = 'ag-dot-over'; pillCls = 'ag-pill-danger'; }
        ensureIdentityGroup().appendChild(makePill(slot, hasVal ? '' : '份额', val, pillCls, dotCls, '家庭池份额估算'));
      }
    }
  }

  // --- 4-Tab Popover rendering ---

  function renderContextTab(body) {
    const ctx = snapshot?.popover?.context || {};
    const capsule = snapshot?.capsule || {};
    const compactWarnPct = isFiniteNum(snapshot?.compact_warn_pct) ? snapshot.compact_warn_pct : 75;

    const currentTokens = isFiniteNum(ctx.current_tokens) ? ctx.current_tokens : capsule.ctx_tokens;
    const effectiveLimit = isFiniteNum(ctx.effective_limit) ? ctx.effective_limit : capsule.ctx_limit;
    const fillPct = isFiniteNum(ctx.fill_pct)
      ? ctx.fill_pct
      : (isFiniteNum(currentTokens) && isFiniteNum(effectiveLimit) && effectiveLimit > 0
          ? (currentTokens / effectiveLimit) * 100
          : capsule.ctx_pct);

    const hero = el('div', 'ag-hero');
    const heroMain = el('span', 'ag-hero-main');
    heroMain.appendChild(el('span', '', formatTokens(currentTokens)));
    heroMain.appendChild(el('span', 'ag-hero-denom', ` / ${formatTokens(effectiveLimit)}`));
    hero.appendChild(heroMain);
    let fillBadgeCls = 'ag-badge ag-badge-accent';
    if (isFiniteNum(fillPct)) {
      if (fillPct >= Math.min(95, compactWarnPct + 15)) fillBadgeCls = 'ag-badge ag-badge-danger';
      else if (fillPct >= compactWarnPct) fillBadgeCls = 'ag-badge ag-badge-warn';
    }
    hero.appendChild(el('span', fillBadgeCls, `${formatPct(fillPct, 1)} 已用`));
    body.appendChild(hero);

    if (ctx.model_display || ctx.limit_source) {
      const metaRow = el('div', 'ag-inline-pair');
      metaRow.appendChild(el('span', '', sanitizeText(ctx.model_display || '未知模型', 32)));
      metaRow.appendChild(el('span', '', `上限来源: ${sanitizeText(ctx.limit_source || 'default', 24)}`));
      body.appendChild(metaRow);
    }

    // 10 categories + unexposedBaseline stacked horizontal bar (sorted descending, baseline last)
    const categories = ctx.categories || {};
    const sortedMeta = CATEGORY_META.slice().sort((a, b) => {
      if (a[0] === 'unexposedBaseline') return 1;
      if (b[0] === 'unexposedBaseline') return -1;
      const va = isFiniteNum(categories[a[0]]) ? categories[a[0]] : 0;
      const vb = isFiniteNum(categories[b[0]]) ? categories[b[0]] : 0;
      return vb - va;
    });
    let totalCat = 0;
    for (const [key] of sortedMeta) {
      const v = categories[key];
      if (isFiniteNum(v) && v > 0) totalCat += v;
    }

    const bar = el('div', 'ag-stack-bar');
    bar.setAttribute('data-role', 'context-stack-bar');
    if (totalCat > 0) {
      for (const [key, label, color] of sortedMeta) {
        const v = isFiniteNum(categories[key]) && categories[key] > 0 ? categories[key] : 0;
        if (v <= 0) continue;
        const seg = el('div', 'ag-stack-seg');
        seg.setAttribute('data-category', key);
        seg.setAttribute('title', `${label}: ${formatTokens(v)}`);
        seg.style.width = `${(v / totalCat) * 100}%`;
        seg.style.background = color;
        bar.appendChild(seg);
      }
    }
    body.appendChild(bar);

    const legend = el('div', 'ag-legend');
    for (const [key, label, color] of sortedMeta) {
      const v = isFiniteNum(categories[key]) ? categories[key] : 0;
      const item = el('div', 'ag-legend-item');
      const left = el('span', 'ag-legend-left');
      const sw = el('span', 'ag-swatch');
      sw.style.background = color;
      left.appendChild(sw);
      left.appendChild(el('span', '', label));
      item.appendChild(left);
      item.appendChild(el('span', 'ag-legend-val', formatTokens(v)));
      legend.appendChild(item);
    }
    body.appendChild(legend);

    // Compact ROI
    const roi = ctx.compact_roi || {};
    const shouldRecommend = roi.recommend_compact === true || (isFiniteNum(fillPct) && fillPct >= compactWarnPct);
    const roiBanner = el('div', `ag-banner${shouldRecommend ? ' ag-banner-warn' : ''}`);
    const growth = isFiniteNum(roi.growth_per_turn) ? `+${formatTokens(roi.growth_per_turn)}/轮` : '--';
    const leftTurns = isFiniteNum(roi.est_turns_left) ? `约 ${Math.round(roi.est_turns_left)} 轮` : '--';
    const prefix = shouldRecommend ? '建议执行 /compact · ' : '压缩评估 · ';
    roiBanner.textContent = `${prefix}增长 ${growth} · 剩余 ${leftTurns}`;
    body.appendChild(roiBanner);

    // Top Context Hogs (<= 5)
    body.appendChild(el('div', 'ag-section-title', '上下文高占用项'));
    const hogs = Array.isArray(ctx.top_hogs) ? ctx.top_hogs.slice(0, 5) : [];
    if (hogs.length === 0) {
      body.appendChild(el('div', 'ag-empty', '暂无高占用项'));
    } else {
      const list = el('div', 'ag-list');
      for (const hog of hogs) {
        const row = el('div', 'ag-row');
        const main = el('div', 'ag-row-main');
        main.appendChild(el('div', 'ag-row-title', sanitizeText(hog?.label || hog?.tool || hog?.category || '项', 48)));
        const subParts = [];
        if (hog?.category) subParts.push(sanitizeText(hog.category, 20));
        if (hog?.tool) subParts.push(sanitizeText(hog.tool, 20));
        if (hog?.detail) subParts.push(sanitizeText(hog.detail, 40));
        if (subParts.length > 0) main.appendChild(el('div', 'ag-row-sub', subParts.join(' · ')));
        row.appendChild(main);
        row.appendChild(el('div', 'ag-row-right', formatTokens(hog?.tokens_est)));
        list.appendChild(row);
      }
      body.appendChild(list);
    }
  }

  function makeReadoutCell(label, value, sub) {
    const cell = el('div', 'ag-readout-cell');
    cell.appendChild(el('div', 'ag-readout-label', label));
    cell.appendChild(el('div', 'ag-readout-val', value));
    if (sub) cell.appendChild(el('div', 'ag-readout-sub', sub));
    return cell;
  }

  function makeKvRow(label, value, sub) {
    const row = el('div', 'ag-kv-row');
    row.appendChild(el('span', 'ag-kv-label', label));
    const right = el('span', 'ag-kv-right');
    right.appendChild(el('span', 'ag-kv-val', value));
    if (sub) right.appendChild(el('span', 'ag-kv-sub', `(${sub})`));
    row.appendChild(right);
    return row;
  }

  function renderSpeedTab(body) {
    const speed = snapshot?.popover?.speed || {};
    const capsule = snapshot?.capsule || {};
    const diag = speed.cache_diagnostics || {};
    const ttlSec = getEffectiveTtlSec();

    const grid = el('div', 'ag-readout-grid');
    const tpsE2e = isFiniteNum(speed.tps_e2e) ? speed.tps_e2e : capsule.tps_e2e;
    const tpsDecode = isFiniteNum(speed.tps_decode) ? speed.tps_decode : capsule.tps_decode;
    grid.appendChild(makeReadoutCell('E2E TPS', isFiniteNum(tpsE2e) ? `${formatTps(tpsE2e)} t/s` : '--', `15m 均值 ${isFiniteNum(speed.recent_15m_tps_e2e) ? formatTps(speed.recent_15m_tps_e2e) : '--'}`));
    grid.appendChild(makeReadoutCell('Decode TPS', isFiniteNum(tpsDecode) ? `${formatTps(tpsDecode)} t/s` : '--', `15m 均值 ${isFiniteNum(speed.recent_15m_tps_decode) ? formatTps(speed.recent_15m_tps_decode) : '--'}`));
    grid.appendChild(makeReadoutCell('TTFT P50 / P95', `${formatMs(speed.ttft_p50_ms)} / ${formatMs(speed.ttft_p95_ms)}`, `最新 ${formatMs(capsule.ttft_ms)}`));
    const ttlCell = makeReadoutCell('缓存 TTL', formatTtl(ttlSec), computeTtlSubText(ttlSec));
    speedTtlValEl = ttlCell.querySelector('.ag-readout-val');
    speedTtlSubEl = ttlCell.querySelector('.ag-readout-sub');
    grid.appendChild(ttlCell);
    body.appendChild(grid);

    // Cache invalidation counts (open-canvas hairline KV list, zero nested boxes)
    body.appendChild(el('div', 'ag-section-title', '缓存失效归因'));
    const kvList = el('div', 'ag-kv-list');
    kvList.appendChild(makeKvRow('TTL 过期', isFiniteNum(diag.ttl_expired) ? String(diag.ttl_expired) : '--', isFiniteNum(diag.likely_ttl_expired) ? `疑似 ${diag.likely_ttl_expired}` : ''));
    kvList.appendChild(makeKvRow('被逐出 (Evicted)', isFiniteNum(diag.evicted) ? String(diag.evicted) : '--', ''));
    kvList.appendChild(makeKvRow('前缀变异', isFiniteNum(diag.prefix_mutated) ? String(diag.prefix_mutated) : '--', ''));
    kvList.appendChild(makeKvRow('估算浪费 Token', formatTokens(diag.wasted_tokens_est), isFiniteNum(diag.unknown) && diag.unknown > 0 ? `未知 ${diag.unknown}` : ''));
    body.appendChild(kvList);

    // Mini survival curve bars
    body.appendChild(el('div', 'ag-section-title', '缓存存活曲线'));
    const curve = Array.isArray(diag.survival_curve) ? diag.survival_curve : [];
    if (curve.length === 0) {
      body.appendChild(el('div', 'ag-empty', '暂无存活曲线样本'));
    } else {
      const curveWrap = el('div', 'ag-curve');
      curveWrap.setAttribute('data-role', 'survival-curve');
      for (const pt of curve.slice(0, 8)) {
        const col = el('div', 'ag-curve-col');
        const plot = el('div', 'ag-curve-plot');
        const pct = normalizeHitRatePct(pt?.hit_rate);
        const barEl = el('div', 'ag-curve-bar');
        barEl.style.height = `${pct === null ? 4 : Math.max(4, Math.round(pct))}%`;
        if (pct !== null && pct < 40) barEl.style.background = 'var(--ag-warn)';
        barEl.setAttribute('title', `${sanitizeText(pt?.bin || '', 16)}: ${pct === null ? '--' : formatPct(pct, 0)} (n=${isFiniteNum(pt?.samples) ? pt.samples : '--'})`);
        plot.appendChild(barEl);
        col.appendChild(plot);
        col.appendChild(el('div', 'ag-curve-lbl', sanitizeText(pt?.bin || '', 8)));
        curveWrap.appendChild(col);
      }
      body.appendChild(curveWrap);
    }
  }

  function renderSessionTab(body) {
    const sess = snapshot?.popover?.session || {};
    const speedMode = snapshot?.speed_mode === 'decode' ? 'decode' : 'e2e';
    const title = sanitizeText(sess.title, 64) || '当前无活跃会话';
    const hero = el('div', 'ag-hero');
    hero.appendChild(el('span', 'ag-hero-main is-title', title));
    hero.appendChild(el('span', 'ag-badge ag-badge-accent', `${isFiniteNum(sess.turns_count) ? sess.turns_count : '--'} 轮`));
    body.appendChild(hero);

    if (sess.session_id) {
      body.appendChild(el('div', 'ag-row-sub', `ID: ${sanitizeText(sess.session_id, 24)}`));
    }

    const turns = Array.isArray(sess.recent_turns) ? sess.recent_turns.slice(0, 8) : [];
    if (turns.length === 0) {
      body.appendChild(el('div', 'ag-empty', '暂无回合明细'));
      return;
    }

    const list = el('div', 'ag-list');
    list.setAttribute('data-role', 'recent-turns');
    for (let i = 0; i < turns.length; i += 1) {
      const t = turns[i] || {};
      const turnNo = isFiniteNum(t.turn_number) ? t.turn_number : (isFiniteNum(t.turn) ? t.turn : i + 1);
      const row = el('div', 'ag-row');
      const main = el('div', 'ag-row-main');
      main.appendChild(el('div', 'ag-row-title', `#${turnNo} ${sanitizeText(t.prompt_title || t.title || '回合', 44)}`));
      const tps = speedMode === 'decode' ? (t.tps_decode ?? t.tps) : (t.tps_e2e ?? t.tps);
      const sub = `ΔCtx ${formatDelta(t.delta_context ?? t.delta_tokens)} · TPS ${formatTps(tps)} · TTFT ${formatMs(t.ttft_ms)}`;
      main.appendChild(el('div', 'ag-row-sub', sub));
      row.appendChild(main);
      row.appendChild(el('div', 'ag-row-right', formatTokens(t.total_tokens ?? t.tokens)));
      list.appendChild(row);
    }
    body.appendChild(list);
  }

  function makeQuotaBar(label, quotaObj) {
    const wrap = el('div', 'ag-quota-group');
    const rem = quotaObj && isFiniteNum(quotaObj.remaining_pct) ? clamp(quotaObj.remaining_pct, 0, 100) : null;
    const resetShort = formatResetShort(quotaObj?.reset_time_iso);
    const valText = rem === null
      ? '--'
      : (resetShort ? `剩余 ${formatPct(rem, 1)} · 重置 ${resetShort}` : `剩余 ${formatPct(rem, 1)}`);
    const head = el('div', 'ag-inline-pair');
    head.appendChild(el('span', '', label));
    head.appendChild(el('span', 'ag-legend-val', valText));
    wrap.appendChild(head);
    const track = el('div', 'ag-progress-track');
    if (rem !== null) {
      const fill = el('div', `ag-progress-fill${rem <= 15 ? ' is-over' : rem <= 35 ? ' is-warn' : ' is-ok'}`);
      fill.style.width = `${rem}%`;
      track.appendChild(fill);
    }
    wrap.appendChild(track);
    return wrap;
  }

  function renderAccountTab(body) {
    const ledger = snapshot?.popover?.ledger || {};
    const capsule = snapshot?.capsule || {};
    const accounts = Array.isArray(ledger.accounts) ? ledger.accounts : [];
    const activeId = ledger.active_account_id || ledger.detected_account_id || capsule.account_id || '';
    const activeAcc = accounts.find(a => a && a.id === activeId);
    const activeLabel = sanitizeText(activeAcc?.label || capsule.account_label, 24) || '未归属';

    const hero = el('div', 'ag-hero');
    hero.appendChild(el('span', 'ag-hero-main is-title', activeLabel));
    hero.appendChild(el('span', 'ag-badge ag-badge-accent', activeAcc?.tier ? sanitizeText(activeAcc.tier, 12).toUpperCase() : '未归属'));
    body.appendChild(hero);

    // Dual-pool (Gemini / 3P) or legacy 5h & weekly quota bars for active account
    if (activeAcc) {
      const hasDualPool = Boolean(
        activeAcc.latest_quota_gemini_5h ||
        activeAcc.latest_quota_gemini_weekly ||
        activeAcc.latest_quota_3p_5h ||
        activeAcc.latest_quota_3p_weekly
      );
      if (hasDualPool) {
        const geminiGroup = el('div', 'ag-quota-pool');
        geminiGroup.setAttribute('data-quota-pool', 'gemini');
        geminiGroup.appendChild(el('div', 'ag-section-title', 'Gemini 模型'));
        geminiGroup.appendChild(makeQuotaBar('5h', activeAcc.latest_quota_gemini_5h));
        geminiGroup.appendChild(makeQuotaBar('周', activeAcc.latest_quota_gemini_weekly));
        body.appendChild(geminiGroup);

        const thirdPartyGroup = el('div', 'ag-quota-pool');
        thirdPartyGroup.setAttribute('data-quota-pool', '3p');
        thirdPartyGroup.appendChild(el('div', 'ag-section-title', 'Claude & GPT (3P)'));
        thirdPartyGroup.appendChild(makeQuotaBar('5h', activeAcc.latest_quota_3p_5h));
        thirdPartyGroup.appendChild(makeQuotaBar('周', activeAcc.latest_quota_3p_weekly));
        body.appendChild(thirdPartyGroup);
      } else {
        body.appendChild(makeQuotaBar('5h 额度', activeAcc.latest_quota_5h));
        body.appendChild(makeQuotaBar('周额度 (Weekly)', activeAcc.latest_quota_weekly));
      }
    }

    // Family share comparison bar (open-canvas section, zero nested card box)
    let familyList = [];
    if (Array.isArray(ledger.family_summary) && ledger.family_summary.length > 0) {
      familyList = ledger.family_summary;
    } else if (activeAcc?.family_share_5h || activeAcc?.family_share_weekly) {
      familyList = [
        activeAcc.family_share_5h
          ? { ...activeAcc.family_share_5h, bucket: activeAcc.family_share_5h_bucket || null }
          : null,
        activeAcc.family_share_weekly
          ? { ...activeAcc.family_share_weekly, bucket: activeAcc.family_share_weekly_bucket || null }
          : null,
      ].filter(Boolean);
    } else if (activeAcc?.family_share) {
      familyList = [activeAcc.family_share];
    }
    if (familyList.length > 0) {
      body.appendChild(el('div', 'ag-section-title', '家庭池份额对比 (估算)'));
      for (const fam of familyList.slice(0, 4)) {
        const section = el('div', 'ag-family-section');
        const myPct = isFiniteNum(fam?.my_est_pct) ? clamp(fam.my_est_pct, 0, 100) : null;
        const othersPct = isFiniteNum(fam?.others_est_pct) ? clamp(fam.others_est_pct, 0, 100) : 0;
        const budgetPct = isFiniteNum(fam?.budget_pct) ? clamp(fam.budget_pct, 0, 100) : 33.3;
        const level = fam?.level === 'over' ? 'over' : fam?.level === 'warn' ? 'warn' : 'ok';
        const levelText = level === 'over' ? '超预算' : level === 'warn' ? '接近预算' : '健康';

        const poolLabel = fam?.bucket
          ? (fam.bucket === 'gemini' ? 'Gemini' : fam.bucket === '3p' ? '3P' : sanitizeText(fam.bucket, 12))
          : '';
        const winLabel = fam?.window === 'weekly'
          ? '周窗口'
          : `${sanitizeText(fam?.window || '5h', 10)} 窗口`;
        const headText = poolLabel
          ? `${poolLabel} · ${winLabel} · 预算 ${formatPct(budgetPct, 1)}`
          : `${winLabel} · 预算 ${formatPct(budgetPct, 1)}`;

        const header = el('div', 'ag-inline-pair');
        header.appendChild(el('span', '', headText));
        const badge = el('span', `ag-badge ag-badge-${level}`, levelText);
        header.appendChild(badge);
        section.appendChild(header);

        const bar = el('div', 'ag-family-bar');
        bar.setAttribute('data-role', 'family-share-bar');
        if (myPct !== null && myPct > 0) {
          const myEl = el('div', `ag-family-my${level === 'ok' ? '' : ' is-' + level}`);
          myEl.style.width = `${Math.min(100, myPct)}%`;
          bar.appendChild(myEl);
        }
        if (othersPct > 0) {
          const remSpace = Math.max(0, 100 - (myPct || 0));
          const othEl = el('div', 'ag-family-others');
          othEl.style.width = `${Math.min(remSpace, othersPct)}%`;
          bar.appendChild(othEl);
        }
        const marker = el('div', 'ag-family-marker');
        marker.style.left = `${budgetPct}%`;
        bar.appendChild(marker);
        section.appendChild(bar);

        const foot = el('div', 'ag-inline-pair');
        foot.appendChild(el('span', '', `我方估算 ${myPct === null ? '--' : formatPct(myPct, 1)}`));
        foot.appendChild(el('span', '', `其他成员 ${formatPct(othersPct, 1)}`));
        section.appendChild(foot);
        body.appendChild(section);
      }
    }

    // Registered accounts summary
    body.appendChild(el('div', 'ag-section-title', `已登记账号 (${accounts.length})`));
    if (accounts.length === 0) {
      body.appendChild(el('div', 'ag-empty', '暂未登记账号'));
    } else {
      const list = el('div', 'ag-list');
      for (const acc of accounts.slice(0, 6)) {
        const row = el('div', 'ag-row');
        const main = el('div', 'ag-row-main');
        const lbl = sanitizeText(acc?.label || acc?.id || '账号', 32);
        const tag = acc?.is_family_pool ? '家庭池' : '独享';
        const titleRow = el('div', 'ag-row-title');
        if (acc?.id === activeId) {
          const dot = el('span', 'ag-dot ag-dot-accent');
          dot.setAttribute('aria-hidden', 'true');
          titleRow.appendChild(dot);
        }
        titleRow.appendChild(el('span', '', lbl));
        main.appendChild(titleRow);
        main.appendChild(el('div', 'ag-row-sub', `${sanitizeText(acc?.tier || 'custom', 12)} · ${tag}`));
        row.appendChild(main);
        const rightTxt = `${formatTokens(acc?.attributed_tokens_total)} · ${formatUsd(acc?.attributed_cost_usd_est)}`;
        row.appendChild(el('div', 'ag-row-right', rightTxt));
        list.appendChild(row);
      }
      body.appendChild(list);
    }
  }

  function renderPopoverBody() {
    if (!popBodyEl) return;
    clearChildren(popBodyEl);
    for (const [key, btn] of tabButtons) {
      btn.setAttribute('aria-selected', key === activeTab ? 'true' : 'false');
    }
    if (activeTab === 'context') renderContextTab(popBodyEl);
    else if (activeTab === 'speed') renderSpeedTab(popBodyEl);
    else if (activeTab === 'session') renderSessionTab(popBodyEl);
    else if (activeTab === 'account') renderAccountTab(popBodyEl);
  }

  function setPopoverOpen(open) {
    popoverOpen = Boolean(open);
    syncHostZIndex();
    if (!popoverEl) return;
    popoverEl.hidden = !popoverOpen;
    if (pillsBtnEl) pillsBtnEl.setAttribute('aria-expanded', popoverOpen ? 'true' : 'false');
    if (popoverOpen) {
      renderPopoverBody();
      updatePosition();
    }
  }

  // --- Dragging & interaction ---

  function startDrag(ev) {
    if (!host) return;
    if (typeof ev.button === 'number' && ev.button !== 0) return;
    if (typeof ev.preventDefault === 'function') ev.preventDefault();
    const { w: vw, h: vh } = getViewport();
    const rect = typeof host.getBoundingClientRect === 'function' ? host.getBoundingClientRect() : null;
    const styleRight = parseFloat(host.style?.right);
    const styleBottom = parseFloat(host.style?.bottom);
    const startRight = rect && isFiniteNum(rect.right) && (rect.width > 0 || rect.right > 0)
      ? Math.round(vw - rect.right)
      : (Number.isFinite(styleRight) ? Math.round(styleRight) : (customPos ? customPos.right : FALLBACK_RIGHT));
    const startBottom = rect && isFiniteNum(rect.bottom) && (rect.height > 0 || rect.bottom > 0)
      ? Math.round(vh - rect.bottom)
      : (Number.isFinite(styleBottom) ? Math.round(styleBottom) : (customPos ? customPos.bottom : FALLBACK_BOTTOM));
    dragging = {
      startX: isFiniteNum(ev.clientX) ? ev.clientX : 0,
      startY: isFiniteNum(ev.clientY) ? ev.clientY : 0,
      startRight,
      startBottom,
      moved: false
    };
    cancelScheduledLayout();
    syncHostZIndex();
  }

  function moveDrag(ev) {
    if (!dragging || !host) return;
    const cx = isFiniteNum(ev.clientX) ? ev.clientX : dragging.startX;
    const cy = isFiniteNum(ev.clientY) ? ev.clientY : dragging.startY;
    const dx = cx - dragging.startX;
    const dy = cy - dragging.startY;
    if (!dragging.moved && Math.abs(dx) < 3 && Math.abs(dy) < 3) return;
    dragging.moved = true;
    const { w: vw, h: vh } = getViewport();
    const { w: capW, h: capH } = getHostSize();
    const maxRight = Math.max(EDGE_MARGIN, Math.round(vw - capW - EDGE_MARGIN));
    const maxBottom = Math.max(EDGE_MARGIN, Math.round(vh - capH - EDGE_MARGIN));
    const nextRight = clamp(Math.round(dragging.startRight - dx), EDGE_MARGIN, maxRight);
    const nextBottom = clamp(Math.round(dragging.startBottom - dy), EDGE_MARGIN, maxBottom);
    customPos = { right: nextRight, bottom: nextBottom };
    dockMode = 'dragged';
    host.setAttribute('data-dock-mode', dockMode);
    setObservedAnchor(null);
    if (capsuleEl) {
      capsuleEl.style.width = '';
      capsuleEl.style.maxWidth = '';
    }
    if (popoverEl) popoverEl.style.width = '';
    host.style.left = 'auto';
    host.style.top = 'auto';
    host.style.right = `${nextRight}px`;
    host.style.bottom = `${nextBottom}px`;
    if (redockBtnEl) redockBtnEl.hidden = false;
  }

  function endDrag() {
    if (!dragging) return;
    const didMove = dragging.moved;
    dragging = null;
    syncHostZIndex();
    if (didMove && customPos) {
      saveCustomPos(customPos);
      attachMutationObserver();
    }
  }

  function resetDock() {
    customPos = null;
    saveCustomPos(null);
    attachMutationObserver();
    updatePosition();
  }

  // --- Mount & Teardown ---

  function mount() {
    if (!isFrameEligible()) return false;
    if (tornDown || !document.body) return false;
    const already = document.getElementById(HOST_ID);
    if (already && already === host) return true;
    if (already && already.parentNode) {
      try { already.parentNode.removeChild(already); } catch { /* ignore */ }
    }

    host = document.createElement('div');
    host.id = HOST_ID;
    // CRITICAL isolation rule: set data-agi18n-ignore BEFORE appending to document.body,
    // and never set role="button" or aria-haspopup on the outer host element.
    host.setAttribute('data-agi18n-ignore', 'true');
    host.style.position = 'fixed';
    syncHostZIndex();
    host.style.margin = '0';
    host.style.padding = '0';
    host.style.border = '0';
    host.style.background = 'transparent';
    host.style.overflow = 'visible';
    host.style.pointerEvents = 'auto';

    shadow = host.attachShadow({ mode: 'open' });
    const styleEl = el('style', '', buildCss());
    shadow.appendChild(styleEl);

    rootEl = el('div', 'ag-root');

    // Popover
    popoverEl = el('div', 'ag-popover');
    popoverEl.setAttribute('data-role', 'popover');
    popoverEl.hidden = true;

    const popHeader = el('div', 'ag-pop-header');
    popHeader.appendChild(el('span', 'ag-pop-title', 'Antigravity 用量'));
    const popActions = el('div', 'ag-pop-actions');
    redockBtnEl = el('button', 'ag-icon-btn');
    redockBtnEl.setAttribute('type', 'button');
    redockBtnEl.setAttribute('data-role', 'redock-btn');
    redockBtnEl.setAttribute('title', '恢复停靠到输入框');
    const redockIcon = el('span', 'ag-redock-icon');
    redockIcon.setAttribute('aria-hidden', 'true');
    redockBtnEl.appendChild(redockIcon);
    redockBtnEl.appendChild(el('span', '', '停靠'));
    redockBtnEl.hidden = customPos === null;
    addListener(redockBtnEl, 'click', () => resetDock());
    popActions.appendChild(redockBtnEl);

    const closeBtn = el('button', 'ag-icon-btn');
    closeBtn.setAttribute('type', 'button');
    closeBtn.setAttribute('data-role', 'close-btn');
    closeBtn.setAttribute('aria-label', '关闭');
    closeBtn.setAttribute('title', '关闭');
    const closeIcon = el('span', 'ag-close-icon');
    closeIcon.setAttribute('aria-hidden', 'true');
    closeBtn.appendChild(closeIcon);
    addListener(closeBtn, 'click', () => setPopoverOpen(false));
    popActions.appendChild(closeBtn);
    popHeader.appendChild(popActions);
    popoverEl.appendChild(popHeader);

    const tabsRow = el('div', 'ag-tabs');
    tabsRow.setAttribute('role', 'tablist');
    tabButtons = new Map();
    for (const [key, label] of TAB_META) {
      const btn = el('button', 'ag-tab', label);
      btn.setAttribute('type', 'button');
      btn.setAttribute('role', 'tab');
      btn.setAttribute('data-tab', key);
      btn.setAttribute('aria-selected', key === activeTab ? 'true' : 'false');
      addListener(btn, 'click', () => {
        activeTab = key;
        renderPopoverBody();
      });
      tabButtons.set(key, btn);
      tabsRow.appendChild(btn);
    }
    popoverEl.appendChild(tabsRow);

    popBodyEl = el('div', 'ag-body');
    popBodyEl.setAttribute('data-role', 'popover-body');
    popoverEl.appendChild(popBodyEl);
    rootEl.appendChild(popoverEl);

    // Capsule
    capsuleEl = el('div', 'ag-capsule');
    capsuleEl.setAttribute('data-role', 'capsule');

    dragHandleEl = el('button', 'ag-drag-handle');
    dragHandleEl.setAttribute('type', 'button');
    dragHandleEl.setAttribute('data-role', 'drag-handle');
    dragHandleEl.setAttribute('aria-label', '拖拽移动位置');
    dragHandleEl.setAttribute('title', '拖拽移动位置，双击重新停靠');
    const gripIcon = el('span', 'ag-grip-icon');
    gripIcon.setAttribute('aria-hidden', 'true');
    dragHandleEl.appendChild(gripIcon);
    addListener(dragHandleEl, 'pointerdown', startDrag);
    addListener(dragHandleEl, 'dblclick', () => resetDock());
    capsuleEl.appendChild(dragHandleEl);

    pillsBtnEl = el('button', 'ag-pills-btn');
    pillsBtnEl.setAttribute('type', 'button');
    pillsBtnEl.setAttribute('data-role', 'capsule-toggle');
    pillsBtnEl.setAttribute('aria-expanded', 'false');
    addListener(pillsBtnEl, 'click', () => {
      setPopoverOpen(!popoverOpen);
    });
    capsuleEl.appendChild(pillsBtnEl);
    rootEl.appendChild(capsuleEl);
    shadow.appendChild(rootEl);

    // Append AFTER data-agi18n-ignore="true" is set.
    document.body.appendChild(host);

    applyTheme();
    renderCapsule();
    updatePosition();
    syncTtlTimer();

    addListener(window, 'resize', () => scheduleLayout());
    addListener(window, 'pointermove', moveDrag);
    addListener(window, 'pointerup', endDrag);
    addListener(window, 'keydown', ev => {
      if (ev && ev.key === 'Escape' && popoverOpen) setPopoverOpen(false);
    });
    addListener(document, 'click', ev => {
      if (!popoverOpen || !host) return;
      const path = typeof ev?.composedPath === 'function' ? ev.composedPath() : null;
      if (Array.isArray(path)) {
        if (path.includes(host)) return;
      } else if (ev?.target === host || (typeof host.contains === 'function' && host.contains(ev.target))) {
        return;
      }
      setPopoverOpen(false);
    });

    addListener(document, 'visibilitychange', () => {
      if (tornDown || !host) return;
      if (document.hidden) {
        stopTtlTimer();
      } else {
        updateTtlInPlace();
        syncTtlTimer();
      }
    });

    if (typeof ResizeObserver === 'function') {
      try {
        resizeObserver = new ResizeObserver(() => scheduleLayout());
        if (observedAnchor) resizeObserver.observe(observedAnchor);
      } catch { resizeObserver = null; }
    }

    attachMutationObserver();

    return true;
  }

  function teardown() {
    if (tornDown) return;
    tornDown = true;
    popoverOpen = false;
    dragging = null;
    cancelScheduledLayout();
    stopTtlTimer();
    if (mutationObserver) {
      try { mutationObserver.disconnect(); } catch { /* ignore */ }
      mutationObserver = null;
      observerHasSubtree = null;
    }
    if (resizeObserver) {
      try { resizeObserver.disconnect(); } catch { /* ignore */ }
      resizeObserver = null;
    }
    observedAnchor = null;
    removeAllListeners();
    if (host && host.parentNode) {
      try { host.parentNode.removeChild(host); } catch { /* ignore */ }
    }
    const stray = document.getElementById(HOST_ID);
    if (stray && stray.parentNode) {
      try { stray.parentNode.removeChild(stray); } catch { /* ignore */ }
    }
    host = null;
    shadow = null;
    rootEl = null;
    capsuleEl = null;
    dragHandleEl = null;
    pillsBtnEl = null;
    cachePillEl = null;
    cacheDotEl = null;
    speedTtlValEl = null;
    speedTtlSubEl = null;
    popoverEl = null;
    popBodyEl = null;
    redockBtnEl = null;
    tabButtons.clear();
    if (window[GLOBAL_KEY] === api) {
      try { delete window[GLOBAL_KEY]; } catch { window[GLOBAL_KEY] = undefined; }
    }
  }

  function update(nextSnapshot) {
    if (tornDown || !nextSnapshot || typeof nextSnapshot !== 'object') return;
    if (nextSnapshot.enabled === false) {
      teardown();
      return;
    }
    snapshot = nextSnapshot;
    snapshotReceivedAtMs = Date.now();
    if (!host && document.body) mount();
    if (!host) return;
    applyTheme();
    renderCapsule();
    if (popoverOpen) renderPopoverBody();
    syncTtlTimer();
    scheduleLayout();
  }

  const api = {
    buildId: BUILD_ID,
    isMounted: () => Boolean(document.getElementById(HOST_ID)),
    update,
    teardown
  };

  window[GLOBAL_KEY] = api;

  if (document.body) {
    mount();
    return true;
  }
  domReadyListener = () => {
    domReadyListener = null;
    if (!tornDown) mount();
  };
  if (typeof document.addEventListener === 'function') {
    document.addEventListener('DOMContentLoaded', domReadyListener, { once: true });
  }
  return true;
})();
