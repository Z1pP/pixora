"use strict";

// ---------------------------------------------------------------------------
// Layout, workspace presets, resizable panels
// ---------------------------------------------------------------------------
function applyLayout() {
  const shell = $("studioWork"), work = $("workArea"); if (!shell || !work) return;
  const totalW = Math.max(420, shell.clientWidth || (window.innerWidth - 16));
  const SPLIT = 6;
  const coll = { ...S.ui.collapsed };
  // At narrow widths the left sidebar yields space automatically; it stays
  // accessible from View / Command Palette / the workspace menu.
  if (totalW < 820) coll.left = true;
  const left = coll.left ? 0 : clamp(S.ui.left, 224, Math.min(390, totalW * 0.25));
  const rightAvail = Math.max(280, totalW - (coll.left ? 0 : left) - (coll.left ? 0 : SPLIT));
  const centerMin = rightAvail < 760 ? 300 : 340;
  let insp = coll.inspector ? 0 : clamp(S.ui.inspector, 236, Math.min(380, rightAvail * 0.36));
  let ai = coll.ai ? 0 : clamp(S.ui.ai, 220, Math.min(380, rightAvail * 0.32));
  const fixed = () => (insp ? insp + SPLIT : 0) + (ai ? ai + SPLIT : 0);
  if (rightAvail - fixed() < centerMin && !coll.ai) { coll.ai = true; ai = 0; }
  if (rightAvail - fixed() < centerMin && !coll.inspector) { coll.inspector = true; insp = 0; }
  S.effCollapsed = coll;
  shell.style.setProperty("--left-w", Math.round(left) + "px");
  shell.style.setProperty("--split-left", coll.left ? "0px" : SPLIT + "px");
  work.style.setProperty("--insp-w", Math.round(insp) + "px");
  work.style.setProperty("--split-insp", coll.inspector ? "0px" : SPLIT + "px");
  work.style.setProperty("--ai-w", Math.round(ai) + "px");
  work.style.setProperty("--split-ai", coll.ai ? "0px" : SPLIT + "px");
  $("leftSidebar").classList.toggle("hidden", coll.left);
  $("inspectorPanel").classList.toggle("hidden", coll.inspector);
  $("aiActivityPanel").classList.toggle("hidden", coll.ai);
  const sl = shell.querySelector('.v-splitter[data-resize="left"]');
  const si = work.querySelector('.v-splitter[data-resize="inspector"]');
  const sa = work.querySelector('.v-splitter[data-resize="ai"]');
  if (sl) sl.hidden = coll.left;
  if (si) si.hidden = coll.inspector;
  if (sa) sa.hidden = coll.ai;
  const tl = $("timelinePanel");
  const mode = S.ui.timelineMode || "compact";
  if (tl) tl.dataset.mode = mode;
  const tlmode = mode === "collapsed" ? 38 : clamp(S.ui.timeline || 184, 128, 460);
  shell.style.setProperty("--timeline-h", tlmode + "px");
  const hr = $("timelineResizer"); if (hr) hr.classList.toggle("hidden", mode === "collapsed");
  const aiBtn = $("btnAiToggle"); if (aiBtn) aiBtn.classList.toggle("active", !coll.ai && !!activeDoc());
  // collapsed section states
  for (const key of ["tools", "layers", "palette"]) {
    const panel = $(key + "Panel");
    if (panel) panel.classList.toggle("is-collapsed", !S.ui.sections[key]);
    const btn = panel && panel.querySelector(".panel-collapse");
    if (btn) { btn.title = S.ui.sections[key] ? t("panel.collapse", "Свернуть раздел") : t("panel.expand", "Развернуть раздел"); btn.setAttribute("aria-expanded", String(!!S.ui.sections[key])); }
  }
  document.querySelectorAll("#timelineModes [data-mode]").forEach(btn => btn.classList.toggle("active", btn.dataset.mode === S.ui.timelineMode));
}
function applyWorkspacePreset(name, silent = false) {
  if (!PRESETS[name]) return;
  const p = PRESETS[name];
  S.ui.preset = name;
  S.ui.left = p.left; S.ui.inspector = p.inspector; S.ui.ai = p.ai;
  S.ui.timeline = p.timeline; S.ui.timelineMode = p.timelineMode;
  S.ui.collapsed = { ...p.collapsed };
  saveUi();
  const app = $("app"); if (app) app.dataset.workspace = name;
  applyLayout();
  renderWorkspaceSwitch();
  renderAll();
  scheduleCanvas(30);
  setTimeout(() => { if (activeDoc()) scheduleCanvas(0); }, 240);
  if (!silent) localToast(t("toast.workspace", "Рабочая среда") + ": " + t("workspace." + name, name), "info", 2200);
}
function resetLayout() {
  const sections = { ...S.ui.sections };
  S.ui = defaultUi();
  S.ui.sections = sections;
  saveUi();
  const app = $("app"); app.dataset.workspace = S.ui.preset;
  applyLayout();
  renderWorkspaceSwitch();
  renderAll();
  scheduleCanvas(30);
  setTimeout(() => { if (activeDoc()) scheduleCanvas(0); }, 240);
  localToast(t("toast.layout_reset", "Раскладка сброшена"), "success", 2400);
}
function togglePanel(panel) {
  if (panel === "inspector") { S.ui.collapsed.inspector = !S.ui.collapsed.inspector; if (!S.ui.collapsed.inspector) S.ui.inspector = Math.max(S.ui.inspector, 280); }
  else if (panel === "ai") { S.ui.collapsed.ai = !S.ui.collapsed.ai; if (!S.ui.collapsed.ai) S.ui.ai = Math.max(S.ui.ai, 248); }
  else if (panel === "left") { S.ui.collapsed.left = !S.ui.collapsed.left; }
  saveUi(); applyLayout();
  // If responsive auto-collapse immediately hides a panel the user just opened,
  // collapse the next secondary panel so the requested panel stays usable.
  if (panel === "ai" && !S.ui.collapsed.ai && S.effCollapsed.ai) {
    S.ui.collapsed.inspector = true; saveUi(); applyLayout();
  }
  renderWorkspaceSwitch();
  renderAll();
  scheduleCanvas(30);
}
function updateResize(ev, state) {
  const dx = ev.clientX - state.x, dy = ev.clientY - state.y;
  if (state.kind === "left") S.ui.left = clamp(state.start + dx, 224, 390);
  else if (state.kind === "inspector") S.ui.inspector = clamp(state.start - dx, 236, 380);
  else if (state.kind === "ai") S.ui.ai = clamp(state.start - dx, 220, 380);
  else if (state.kind === "timeline") {
    S.ui.timeline = clamp(state.start - dy, 128, 460);
    if (S.ui.timelineMode === "collapsed") S.ui.timelineMode = S.ui.timeline > 230 ? "expanded" : "compact";
  }
  applyLayout();
}
function bindSplitters() {
  document.querySelectorAll(".v-splitter, .h-splitter").forEach(el => {
    el.addEventListener("pointerdown", ev => {
      if (ev.button !== 0) return;
      const kind = el.dataset.resize;
      if (kind !== "timeline" && (S.effCollapsed[kind] || (kind === "left" && S.effCollapsed.left))) return;
      ev.preventDefault();
      el.classList.add("dragging");
      if (kind === "timeline") $("timelinePanel").classList.add("resizing");
      el.setPointerCapture && el.setPointerCapture(ev.pointerId);
      const state = { kind, x: ev.clientX, y: ev.clientY, start: kind === "inspector" || kind === "ai" || kind === "timeline" ? S.ui[kind === "inspector" ? "inspector" : kind === "ai" ? "ai" : "timeline"] : S.ui.left };
      let raf = 0;
      const move = e => {
        if (raf) return;
        raf = requestAnimationFrame(() => { raf = 0; updateResize(e, state); });
      };
      const up = () => {
        el.classList.remove("dragging");
        $("timelinePanel").classList.remove("resizing");
        el.removeEventListener("pointermove", move);
        el.removeEventListener("pointerup", up);
        el.removeEventListener("pointercancel", up);
        saveUi();
        if (kind === "timeline") renderTimelineModes();
        scheduleCanvas(0);
      };
      el.addEventListener("pointermove", move);
      el.addEventListener("pointerup", up);
      el.addEventListener("pointercancel", up);
    });
    el.addEventListener("dblclick", () => {
      const kind = el.dataset.resize;
      if (kind === "timeline") { S.ui.timelineMode = S.ui.timelineMode === "expanded" ? "compact" : "expanded"; S.ui.timeline = S.ui.timelineMode === "expanded" ? 306 : 218; saveUi(); applyLayout(); renderTimelineModes(); renderAll(); scheduleCanvas(20); setTimeout(() => { if (activeDoc()) scheduleCanvas(0); }, 240); }
      else if (kind === "inspector" || kind === "ai" || kind === "left") {
        S.ui[kind] = kind === "left" ? 288 : kind === "inspector" ? 292 : 248; saveUi(); applyLayout(); scheduleCanvas(0);
      }
    });
  });
}

// ---------------------------------------------------------------------------
// Thumbnail queue (real document/frame previews via document/export_preview)
// ---------------------------------------------------------------------------
function pathKeyOf(rootId, path) { return `${rootId || ""}:${path || ""}`; }
function docThumbKey(doc) { return `doc:${doc.document_id}:${doc.info.revision}`; }
function frameThumbKey(doc, frameId) { return `frame:${doc.document_id}:${doc.info.revision}:${frameId}`; }
function thumbIdentity(key) {
  const parts = String(key).split(":");
  if (parts[0] === "frame") return `frame:${parts[1]}:${parts[3] || ""}`;
  return `doc:${parts[1] || ""}`;
}
function pruneThumbCache() {
  const keys = Object.keys(S.thumbs);
  if (keys.length <= 260) return;
  const used = new Set();
  try { document.querySelectorAll("[data-thumb-key]").forEach(el => used.add(el.getAttribute("data-thumb-key"))); } catch (_) {}
  let remove = keys.length - 200;
  for (const key of keys) {
    if (remove <= 0) break;
    if (used.has(key)) continue;
    delete S.thumbs[key];
    remove -= 1;
  }
}
// Preview thumbnails are debounced and coalesced per document/frame so that
// rapid drawing on a 24-frame document never queues 24 previews per revision.
function enqueueThumb(key, params, pathKey = null) {
  if (!token || !params || !params.document_id) return;
  if (S.thumbs[key] || S.thumbPending.has(key)) return;
  const identity = thumbIdentity(key);
  const isFrame = !!(params.params && params.params.target === "frame");
  S.thumbDesired.set(identity, { key, params, pathKey, identity });
  // Drop not-yet-started stale previews of the same frame/document immediately.
  if (S.thumbQueue.length) {
    const kept = [];
    for (const queued of S.thumbQueue) {
      if (queued.identity === identity) S.thumbPending.delete(queued.key);
      else kept.push(queued);
    }
    S.thumbQueue = kept;
  }
  const previous = S.thumbTimers.get(identity);
  if (previous) clearTimeout(previous);
  // Document previews refresh shortly after edits; frame thumbnails wait for a
  // longer idle window so strokes never trigger 24 preview renders per revision.
  const delay = isFrame ? 650 : 220;
  S.thumbTimers.set(identity, setTimeout(() => { S.thumbTimers.delete(identity); flushThumbDesired(identity); }, delay));
}
function flushThumbDesired(identity) {
  const job = S.thumbDesired.get(identity);
  if (!job) return;
  S.thumbDesired.delete(identity);
  if (S.thumbs[job.key] || S.thumbPending.has(job.key)) return;
  const kept = [];
  for (const queued of S.thumbQueue) {
    if (queued.identity === identity) S.thumbPending.delete(queued.key);
    else kept.push(queued);
  }
  S.thumbQueue = kept;
  S.thumbPending.add(job.key);
  S.thumbQueue.push(job);
  pumpThumbQueue();
}
async function pumpThumbQueue() {
  if (S.thumbBusy) return;
  S.thumbBusy = true;
  while (S.thumbQueue.length) {
    // Avoid racing the user's export/staged preview with background thumbnails.
    if (S.modal) { await sleep(140); continue; }
    const job = S.thumbQueue.shift();
    try {
      let res = null;
      for (let attempt = 0; attempt < 5; attempt++) {
        res = await api("document/export_preview", { document_id: job.params.document_id, params: job.params.params });
        if (res && !res.superseded) break;
        await sleep(28);
      }
      if (res && res.preview_png_base64) {
        const url = "data:image/png;base64," + res.preview_png_base64;
        S.thumbs[job.key] = url;
        if (job.pathKey) S.pathThumbs[job.pathKey] = url;
        updateThumbNodes(job.key, job.pathKey);
        pruneThumbCache();
      }
    } catch (_) { /* thumbnails are non-critical */ }
    S.thumbPending.delete(job.key);
  }
  S.thumbBusy = false;
}
const THUMB_STORAGE_KEY = "pixora.thumbs.v2";
function loadPathThumbs() {
  try {
    const saved = JSON.parse(localStorage.getItem(THUMB_STORAGE_KEY) || "{}");
    if (saved && typeof saved === "object") {
      for (const [key, val] of Object.entries(saved)) {
        if (typeof val === "string" && val.startsWith("data:image/png;base64,")) S.pathThumbs[key] = val;
      }
    }
  } catch (_) {}
}
function persistPathThumbs() {
  try {
    const entries = Object.entries(S.pathThumbs).filter(([, val]) => typeof val === "string" && val.length < 160000);
    while (entries.length > 18) entries.shift();
    localStorage.setItem(THUMB_STORAGE_KEY, JSON.stringify(Object.fromEntries(entries)));
  } catch (_) {}
}
function updateThumbNodes(key, pathKey) {
  const url = S.thumbs[key] || (pathKey && S.pathThumbs[pathKey]);
  if (!url) return;
  try {
    document.querySelectorAll(`[data-thumb-key="${CSS.escape(key)}"]`).forEach(img => { if (img.tagName === "IMG") img.src = url; });
    if (pathKey) {
      document.querySelectorAll(`[data-path-thumb="${CSS.escape(pathKey)}"]`).forEach(img => { if (img.tagName === "IMG") img.src = url; });
      if (S.pathThumbs[pathKey] === url) persistPathThumbs();
    }
  } catch (_) {}
}
function thumbImgHtml(key, pathKey, params, fallbackIcon) {
  const cached = S.thumbs[key] || (pathKey && S.pathThumbs[pathKey]);
  if (params) enqueueThumb(key, params, pathKey);
  const attrs = `data-thumb-key="${esc(key)}"${pathKey ? ` data-path-thumb="${esc(pathKey)}"` : ""}`;
  return `<img ${attrs}${cached ? ` src="${cached}"` : ""} alt="">${icon(fallbackIcon || "image", "thumb-fallback")}`;
}

// ---------------------------------------------------------------------------
// Canvas View
// ---------------------------------------------------------------------------
function canvasDims() {
  const wrap = $("canvasWrap");
  const dpr = Math.max(1, Math.min(2, window.devicePixelRatio || 1));
  V.dpr = dpr;
  const w = Math.max(64, wrap.clientWidth || 640);
  const h = Math.max(64, wrap.clientHeight || 420);
  V.w = Math.max(64, Math.min(4096, Math.round(w * dpr)));
  V.h = Math.max(64, Math.min(4096, Math.round(h * dpr)));
}
function scheduleCanvas(delay = 16) {
  const now = Date.now();
  if (canvasTimer && now - canvasScheduledAt < delay) return;
  clearTimeout(canvasTimer);
  canvasScheduledAt = now;
  canvasTimer = setTimeout(() => { canvasTimer = null; refreshCanvas().catch(showError); }, delay);
}
async function refreshCanvas(attempt = 0) {
  const doc = activeDoc();
  const canvasEl = $("canvasImg");
  if (!doc) {
    canvasRequestSeq += 1;
    canvasEl.width = 1; canvasEl.height = 1;
    canvasEl.style.width = "1px"; canvasEl.style.height = "1px";
    return;
  }
  const wrap = $("canvasWrap");
  if (!wrap || wrap.clientWidth < 2 || wrap.clientHeight < 2) return;
  canvasDims();
  if (V.pendingFitDoc === doc.document_id) {
    V.pendingFitDoc = null;
    V.fitted.add(doc.document_id);
    const fit = fitViewValues(doc);
    V.zoom = fit.zoom; V.panX = fit.panX; V.panY = fit.panY;
    syncSnapshotView();
  }
  const params = {
    document_id: doc.document_id,
    zoom: V.zoom, pan_x: V.panX, pan_y: V.panY,
    viewport_width: V.w, viewport_height: V.h,
    grid_visible: doc.view.grid_visible,
    onion_enabled: doc.view.onion_enabled,
    staged_preview: doc.view.staged_preview,
    current_tool: doc.view.current_tool
  };
  if (V.cursor) { params.cursor_x = V.cursor.x; params.cursor_y = V.cursor.y; }
  const seq = ++canvasRequestSeq;
  const frame = await apiFrame("canvas_raw", params);
  if (seq !== canvasRequestSeq) return;
  if (!frame) {
    if (attempt < 4 && activeDoc() && activeDoc().document_id === doc.document_id) return refreshCanvas(attempt + 1);
    scheduleCanvas(10);
    return;
  }
  const res = frame.meta;
  lastCanvas = res;
  V.zoom = res.zoom; V.panX = res.pan_x; V.panY = res.pan_y;
  syncSnapshotView();
  if (canvasEl.width !== res.width) canvasEl.width = res.width;
  if (canvasEl.height !== res.height) canvasEl.height = res.height;
  const context2d = canvasEl.getContext("2d", { alpha: false });
  if (context2d) context2d.putImageData(new ImageData(frame.pixels, res.width, res.height), 0, 0);
  canvasEl.style.width = Math.round(res.width / (V.dpr || 1)) + "px";
  canvasEl.style.height = Math.round(res.height / (V.dpr || 1)) + "px";
  renderBanner();
  renderStatus();
}
function screenPoint(ev) {
  const wrap = $("canvasWrap");
  const rect = wrap.getBoundingClientRect();
  const sx = (ev.clientX - rect.left) * (V.w / Math.max(1, rect.width));
  const sy = (ev.clientY - rect.top) * (V.h / Math.max(1, rect.height));
  return { x: sx, y: sy };
}
function canvasCoord(ev) {
  const p = screenPoint(ev);
  return { x: Math.floor((p.x - V.panX) / V.zoom), y: Math.floor((p.y - V.panY) / V.zoom) };
}
function modifiers(ev) { return { shift: !!ev.shiftKey, alt: !!ev.altKey, ctrl: !!ev.ctrlKey }; }
function clampZoom(value) { return Math.max(0.125, Math.min(64, value)); }
function zoomAt(value, ax, ay) {
  const next = clampZoom(value);
  if (!Number.isFinite(next) || Math.abs(next - V.zoom) < 1e-9) return;
  const cx = (ax - V.panX) / V.zoom;
  const cy = (ay - V.panY) / V.zoom;
  V.zoom = next;
  V.panX = ax - cx * next;
  V.panY = ay - cy * next;
  scheduleCanvas(0);
  renderStatus();
}
function zoomStep(factor) {
  if (!activeDoc()) return;
  canvasDims();
  zoomAt(V.zoom * factor, V.w / 2, V.h / 2);
}
function fitViewValues(doc) {
  canvasDims();
  const cw = Math.max(1, doc.info.canvas.width);
  const ch = Math.max(1, doc.info.canvas.height);
  const dpr = V.dpr || 1;
  const sidePad = 28 * dpr, topInset = 54 * dpr, bottomInset = 26 * dpr;
  const availW = Math.max(32, V.w - sidePad * 2), availH = Math.max(32, V.h - topInset - bottomInset);
  const z = Math.min(availW / cw, availH / ch);
  const zoom = clampZoom(z > 0 ? z : 1);
  return {
    zoom,
    panX: Math.round(sidePad + (availW - cw * zoom) / 2),
    panY: Math.round(topInset + (availH - ch * zoom) / 2)
  };
}
function syncSnapshotView() {
  const doc = activeDoc();
  if (!doc || !doc.view) return;
  doc.view.zoom = V.zoom; doc.view.pan_x = V.panX; doc.view.pan_y = V.panY;
  doc.view.viewport_width = V.w; doc.view.viewport_height = V.h;
}
function zoomFit() {
  const doc = activeDoc();
  if (!doc) return;
  const fit = fitViewValues(doc);
  V.zoom = fit.zoom; V.panX = fit.panX; V.panY = fit.panY;
  V.fitted.add(doc.document_id); V.pendingFitDoc = null;
  syncSnapshotView();
  scheduleCanvas(0);
  renderStatus();
}
function zoomReset() {
  if (!activeDoc()) return;
  canvasDims();
  V.zoom = 1;
  V.panX = Math.round(24 * (V.dpr || 1));
  V.panY = Math.round(24 * (V.dpr || 1));
  syncSnapshotView();
  scheduleCanvas(0);
  renderStatus();
}
function queueGestureMove(docId, p, mods) {
  pendingMove = { docId, p, mods };
  if (!gestureLoop) gestureLoop = runGestureLoop().finally(() => { gestureLoop = null; });
}
async function runGestureLoop() {
  while (pendingMove && gestureActive) {
    const move = pendingMove;
    pendingMove = null;
    try { await api("pointer/move", { document_id: move.docId, screen_x: move.p.x, screen_y: move.p.y, modifiers: move.mods }); }
    catch (e) { showError(e); gestureActive = false; pendingMove = null; break; }
    if (!gestureActive) break;
    if (canvasTimer) { clearTimeout(canvasTimer); canvasTimer = null; }
    try { await refreshCanvas(); } catch (e) { showError(e); }
  }
}
async function stopGestureInput() {
  gestureActive = false; gestureStarting = false; pendingMove = null; pendingStartMove = null;
  if (canvasTimer) { clearTimeout(canvasTimer); canvasTimer = null; }
  const loop = gestureLoop;
  if (loop) { try { await loop; } catch (_) {} }
}
function bindCanvasEvents() {
  $("canvasWrap").addEventListener("mousedown", async ev => {
    const doc = activeDoc();
    if (!doc) return;
    if (ev.target.closest && ev.target.closest(".canvas-toolbar")) return;
    if (ev.button === 2) return;
    ev.preventDefault();
    $("canvasWrap").focus();
    const p = screenPoint(ev);
    if (ev.button === 1 || (ev.button === 0 && (ev.altKey || (doc.view.current_tool === "zoom" && ev.ctrlKey)))) {
      panDrag = { x: p.x, y: p.y, panX: V.panX, panY: V.panY };
      return;
    }
    if (ev.button !== 0) return;
    const c = canvasCoord(ev);
    V.cursor = c;
    const docId = doc.document_id;
    gestureStarting = true;
    pendingStartMove = null;
    const startPromise = (async () => {
      await api("pointer/down", { document_id: docId, screen_x: p.x, screen_y: p.y, modifiers: modifiers(ev) });
      gestureStarting = false;
      gestureActive = true;
      if (pendingStartMove) {
        const move = pendingStartMove; pendingStartMove = null;
        queueGestureMove(docId, move.p, move.mods);
      } else scheduleCanvas(0);
    })();
    gestureStartPromise = startPromise;
    try { await startPromise; }
    catch (e) { gestureStarting = false; pendingStartMove = null; showError(e); }
    finally { if (gestureStartPromise === startPromise) gestureStartPromise = null; }
  });
  window.addEventListener("mousemove", ev => {
    const doc = activeDoc();
    if (!doc) return;
    const wrap = $("canvasWrap");
    if (panDrag) {
      const p = screenPoint(ev);
      V.panX = panDrag.panX + (p.x - panDrag.x);
      V.panY = panDrag.panY + (p.y - panDrag.y);
      scheduleCanvas(16);
      return;
    }
    if (!wrap || !wrap.offsetParent) return;
    const rect = wrap.getBoundingClientRect();
    if (ev.clientX < rect.left || ev.clientX > rect.right || ev.clientY < rect.top || ev.clientY > rect.bottom) {
      if (ev.buttons === 0 && statusCursor) { statusCursor = ""; renderStatus(); }
      return;
    }
    if (ev.target && ev.target.closest && ev.target.closest(".canvas-toolbar")) return;
    const c = canvasCoord(ev);
    V.cursor = c;
    statusCursor = c.x + ", " + c.y;
    renderStatus();
    if (gestureStarting) { pendingStartMove = { p: screenPoint(ev), mods: modifiers(ev) }; return; }
    if (gestureActive) { queueGestureMove(doc.document_id, screenPoint(ev), modifiers(ev)); return; }
    scheduleCanvas(120);
  });
  window.addEventListener("mouseup", async ev => {
    const doc = activeDoc();
    if (panDrag) { panDrag = null; return; }
    if ((!gestureActive && !gestureStarting) || !doc) return;
    if (gestureStartPromise) { try { await gestureStartPromise; } catch (_) {} }
    if (!gestureActive) return;
    await stopGestureInput();
    const wrap = $("canvasWrap");
    const rect = wrap.getBoundingClientRect();
    const sx = (ev.clientX - rect.left) * (V.w / Math.max(1, rect.width));
    const sy = (ev.clientY - rect.top) * (V.h / Math.max(1, rect.height));
    try {
      await api("pointer/up", { document_id: doc.document_id, screen_x: sx, screen_y: sy, modifiers: modifiers(ev) });
      await refreshState(true);
    } catch (e) { showError(e); await refreshState(true); }
  });
  $("canvasWrap").addEventListener("wheel", ev => {
    const doc = activeDoc();
    if (!doc) return;
    if (ev.target.closest && ev.target.closest(".canvas-toolbar")) return;
    ev.preventDefault();
    const p = screenPoint(ev);
    const factor = ev.deltaY < 0 ? 1.15 : 1 / 1.15;
    const newZoom = clampZoom(V.zoom * factor);
    const cx = (p.x - V.panX) / V.zoom;
    const cy = (p.y - V.panY) / V.zoom;
    V.zoom = newZoom;
    V.panX = p.x - cx * newZoom;
    V.panY = p.y - cy * newZoom;
    scheduleCanvas(0);
  }, { passive: false });
  $("canvasWrap").addEventListener("contextmenu", ev => {
    if (!activeDoc()) return;
    if (ev.target.closest && ev.target.closest(".canvas-toolbar")) return;
    ev.preventDefault();
    openCanvasContextMenu(ev);
  });
  $("canvasWrap").addEventListener("mouseleave", () => { if (!gestureActive) { statusCursor = ""; V.cursor = null; renderStatus(); } });
  window.addEventListener("resize", () => { applyLayout(); if (activeDoc()) scheduleCanvas(60); });
}
