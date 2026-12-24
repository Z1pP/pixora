"use strict";

const UI_STORAGE_KEY = "pixora.ui.v2";
const PRESETS = {
  drawing: { left: 288, inspector: 292, ai: 248, timeline: 218, timelineMode: "compact", collapsed: { left: false, inspector: false, ai: false } },
  animation: { left: 288, inspector: 292, ai: 248, timeline: 306, timelineMode: "expanded", collapsed: { left: false, inspector: false, ai: true } },
  ai: { left: 268, inspector: 280, ai: 344, timeline: 198, timelineMode: "compact", collapsed: { left: false, inspector: false, ai: false } }
};
function clamp(v, lo, hi) { return Math.max(lo, Math.min(hi, v)); }
function defaultUi() {
  const p = PRESETS.drawing;
  return {
    preset: "drawing", left: p.left, inspector: p.inspector, ai: p.ai, timeline: p.timeline, timelineMode: p.timelineMode,
    collapsed: { ...p.collapsed }, sections: { tools: true, layers: true, palette: true }, inspectorTab: "document"
  };
}
function loadUi() {
  const base = defaultUi();
  try {
    const raw = localStorage.getItem(UI_STORAGE_KEY);
    if (!raw) return base;
    const saved = JSON.parse(raw);
    if (!saved || typeof saved !== "object") return base;
    if (PRESETS[saved.preset]) base.preset = saved.preset;
    for (const key of ["left", "inspector", "ai", "timeline"]) {
      if (Number.isFinite(saved[key])) base[key] = saved[key];
    }
    if (["compact", "expanded", "collapsed"].includes(saved.timelineMode)) base.timelineMode = saved.timelineMode;
    if (saved.collapsed && typeof saved.collapsed === "object") {
      for (const key of ["left", "inspector", "ai"]) if (typeof saved.collapsed[key] === "boolean") base.collapsed[key] = saved.collapsed[key];
    }
    if (saved.sections && typeof saved.sections === "object") {
      for (const key of ["tools", "layers", "palette"]) if (typeof saved.sections[key] === "boolean") base.sections[key] = saved.sections[key];
    }
    if (["document", "layer", "frame", "selection", "tool"].includes(saved.inspectorTab)) base.inspectorTab = saved.inspectorTab;
  } catch (_) {}
  return base;
}
function saveUi() { try { localStorage.setItem(UI_STORAGE_KEY, JSON.stringify(S.ui)); } catch (_) {} }

const S = {
  snap: null, snapKey: null, strings: {}, localToasts: [], modal: null, cmdk: null, ctxMenu: null, openMenu: null,
  ui: loadUi(), effCollapsed: { left: false, inspector: false, ai: false },
  recent: { loading: false, loaded: false, entries: [], error: null },
  thumbs: {}, pathThumbs: {}, thumbQueue: [], thumbPending: new Set(), thumbDesired: new Map(), thumbTimers: new Map(), thumbBusy: false,
  lastWelcomeHtml: null, lastRecentFetch: 0, lastActiveTab: null, lastLayerKey: null, tlView: null
};
let V = { docId: null, zoom: 4, panX: 32, panY: 32, w: 640, h: 480, cursor: null, dpr: 1, onionInit: false, fitted: new Set(), pendingFitDoc: null };
let lastCanvas = null;
let gestureActive = false;
let gestureStarting = false;
let pendingStartMove = null;
let pendingMove = null;
let gestureLoop = null;
let gestureStartPromise = null;
let canvasRequestSeq = 0;
let exportPreviewSeq = 0;
let stagedPreviewSeq = 0;
let panDrag = null;
let canvasTimer = null;
let canvasScheduledAt = 0;
let statusCursor = "";
let toolbarPending = false;
const token = (() => {
  const hash = new URLSearchParams(location.hash.slice(1));
  if (hash.get("token")) return hash.get("token");
  return new URLSearchParams(location.search).get("token") || "";
})();

function $(id) { return document.getElementById(id); }
function esc(v) {
  return String(v == null ? "" : v).replace(/[&<>"']/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}
function language() { return (S.snap && S.snap.settings && S.snap.settings.language) || "ru"; }
function t(key, fallback) {
  if (S.strings && S.strings[key]) return S.strings[key];
  const table = UI_TEXT[language()] || UI_TEXT.ru;
  if (table[key]) return table[key];
  return fallback || key;
}
function fmtError(e) { return (e && (e.localized_message || e.message)) || String(e || "error"); }
function activeDoc() { return S.snap && S.snap.document ? S.snap.document : null; }
function docLayers(doc) { return (doc && doc.layers && doc.layers.layers) || []; }
function timelineFrames(doc) { return (doc && doc.timeline && doc.timeline.frames) || []; }
function timelineTags(doc) { return (doc && doc.timeline && doc.timeline.tags) || []; }
function timelineCels(doc) { return (doc && doc.timeline && doc.timeline.cels) || []; }
function ctx(doc) { return (doc && doc.context && doc.context.context) || {}; }
function leaseInfo(v) {
  if (!v) return null;
  if (v.holder) return { kind: v.holder.kind, transaction_id: v.holder.transaction_id, label: v.holder.label, expires_at: v.holder.expires_at };
  return v;
}
function aiBlocked(doc) {
  const lease = leaseInfo(doc && doc.info && doc.info.lease);
  return !!(lease && lease.kind !== "ui");
}
function commandInfo(id) {
  const list = (S.snap && S.snap.commands) || [];
  return list.find(c => c.id === id) || null;
}
function commandEnabled(id) { const c = commandInfo(id); return !!(c && c.enabled); }
function icon(name, cls = "") { return `<svg class="ico ${esc(cls)}" aria-hidden="true"><use href="#i-${name}"></use></svg>`; }
function fmtBytes(n) {
  const v = Number(n) || 0;
  if (v < 1024) return v + " B";
  if (v < 1024 * 1024) return (v / 1024).toFixed(v < 10240 ? 1 : 0) + " KB";
  return (v / (1024 * 1024)).toFixed(1) + " MB";
}
function fmtDate(ms) {
  const n = Number(ms) || 0;
  if (!n) return "";
  try {
    const d = new Date(n);
    const opts = { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" };
    if (d.getFullYear() !== new Date().getFullYear()) opts.year = "numeric";
    return new Intl.DateTimeFormat(language() === "ru" ? "ru-RU" : "en-US", opts).format(d);
  } catch (_) { return new Date(n).toLocaleString(); }
}
function fmtClock(ms) {
  const n = Number(ms) || 0;
  if (!n) return "";
  try { return new Intl.DateTimeFormat(language() === "ru" ? "ru-RU" : "en-US", { hour: "2-digit", minute: "2-digit" }).format(new Date(n)); } catch (_) { return ""; }
}
function hexToRgb(hex) {
  const m = /^#?([0-9a-f]{6})/i.exec(String(hex || ""));
  if (!m) return null;
  const n = parseInt(m[1], 16);
  return { r: (n >> 16) & 255, g: (n >> 8) & 255, b: n & 255 };
}
function sleep(ms) { return new Promise(r => setTimeout(r, ms)); }

async function api(name, params = {}) {
  const res = await fetch("/api/" + name, {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-Pixora-Token": token },
    body: JSON.stringify(params || {})
  });
  let json;
  try { json = await res.json(); } catch (_) { throw { code: "HTTP_" + res.status, message: "Invalid server response" }; }
  if (!res.ok) throw (json && json.error) || { code: "HTTP_" + res.status, message: "HTTP error " + res.status };
  if (!json.ok) throw json.error || { code: "INTERNAL_ERROR", message: "Unknown error" };
  return json.data;
}
async function apiFrame(name, params = {}) {
  const res = await fetch("/api/" + name, {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-Pixora-Token": token },
    body: JSON.stringify(params || {})
  });
  const contentType = res.headers.get("content-type") || "";
  if (!res.ok || !contentType.startsWith("application/octet-stream")) {
    let json = null;
    try { json = await res.json(); } catch (_) {}
    if (json && json.ok === true && json.data && json.data.superseded) return null;
    if (json && json.ok === false && json.error) throw json.error;
    throw { code: "HTTP_" + res.status, message: "Invalid frame response" };
  }
  const buffer = await res.arrayBuffer();
  if (buffer.byteLength < 4) throw { code: "INTERNAL_ERROR", message: "Empty frame response" };
  const metaLen = new DataView(buffer).getUint32(0);
  if (4 + metaLen > buffer.byteLength) throw { code: "INTERNAL_ERROR", message: "Truncated frame metadata" };
  const meta = JSON.parse(new TextDecoder("utf-8").decode(new Uint8Array(buffer, 4, metaLen)));
  const pixelBytes = meta.width * meta.height * 4;
  if (4 + metaLen + pixelBytes > buffer.byteLength) throw { code: "INTERNAL_ERROR", message: "Truncated frame pixels" };
  return { meta, pixels: new Uint8ClampedArray(buffer, 4 + metaLen, pixelBytes) };
}
const TOAST_ICONS = { success: "check-circle", error: "close-circle", warning: "warning", warn: "warning", info: "info" };
function localToast(message, tone = "info", ttl = 5200) {
  const id = Date.now() + Math.random();
  S.localToasts.push({ id, message, tone });
  if (S.localToasts.length > 6) S.localToasts.splice(0, S.localToasts.length - 6);
  setTimeout(() => { S.localToasts = S.localToasts.filter(x => x.id !== id); renderToasts(); }, ttl);
  renderToasts();
}
function showError(e) { localToast(fmtError(e), "error", 6000); }
async function dismissServerToastsByCode(code) {
  try {
    const snap = await api("state", {});
    const toasts = (snap && snap.toasts) || [];
    for (const toast of toasts) {
      if (toast.code === code) { try { await api("toast/dismiss", { id: toast.id }); } catch (_) {} }
    }
  } catch (_) {}
}
async function doAction(fn, redraw = true) {
  try { const r = await fn(); if (redraw) await refreshState(true); return r; }
  catch (e) { showError(e); return null; }
}

// ---------------------------------------------------------------------------
// Settings/theme and snapshot application
// ---------------------------------------------------------------------------
function applyTheme() {
  if (!S.snap) return;
  const settings = S.snap.settings || {};
  let theme = settings.theme || "dark";
  if (theme === "system") theme = (window.matchMedia && window.matchMedia("(prefers-color-scheme: light)").matches) ? "light" : "dark";
  if (theme !== "dark" && theme !== "light") theme = "dark";
  document.documentElement.dataset.theme = theme;
  document.documentElement.classList.toggle("high-contrast", !!settings.high_contrast);
  document.documentElement.classList.toggle("reduce-motion", !!settings.reduce_motion);
  document.documentElement.classList.toggle("large-targets", !!settings.large_targets);
  document.documentElement.style.fontSize = (16 * (settings.ui_scale || 1)) + "px";
  document.documentElement.lang = settings.language || "ru";
}
async function refreshState(redrawCanvas = true) {
  const snap = await api("state", {});
  applySnapshot(snap);
  if (redrawCanvas) await refreshCanvas();
}
function snapshotKey(snap) {
  if (!snap || typeof snap !== "object" || Array.isArray(snap)) return JSON.stringify(snap);
  const copy = Object.assign({}, snap);
  delete copy.counters;
  delete copy.cache;
  return JSON.stringify(copy);
}
function applySnapshot(snap) {
  const nextKey = snapshotKey(snap);
  if (S.snap && S.snapKey === nextKey) {
    S.snap = snap; S.strings = snap.strings || {};
    return;
  }
  S.snapKey = nextKey;
  const previousDoc = activeDoc();
  const previousSelection = previousDoc ? !!((previousDoc.selection && previousDoc.selection.selection) || {}).non_empty : false;
  S.snap = snap;
  S.strings = snap.strings || {};
  applyTheme();
  const doc = activeDoc();
  if (doc) {
    if (V.docId !== doc.document_id) {
      V.docId = doc.document_id;
      V.zoom = (doc.view && doc.view.zoom) || 4;
      V.panX = (doc.view && doc.view.pan_x != null) ? doc.view.pan_x : 32;
      V.panY = (doc.view && doc.view.pan_y != null) ? doc.view.pan_y : 32;
      V.w = (doc.view && doc.view.viewport_width) || 640;
      V.h = (doc.view && doc.view.viewport_height) || 480;
      S.ui.inspectorTab = "document";
      // First activation in this UI session: center the canvas with Fit on the
      // first render (keeps the toolbar clear and avoids a tiny top-left doc).
      if (!V.fitted.has(doc.document_id)) V.pendingFitDoc = doc.document_id;
    }
    const selectionNonEmpty = !!((doc.selection && doc.selection.selection) || {}).non_empty;
    if (selectionNonEmpty && !previousSelection && previousDoc && previousDoc.document_id === doc.document_id && S.ui.inspectorTab === "document") {
      S.ui.inspectorTab = "selection";
    }
  } else {
    V.docId = null;
    S.lastWelcomeHtml = null;
    if (previousDoc) S.recent.loaded = false;
  }
  applyStaticI18n();
  renderAll();
  if (previousDoc && doc && previousDoc.document_id === doc.document_id) {
    const revChanged = previousDoc.info.revision !== doc.info.revision;
    if (revChanged && !gestureActive) scheduleCanvas(10);
  }
}
function applyStaticI18n() {
  document.querySelectorAll("[data-i18n]").forEach(el => {
    const key = el.getAttribute("data-i18n");
    const value = t(key, el.textContent);
    if (value) el.textContent = value;
  });
  document.querySelectorAll("[data-i18n-title]").forEach(el => {
    const key = el.getAttribute("data-i18n-title");
    const value = t(key, el.getAttribute("title") || "");
    if (value) el.setAttribute("title", value);
  });
}
