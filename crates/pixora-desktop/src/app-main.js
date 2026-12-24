"use strict";

// ---------------------------------------------------------------------------
// Zoom menu, misc helpers
// ---------------------------------------------------------------------------
function openZoomMenu(ev, anchor) {
  if (!activeDoc()) return;
  ev.preventDefault(); ev.stopPropagation();
  const rect = anchor.getBoundingClientRect();
  const items = [{ label: t("status.zoom", "Масштаб") }];
  for (const pct of [25, 50, 100, 200, 400, 800]) {
    items.push({ labelText: pct + "%", icon: "zoom", checked: Math.abs(V.zoom * 100 - pct) < 0.5, onClick: () => { canvasDims(); zoomAt(pct / 100, V.w / 2, V.h / 2); } });
  }
  items.push({ sep: true }, { labelText: t("zoom.fit", "Вписать"), icon: "fit", shortcut: "Ctrl+0", onClick: zoomFit });
  showPopoverMenu(items, rect.left, rect.bottom + 5);
}
async function celSelect(layerId, frameId) {
  const doc = activeDoc(); if (!doc) return;
  S.ui.inspectorTab = "layer"; saveUi();
  await doAction(async () => {
    await api("frame/select", { document_id: doc.document_id, frame_id: frameId });
    await api("layer/select", { document_id: doc.document_id, layer_id: layerId });
  }, false);
  await refreshState(true);
}
function afterShortcutCommand(command) {
  if (command === "file.new") dialogNew();
  else if (command === "file.open") dialogOpen();
  else if (command === "file.save_as") dialogSaveAs();
  else if (command === "file.export") exportDialog();
  else if (command === "file.settings") settingsDialog();
  else if (command === "file.save") { S.recent.loaded = false; localToast(t("toast.saved", "Документ сохранён"), "success", 3000); }
}

// ---------------------------------------------------------------------------
// Click / context menu / change delegation
// ---------------------------------------------------------------------------
document.addEventListener("click", ev => {
  const trig = ev.target.closest && ev.target.closest(".menu-trigger");
  if (trig) { toggleMenu(trig.dataset.menu, trig); return; }
  const items = ev.target.closest && ev.target.closest("#menuRoot .menu-item");
  if (items) return;
  if (S.openMenu || S.ctxMenu) {
    if (!(ev.target.closest && ev.target.closest(".menu-popover"))) { closeMenu(); closeContextMenu(); }
  }
});
document.addEventListener("click", async ev => {
  const target = ev.target.closest && ev.target.closest("[data-action]");
  if (!target) return;
  const action = target.dataset.action;
  if (target.disabled) return;
  if (action === "tab-close") ev.stopPropagation();
  try {
    switch (action) {
      case "tab-activate": await tabActivate(target.dataset.doc); break;
      case "tab-close": tabCloseDialog(target.dataset.doc, target.dataset.modified === "1"); break;
      case "dialog-new": dialogNew(); break;
      case "dialog-open": await dialogOpen(); break;
      case "dialog-save-as": await dialogSaveAs(); break;
      case "dialog-export": exportDialog(); break;
      case "dialog-settings": settingsDialog(); break;
      case "dialog-recovery": await recoveryDialog(); break;
      case "dialog-shortcuts": shortcutsDialog(); break;
      case "dialog-about": aboutDialog(); break;
      case "open-cmdk": openCommandPalette(); break;
      case "toggle-ai": togglePanel("ai"); break;
      case "panel-toggle": togglePanel(target.dataset.panel); break;
      case "workspace-preset": applyWorkspacePreset(target.dataset.preset); break;
      case "toggle-section": {
        const key = target.dataset.section;
        if (["tools", "layers", "palette"].includes(key)) {
          S.ui.sections[key] = !S.ui.sections[key]; saveUi(); applyLayout(); scheduleCanvas(20);
        }
        break;
      }
      case "inspector-tab": setInspectorTab(target.dataset.tab); break;
      case "timeline-mode": setTimelineMode(target.dataset.mode); break;
      case "zoom-menu": openZoomMenu(ev, target); break;
      case "zoom-in": zoomStep(1.25); break;
      case "zoom-out": zoomStep(0.8); break;
      case "zoom-fit": zoomFit(); break;
      case "zoom-100": zoomReset(); break;
      case "toggle-grid": await toggleViewFlag("grid_visible"); break;
      case "toggle-onion": await toggleViewFlag("onion_enabled"); break;
      case "cmd": await runServerCommand(target.dataset.cmd); break;
      case "tool": await selectTool(target.dataset.tool); break;
      case "tool-option-set": {
        const key = target.dataset.key, value = target.dataset.value;
        if (activeDoc()) await doAction(() => api("tool/options", { [key]: value }));
        break;
      }
      case "layer-select": await layerSelect(target.dataset.id); break;
      case "layer-create": await layerCreate(target.dataset.kind || "image"); break;
      case "layer-duplicate": await layerDuplicate(target.dataset.id || ctx(activeDoc()).active_layer_id); break;
      case "layer-rename": {
        const layer = docLayers(activeDoc()).find(l => l.id === target.dataset.id);
        layerRenameDialog(target.dataset.id, layer ? layer.name : "");
        break;
      }
      case "layer-delete": layerDeleteDialog(target.dataset.id || ctx(activeDoc()).active_layer_id); break;
      case "layer-move": await layerMove(target.dataset.id, target.dataset.dir); break;
      case "layer-vis": await doAction(() => api("layer/visibility", { document_id: activeDoc().document_id, layer_id: target.dataset.id, visible: target.dataset.visible !== "1" })); break;
      case "layer-lock": await doAction(() => api("layer/properties", { document_id: activeDoc().document_id, layer_id: target.dataset.id, patch: { locked: target.dataset.locked !== "1" } })); break;
      case "palette-swap": await paletteSwap(); break;
      case "palette-select": await paletteSelect(Number(target.dataset.index), true); break;
      case "palette-add": await paletteAdd(); break;
      case "palette-remove": paletteRemoveDialog(S.snap.active_palette_entry); break;
      case "palette-edit": paletteEditDialog(Number(target.dataset.index), target.dataset.hex); break;
      case "frame-select": await frameSelect(target.dataset.id); break;
      case "frame-create": await frameCreate(); break;
      case "frame-duplicate": await frameDuplicate(); break;
      case "frame-delete": frameDeleteDialog(target.dataset.id || null); break;
      case "frame-duration-edit": frameDurationDialog(target.dataset.id, Number(target.dataset.ms) || 100); break;
      case "cel-select": await celSelect(target.dataset.layer, target.dataset.frame); break;
      case "tag-create": createTagDialog(); break;
      case "tag-delete": await doAction(() => api("tag/delete", { document_id: activeDoc().document_id, tag_id: target.dataset.id })); break;
      case "playback": await playbackOp(target.dataset.op, target.dataset.delta); break;
      case "sel-clear": await selectionClear(); break;
      case "sel-invert": await selectionInvert(); break;
      case "sel-delete": await handleSelectionDelete(); break;
      case "sel-move": await selectionMove(Number(target.dataset.dx) || 0, Number(target.dataset.dy) || 0); break;
      case "ai-takeover": aiTakeoverDialog(); break;
      case "ai-staged": await aiStagedPreview(); break;
      case "ai-undo": await aiUndo(); break;
      case "task-cancel": await taskCancel(target.dataset.id); break;
      case "copy-attach": copyText(target.dataset.copy || ""); break;
      case "recent-open": await openWorkspaceFile(target.dataset.root, target.dataset.path); break;
      case "recent-refresh": await loadRecent(true); if (!S.recent.error) localToast(t("toast.recent_refreshed", "Список документов обновлён"), "info", 2200); break;
      case "toast-dismiss": {
        if (target.dataset.server) { await toastPromise(api("toast/dismiss", { id: Number(target.dataset.server) })); await refreshState(false); }
        else { S.localToasts = S.localToasts.filter(x => String(x.id) !== target.dataset.id); renderToasts(); }
        break;
      }
      default: break;
    }
  } catch (e) { showError(e); }
});
document.addEventListener("contextmenu", ev => {
  const tgt = ev.target;
  if (!tgt || !tgt.closest) return;
  const layer = tgt.closest(".layer-item");
  if (layer) { openLayerContextMenu(ev, layer.dataset.id); return; }
  const tlLayer = tgt.closest(".tl-layer-head");
  if (tlLayer) { openLayerContextMenu(ev, tlLayer.dataset.id); return; }
  const frameHead = tgt.closest(".tl-frame-head");
  if (frameHead) { openFrameContextMenu(ev, frameHead.dataset.id, Number(frameHead.dataset.index)); return; }
  const cel = tgt.closest(".tl-cel");
  if (cel) { openFrameContextMenu(ev, cel.dataset.frame, null); return; }
  const sw = tgt.closest(".swatch");
  if (sw) { openPaletteContextMenu(ev, Number(sw.dataset.index), sw.dataset.hex); return; }
  const tab = tgt.closest(".tab");
  if (tab) { openTabContextMenu(ev, tab.dataset.doc, tab.dataset.modified === "1"); return; }
  const toolBtn = tgt.closest(".tool-btn");
  if (toolBtn) { openToolContextMenu(ev, toolBtn.dataset.tool); return; }
});
document.addEventListener("dblclick", ev => {
  const tgt = ev.target;
  if (!tgt || !tgt.closest) return;
  if (tgt.closest(".icon-btn")) return;
  const layer = tgt.closest(".layer-item");
  if (layer) {
    const doc = activeDoc(); if (!doc || aiBlocked(doc)) return;
    const l = docLayers(doc).find(x => x.id === layer.dataset.id);
    if (l) layerRenameDialog(l.id, l.name);
  }
});
document.addEventListener("input", ev => {
  const el = ev.target;
  if (!el || !el.matches || !el.matches("[data-sync]")) return;
  const key = el.dataset.sync;
  const scope = el.closest(".trange") || el.closest(".opt") || el.closest(".insp-card") || el.closest(".modal") || document;
  try { scope.querySelectorAll(`[data-sync="${CSS.escape(key)}"]`).forEach(other => { if (other !== el) other.value = el.value; }); } catch (_) {}
});
document.addEventListener("change", async ev => {
  const el = ev.target;
  const kind = el && el.dataset ? el.dataset.change : null;
  if (!kind) return;
  try {
    if (kind === "tool-opt") {
      const value = el.type === "checkbox" ? el.checked : (["size", "opacity", "tolerance"].includes(el.dataset.key) ? Number(el.value) : el.value);
      await api("tool/options", { [el.dataset.key]: value });
      await refreshState(true);
    } else if (kind === "palette-color") {
      if (!el.value) return;
      await doAction(() => api("palette/color", { document_id: activeDoc().document_id, foreground: el.dataset.fg === "1", hex: el.value.toUpperCase() }));
    } else if (kind === "playback-speed") {
      await api("playback/speed", { document_id: activeDoc().document_id, speed: Number(el.value) });
      await refreshState(false); await refreshCanvas();
    } else if (kind === "playback-mode") {
      await api("playback/mode", { document_id: activeDoc().document_id, mode: el.value });
      await refreshState(false);
      if (el.value === "loop_tag" && activeDoc()) await doAction(() => api("playback/play", { document_id: activeDoc().document_id }));
    } else if (kind === "view-flag") {
      if (el.dataset.key === "onion_enabled" && activeDoc()) {
        await api("view/update", { document_id: activeDoc().document_id, patch: { onion_enabled: el.checked } });
        await refreshState(false); await refreshCanvas();
      }
    } else if (kind === "frame-duration") {
      const doc = activeDoc(); const fid = ctx(doc).active_frame_id;
      if (!fid) return;
      await api("frame/duration", { document_id: doc.document_id, frame_id: fid, duration_ms: Number(el.value) });
      await refreshState(true);
    } else if (kind === "layer-rename") {
      await api("layer/rename", { document_id: activeDoc().document_id, layer_id: el.dataset.id, name: el.value });
      await refreshState(true);
    } else if (kind === "layer-opacity") {
      await api("layer/opacity", { document_id: activeDoc().document_id, layer_id: el.dataset.id, opacity: Number(el.value) });
      await refreshState(true);
    } else if (kind === "layer-blend") {
      await api("layer/blend", { document_id: activeDoc().document_id, layer_id: el.dataset.id, blend_mode: el.value });
      await refreshState(true);
    } else if (kind === "layer-vis") {
      await api("layer/visibility", { document_id: activeDoc().document_id, layer_id: el.dataset.id, visible: el.checked });
      await refreshState(true);
    } else if (kind === "layer-lock") {
      await api("layer/properties", { document_id: activeDoc().document_id, layer_id: el.dataset.id, patch: { locked: el.checked } });
      await refreshState(true);
    } else if (kind === "layer-prop") {
      await api("layer/properties", { document_id: activeDoc().document_id, layer_id: el.dataset.id, patch: { [el.dataset.key]: el.checked } });
      await refreshState(true);
    }
  } catch (e) { showError(e); await refreshState(true).catch(() => {}); }
});

// ---------------------------------------------------------------------------
// Keyboard shortcuts
// ---------------------------------------------------------------------------
window.addEventListener("keydown", async ev => {
  const target = ev.target;
  const typing = !!(target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT" || target.isContentEditable));
  if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && !ev.shiftKey && String(ev.key).toLowerCase() === "k") {
    if (S.modal) return;
    ev.preventDefault();
    if (S.cmdk) closeCommandPalette(); else openCommandPalette();
    return;
  }
  if (S.cmdk) { if (ev.key === "Escape") { ev.preventDefault(); closeCommandPalette(); } return; }
  if (S.modal) { if (ev.key === "Escape") { closeModal(); ev.preventDefault(); } return; }
  if (ev.key === "Escape" && (S.openMenu || S.ctxMenu)) { closeMenu(); closeContextMenu(); ev.preventDefault(); return; }
  if (typing && ev.key === "Enter" && target && target.matches && target.matches("input[data-change]")) {
    // Commit inline Inspector / panel fields on Enter (change fires on blur).
    ev.preventDefault(); target.blur(); return;
  }
  if (typing) return;
  if (target && (target.tagName === "BUTTON" || target.tagName === "A") && (ev.key === " " || ev.key === "Enter")) return;
  if (target && target.classList && target.classList.contains("tab") && (ev.key === "Enter" || ev.key === " ")) {
    ev.preventDefault(); tabActivate(target.dataset.doc); return;
  }
  if ((ev.ctrlKey || ev.metaKey) && ev.altKey && ["1", "2", "3"].includes(ev.key)) {
    ev.preventDefault(); applyWorkspacePreset(["drawing", "animation", "ai"][Number(ev.key) - 1]); return;
  }
  if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && ["+", "=", "-", "_", "0"].includes(ev.key)) {
    if (!activeDoc()) return;
    ev.preventDefault();
    if (ev.key === "0") zoomFit(); else if (ev.key === "+" || ev.key === "=") zoomStep(1.25); else zoomStep(0.8);
    return;
  }
  if (ev.key === "?") { ev.preventDefault(); shortcutsDialog(); return; }
  let key = ev.key;
  let combo = "";
  if (ev.ctrlKey || ev.metaKey) combo += "Ctrl+";
  if (ev.shiftKey && key.length === 1) combo += "Shift+";
  if (key === " ") key = "Space"; else if (key.length === 1) key = key.toUpperCase();
  combo += key;
  ev.preventDefault();
  if (ev.key === "Escape" && (gestureActive || gestureStarting)) {
    if (gestureStartPromise) { try { await gestureStartPromise; } catch (_) {} }
    await stopGestureInput();
  }
  try {
    const res = await api("key", { key: combo });
    if (res && res.handled) {
      await refreshState(true);
      if (res.command) afterShortcutCommand(res.command);
    } else if (res && res.command === "dialog.close") closeModal();
    else await refreshState(false);
  } catch (e) {
    if (e && e.code === "SAVE_PATH_REQUIRED") {
      // Ctrl+S on an unsaved document falls back to Save As; drop the
      // controller's error toast so only the positive save confirmation remains.
      await dismissServerToastsByCode("SAVE_PATH_REQUIRED");
      try { await refreshState(false); } catch (_) {}
      await dialogSaveAs();
    } else showError(e);
  }
});

// ---------------------------------------------------------------------------
// Polling and startup
// ---------------------------------------------------------------------------
setInterval(async () => {
  if (!token || S.modal || gestureActive || S.cmdk) return;
  const ae = document.activeElement;
  if (ae && (ae.tagName === "INPUT" || ae.tagName === "TEXTAREA" || ae.tagName === "SELECT")) return;
  try {
    const prevDoc = activeDoc();
    const snap = await api("poll", {});
    if (!snap) return;
    const prevRev = prevDoc ? prevDoc.info.revision : null;
    const prevFrame = prevDoc ? ctx(prevDoc).active_frame_id : null;
    const prevDocId = prevDoc ? prevDoc.document_id : null;
    const prevCount = (snap.tabs || []).length;
    applySnapshot(snap);
    const doc = activeDoc();
    const newRev = doc ? doc.info.revision : null;
    const newFrame = doc ? ctx(doc).active_frame_id : null;
    if (doc && (prevDocId !== doc.document_id || V.pendingFitDoc === doc.document_id || newRev !== prevRev || newFrame !== prevFrame || prevCount !== (snap.tabs || []).length || (doc.playback && doc.playback.playback && doc.playback.playback.status === "playing"))) {
      await refreshCanvas();
    }
  } catch (e) { /* poll errors are shown only on user actions */ }
}, 400);

(async function boot() {
  if (!token) {
    document.body.innerHTML = '<div style="padding:24px;font-family:sans-serif">Missing access token. Open the URL printed by <code>pixora-desktop</code> (it contains <code>#token=...</code>).</div>';
    return;
  }
  try {
    loadPathThumbs();
    bindSplitters();
    bindCanvasEvents();
    const tabsScrollEl = $("tabsScroll");
    if (tabsScrollEl) tabsScrollEl.addEventListener("wheel", ev => {
      if (tabsScrollEl.scrollWidth <= tabsScrollEl.clientWidth || Math.abs(ev.deltaY) <= Math.abs(ev.deltaX)) return;
      ev.preventDefault();
      tabsScrollEl.scrollLeft += ev.deltaY;
    }, { passive: false });
    const app = $("app"); if (app) app.dataset.workspace = S.ui.preset;
    applyLayout();
    await refreshState(true);
    if (!activeDoc()) { await loadRecent(); }
  } catch (e) {
    showError(e);
    const welcome = $("welcomeScreen");
    welcome.classList.remove("hidden");
    welcome.innerHTML = `<div class="welcome-empty"><span class="welcome-empty-art">${icon("warning")}</span><b>Pixora</b><p>${esc(fmtError(e))}</p></div>`;
  }
})();
