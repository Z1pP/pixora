"use strict";

// ---------------------------------------------------------------------------
// Core UI actions (shared by panels, menus, context menus and command palette)
// ---------------------------------------------------------------------------
function setInspectorTab(tab, reveal = false) {
  if (!["document", "layer", "frame", "selection", "tool"].includes(tab)) return;
  S.ui.inspectorTab = tab; saveUi();
  if (reveal && S.ui.collapsed.inspector) { S.ui.collapsed.inspector = false; saveUi(); applyLayout(); renderWorkspaceSwitch(); }
  renderInspector();
}
async function selectTool(tool) {
  try { await api("tool/select", { tool }); await refreshState(true); }
  catch (e) { showError(e); }
}
async function toggleViewFlag(key) {
  const doc = activeDoc(); if (!doc) return;
  await doAction(() => api("view/update", { document_id: doc.document_id, patch: { [key]: !doc.view[key] } }));
}
async function runServerCommand(id, args = {}) {
  if (id === "file.new") { dialogNew(); return null; }
  if (id === "file.open") { await dialogOpen(); return null; }
  if (id === "file.save_as") { await dialogSaveAs(); return null; }
  if (id === "file.export") { exportDialog(); return null; }
  if (id === "file.settings") { settingsDialog(); return null; }
  if (id === "selection.delete_content") { await handleSelectionDelete(); return null; }
  if (id === "file.save") {
    const doc = activeDoc(); if (!doc) return null;
    if (!doc.info.source_path) { await dialogSaveAs(); return null; }
  }
  try {
    const res = await api("command", { command: id, args });
    await refreshState(true);
    if (id === "file.save") {
      const doc = activeDoc();
      localToast(t("toast.saved", "Документ сохранён") + (doc && doc.info && doc.info.title ? ": " + doc.info.title : ""), "success");
      S.recent.loaded = false;
    }
    return res;
  } catch (e) { showError(e); return null; }
}
function refreshCommandMeta() {
  // Commands are executed via the server registry; no local state to sync here.
}

// Layers
function orderedLayers(doc, topFirst = false) {
  const list = [...docLayers(doc)].sort((a, b) => (a.order || 0) - (b.order || 0));
  return topFirst ? list.reverse() : list;
}
function layerSiblings(doc, layer) {
  return docLayers(doc).filter(l => (l.parent_id || null) === (layer.parent_id || null)).sort((a, b) => (a.order || 0) - (b.order || 0));
}
async function layerSelect(id) {
  const doc = activeDoc(); if (!doc) return;
  S.ui.inspectorTab = "layer"; saveUi();
  await doAction(() => api("layer/select", { document_id: doc.document_id, layer_id: id }), false);
  await refreshState(true);
}
async function layerCreate(kind = "image") {
  const doc = activeDoc(); if (!doc) return;
  S.ui.inspectorTab = "layer"; saveUi();
  const res = await doAction(() => api("layer/create", { document_id: doc.document_id, kind, name: kind === "group" ? (language() === "ru" ? "Группа" : "Group") : undefined }));
  if (res) localToast(t("toast.layer_created", "Слой создан"), "success", 2600);
}
async function layerDuplicate(id) {
  const doc = activeDoc(); if (!doc) return;
  S.ui.inspectorTab = "layer"; saveUi();
  const res = await doAction(() => api("layer/duplicate", { document_id: doc.document_id, layer_id: id }));
  if (res) localToast(t("toast.layer_duplicated", "Слой дублирован"), "success", 2600);
}
function layerRenameDialog(id, currentName) {
  const doc = activeDoc(); if (!doc || !id) return;
  openModal("rename_layer", t("action.rename", "Rename layer"), `<label class="field"><span>${esc(t("option.name", "Name"))}</span><input name="name" type="text" maxlength="128" value="${esc(currentName || "")}" required></label>`, async d => {
    await api("layer/rename", { document_id: activeDoc().document_id, layer_id: id, name: d.name });
    closeModal(); await refreshState(true);
  }, t("action.rename", "Rename"), false, "pencil");
}
function layerDeleteDialog(id, name) {
  const doc = activeDoc(); if (!doc || !id) return;
  confirmDialog(t("panel.confirm", "Confirmation"), t("layers.delete_confirm", "Удалить слой и его содержимое? Действие можно отменить через Undo."), async () => {
    await doAction(() => api("layer/delete", { document_id: activeDoc().document_id, layer_id: id, confirm: true }));
    localToast(t("toast.layer_deleted", "Слой удалён"), "success", 2600);
  });
}
async function layerMove(id, dir) {
  const doc = activeDoc(); if (!doc) return;
  const layer = docLayers(doc).find(l => l.id === id); if (!layer) return;
  const siblings = layerSiblings(doc, layer);
  const idx = siblings.findIndex(l => l.id === id);
  let target = dir === "up" ? idx + 1 : idx - 1;
  target = clamp(target, 0, siblings.length - 1);
  if (target === idx) return;
  const params = { document_id: doc.document_id, layer_id: id, index: target };
  if (layer.parent_id) params.parent_id = layer.parent_id;
  await doAction(() => api("layer/move", params));
}
async function layerMoveInto(id, parentId, out = false) {
  const doc = activeDoc(); if (!doc) return;
  const params = { document_id: doc.document_id, layer_id: id };
  if (!out && parentId) params.parent_id = parentId;
  await doAction(() => api("layer/move", params));
}

// Frames, playback, tags
async function frameSelect(id) {
  const doc = activeDoc(); if (!doc) return;
  S.ui.inspectorTab = "frame"; saveUi();
  await doAction(() => api("frame/select", { document_id: doc.document_id, frame_id: id }), false);
  await refreshState(true);
}
async function selectFrameQuietly(docId, frameId) {
  if (!frameId) return;
  try { await api("frame/select", { document_id: docId, frame_id: frameId }); } catch (_) {}
}
async function frameCreate() {
  const doc = activeDoc(); if (!doc) return;
  try {
    const res = await api("frame/create", { document_id: doc.document_id });
    await selectFrameQuietly(doc.document_id, res && (res.frame_id || res.new_frame_id));
    S.ui.inspectorTab = "frame"; saveUi();
    await refreshState(true);
  } catch (e) { showError(e); }
}
async function frameDuplicate() {
  const doc = activeDoc(); if (!doc) return;
  const fid = ctx(doc).active_frame_id;
  try {
    const res = await api("frame/duplicate", { document_id: doc.document_id, source_frame: fid ? { frame_id: fid } : {}, mode: "auto" });
    // Select the new copy so the next stroke edits it rather than the source frame.
    await selectFrameQuietly(doc.document_id, res && (res.frame_id || res.new_frame_id));
    S.ui.inspectorTab = "frame"; saveUi();
    await refreshState(true);
  } catch (e) { showError(e); }
}
function frameDeleteDialog(id, index) {
  const doc = activeDoc(); if (!doc) return;
  const fid = id || ctx(doc).active_frame_id; if (!fid) return;
  confirmDialog(t("panel.confirm", "Confirmation"), t("dialog.confirm_delete_frame", "Удалить кадр и его cel’ы? Действие можно отменить через Undo."), async () => {
    await doAction(() => api("frame/delete", { document_id: activeDoc().document_id, frame_id: fid, confirm: true }));
    localToast(t("toast.frame_deleted", "Кадр удалён"), "success", 2600);
  });
}
function frameDurationDialog(id, currentMs) {
  const doc = activeDoc(); if (!doc) return;
  const fid = id || ctx(doc).active_frame_id; if (!fid) return;
  openModal("frame_duration", t("timeline.frame_duration", "Длительность кадра, мс"), `<label class="field"><span>${esc(t("properties.duration", "Duration, ms"))}</span><input name="duration_ms" type="number" min="1" max="65535" value="${currentMs || 100}" required></label>`, async d => {
    await api("frame/duration", { document_id: activeDoc().document_id, frame_id: fid, duration_ms: Number(d.duration_ms) });
    closeModal(); await refreshState(true);
  }, t("action.apply", "Apply"), false, "timeline");
}
async function playbackOp(op, delta) {
  const doc = activeDoc(); if (!doc) return;
  if (op === "play") await doAction(() => api("playback/play", { document_id: doc.document_id }));
  else if (op === "pause") await doAction(() => api("playback/pause", { document_id: doc.document_id }));
  else if (op === "stop") await doAction(() => api("playback/stop", { document_id: doc.document_id }));
  else if (op === "step") await doAction(() => api("playback/step", { document_id: doc.document_id, delta: Number(delta) }));
}
function createTagDialog(startIndex = null) {
  const doc = activeDoc(); if (!doc) return;
  const frames = timelineFrames(doc);
  if (!frames.length) return;
  let idx = startIndex;
  if (idx == null || idx < 0) {
    const fid = ctx(doc).active_frame_id;
    idx = Math.max(0, frames.findIndex(f => f.frame_id === fid));
  }
  const maxIdx = Math.max(0, frames.length - 1);
  idx = clamp(Number(idx) || 0, 0, maxIdx);
  const dirs = (S.snap && S.snap.directions) || ["forward", "reverse", "ping_pong", "ping_pong_reverse"];
  // Frame numbers are 1-based in the UI (#1..#N); the API uses 0-based indexes.
  openModal("create_tag", t("action.create_tag", "Create tag"), `
    <label class="field"><span>${esc(t("option.name", "Name"))}</span><input name="name" type="text" maxlength="64" value="tag" required></label>
    <div class="modal-split">
      <label class="field"><span>${esc(t("timeline.tag_start", "Start"))} (#)</span><input name="start" type="number" min="1" max="${frames.length}" value="${idx + 1}" required></label>
      <label class="field"><span>${esc(t("timeline.tag_end", "End"))} (#)</span><input name="end" type="number" min="1" max="${frames.length}" value="${idx + 1}" required></label>
      <label class="field"><span>${esc(t("timeline.tag_direction", "Direction"))}</span><select name="direction">${dirs.map(v => `<option>${esc(v)}</option>`).join("")}</select></label>
      <label class="field"><span>${esc(t("timeline.tag_repeat", "Repeat"))}</span><input name="repeat" type="number" min="0" max="65535" value="0"></label>
    </div>`,
    async d => {
      const start = Number(d.start), end = Number(d.end);
      await api("tag/create", { document_id: activeDoc().document_id, name: d.name, start_frame_index: start - 1, end_frame_index: end - 1, direction: d.direction, repeat: Number(d.repeat) || 0, color: "#9875F5" });
      closeModal(); await refreshState(true);
    }, t("action.create_tag", "Create"), false, "tag");
}

// Palette
async function paletteSwap() { const doc = activeDoc(); if (!doc) return; await doAction(() => api("palette/swap", { document_id: doc.document_id })); }
async function paletteSelect(index, foreground = true) {
  const doc = activeDoc(); if (!doc) return;
  await doAction(() => api("palette/select", { document_id: doc.document_id, index, foreground }), false);
  await refreshState(true);
}
async function paletteAdd() {
  const doc = activeDoc(); if (!doc) return;
  const fg = ctx(doc).foreground; let hex = (fg && fg.hex) || "#9875F5FF";
  if (hex.length === 7) hex += "FF";
  try {
    if (!doc.palette) {
      await api("palette/create", { document_id: doc.document_id, name: t("panel.palette", "Palette"), entries: [{ hex }], activate: true });
    } else {
      await api("palette/add", { document_id: doc.document_id, hex });
    }
    await refreshState(true);
  } catch (e) { showError(e); }
}
function paletteRemoveDialog(index) {
  const doc = activeDoc(); if (!doc || index == null) return;
  const idx = index != null ? index : S.snap.active_palette_entry;
  confirmDialog(t("panel.confirm", "Confirmation"), t("dialog.confirm_remove_color", "Удалить запись палитры? Действие можно отменить через Undo."), async () => {
    await doAction(() => api("palette/remove", { document_id: activeDoc().document_id, index: idx, confirm: true }));
  });
}
function paletteEditDialog(index, hex) {
  const doc = activeDoc(); if (!doc || index == null) return;
  const rgb = String(hex || "#000000").slice(0, 7).toLowerCase();
  openModal("palette_color", t("palette.edit", "Изменить цвет…") + " #" + index, `
    <div class="row" style="gap:10px;align-items:center">
      <input name="hex" type="color" value="${esc(rgb)}" style="width:54px;height:40px;padding:2px;border-radius:9px;background:var(--bg-app);border:1px solid var(--border);cursor:pointer">
      <div class="muted" style="font-size:.7rem;line-height:1.5">${esc(language() === "ru" ? "Цвет записи палитры сохраняется через set_palette_color; для indexed-документов он применяется к пикселям с этим индексом." : "The entry color is saved via set_palette_color; indexed documents update pixels using this index.")}</div>
    </div>`, async d => {
    await api("palette/set_color", { document_id: activeDoc().document_id, index, hex: String(d.hex || rgb).toUpperCase() });
    closeModal(); await refreshState(true);
  }, t("action.apply", "Apply"), false, "palette");
}

// Selection
async function selectionClear() { const doc = activeDoc(); if (!doc) return; await doAction(() => api("selection/clear", { document_id: doc.document_id })); }
async function selectionInvert() { const doc = activeDoc(); if (!doc) return; await doAction(() => api("selection/invert", { document_id: doc.document_id })); }
async function selectionMove(dx, dy) { const doc = activeDoc(); if (!doc) return; await doAction(() => api("selection/move", { document_id: doc.document_id, dx, dy })); }
async function handleSelectionDelete() {
  const doc = activeDoc();
  const sel = (doc && doc.selection && doc.selection.selection) || {};
  if (!doc || !sel.non_empty) return;
  confirmDialog(t("panel.confirm", "Confirmation"), t("dialog.confirm_delete_selection", "Удалить содержимое выделения? Действие можно отменить через Undo."), async () => {
    await doAction(() => api("selection/delete_content", { document_id: doc.document_id, confirm: true }));
  });
}

// Tabs / documents
async function tabActivate(id) {
  if (!id || (S.snap && S.snap.active_document_id === id)) { setInspectorTab("document"); return; }
  await doAction(() => api("document/activate", { document_id: id }));
}
function tabCloseDialog(id, modified) {
  if (modified) {
    confirmDialog(t("panel.confirm", "Confirmation"), t("dialog.confirm_close_discard", "Закрыть документ и отбросить несохранённые изменения?"), async () => {
      await doAction(() => api("document/close", { document_id: id, discard: true }));
    });
  } else doAction(() => api("document/close", { document_id: id }));
}
function closeOtherTabsDialog(activeId) {
  const others = ((S.snap && S.snap.tabs) || []).filter(tab => tab.document_id !== activeId);
  if (!others.length) return;
  const anyModified = others.some(tab => tab.modified);
  const run = async () => {
    for (const tab of others) {
      try { await api("document/close", { document_id: tab.document_id, discard: true }); } catch (_) {}
    }
    await refreshState(true);
  };
  if (anyModified) confirmDialog(t("panel.confirm", "Confirmation"), t("action.close_others", "Закрыть другие") + "? " + t("dialog.confirm_close_discard", "Закрыть документ и отбросить несохранённые изменения?"), run);
  else run();
}
async function closeSavedTabs() {
  const activeId = S.snap && S.snap.active_document_id;
  const saved = ((S.snap && S.snap.tabs) || []).filter(tab => !tab.modified && tab.document_id !== activeId);
  for (const tab of saved) { try { await api("document/close", { document_id: tab.document_id }); } catch (_) {} }
  await refreshState(true);
}
async function openWorkspaceFile(rootId, path) {
  try {
    await api("document/open", { path, root_id: rootId || undefined });
    closeModal();
    S.recent.loaded = false;
    await refreshState(true);
  } catch (e) { showError(e); }
}

// AI
function aiTakeoverDialog() {
  const doc = activeDoc(); if (!doc) return;
  confirmDialog(t("panel.confirm", "Confirmation"), t("ai.takeover_confirm", "Забрать управление? Незакоммиченные изменения AI будут потеряны."), async () => {
    await doAction(() => api("ai/takeover", { document_id: activeDoc().document_id }));
  });
}
async function aiStagedPreview() {
  const active = activeDoc(); if (!active) return;
  const docId = active.document_id;
  const seq = ++stagedPreviewSeq;
  try {
    const res = await api("ai/staged_preview", { document_id: docId });
    if (seq === stagedPreviewSeq && activeDoc() && activeDoc().document_id === docId && res && !res.superseded && res.preview_png_base64) {
      openModal("staged", t("ai.staged", "AI staged preview"), `<p class="muted">${esc(t("ai.staged", "AI staged preview"))} · ${esc(res.transaction_id || "")}</p><img class="preview-img" src="data:image/png;base64,${res.preview_png_base64}" alt="AI staged preview">`, null, null, true, "sparkles");
    } else if (res && res.superseded) {
      // A newer preview request superseded this one; ignore quietly.
    }
  } catch (e) { if (seq === stagedPreviewSeq) showError(e); }
}
async function aiUndo() { const doc = activeDoc(); if (!doc) return; await doAction(() => api("ai/undo", { document_id: doc.document_id })); }
async function taskCancel(id) { await doAction(() => api("ai/cancel_task", { task_id: id })); }

function copyText(text) {
  const done = () => localToast(t("toast.copied", "Скопировано в буфер обмена"), "success", 2200);
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(text).then(done).catch(() => fallbackCopy(text) && done());
  } else if (fallbackCopy(text)) done();
}
function fallbackCopy(text) {
  try {
    const ta = document.createElement("textarea");
    ta.value = text; ta.style.position = "fixed"; ta.style.opacity = "0"; document.body.appendChild(ta); ta.select();
    const ok = document.execCommand("copy"); ta.remove(); return ok;
  } catch (_) { return false; }
}

// Recent documents (Welcome screen)
async function loadRecent(force = false) {
  if (S.recent.loading) return;
  if (!force && S.recent.loaded) return;
  S.recent.loading = true;
  S.lastRecentFetch = Date.now();
  try {
    const res = await api("recent/list", {});
    S.recent.entries = (res && res.entries) || [];
    S.recent.error = null;
  } catch (e) { S.recent.error = fmtError(e); }
  S.recent.loading = false;
  S.recent.loaded = true;
  renderStart();
}

// ---------------------------------------------------------------------------
// Menu bar, context menus, command palette
// ---------------------------------------------------------------------------
function closeMenu() {
  S.openMenu = null;
  const root = $("menuRoot"); if (root) root.innerHTML = "";
  document.querySelectorAll(".menu-trigger").forEach(btn => btn.setAttribute("aria-expanded", "false"));
}
function closeContextMenu() {
  S.ctxMenu = null;
  const root = $("contextMenuRoot"); if (root) root.innerHTML = "";
}
function positionPopover(pop, x, y) {
  pop.style.left = "0px"; pop.style.top = "0px"; pop.style.visibility = "hidden"; pop.style.display = "block";
  const w = pop.offsetWidth, h = pop.offsetHeight;
  const left = clamp(x, 6, Math.max(6, window.innerWidth - w - 6));
  const top = clamp(y, 6, Math.max(6, window.innerHeight - h - 6));
  pop.style.left = left + "px"; pop.style.top = top + "px"; pop.style.visibility = "visible";
}
function renderMenuMarkup(items) {
  return items.map((it, i) => {
    if (it.sep) return `<div class="menu-sep"></div>`;
    if (it.label) return `<div class="menu-label">${esc(it.label)}</div>`;
    return `<button class="menu-item ${it.danger ? "danger" : ""}" data-menu-item="${i}" role="menuitem" ${it.disabled ? "disabled" : ""} title="${esc(it.disabled ? (it.reason || "") : "")}">
      ${it.icon ? icon(it.icon, "mi-ico") : `<span class="mi-ico">${it.checked ? icon("check") : ""}</span>`}
      <span class="mi-label">${esc(it.labelText || "")}</span>
      ${it.checked && it.icon ? `<span class="mi-check">${icon("check")}</span>` : ""}
      ${it.shortcut ? `<kbd>${esc(it.shortcut)}</kbd>` : ""}
      ${it.hint ? `<span class="mi-sub">${esc(it.hint)}</span>` : ""}
    </button>`;
  }).join("");
}
function showPopoverMenu(items, x, y, menuId = null) {
  closeContextMenu(); closeMenu();
  if (menuId) S.openMenu = { id: menuId, items };
  else S.ctxMenu = { items };
  const root = $("contextMenuRoot");
  root.innerHTML = `<div class="menu-popover ctx-menu" role="menu">${renderMenuMarkup(items)}</div>`;
  root.querySelectorAll("[data-menu-item]").forEach(btn => {
    btn.addEventListener("click", () => {
      const item = items[Number(btn.dataset.menuItem)];
      closeContextMenu();
      if (item && !item.disabled && item.onClick) item.onClick();
    });
  });
  const pop = root.firstElementChild;
  positionPopover(pop, x, y);
  return pop;
}
function toggleMenu(id, trigger) {
  if (S.openMenu && S.openMenu.id === id) { closeMenu(); return; }
  closeContextMenu(); closeMenu();
  const items = menuItems(id);
  S.openMenu = { id, items };
  const root = $("menuRoot");
  root.innerHTML = `<div class="menu-popover" role="menu">${renderMenuMarkup(items)}</div>`;
  if (trigger) trigger.setAttribute("aria-expanded", "true");
  root.querySelectorAll("[data-menu-item]").forEach(btn => {
    btn.addEventListener("click", () => {
      const item = items[Number(btn.dataset.menuItem)];
      closeMenu();
      if (item && !item.disabled && item.onClick) item.onClick();
    });
  });
  const pop = root.firstElementChild;
  const rect = trigger.getBoundingClientRect();
  positionPopover(pop, rect.left, rect.bottom + 5);
}
function menuItems(id) {
  const doc = activeDoc();
  const blocked = aiBlocked(doc);
  const hasDoc = !!doc;
  const activeLayer = doc ? docLayers(doc).find(l => l.id === ctx(doc).active_layer_id) : null;
  const layers = doc ? docLayers(doc) : [];
  const layerLocked = !!(activeLayer && (activeLayer.locked || activeLayer.background));
  const layerSiblingsList = activeLayer ? layerSiblings(doc, activeLayer) : [];
  const layerIndex = activeLayer ? layerSiblingsList.findIndex(l => l.id === activeLayer.id) : -1;
  const canUndo = commandEnabled("edit.undo");
  const canRedo = commandEnabled("edit.redo");
  const undoReason = (commandInfo("edit.undo") || {}).reason;
  const redoReason = (commandInfo("edit.redo") || {}).reason;
  const reasonText = reason => reason ? t("error.reason." + reason, reason) : "";
  const selNonEmpty = !!(doc && doc.selection && doc.selection.selection && doc.selection.selection.non_empty);
  if (id === "file") return [
    { labelText: t("panel.new_document", "Новый документ"), icon: "new", shortcut: "Ctrl+N", onClick: dialogNew },
    { labelText: t("action.open", "Открыть"), icon: "open", shortcut: "Ctrl+O", onClick: () => dialogOpen() },
    { sep: true },
    { labelText: t("action.save", "Сохранить"), icon: "save", shortcut: "Ctrl+S", disabled: !hasDoc || blocked, reason: reasonText(blocked ? "WRITE_LEASE_HELD" : ""), onClick: () => runServerCommand("file.save") },
    { labelText: t("action.save_as", "Сохранить как…"), icon: "save-as", shortcut: "Ctrl+Shift+S", disabled: !hasDoc || blocked, onClick: () => dialogSaveAs() },
    { labelText: t("action.export", "Экспорт…"), icon: "export", shortcut: "Ctrl+E", disabled: !hasDoc, onClick: exportDialog },
    { sep: true },
    { labelText: t("action.settings", "Настройки"), icon: "settings", onClick: settingsDialog },
    { sep: true },
    { labelText: t("action.close_document", "Закрыть документ"), icon: "close", disabled: !hasDoc, onClick: () => doc && tabCloseDialog(doc.document_id, doc.info.saved && doc.info.saved.is_modified) },
    { labelText: t("action.close_others", "Закрыть другие"), icon: "close", disabled: !hasDoc || ((S.snap.tabs || []).length < 2), onClick: () => S.snap.active_document_id && closeOtherTabsDialog(S.snap.active_document_id) },
    { labelText: t("action.close_saved", "Закрыть сохранённые"), icon: "close", disabled: !hasDoc || !((S.snap.tabs || []).some(tab => !tab.modified && tab.document_id !== S.snap.active_document_id)), onClick: closeSavedTabs }
  ];
  if (id === "edit") return [
    { labelText: t("action.undo", "Отменить"), icon: "undo", shortcut: "Ctrl+Z", disabled: !canUndo, reason: reasonText(undoReason), onClick: () => runServerCommand("edit.undo") },
    { labelText: t("action.redo", "Повторить"), icon: "redo", shortcut: "Ctrl+Y", disabled: !canRedo, reason: reasonText(redoReason), onClick: () => runServerCommand("edit.redo") },
    { sep: true },
    { labelText: t("action.clear_selection", "Снять выделение"), icon: "select", disabled: !hasDoc || blocked, onClick: selectionClear },
    { labelText: t("action.invert_selection", "Инвертировать"), icon: "select", disabled: !hasDoc || blocked, onClick: selectionInvert },
    { labelText: t("action.delete_selection", "Удалить содержимое"), icon: "trash", shortcut: "Delete", disabled: !hasDoc || blocked || !selNonEmpty, onClick: handleSelectionDelete },
    { sep: true },
    { labelText: t("action.undo_ai", "Отменить запись AI"), icon: "history", disabled: !commandEnabled("edit.undo_ai"), onClick: aiUndo },
    { sep: true },
    { labelText: t("action.cmdk", "Поиск команд…"), icon: "search", shortcut: "Ctrl+K", onClick: openCommandPalette }
  ];
  if (id === "view") {
    const ws = S.ui.preset;
    return [
      { labelText: t("zoom.in", "Приблизить"), icon: "zoom-in", shortcut: "Ctrl++", disabled: !hasDoc, onClick: () => zoomStep(1.25) },
      { labelText: t("zoom.out", "Отдалить"), icon: "zoom-out", shortcut: "Ctrl+-", disabled: !hasDoc, onClick: () => zoomStep(0.8) },
      { labelText: t("zoom.fit", "Вписать"), icon: "fit", shortcut: "Ctrl+0", disabled: !hasDoc, onClick: zoomFit },
      { labelText: "100%", icon: "zoom", disabled: !hasDoc, onClick: zoomReset },
      { sep: true },
      { labelText: t("view.grid", "Сетка"), icon: "grid", disabled: !hasDoc, checked: !!(doc && doc.view.grid_visible), onClick: () => toggleViewFlag("grid_visible") },
      { labelText: t("view.onion", "Onion skin"), icon: "onion", disabled: !hasDoc, checked: !!(doc && doc.view.onion_enabled), onClick: () => toggleViewFlag("onion_enabled") },
      { sep: true },
      { label: t("tabs.workspace", "Рабочая среда") },
      { labelText: t("workspace.drawing", "Рисование"), icon: "pencil", checked: ws === "drawing", onClick: () => applyWorkspacePreset("drawing") },
      { labelText: t("workspace.animation", "Анимация"), icon: "timeline", checked: ws === "animation", onClick: () => applyWorkspacePreset("animation") },
      { labelText: t("workspace.ai", "AI-студия"), icon: "sparkles", checked: ws === "ai", onClick: () => applyWorkspacePreset("ai") },
      { sep: true },
      { labelText: t("panel.tools", "Инструменты") + " / " + t("panel.layers", "Слои") + " · " + t("leftSidebar.show", "панель"), icon: "panel-left", checked: !S.ui.collapsed.left, onClick: () => togglePanel("left") },
      { labelText: t("panel.inspector", "Инспектор"), icon: "panel-right", checked: !S.ui.collapsed.inspector, onClick: () => togglePanel("inspector") },
      { labelText: "AI Activity", icon: "sparkles", checked: !S.ui.collapsed.ai, onClick: () => togglePanel("ai") },
      { sep: true },
      { label: "Timeline" },
      { labelText: t("timeline.compact", "Компактный"), icon: "timeline", checked: S.ui.timelineMode === "compact", onClick: () => setTimelineMode("compact") },
      { labelText: t("timeline.expanded", "Расширенный"), icon: "timeline", checked: S.ui.timelineMode === "expanded", onClick: () => setTimelineMode("expanded") },
      { labelText: t("timeline.collapsed", "Свёрнут"), icon: "panel-bottom", checked: S.ui.timelineMode === "collapsed", onClick: () => setTimelineMode("collapsed") },
      { sep: true },
      { labelText: t("action.reset_layout", "Сбросить раскладку"), icon: "refresh", onClick: resetLayout }
    ];
  }
  if (id === "image") return [
    { labelText: t("welcome.new", "Новый документ"), icon: "new", shortcut: "Ctrl+N", onClick: dialogNew },
    { labelText: t("welcome.open", "Открыть документ"), icon: "open", shortcut: "Ctrl+O", onClick: () => dialogOpen() },
    { sep: true },
    { labelText: t("action.export", "Экспорт…"), icon: "export", shortcut: "Ctrl+E", disabled: !hasDoc, onClick: exportDialog },
    { sep: true },
    { labelText: t("insp.tab.document", "Документ"), icon: "info", disabled: !hasDoc, onClick: () => setInspectorTab("document", true) },
    { labelText: t("zoom.fit", "Вписать"), icon: "fit", shortcut: "Ctrl+0", disabled: !hasDoc, onClick: zoomFit }
  ];
  if (id === "layer") {
    const canEditLayer = hasDoc && !blocked && !!activeLayer && !layerLocked;
    return [
      { labelText: t("action.add_layer", "Новый слой"), icon: "plus", disabled: !hasDoc || blocked, onClick: () => layerCreate("image") },
      { labelText: t("action.add_group", "Новая группа"), icon: "folder-plus", disabled: !hasDoc || blocked, onClick: () => layerCreate("group") },
      { labelText: t("action.duplicate_layer", "Дублировать слой"), icon: "copy", disabled: !canEditLayer || activeLayer.kind === "group", onClick: () => activeLayer && layerDuplicate(activeLayer.id) },
      { labelText: t("action.rename", "Переименовать"), icon: "pencil", disabled: !canEditLayer, onClick: () => activeLayer && layerRenameDialog(activeLayer.id, activeLayer.name) },
      { sep: true },
      { labelText: t("action.move_up", "Выше"), icon: "arrow-up", disabled: !canEditLayer || layerIndex < 0 || layerIndex >= layerSiblingsList.length - 1, onClick: () => activeLayer && layerMove(activeLayer.id, "up") },
      { labelText: t("action.move_down", "Ниже"), icon: "arrow-down", disabled: !canEditLayer || layerIndex <= 0, onClick: () => activeLayer && layerMove(activeLayer.id, "down") },
      { sep: true },
      { labelText: t("action.delete", "Удалить"), icon: "trash", danger: true, disabled: !canEditLayer || activeLayer.kind === "group" && false, onClick: () => activeLayer && layerDeleteDialog(activeLayer.id, activeLayer.name) }
    ];
  }
  if (id === "animation") return [
    { labelText: t("timeline.play", "Воспроизвести"), icon: "play", shortcut: "Space", disabled: !hasDoc, onClick: () => runServerCommand("timeline.play") },
    { labelText: t("timeline.pause", "Пауза"), icon: "pause", disabled: !hasDoc, onClick: () => runServerCommand("timeline.pause") },
    { labelText: t("timeline.stop", "Стоп"), icon: "stop", disabled: !hasDoc, onClick: () => runServerCommand("timeline.stop") },
    { labelText: t("timeline.step_prev", "Предыдущий кадр"), icon: "step-back", shortcut: ",", disabled: !hasDoc, onClick: () => runServerCommand("timeline.step_back") },
    { labelText: t("timeline.step_next", "Следующий кадр"), icon: "step-fwd", shortcut: ".", disabled: !hasDoc, onClick: () => runServerCommand("timeline.step_forward") },
    { sep: true },
    { labelText: t("action.add_frame", "Новый кадр"), icon: "plus", disabled: !hasDoc || blocked, onClick: frameCreate },
    { labelText: t("action.duplicate_frame", "Дублировать кадр"), icon: "copy", disabled: !hasDoc || blocked, onClick: frameDuplicate },
    { labelText: t("action.delete_frame", "Удалить кадр"), icon: "trash", disabled: !hasDoc || blocked, onClick: () => frameDeleteDialog() },
    { labelText: t("action.create_tag", "Создать тег"), icon: "tag", disabled: !hasDoc || blocked, onClick: () => createTagDialog() },
    { sep: true },
    { labelText: t("view.onion", "Onion skin"), icon: "onion", disabled: !hasDoc, checked: !!(doc && doc.view.onion_enabled), onClick: () => toggleViewFlag("onion_enabled") },
    { labelText: t("timeline.expanded", "Расширенный Timeline"), icon: "timeline", checked: S.ui.timelineMode === "expanded", onClick: () => setTimelineMode("expanded") }
  ];
  if (id === "help") return [
    { labelText: t("dialog.shortcuts_title", "Горячие клавиши"), icon: "keyboard", shortcut: "?", onClick: shortcutsDialog },
    { labelText: t("welcome.recovery", "Восстановление"), icon: "history", onClick: recoveryDialog },
    { sep: true },
    { labelText: t("action.about", "О программе"), icon: "info", onClick: aboutDialog }
  ];
  return [];
}
function setTimelineMode(mode) {
  if (!["compact", "expanded", "collapsed"].includes(mode)) return;
  S.ui.timelineMode = mode;
  if (mode === "expanded" && S.ui.timeline < 240) S.ui.timeline = 300;
  if (mode === "compact") S.ui.timeline = clamp(S.ui.timeline || 218, 180, 230);
  saveUi(); applyLayout(); renderTimelineModes(); scheduleCanvas(20);
  // The timeline height animates (180 ms); re-render the canvas once the
  // viewport has reached its final size so nearest-neighbour pixels stay crisp.
  setTimeout(() => { if (activeDoc()) scheduleCanvas(0); }, 240);
}
function openCanvasContextMenu(ev) {
  const doc = activeDoc(); if (!doc) return;
  const blocked = aiBlocked(doc);
  const selNonEmpty = !!(doc.selection && doc.selection.selection && doc.selection.selection.non_empty);
  const items = [
    { labelText: t("ctx.undo", "Отменить"), icon: "undo", shortcut: "Ctrl+Z", disabled: !commandEnabled("edit.undo"), onClick: () => runServerCommand("edit.undo") },
    { labelText: t("ctx.redo", "Повторить"), icon: "redo", shortcut: "Ctrl+Y", disabled: !commandEnabled("edit.redo"), onClick: () => runServerCommand("edit.redo") },
    { sep: true },
    { labelText: t("ctx.zoom_in", "Приблизить"), icon: "zoom-in", onClick: () => zoomStep(1.25) },
    { labelText: t("ctx.zoom_out", "Отдалить"), icon: "zoom-out", onClick: () => zoomStep(0.8) },
    { labelText: t("ctx.zoom_fit", "Вписать холст"), icon: "fit", shortcut: "Ctrl+0", onClick: zoomFit },
    { labelText: t("ctx.zoom_100", "Масштаб 100%"), icon: "zoom", onClick: zoomReset },
    { sep: true },
    { labelText: t("ctx.toggle_grid", "Показать или скрыть сетку"), icon: "grid", checked: !!doc.view.grid_visible, onClick: () => toggleViewFlag("grid_visible") },
    { labelText: t("ctx.toggle_onion", "Показать или скрыть onion skin"), icon: "onion", checked: !!doc.view.onion_enabled, onClick: () => toggleViewFlag("onion_enabled") },
    { sep: true },
    { labelText: t("action.invert_selection", "Инвертировать"), icon: "select", disabled: blocked, onClick: selectionInvert },
    { labelText: t("action.clear_selection", "Снять выделение"), icon: "select", disabled: blocked, onClick: selectionClear },
    { labelText: t("action.delete_selection", "Удалить содержимое"), icon: "trash", danger: true, disabled: blocked || !selNonEmpty, onClick: handleSelectionDelete },
    { sep: true },
    { labelText: t("action.add_frame", "Новый кадр"), icon: "plus", disabled: blocked, onClick: frameCreate },
    { labelText: t("action.duplicate_frame", "Дублировать кадр"), icon: "copy", disabled: blocked, onClick: frameDuplicate },
    { sep: true },
    { labelText: t("ctx.save", "Сохранить"), icon: "save", shortcut: "Ctrl+S", disabled: blocked, onClick: () => runServerCommand("file.save") },
    { labelText: t("ctx.export", "Экспорт…"), icon: "export", shortcut: "Ctrl+E", onClick: exportDialog }
  ];
  showPopoverMenu(items, ev.clientX, ev.clientY);
}
function openLayerContextMenu(ev, id) {
  const doc = activeDoc(); if (!doc) return;
  ev.preventDefault(); ev.stopPropagation();
  if (S.ui.inspectorTab !== "layer") { /* context click selects layer first only via item actions; keep visual stable */ }
  const blocks = aiBlocked(doc);
  const layers = docLayers(doc);
  const layer = layers.find(l => l.id === id); if (!layer) return;
  const locked = !!layer.locked || !!layer.background;
  const editable = !blocks && !locked;
  const sibs = layerSiblings(doc, layer);
  const idx = sibs.findIndex(l => l.id === id);
  const isGroup = layer.kind === "group";
  const items = [
    { labelText: layer.name, icon: isGroup ? "folder" : layer.kind === "reference" ? "image" : "layers", disabled: true },
    { sep: true },
    { labelText: t("action.rename", "Переименовать"), icon: "pencil", disabled: !editable, onClick: () => layerRenameDialog(id, layer.name) },
    { labelText: t("action.duplicate_layer", "Дублировать слой"), icon: "copy", disabled: !editable || isGroup, onClick: () => layerDuplicate(id) },
    { labelText: t("action.move_up", "Выше"), icon: "arrow-up", disabled: !editable || idx >= sibs.length - 1, onClick: () => layerMove(id, "up") },
    { labelText: t("action.move_down", "Ниже"), icon: "arrow-down", disabled: !editable || idx <= 0, onClick: () => layerMove(id, "down") },
    { labelText: t("layers.visibility", "Видимость"), icon: layer.visible ? "eye-off" : "eye", disabled: blocks, onClick: () => doAction(() => api("layer/visibility", { document_id: doc.document_id, layer_id: id, visible: !layer.visible })) },
    { labelText: t("layers.locked", "Блокировка"), icon: layer.locked ? "unlock" : "lock", disabled: blocks, onClick: () => doAction(() => api("layer/properties", { document_id: doc.document_id, layer_id: id, patch: { locked: !layer.locked } })) }
  ];
  const groups = layers.filter(g => g.kind === "group" && g.id !== id);
  const targetGroups = groups.filter(g => g.parent_id !== layer.parent_id || layer.parent_id !== g.id);
  if (targetGroups.length && editable && !isGroup) {
    items.push({ sep: true });
    targetGroups.slice(0, 4).forEach(g => {
      const label = (layer.parent_id === g.id ? t("layers.move_out", "Извлечь из группы") : t("layers.move_into", "Переместить в группу")) + " «" + g.name + "»";
      items.push({ labelText: label, icon: "folder", onClick: () => layer.parent_id === g.id ? layerMoveInto(id, null, true) : layerMoveInto(id, g.id) });
    });
  }
  items.push({ sep: true }, { labelText: t("action.delete", "Удалить"), icon: "trash", danger: true, disabled: !editable, onClick: () => layerDeleteDialog(id, layer.name) });
  showPopoverMenu(items, ev.clientX, ev.clientY);
}
function openFrameContextMenu(ev, id, index) {
  const doc = activeDoc(); if (!doc) return;
  ev.preventDefault(); ev.stopPropagation();
  const blocked = aiBlocked(doc);
  const frame = timelineFrames(doc).find(f => f.frame_id === id); if (!frame) return;
  const items = [
    { labelText: t("panel.frame", "Кадр") + " #" + frame.index + " · " + frame.duration_ms + " " + t("timeline.ms", "мс"), icon: "timeline", disabled: true },
    { sep: true },
    { labelText: t("ctx.select_frame", "Выбрать кадр"), icon: "check", onClick: () => frameSelect(id) },
    { labelText: t("action.duplicate_frame", "Дублировать кадр"), icon: "copy", disabled: blocked, onClick: async () => { await doAction(() => api("frame/select", { document_id: doc.document_id, frame_id: id }), false); await refreshState(false); await frameDuplicate(); } },
    { labelText: t("ctx.set_duration", "Задать длительность…"), icon: "sliders", disabled: blocked, onClick: () => frameDurationDialog(id, frame.duration_ms) },
    { labelText: t("ctx.tag_from_frame", "Создать тег с этого кадра"), icon: "tag", disabled: blocked, onClick: () => createTagDialog(frame.index) },
    { sep: true },
    { labelText: t("action.delete_frame", "Удалить кадр"), icon: "trash", danger: true, disabled: blocked, onClick: () => frameDeleteDialog(id, frame.index) }
  ];
  showPopoverMenu(items, ev.clientX, ev.clientY);
}
function openPaletteContextMenu(ev, index, hex) {
  const doc = activeDoc(); if (!doc || index == null) return;
  ev.preventDefault(); ev.stopPropagation();
  const blocked = aiBlocked(doc);
  const items = [
    { labelText: "#" + index + " · " + String(hex || "").slice(0, 7).toUpperCase(), icon: "palette", disabled: true },
    { sep: true },
    { labelText: t("palette.select_fg", "Выбрать как FG"), icon: "check", disabled: blocked, onClick: () => paletteSelect(index, true) },
    { labelText: t("palette.select_bg", "Выбрать как BG"), icon: "check", disabled: blocked, onClick: () => paletteSelect(index, false) },
    { labelText: t("palette.edit", "Изменить цвет…"), icon: "pencil", disabled: blocked, onClick: () => paletteEditDialog(index, hex) },
    { sep: true },
    { labelText: t("palette.delete_color", "Удалить цвет"), icon: "trash", danger: true, disabled: blocked, onClick: () => paletteRemoveDialog(index) }
  ];
  showPopoverMenu(items, ev.clientX, ev.clientY);
}
function openTabContextMenu(ev, id, modified) {
  ev.preventDefault();
  const activeId = S.snap && S.snap.active_document_id;
  const doc = activeDoc();
  const tabs = (S.snap && S.snap.tabs) || [];
  let items;
  if (activeId !== id) {
    items = [
      { labelText: t("ctx.activate_tab", "Переключиться на вкладку"), icon: "arrow-right", onClick: () => tabActivate(id) },
      { sep: true },
      { labelText: t("action.close_document", "Закрыть документ"), icon: "close", onClick: () => tabCloseDialog(id, modified) },
      { labelText: t("action.close_others", "Закрыть другие"), icon: "close", disabled: tabs.length < 2, onClick: () => closeOtherTabsDialog(id) },
      { labelText: t("action.close_saved", "Закрыть сохранённые"), icon: "close", disabled: !tabs.some(tab => !tab.modified && tab.document_id !== activeId), onClick: closeSavedTabs }
    ];
  } else {
    const blocked = aiBlocked(doc);
    items = [
      { labelText: t("ctx.save", "Сохранить"), icon: "save", shortcut: "Ctrl+S", disabled: blocked, onClick: () => runServerCommand("file.save") },
      { labelText: t("ctx.save_as", "Сохранить как…"), icon: "save-as", shortcut: "Ctrl+Shift+S", disabled: blocked, onClick: () => dialogSaveAs() },
      { sep: true },
      { labelText: t("action.close_document", "Закрыть документ"), icon: "close", onClick: () => tabCloseDialog(id, modified) },
      { labelText: t("action.close_others", "Закрыть другие"), icon: "close", disabled: tabs.length < 2, onClick: () => closeOtherTabsDialog(id) },
      { labelText: t("action.close_saved", "Закрыть сохранённые"), icon: "close", disabled: !tabs.some(tab => !tab.modified && tab.document_id !== activeId), onClick: closeSavedTabs }
    ];
  }
  showPopoverMenu(items, ev.clientX, ev.clientY);
}
function openToolContextMenu(ev, tool) {
  ev.preventDefault(); ev.stopPropagation();
  const group = TOOL_GROUP[tool] || "drawing";
  const tools = TOOL_ORDER.filter(x => TOOL_GROUP[x] === group || (group === "navigation" && TOOL_GROUP[x] === "selection" && false));
  const labels = { drawing: t("tools.cat.drawing", "Рисование"), shapes: t("tools.cat.shapes", "Фигуры"), selection: t("tools.cat.selection", "Выделение"), navigation: t("tools.cat.navigation", "Навигация") };
  const items = [{ label: labels[group] || "" }];
  tools.forEach(x => {
    const info = commandInfo("tool." + x);
    items.push({ labelText: t("tool." + x, x), icon: TOOL_ICONS[x] || "pencil", shortcut: TOOL_KEYS[x] || "", checked: !!(activeDoc() && activeDoc().view.current_tool === x), disabled: info ? !info.enabled : !activeDoc(), onClick: () => selectTool(x) });
  });
  if (group === "selection") {
    TOOL_ORDER.filter(x => TOOL_GROUP[x] === "navigation").forEach(x => {
      const info = commandInfo("tool." + x);
      items.push({ labelText: t("tool." + x, x), icon: TOOL_ICONS[x] || "pencil", shortcut: TOOL_KEYS[x] || "", checked: !!(activeDoc() && activeDoc().view.current_tool === x), disabled: info ? !info.enabled : !activeDoc(), onClick: () => selectTool(x) });
    });
  }
  showPopoverMenu(items, ev.clientX, ev.clientY);
}

const COMMAND_ICONS = {
  "file.new": "new", "file.open": "open", "file.save": "save", "file.save_as": "save-as", "file.export": "export", "file.settings": "settings",
  "edit.undo": "undo", "edit.redo": "redo", "edit.undo_ai": "history", "selection.clear": "select", "selection.invert": "select", "selection.delete_content": "trash",
  "ai.takeover": "shield", "ai.stop_task": "stop", "timeline.play": "play", "timeline.pause": "pause", "timeline.stop": "stop", "timeline.step_forward": "step-fwd", "timeline.step_back": "step-back"
};
const COMMAND_LABELS = {
  "timeline.step_back": ["timeline.step_prev", "Предыдущий кадр"], "timeline.step_forward": ["timeline.step_next", "Следующий кадр"]
};
function commandLabel(c) {
  if (c.id.startsWith("tool.")) return t(c.label_key || c.id, c.id);
  if (COMMAND_LABELS[c.id]) return t(COMMAND_LABELS[c.id][0], COMMAND_LABELS[c.id][1]);
  return t(c.label_key || c.id, c.id);
}
function buildPaletteItems() {
  const items = [];
  const doc = activeDoc();
  const serverCommands = (S.snap && S.snap.commands) || [];
  for (const c of serverCommands) {
    const isTool = c.id.startsWith("tool.");
    const tool = isTool ? c.id.slice(5) : null;
    items.push({
      id: c.id, category: isTool ? "tools" : "commands", label: commandLabel(c), shortcut: c.shortcut || "", enabled: !!c.enabled, reason: c.reason || "",
      icon: isTool ? (TOOL_ICONS[tool] || "pencil") : (COMMAND_ICONS[c.id] || "more"), search: c.id,
      run: () => { if (isTool) selectTool(tool); else runServerCommand(c.id); }
    });
  }
  const local = [
    { id: "workspace.drawing", category: "workspace", label: t("cmdk.workspace_drawing", "Рабочая среда: Рисование"), icon: "pencil", run: () => applyWorkspacePreset("drawing") },
    { id: "workspace.animation", category: "workspace", label: t("cmdk.workspace_animation", "Рабочая среда: Анимация"), icon: "timeline", run: () => applyWorkspacePreset("animation") },
    { id: "workspace.ai", category: "workspace", label: t("cmdk.workspace_ai", "Рабочая среда: AI-студия"), icon: "sparkles", run: () => applyWorkspacePreset("ai") },
    { id: "panel.left", category: "panels", label: t("cmdk.toggle_left", "Показать или скрыть левую панель"), icon: "panel-left", run: () => togglePanel("left") },
    { id: "panel.inspector", category: "panels", label: t("cmdk.toggle_inspector", "Показать или скрыть инспектор"), icon: "panel-right", run: () => togglePanel("inspector") },
    { id: "panel.ai", category: "panels", label: t("cmdk.toggle_ai", "Показать или скрыть AI Activity"), icon: "sparkles", run: () => togglePanel("ai") },
    { id: "timeline.compact", category: "panels", label: t("cmdk.timeline_compact", "Timeline: компактный"), icon: "timeline", enabled: !!doc, run: () => setTimelineMode("compact") },
    { id: "timeline.expanded", category: "panels", label: t("cmdk.timeline_expanded", "Timeline: расширенный"), icon: "timeline", enabled: !!doc, run: () => setTimelineMode("expanded") },
    { id: "timeline.collapsed", category: "panels", label: t("cmdk.timeline_collapsed", "Timeline: свернуть"), icon: "panel-bottom", enabled: !!doc, run: () => setTimelineMode("collapsed") },
    { id: "view.fit", category: "panels", label: t("cmdk.view_fit", "Вид: вписать холст"), icon: "fit", shortcut: "Ctrl+0", enabled: !!doc, run: zoomFit },
    { id: "view.100", category: "panels", label: t("cmdk.view_100", "Вид: масштаб 100%"), icon: "zoom", enabled: !!doc, run: zoomReset },
    { id: "view.grid", category: "panels", label: t("cmdk.toggle_grid", "Вид: пиксельная сетка"), icon: "grid", enabled: !!doc, run: () => toggleViewFlag("grid_visible") },
    { id: "view.onion", category: "panels", label: t("cmdk.toggle_onion", "Вид: onion skin"), icon: "onion", enabled: !!doc, run: () => toggleViewFlag("onion_enabled") },
    { id: "layout.reset", category: "panels", label: t("cmdk.reset_layout", "Сбросить раскладку панелей"), icon: "refresh", run: resetLayout },
    { id: "dialog.shortcuts", category: "settings", label: t("cmdk.shortcuts", "Горячие клавиши"), icon: "keyboard", run: shortcutsDialog },
    { id: "dialog.recovery", category: "settings", label: t("cmdk.recovery", "Восстановление документов"), icon: "history", run: recoveryDialog },
    { id: "dialog.about", category: "settings", label: t("cmdk.about", "О программе"), icon: "info", run: aboutDialog }
  ];
  for (const l of local) items.push({ shortcut: "", enabled: true, reason: "", search: "", ...l });
  return items;
}
function highlightText(label, query) {
  const q = String(query || "").trim();
  if (!q) return esc(label);
  const tokens = q.toLowerCase().split(/\s+/).filter(Boolean);
  let html = esc(label), found = false;
  for (const tok of tokens) {
    const safeTok = esc(tok).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const re = new RegExp("(" + safeTok + ")", "i");
    if (re.test(html)) { html = html.replace(re, "<mark>$1</mark>"); found = true; }
  }
  return found ? html : esc(label);
}
function reasonLabel(reason) {
  if (!reason) return "";
  const key = "error.reason." + reason;
  const table = UI_TEXT[language()] || UI_TEXT.ru;
  return table[key] || UI_TEXT.en[key] || reason;
}
function renderCmdkList() {
  if (!S.cmdk) return;
  const { all, query } = S.cmdk;
  const tokens = String(query || "").toLowerCase().trim().split(/\s+/).filter(Boolean);
  const filtered = all.filter(it => {
    if (!tokens.length) return true;
    const hay = (it.label + " " + it.id + " " + it.category + " " + (it.search || "") + " " + (it.shortcut || "")).toLowerCase();
    return tokens.every(tok => hay.includes(tok));
  });
  S.cmdk.items = filtered;
  if (S.cmdk.index >= filtered.length) S.cmdk.index = Math.max(0, filtered.length - 1);
  const list = document.querySelector("#cmdkRoot .cmdk-list");
  if (!list) return;
  if (!filtered.length) {
    list.innerHTML = `<div class="cmdk-empty">${esc(t("cmdk.empty", "Ничего не найдено"))}</div>`;
    return;
  }
  const order = ["commands", "tools", "workspace", "panels", "settings"];
  const catLabels = { commands: "cmdk.cat.commands", tools: "cmdk.cat.tools", workspace: "cmdk.cat.workspace", panels: "cmdk.cat.panels", settings: "cmdk.cat.settings" };
  let html = "";
  filtered.forEach((it, idx) => { it._idx = idx; });
  for (const cat of order) {
    const group = filtered.filter(it => it.category === cat);
    if (!group.length) continue;
    html += `<div class="cmdk-group">${esc(t(catLabels[cat], cat))}</div>`;
    html += group.map(it => `<button class="cmdk-item" role="option" data-cmdk-idx="${it._idx}" aria-selected="${it._idx === S.cmdk.index}" ${it.enabled ? "" : "disabled"}>
      ${icon(it.icon || "more", "ci-ico")}
      <span class="ci-label">${highlightText(it.label, query)}</span>
      ${it.enabled ? "" : `<span class="ci-reason">${esc(reasonLabel(it.reason) || t("cmdk.unavailable", "Недоступно"))}</span>`}
      ${it.shortcut ? `<kbd>${esc(it.shortcut)}</kbd>` : ""}
    </button>`).join("");
  }
  list.innerHTML = html;
  const sel = list.querySelector('.cmdk-item[aria-selected="true"]');
  if (sel && sel.scrollIntoView) sel.scrollIntoView({ block: "nearest" });
}
function updateCmdkSelection() {
  if (!S.cmdk) return;
  const list = document.querySelector("#cmdkRoot .cmdk-list");
  if (!list) return;
  list.querySelectorAll(".cmdk-item").forEach(el => el.setAttribute("aria-selected", String(Number(el.dataset.cmdkIdx) === S.cmdk.index)));
  const sel = list.querySelector('.cmdk-item[aria-selected="true"]');
  if (sel && sel.scrollIntoView) sel.scrollIntoView({ block: "nearest" });
}
function closeCommandPalette() {
  S.cmdk = null;
  const root = $("cmdkRoot"); if (root) root.innerHTML = "";
}
function openCommandPalette() {
  closeContextMenu(); closeMenu();
  const all = buildPaletteItems();
  S.cmdk = { all, items: all, index: 0, query: "" };
  const root = $("cmdkRoot");
  root.innerHTML = `<div class="cmdk-backdrop" data-cmdk-backdrop="1">
    <div class="cmdk" role="dialog" aria-modal="true" aria-label="${esc(t("action.cmdk", "Поиск команд…"))}">
      <div class="cmdk-input-row">${icon("search")}<input id="cmdkInput" type="text" autocomplete="off" spellcheck="false" placeholder="${esc(t("cmdk.placeholder", "Поиск команд и инструментов…"))}" aria-label="${esc(t("cmdk.placeholder", "Поиск команд и инструментов…"))}"><kbd>Esc</kbd></div>
      <div class="cmdk-list" role="listbox"></div>
      <div class="cmdk-foot"><span>${esc(t("cmdk.hint", "↑↓ — выбрать · Enter — выполнить · Esc — закрыть"))}</span></div>
    </div>
  </div>`;
  const backdrop = root.querySelector("[data-cmdk-backdrop]");
  backdrop.addEventListener("mousedown", ev => { if (ev.target === backdrop) closeCommandPalette(); });
  const input = root.querySelector("#cmdkInput");
  const list = root.querySelector(".cmdk-list");
  input.addEventListener("input", () => {
    if (!S.cmdk) return;
    S.cmdk.query = input.value; S.cmdk.index = 0; renderCmdkList();
  });
  input.addEventListener("keydown", ev => {
    if (!S.cmdk) return;
    if (ev.key === "ArrowDown") { ev.preventDefault(); if (S.cmdk.items.length) { S.cmdk.index = (S.cmdk.index + 1) % S.cmdk.items.length; updateCmdkSelection(); } }
    else if (ev.key === "ArrowUp") { ev.preventDefault(); if (S.cmdk.items.length) { S.cmdk.index = (S.cmdk.index - 1 + S.cmdk.items.length) % S.cmdk.items.length; updateCmdkSelection(); } }
    else if (ev.key === "Enter") {
      ev.preventDefault();
      const it = S.cmdk.items[S.cmdk.index];
      if (it && it.enabled) { closeCommandPalette(); it.run(); }
    } else if (ev.key === "Escape") { ev.preventDefault(); closeCommandPalette(); }
  });
  list.addEventListener("mousemove", ev => {
    const btn = ev.target.closest("[data-cmdk-idx]"); if (!btn || !S.cmdk) return;
    const idx = Number(btn.dataset.cmdkIdx);
    if (idx !== S.cmdk.index) { S.cmdk.index = idx; updateCmdkSelection(); }
  });
  list.addEventListener("click", ev => {
    const btn = ev.target.closest("[data-cmdk-idx]"); if (!btn || !S.cmdk || btn.disabled) return;
    const it = S.cmdk.items[Number(btn.dataset.cmdkIdx)];
    if (it && it.enabled) { closeCommandPalette(); it.run(); }
  });
  renderCmdkList();
  input.focus();
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------
const TOOL_ORDER = ["pencil", "eraser", "eyedropper", "paint_bucket", "line", "rectangle", "ellipse", "filled_rectangle", "filled_ellipse", "selection", "move", "zoom"];
const TOOL_ICONS = {
  pencil: "pencil", eraser: "eraser", eyedropper: "eyedropper", paint_bucket: "bucket", line: "line",
  rectangle: "rect", filled_rectangle: "rect-filled", ellipse: "ellipse", filled_ellipse: "ellipse-filled",
  selection: "select", move: "move", zoom: "zoom"
};
const TOOL_KEYS = {
  pencil: "B", eraser: "E", eyedropper: "I", paint_bucket: "G", line: "L", rectangle: "U",
  filled_rectangle: "Shift+U", ellipse: "O", filled_ellipse: "Shift+O", selection: "M", move: "V", zoom: "Z"
};
const TOOL_GROUP = {
  pencil: "drawing", eraser: "drawing", eyedropper: "drawing", paint_bucket: "drawing",
  line: "shapes", rectangle: "shapes", filled_rectangle: "shapes", ellipse: "shapes", filled_ellipse: "shapes",
  selection: "selection", move: "navigation", zoom: "navigation"
};
const TOOL_OPTION_KEYS = {
  pencil: ["size", "opacity", "ink", "brush_shape"],
  eraser: ["size", "opacity", "brush_shape"],
  paint_bucket: ["opacity", "ink", "tolerance", "contiguous", "sample_merged"],
  line: ["size", "opacity", "ink", "brush_shape"],
  rectangle: ["size", "opacity", "ink", "brush_shape"],
  filled_rectangle: ["size", "opacity", "ink", "brush_shape"],
  ellipse: ["size", "opacity", "ink", "brush_shape"],
  filled_ellipse: ["size", "opacity", "ink", "brush_shape"],
  selection: ["selection_operation"],
  move: ["move_mode"],
  eyedropper: [],
  zoom: []
};
const TOOL_VALUE_LABELS = {
  ink: { normal: ["option.ink_normal", "Обычный"], copy: ["option.ink_copy", "Замена (copy)"] },
  ink_mode: { normal: ["option.ink_normal", "Обычный"], copy: ["option.ink_copy", "Замена (copy)"] },
  brush_shape: { square: ["option.brush_square", "Квадрат"], circle: ["option.brush_circle", "Круг"], pixel: ["option.brush_pixel", "Пиксель"] },
  selection_operation: { replace: ["option.sel_replace", "Замена"], add: ["option.sel_add", "Добавить"], subtract: ["option.sel_subtract", "Вычесть"], intersect: ["option.sel_intersect", "Пересечение"] },
  move_mode: { auto: ["option.move_auto", "Авто"], pixels: ["option.move_pixels", "Пиксели"], cel: ["option.move_cel", "Cel"] }
};

function renderAll() {
  applyStaticI18n();
  applyLayout();
  renderMenuState();
  renderTabs();
  renderWorkspaceSwitch();
  renderToolbar();
  renderToolOptions();
  renderLayers();
  renderPalette();
  renderTimeline();
  renderInspector();
  renderAiPanel();
  renderStart();
  renderBanner();
  renderStatus();
  renderToasts();
  renderModal();
}
function renderMenuState() {
  const doc = activeDoc();
  const setBtn = (id, enabled) => { const el = $(id); if (el) el.disabled = !enabled; };
  setBtn("btnSave", commandEnabled("file.save"));
  setBtn("btnExport", commandEnabled("file.export"));
  setBtn("btnUndo", commandEnabled("edit.undo"));
  setBtn("btnRedo", commandEnabled("edit.redo"));
  const undo = $("btnUndo"), redo = $("btnRedo");
  if (undo) { undo.title = t("action.undo", "Отменить") + " (Ctrl+Z)"; undo.setAttribute("aria-label", t("action.undo", "Отменить")); }
  if (redo) { redo.title = t("action.redo", "Повторить") + " (Ctrl+Y)"; redo.setAttribute("aria-label", t("action.redo", "Повторить")); }
  const grid = $("btnGrid"), onion = $("btnOnion");
  if (grid) { grid.classList.toggle("active", !!(doc && doc.view.grid_visible)); grid.disabled = !doc; }
  if (onion) { onion.classList.toggle("active", !!(doc && doc.view.onion_enabled)); onion.disabled = !doc; }
  const app = $("app"); if (app) app.dataset.hasDoc = doc ? "true" : "false";
  const titleEl = $("headerDocTitle"), statusEl = $("headerDocStatus");
  if (titleEl && statusEl) {
    if (!doc) {
      titleEl.textContent = "Pixora Creative Studio";
      titleEl.removeAttribute("title");
      statusEl.className = "appbar-doc-status";
      statusEl.innerHTML = "";
    } else {
      const title = doc.info.title || t("header.untitled", "Без названия");
      titleEl.textContent = title;
      const source = doc.info.source_path || "";
      titleEl.title = source ? title + " — " + source : title;
      const modified = !!(doc.info.saved && doc.info.saved.is_modified);
      statusEl.className = "appbar-doc-status" + (modified ? " modified" : "");
      statusEl.innerHTML = modified
        ? `<span class="status-dot"></span><span>${esc(t("header.modified", "Есть изменения"))}</span>`
        : `${icon("check")}<span>${esc(t("header.saved", "Сохранено"))}</span>`;
    }
  }
}
function renderTabs() {
  const tabs = (S.snap && S.snap.tabs) || [];
  const activeId = S.snap && S.snap.active_document_id;
  const host = $("tabsScroll"); if (!host) return;
  const prevScroll = host.scrollLeft;
  const prevActive = S.lastActiveTab;
  host.innerHTML = tabs.map(tab => {
    const active = tab.document_id === activeId;
    return `<div class="tab ${active ? "active" : ""}" role="tab" tabindex="${active ? "0" : "-1"}" data-action="tab-activate" data-doc="${esc(tab.document_id)}" data-modified="${tab.modified ? 1 : 0}" aria-selected="${active}" title="${esc((tab.title || "Untitled") + (tab.modified ? " •" : ""))}">
      ${icon("doc", "doc-ico")}
      <span class="tab-title">${esc(tab.title || t("header.untitled", "Untitled"))}</span>
      ${tab.modified ? `<span class="mod" title="${esc(t("status.modified", "Изменён"))}"></span>` : icon("check", "saved-ico")}
      ${tab.ai_lease ? icon("sparkles", "ai-chip") : ""}
      <button class="close" data-action="tab-close" data-doc="${esc(tab.document_id)}" data-modified="${tab.modified ? 1 : 0}" aria-label="${esc(t("action.close", "Закрыть"))}" title="${esc(t("action.close", "Закрыть"))}">${icon("close")}</button>
    </div>`;
  }).join("");
  host.scrollLeft = prevScroll;
  const addBtn = document.querySelector("#tabs .tab-add");
  if (addBtn) { addBtn.title = t("welcome.new", "Новый документ"); addBtn.setAttribute("aria-label", t("welcome.new", "Новый документ")); }
  const activeEl = host.querySelector(".tab.active");
  if (activeEl && prevActive !== activeId) {
    const hr = host.getBoundingClientRect(), ar = activeEl.getBoundingClientRect();
    if (ar.left < hr.left) host.scrollLeft = Math.max(0, host.scrollLeft - (hr.left - ar.left) - 6);
    else if (ar.right > hr.right) host.scrollLeft += (ar.right - hr.right) + 6;
  }
  S.lastActiveTab = activeId || null;
}
function renderWorkspaceSwitch() {
  const host = $("workspaceSwitch"); if (!host) return;
  const items = [["drawing", "pencil"], ["animation", "timeline"], ["ai", "sparkles"]];
  host.innerHTML = items.map(([id, ic]) => `<button class="ws-btn ${S.ui.preset === id ? "active" : ""}" data-action="workspace-preset" data-preset="${id}" title="${esc(t("workspace." + id, id))}" aria-pressed="${S.ui.preset === id}">${icon(ic)}<span>${esc(t("workspace." + id, id))}</span></button>`).join("");
  const app = $("app"); if (app) app.dataset.workspace = S.ui.preset;
}
let lastToolbarHtml = null, lastToolbarLabel = null;
function renderToolbar() {
  const doc = activeDoc();
  const available = new Set((S.snap && S.snap.tools) || TOOL_ORDER);
  const tools = TOOL_ORDER.filter(x => available.has(x));
  const active = doc ? doc.view.current_tool : null;
  const activeLabel = $("activeToolName");
  const labelText = active ? t("tool." + active, active) : "";
  if (activeLabel && lastToolbarLabel !== labelText) { activeLabel.textContent = labelText; activeLabel.title = labelText; lastToolbarLabel = labelText; }
  const catLabels = { drawing: t("tools.cat.drawing", "Рисование"), shapes: t("tools.cat.shapes", "Фигуры"), selection: t("tools.cat.selection", "Выделение"), navigation: t("tools.cat.navigation", "Навигация") };
  const html = tools.map(tool => {
    const label = t("tool." + tool, tool);
    const short = TOOL_KEYS[tool] || "";
    const ico = TOOL_ICONS[tool] || "pencil";
    const info = commandInfo("tool." + tool);
    const disabled = !doc || (info ? !info.enabled : false);
    const tip = `${label}${short ? " (" + short + ")" : ""} · ${catLabels[TOOL_GROUP[tool]] || ""}`;
    return `<button class="tool-btn ${tool === active ? "active" : ""}" data-action="tool" data-tool="${esc(tool)}" data-tool-group="${TOOL_GROUP[tool] || ""}"
      title="${esc(tip)}" aria-label="${esc(label)}" aria-pressed="${tool === active}" ${disabled ? "disabled" : ""}>
      ${icon(ico)}</button>`;
  }).join("");
  if (html !== lastToolbarHtml) { lastToolbarHtml = html; $("toolbar").innerHTML = html; }
}
function toolOptionsHtml(doc) {
  if (!doc) return `<div class="opt-hint">${esc(t("tooloptions.none", "Откройте документ, чтобы настроить параметры инструмента."))}</div>`;
  const o = doc.view.tool_options || {};
  const current = doc.view.current_tool || "pencil";
  const keys = TOOL_OPTION_KEYS[current] || [];
  if (!keys.length) return `<div class="opt-hint">${esc(t("tooloptions.none_for_tool", "У этого инструмента нет дополнительных параметров."))}</div>`;
  const blocked = aiBlocked(doc);
  const dis = blocked ? "disabled" : "";
  const optRow = (label, control) => `<div class="opt-row"><span class="opt-label" title="${esc(label)}">${esc(label)}</span><div class="opt-control">${control}</div></div>`;
  const rangeOpt = (key, min, max, label) => optRow(label, `<div class="trange">
      <input type="range" min="${min}" max="${max}" value="${Number(o[key]) || 0}" data-change="tool-opt" data-key="${key}" data-sync="${key}" ${dis} aria-label="${esc(label)}">
      <input type="number" min="${min}" max="${max}" value="${Number(o[key]) || 0}" data-change="tool-opt" data-key="${key}" data-sync="${key}" ${dis} aria-label="${esc(label)}"></div>`);
  const selectOpt = (key, values, label) => optRow(label, `<select class="opt-select" data-change="tool-opt" data-key="${key}" ${dis}>${values.map(v => {
    const vl = (TOOL_VALUE_LABELS[key] || {})[v];
    const text = vl ? t(vl[0], vl[1]) : v;
    return `<option value="${esc(v)}" ${o[key] === v ? "selected" : ""}>${esc(text)}</option>`;
  }).join("")}</select>`);
  const fields = {
    size: () => rangeOpt("size", 1, 64, t("option.size", "Размер кисти")),
    opacity: () => rangeOpt("opacity", 0, 255, t("option.opacity", "Непрозрачность")),
    tolerance: () => rangeOpt("tolerance", 0, 255, t("option.tolerance", "Допуск")),
    ink: () => selectOpt("ink", ["normal", "copy"], t("option.ink", "Режим чернил")),
    brush_shape: () => {
      const opts = [["square", "rect-filled"], ["circle", "ellipse-filled"], ["pixel", "grid"]];
      return optRow(t("option.brush_shape", "Форма кисти"), `<div class="seg-opt">${opts.map(([val, ic]) => {
        const vl = TOOL_VALUE_LABELS.brush_shape[val];
        return `<button type="button" class="seg-btn ${o.brush_shape === val ? "active" : ""}" data-action="tool-option-set" data-key="brush_shape" data-value="${val}" ${dis} title="${esc(t(vl[0], vl[1]))}" aria-label="${esc(t(vl[0], vl[1]))}">${icon(ic)}</button>`;
      }).join("")}</div>`);
    },
    contiguous: () => `<label class="opt-check"><input type="checkbox" ${o.contiguous ? "checked" : ""} ${dis} data-change="tool-opt" data-key="contiguous"> ${esc(t("option.contiguous", "Смежные"))}</label>`,
    sample_merged: () => `<label class="opt-check"><input type="checkbox" ${o.sample_merged ? "checked" : ""} ${dis} data-change="tool-opt" data-key="sample_merged"> ${esc(t("option.sample_merged", "Образец со всех слоёв"))}</label>`,
    selection_operation: () => selectOpt("selection_operation", ["replace", "add", "subtract", "intersect"], t("option.selection_op", "Операция выделения")),
    move_mode: () => selectOpt("move_mode", ["auto", "pixels", "cel"], t("option.move_mode", "Режим Move"))
  };
  return `<div class="opt-grid">${keys.map(key => fields[key] ? fields[key]() : "").join("")}</div>`;
}
function renderToolOptions() {
  const host = $("toolOptions"); if (!host) return;
  const doc = activeDoc();
  host.innerHTML = toolOptionsHtml(doc);
  const propsName = $("toolPropsName");
  if (propsName) propsName.textContent = doc ? t("tool." + (doc.view.current_tool || "pencil"), doc.view.current_tool || "") : "";
}
function renderLayers() {
  const doc = activeDoc();
  const actions = $("layerActions"), host = $("layers"), count = $("layerCount");
  const panelBody = host ? host.closest(".panel-body") : null;
  const prevScroll = panelBody ? panelBody.scrollTop : 0;
  if (!doc) {
    S.lastLayerKey = null;
    if (actions) actions.innerHTML = "";
    if (count) count.textContent = "";
    host.innerHTML = `<div class="empty-state">${icon("layers")}<b>${esc(t("layers.empty", "Нет слоёв"))}</b><span>${esc(t("tooloptions.none", "Откройте документ, чтобы настроить параметры инструмента."))}</span></div>`;
    return;
  }
  const layers = docLayers(doc);
  const activeLayer = ctx(doc).active_layer_id;
  const blocked = aiBlocked(doc);
  const active = layers.find(l => l.id === activeLayer);
  const canDup = !!active && !blocked && !active.locked && !active.background && active.kind !== "group";
  if (count) count.textContent = String(layers.length);
  if (actions) actions.innerHTML = `
    <button class="icon-btn sm" data-action="layer-create" data-kind="image" title="${esc(t("action.add_layer", "Новый слой"))}" aria-label="${esc(t("action.add_layer", "Новый слой"))}" ${blocked ? "disabled" : ""}>${icon("plus")}</button>
    <button class="icon-btn sm" data-action="layer-create" data-kind="group" title="${esc(t("action.add_group", "Новая группа"))}" aria-label="${esc(t("action.add_group", "Новая группа"))}" ${blocked ? "disabled" : ""}>${icon("folder-plus")}</button>
    <button class="icon-btn sm" data-action="layer-duplicate" data-id="${esc(activeLayer || "")}" title="${esc(t("action.duplicate_layer", "Дублировать слой"))}" aria-label="${esc(t("action.duplicate_layer", "Дублировать слой"))}" ${canDup ? "" : "disabled"}>${icon("copy")}</button>
    <button class="icon-btn sm danger" data-action="layer-delete" data-id="${esc(activeLayer || "")}" title="${esc(t("action.delete", "Удалить"))}" aria-label="${esc(t("action.delete", "Удалить"))}" ${!activeLayer || blocked || active.background ? "disabled" : ""}>${icon("trash")}</button>`;
  if (!layers.length) { host.innerHTML = `<div class="empty-state">${icon("layers")}<b>${esc(t("layers.empty", "Нет слоёв"))}</b></div>`; return; }
  const ordered = orderedLayers(doc, true);
  const depthOf = l => { let d = 0, p = l.parent_id, guard = 0; while (p && guard++ < 50) { const pl = layers.find(x => x.id === p); if (!pl) break; d++; p = pl.parent_id; } return d; };
  host.innerHTML = ordered.map(l => {
    const isActive = l.id === activeLayer;
    const ico = l.kind === "group" ? "folder" : l.kind === "reference" ? "image" : "layers";
    const kindLabel = l.kind === "group" ? t("layers.group", "Группа") : l.kind === "reference" ? t("layers.reference", "Референс") : t("layers.image", "Слой");
    const lockedCls = l.locked ? "is-locked" : "";
    return `<div class="item layer-item ${isActive ? "active" : ""} ${!l.visible ? "is-hidden" : ""} ${lockedCls}" style="margin-left:${Math.min(depthOf(l) * 10, 50)}px"
      data-action="layer-select" data-id="${esc(l.id)}" title="${esc(kindLabel + " · " + l.name + " · " + t("layers.context_hint", "ПКМ — действия со слоем"))}">
      <span class="layer-ico">${icon(ico)}</span>
      <span class="name">${esc(l.name)}</span>
      ${l.opacity != null && l.opacity !== 255 ? `<span class="tag" title="${esc(t("properties.opacity", "Непрозрачность"))}">${l.opacity}</span>` : ""}
      <button class="icon-btn sm" data-action="layer-vis" data-id="${esc(l.id)}" data-visible="${l.visible ? 1 : 0}" title="${esc(t("layers.visibility", "Видимость"))}" aria-label="${esc(t("layers.visibility", "Видимость"))}" ${blocked ? "disabled" : ""}>${icon(l.visible ? "eye" : "eye-off")}</button>
      <button class="icon-btn sm" data-action="layer-lock" data-id="${esc(l.id)}" data-locked="${l.locked ? 1 : 0}" title="${esc(t("layers.locked", "Блокировка"))}" aria-label="${esc(t("layers.locked", "Блокировка"))}" ${blocked ? "disabled" : ""}>${icon(l.locked ? "lock" : "unlock")}</button>
    </div>`;
  }).join("");
  if (panelBody) {
    panelBody.scrollTop = prevScroll;
    const key = doc.document_id + ":" + activeLayer;
    if (S.lastLayerKey !== key) {
      S.lastLayerKey = key;
      const row = host.querySelector(`.layer-item[data-id="${CSS.escape(activeLayer || "")}"]`);
      if (row) {
        const br = panelBody.getBoundingClientRect(), rr = row.getBoundingClientRect();
        if (rr.top < br.top) panelBody.scrollTop -= (br.top - rr.top) + 4;
        else if (rr.bottom > br.bottom) panelBody.scrollTop += (rr.bottom - br.bottom) + 4;
      }
    }
  }
}
function cssColor(hex) {
  const rgb = hexToRgb(hex);
  if (!rgb) return "transparent";
  const s = String(hex || "");
  const alpha = s.length >= 9 ? parseInt(s.slice(7, 9), 16) : 255;
  return `rgba(${rgb.r}, ${rgb.g}, ${rgb.b}, ${(alpha / 255).toFixed(3)})`;
}
function renderPalette() {
  const doc = activeDoc();
  const host = $("palette"); if (!host) return;
  if (!doc) { host.innerHTML = `<div class="empty-state">${icon("palette")}<span>${esc(t("palette.empty", "В документе нет палитры"))}</span></div>`; return; }
  const prevSwatches = host.querySelector(".swatches");
  const prevSwatchScroll = prevSwatches ? prevSwatches.scrollTop : 0;
  const c = ctx(doc);
  const fg = (c.foreground && c.foreground.hex) || "#9875F5FF";
  const bg = (c.background && c.background.hex) || "#000000FF";
  const pal = doc.palette;
  const entries = (pal && pal.entries) || [];
  const selected = S.snap.active_palette_entry;
  const fg7 = fg.slice(0, 7), bg7 = bg.slice(0, 7);
  const rgb = hexToRgb(fg7) || { r: 0, g: 0, b: 0 };
  const blocked = aiBlocked(doc);
  const hasPalette = !!pal;
  host.innerHTML = `
    <div class="color-row">
      <div class="color-pair">
        <div class="color-stack">
          <input type="color" class="swatch-input fg" aria-label="${esc(t("palette.fg_label", "Основной цвет (FG)"))}" title="${esc(t("palette.fg_label", "Основной цвет (FG)"))}" value="${esc(fg7.toLowerCase())}" data-change="palette-color" data-fg="1" ${blocked ? "disabled" : ""}>
          <input type="color" class="swatch-input bg" aria-label="${esc(t("palette.bg_label", "Фоновый цвет (BG)"))}" title="${esc(t("palette.bg_label", "Фоновый цвет (BG)"))}" value="${esc(bg7.toLowerCase())}" data-change="palette-color" data-fg="0" ${blocked ? "disabled" : ""}>
        </div>
        <button class="icon-btn" data-action="palette-swap" title="${esc(t("action.swap_colors", "Поменять FG/BG"))}" aria-label="${esc(t("action.swap_colors", "Поменять FG/BG"))}" ${blocked ? "disabled" : ""}>${icon("swap")}</button>
      </div>
      <div class="color-info">
        <span class="fg-hex">${esc(fg7.toUpperCase())}</span>
        <span class="color-rgb">RGB ${rgb.r} · ${rgb.g} · ${rgb.b}</span>
        <span class="bg-hex">BG ${esc(bg7.toUpperCase())}</span>
      </div>
    </div>
    <div class="palette-meta">
      <span class="meta" title="${pal ? esc((pal.name || pal.palette_id) + " · " + pal.entry_count + " · #" + pal.frame_index) : ""}">${pal ? `${esc(pal.name || pal.palette_id)} · ${pal.entry_count}` : esc(t("palette.empty", "В документе нет палитры"))}</span>
      <button class="icon-btn sm danger" data-action="palette-remove" ${selected == null || entries.length <= 1 || !hasPalette || blocked ? "disabled" : ""} title="${esc(t("action.delete", "Удалить"))}" aria-label="${esc(t("action.delete", "Удалить"))}">${icon("minus")}</button>
    </div>
    ${entries.length ? `<div class="swatches">${entries.map(e => {
      const color = (e.color && e.color.hex) || "#00000000";
      const isSel = selected === e.index;
      const transparent = color.slice(-2) === "00";
      return `<button class="swatch ${transparent ? "transparent" : ""} ${isSel ? "active" : ""}"
        style="background-color:${transparent ? "transparent" : esc(cssColor(color))}" data-action="palette-select" data-index="${e.index}" data-hex="${esc(color)}"
        title="${e.index}: ${esc(color)}${e.name ? " · " + esc(e.name) : ""}" aria-label="${e.index}: ${esc(color)}" ${blocked ? "disabled" : ""}></button>`;
    }).join("")}</div>` : (hasPalette ? `<div class="opt-hint" style="margin-bottom:4px">${esc(t("palette.no_entries", "В палитре пока нет цветов"))}</div>` : "")}
    <button class="add-color-btn" data-action="palette-add" ${blocked ? "disabled" : ""}>${icon("plus")}<span>${esc(t("palette.add", "Добавить цвет"))}</span></button>`;
  const nextSwatches = host.querySelector(".swatches");
  if (nextSwatches) nextSwatches.scrollTop = prevSwatchScroll;
}
function renderTimelineModes() {
  const host = $("timelineModes"); if (!host) return;
  const modes = [["compact", "timeline"], ["expanded", "panel-bottom"], ["collapsed", "chevron"]];
  host.innerHTML = modes.map(([mode, ic]) => `<button class="btn-soft tl-mode-btn ${S.ui.timelineMode === mode ? "active" : ""}" data-action="timeline-mode" data-mode="${mode}" title="${esc(t("timeline." + mode, mode))}" aria-pressed="${S.ui.timelineMode === mode}">${icon(ic)}<span>${esc(t("timeline." + mode, mode))}</span></button>`).join("");
}
function playbackSpeedOptions(speed) {
  const base = [0.25, 0.5, 1, 1.5, 2, 4];
  if (!base.some(v => Math.abs(v - speed) < 0.001)) base.push(speed);
  return base.sort((a, b) => a - b);
}
function renderTimeline() {
  renderTimelineModes();
  const doc = activeDoc();
  const playbackHost = $("playback"), tagsHost = $("tags"), actionsHost = $("timelineFrameActions"), summary = $("animSummary"), gridHost = $("celGrid");
  if (!doc) {
    S.tlView = null;
    playbackHost.innerHTML = ""; tagsHost.innerHTML = ""; actionsHost.innerHTML = ""; summary.textContent = "";
    gridHost.innerHTML = `<div class="empty-state">${icon("timeline")}<span>${esc(t("status.no_document", "Нет открытого документа"))}</span></div>`;
    return;
  }
  const frames = timelineFrames(doc);
  const tags = timelineTags(doc);
  const activeFrame = ctx(doc).active_frame_id;
  const activeLayer = ctx(doc).active_layer_id;
  const blocked = aiBlocked(doc);
  const pb = (doc.playback && doc.playback.playback) || {};
  const status = pb.status || "stopped";
  const statusLabel = t("timeline." + status, status);
  const speed = Number(doc.view.playback_speed) || 1;
  const mode = doc.view.playback_mode || "once";
  const modeLabels = { once: ["timeline.mode.once", "Один раз"], loop: ["timeline.mode.loop", "Цикл"], loop_tag: ["timeline.mode.loop_tag", "Цикл по тегу"], all_frames: ["timeline.mode.all_frames", "Все кадры"] };
  playbackHost.innerHTML = `
    <div class="cluster" role="group" aria-label="Playback">
      <button class="transport-btn" data-action="playback" data-op="step" data-delta="-1" title="${esc(t("timeline.step_prev", "Предыдущий кадр"))}" aria-label="${esc(t("timeline.step_prev", "Предыдущий кадр"))}">${icon("step-back")}</button>
      <button class="transport-btn play" data-action="playback" data-op="play" ${status === "playing" ? "disabled" : ""} title="${esc(t("timeline.play", "Воспроизвести"))}" aria-label="${esc(t("timeline.play", "Воспроизвести"))}">${icon("play")}</button>
      <button class="transport-btn" data-action="playback" data-op="pause" ${status !== "playing" ? "disabled" : ""} title="${esc(t("timeline.pause", "Пауза"))}" aria-label="${esc(t("timeline.pause", "Пауза"))}">${icon("pause")}</button>
      <button class="transport-btn" data-action="playback" data-op="stop" title="${esc(t("timeline.stop", "Стоп"))}" aria-label="${esc(t("timeline.stop", "Стоп"))}">${icon("stop")}</button>
      <button class="transport-btn" data-action="playback" data-op="step" data-delta="1" title="${esc(t("timeline.step_next", "Следующий кадр"))}" aria-label="${esc(t("timeline.step_next", "Следующий кадр"))}">${icon("step-fwd")}</button>
    </div>
    <label class="inline-field speed-field">${esc(t("timeline.speed", "Скорость"))}<select data-change="playback-speed" aria-label="${esc(t("timeline.speed", "Скорость"))}">${playbackSpeedOptions(speed).map(v => `<option value="${v}" ${Math.abs(v - speed) < 0.001 ? "selected" : ""}>${v}×</option>`).join("")}</select></label>
    <label class="inline-field">${esc(t("timeline.loop_mode", "Режим"))}<select data-change="playback-mode" aria-label="${esc(t("timeline.loop_mode", "Режим"))}">${["once", "loop", "loop_tag", "all_frames"].map(m => `<option value="${m}" ${mode === m ? "selected" : ""}>${esc(getLabel(modeLabels, m))}</option>`).join("")}</select></label>
    <button class="btn-soft ${doc.view.onion_enabled ? "active" : ""}" data-action="toggle-onion" title="${esc(t("timeline.onion_toggle", "Onion skin"))}">${icon("onion")}<span>${esc(t("view.onion", "Onion skin"))}</span></button>
    <span class="transport-status ${status === "playing" ? "playing" : ""}" title="${esc(statusLabel)}"><span class="dot"></span>${esc(statusLabel)}${pb.current_frame_index != null ? " · #" + (Number(pb.current_frame_index) + 1) : ""}</span>`;
  const totalMs = frames.reduce((a, f) => a + (f.duration_ms || 0), 0);
  const lang = language();
  const frameWord = lang === "ru" ? (frames.length === 1 || (frames.length % 10 === 1 && frames.length % 100 !== 11) ? "кадр" : ([2, 3, 4].includes(frames.length % 10) && ![12, 13, 14].includes(frames.length % 100) ? "кадра" : "кадров")) : (frames.length === 1 ? "frame" : "frames");
  summary.textContent = `${frames.length} ${frameWord} · ${totalMs} ms`;
  if (doc.view.onion_enabled) { const bo = $("btnOnion"); if (bo) bo.classList.add("active"); }
  tagsHost.innerHTML = tags.map(tag => {
    const col = tag.color && /^#[0-9a-fA-F]{6}/.test(tag.color) ? tag.color : "#9875F5";
    const tStart = (tag.start_frame_index != null ? tag.start_frame_index : (tag.start_index != null ? tag.start_index : 0)) + 1;
    const tEnd = (tag.end_frame_index != null ? tag.end_frame_index : (tag.end_index != null ? tag.end_index : 0)) + 1;
    return `<span class="tag-chip" style="--tag-color:${esc(col)}" title="${esc(tag.name)} · #${tStart}–#${tEnd} · ${esc(tag.direction)} ×${tag.repeat}">${icon("tag")}
      <span class="tag-name">${esc(tag.name)}</span><span class="tag-meta">${tStart}–${tEnd}</span>
      <button data-action="tag-delete" data-id="${esc(tag.tag_id)}" title="${esc(t("action.delete_tag", "Удалить тег"))}" aria-label="${esc(t("action.delete_tag", "Удалить тег"))}" ${blocked ? "disabled" : ""}>${icon("close")}</button></span>`;
  }).join("") + `<button class="btn-soft" data-action="tag-create" ${blocked ? "disabled" : ""} title="${esc(t("action.create_tag", "Создать тег"))}">${icon("plus")}<span>${esc(t("timeline.new_tag", "Тег"))}</span></button>`;
  const activeFrameObj = frames.find(f => f.frame_id === activeFrame);
  const activeDur = (activeFrameObj && activeFrameObj.duration_ms) || 100;
  actionsHost.innerHTML = `
    <button class="icon-btn" data-action="frame-create" title="${esc(t("action.add_frame", "Новый кадр"))}" aria-label="${esc(t("action.add_frame", "Новый кадр"))}" ${blocked ? "disabled" : ""}>${icon("plus")}</button>
    <button class="icon-btn" data-action="frame-duplicate" title="${esc(t("action.duplicate_frame", "Дублировать кадр"))}" aria-label="${esc(t("action.duplicate_frame", "Дублировать кадр"))}" ${blocked ? "disabled" : ""}>${icon("copy")}</button>
    <button class="icon-btn danger" data-action="frame-delete" title="${esc(t("action.delete_frame", "Удалить кадр"))}" aria-label="${esc(t("action.delete_frame", "Удалить кадр"))}" ${!activeFrameObj || blocked || frames.length <= 1 ? "disabled" : ""}>${icon("trash")}</button>
    <label class="tl-dur" title="${esc(t("timeline.frame_duration", "Длительность кадра, мс"))}">${esc(t("timeline.ms", "мс"))}<input type="number" min="1" max="65535" value="${activeDur}" data-change="frame-duration" aria-label="${esc(t("timeline.frame_duration", "Длительность кадра, мс"))}" ${blocked || !activeFrameObj ? "disabled" : ""}></label>`;
  // Timeline grid
  const scroll = $("frames");
  const prevScrollLeft = scroll ? scroll.scrollLeft : 0, prevScrollTop = scroll ? scroll.scrollTop : 0;
  if (!frames.length) {
    S.tlView = null;
    gridHost.innerHTML = `<div class="empty-state">${icon("timeline")}<span>${esc(t("timeline.no_frames", "Кадров пока нет"))}</span></div>`;
    return;
  }
  const layers = orderedLayers(doc, true);
  const cels = timelineCels(doc);
  const celSet = new Set(cels.map(c => c.layer_id + "|" + c.frame_id));
  const hasCel = (lid, fid) => celSet.has(lid + "|" + fid);
  const headCells = frames.map(f => {
    const isActive = f.frame_id === activeFrame;
    const key = frameThumbKey(doc, f.frame_id);
    const params = { document_id: doc.document_id, params: { target: "frame", frame_id: f.frame_id, scale: 1, max_width: 64, max_height: 64 } };
    return `<th class="tl-frame-head ${isActive ? "active" : ""}" data-action="frame-select" data-id="${esc(f.frame_id)}" data-index="${f.index}" title="${esc(t("panel.frame", "Кадр") + " #" + (f.index + 1) + " · " + f.duration_ms + " " + t("timeline.ms", "мс"))}">
      <div class="tl-thumb">${thumbImgHtml(key, null, params, "image")}</div>
      <span class="tl-fnum">#${f.index + 1}</span><span class="tl-fdur">${f.duration_ms} ms</span></th>`;
  }).join("");
  const rows = layers.map(l => {
    const isActive = l.id === activeLayer;
    const ico = l.kind === "group" ? "folder" : l.kind === "reference" ? "image" : "layers";
    const cells = frames.map(f => {
      const filled = hasCel(l.id, f.frame_id);
      const colActive = f.frame_id === activeFrame;
      return `<td class="tl-cel ${filled ? "filled" : ""} ${colActive ? "col-active" : ""}" data-action="cel-select" data-layer="${esc(l.id)}" data-frame="${esc(f.frame_id)}" title="${esc(l.name)} · #${f.index + 1}"></td>`;
    }).join("");
    return `<tr class="tl-row ${isActive ? "active" : ""}">
      <th class="tl-layer-head" data-action="layer-select" data-id="${esc(l.id)}" title="${esc(l.name)}"><span class="tl-layer-inner">${icon(ico)}<span class="tl-layer-name">${esc(l.name)}</span>${!l.visible ? icon("eye-off", "tl-layer-flag hidden-flag") : ""}${l.locked ? icon("lock", "tl-layer-flag") : ""}</span></th>
      ${cells}</tr>`;
  }).join("");
  gridHost.innerHTML = `<table class="tl-table" aria-label="${esc(t("panel.timeline", "Timeline"))}">
    <thead><tr><th class="tl-corner">${esc(t("timeline.layers_col", "Слои"))}</th>${headCells}</tr></thead>
    <tbody>${rows || `<tr><td colspan="${frames.length + 1}"><div class="empty-state">${icon("layers")}<span>${esc(t("layers.empty", "Нет слоёв"))}</span></div></td></tr>`}</tbody></table>`;
  if (scroll) {
    scroll.scrollLeft = prevScrollLeft;
    scroll.scrollTop = prevScrollTop;
    const prevView = S.tlView || {};
    const activeChanged = prevView.docId !== doc.document_id || prevView.frameId !== activeFrame || prevView.layerId !== activeLayer;
    S.tlView = { docId: doc.document_id, frameId: activeFrame || null, layerId: activeLayer || null };
    if (activeChanged && activeFrame) {
      const sr = scroll.getBoundingClientRect();
      const corner = gridHost.querySelector(".tl-corner");
      const leftInset = corner ? corner.getBoundingClientRect().width : 132;
      const headRow = gridHost.querySelector("thead tr");
      const topInset = headRow ? headRow.getBoundingClientRect().height : 45;
      const head = gridHost.querySelector(`.tl-frame-head[data-id="${CSS.escape(activeFrame)}"]`);
      if (head) {
        const hr = head.getBoundingClientRect();
        if (hr.left < sr.left + leftInset) scroll.scrollLeft = Math.max(0, scroll.scrollLeft - (sr.left + leftInset - hr.left) - 6);
        else if (hr.right > sr.right - 2) scroll.scrollLeft += (hr.right - (sr.right - 2)) + 6;
      }
      const rowHead = activeLayer ? gridHost.querySelector(`.tl-layer-head[data-id="${CSS.escape(activeLayer)}"]`) : null;
      if (rowHead) {
        const rr = rowHead.getBoundingClientRect();
        if (rr.top < sr.top + topInset) scroll.scrollTop = Math.max(0, scroll.scrollTop - (sr.top + topInset - rr.top) - 4);
        else if (rr.bottom > sr.bottom - 2) scroll.scrollTop += (rr.bottom - (sr.bottom - 2)) + 4;
      }
    }
  }
}
function getLabel(map, key) {
  const v = map[key]; if (!v) return key;
  return t(v[0], v[1]);
}
function renderInspector() {
  const host = $("properties"); if (!host) return;
  const doc = activeDoc();
  const scrollTop = host.scrollTop || 0;
  if (!doc) {
    host.innerHTML = `<div class="insp-empty">${icon("sliders")}<b>${esc(t("panel.inspector", "Инспектор"))}</b><span>${esc(t("tooloptions.none", "Откройте документ, чтобы настроить параметры инструмента."))}</span></div>`;
    return;
  }
  const tabs = [["document", "doc", "insp.tab.document", "Документ"], ["layer", "layers", "insp.tab.layer", "Слой"], ["frame", "timeline", "insp.tab.frame", "Кадр"], ["selection", "select", "insp.tab.selection", "Выделение"], ["tool", "tools", "insp.tab.tool", "Инструмент"]];
  const current = S.ui.inspectorTab || "document";
  let html = `<div class="insp-tabs" role="tablist" aria-label="${esc(t("panel.inspector", "Инспектор"))}">${tabs.map(([id, ic, key, fb]) => `<button class="insp-tab ${current === id ? "active" : ""}" role="tab" aria-selected="${current === id}" data-action="inspector-tab" data-tab="${id}" title="${esc(t(key, fb))}" aria-label="${esc(t(key, fb))}"><span>${esc(t("insp.tab.short." + id, t(key, fb)))}</span></button>`).join("")}</div>`;
  html += inspectorTabHtml(doc, current);
  host.innerHTML = html;
  host.scrollTop = scrollTop;
}
function inspectorTabHtml(doc, tab) {
  const info = doc.info;
  const c = ctx(doc);
  const blocked = aiBlocked(doc);
  if (tab === "document") {
    const layers = docLayers(doc), frames = timelineFrames(doc);
    const modified = !!(info.saved && info.saved.is_modified);
    const pathKey = info.source_path ? pathKeyOf(doc.source_root_id || "", info.source_path) : null;
    const thumb = thumbImgHtml(docThumbKey(doc), pathKey, { document_id: doc.document_id, params: { target: "document", scale: 1, max_width: 160, max_height: 160 } }, "doc");
    const paletteName = doc.palette ? (doc.palette.name || doc.palette.palette_id) : "—";
    return `
      <div class="insp-doc-head">
        <div class="insp-doc-thumb">${thumb}</div>
        <div class="insp-doc-meta">
          <span class="insp-doc-name" title="${esc(info.title || "")}">${esc(info.title || t("header.untitled", "Без названия"))}</span>
          <span class="insp-doc-sub" title="${esc(info.source_path || "")}">${esc(info.source_path || t("insp.document.unsaved", "Не сохранён на диск"))}</span>
        </div>
      </div>
      <div class="meta-grid">
        <div class="meta-tile"><span class="k">${esc(t("insp.document.size", "Размер"))}</span><span class="v mono">${info.canvas ? info.canvas.width + "×" + info.canvas.height : "—"}</span></div>
        <div class="meta-tile"><span class="k">${esc(t("insp.document.mode", "Формат"))}</span><span class="v">${esc(String(info.color_mode || "rgba").toUpperCase())}</span></div>
        <div class="meta-tile"><span class="k">${esc(t("insp.document.layers", "Слоёв"))}</span><span class="v mono">${layers.length}</span></div>
        <div class="meta-tile"><span class="k">${esc(t("insp.document.frames", "Кадров"))}</span><span class="v mono">${frames.length}</span></div>
        <div class="meta-tile"><span class="k">${esc(t("insp.document.revision", "Ревизия"))}</span><span class="v mono">${info.revision}</span></div>
        <div class="meta-tile"><span class="k">${esc(t("insp.document.palette", "Палитра"))}</span><span class="v" title="${esc(paletteName)}">${esc(paletteName)}</span></div>
      </div>
      <div class="insp-card">
        <div class="insp-card-title">${icon("shield")}${esc(t("insp.document.state", "Состояние"))}</div>
        <div class="prop-row"><span class="secondary" style="font-size:.7rem">${esc(t("panel.inspector", "Инспектор"))} · ${esc(t("tabs.workspace", "Рабочая среда"))}</span><span class="badge ${modified ? "warning" : "success"}">${esc(modified ? t("insp.document.modified", "Изменён") : t("insp.document.saved", "Сохранён"))}</span></div>
      </div>
      <div class="insp-card">
        <div class="insp-card-title">${icon("bolt")}${esc(t("insp.document.actions", "Быстрые действия"))}</div>
        <div class="btn-row">
          <button data-action="cmd" data-cmd="file.save" ${blocked ? "disabled" : ""}>${icon("save")}${esc(t("action.save", "Сохранить"))}</button>
          <button data-action="dialog-save-as" ${blocked ? "disabled" : ""}>${icon("save-as")}${esc(t("action.save_as", "Сохранить как…"))}</button>
          <button data-action="dialog-export">${icon("export")}${esc(t("action.export", "Экспорт…"))}</button>
        </div>
      </div>`;
  }
  if (tab === "layer") {
    const layer = docLayers(doc).find(l => l.id === c.active_layer_id);
    if (!layer) return `<div class="insp-empty">${icon("layers")}<b>${esc(t("insp.empty.layer", "Слой не выбран"))}</b></div>`;
    const locked = !!layer.locked || !!layer.background;
    const editable = !blocked && !locked;
    const sibs = layerSiblings(doc, layer); const idx = sibs.findIndex(l => l.id === layer.id);
    const kindLabel = layer.kind === "group" ? t("layers.group", "Группа") : layer.kind === "reference" ? t("layers.reference", "Референс") : t("layers.image", "Слой");
    return `
      <div class="insp-doc-head" style="padding:8px 9px">
        <span class="insp-tool-icon">${icon(layer.kind === "group" ? "folder" : layer.kind === "reference" ? "image" : "layers")}</span>
        <div class="insp-doc-meta"><span class="insp-doc-name">${esc(layer.name)}</span><span class="insp-doc-sub">${esc(kindLabel)}${layer.background ? " · Background" : ""}</span></div>
      </div>
      ${locked ? `<div class="insp-card"><div class="prop-row"><span class="secondary" style="font-size:.68rem">${esc(layer.background ? t("layers.background_protected", "Фоновый слой защищён") : t("insp.layer.locked_hint", "Слой заблокирован — разблокируйте для редактирования"))}</span>${icon("lock")}</div></div>` : ""}
      <div class="insp-card">
        <label class="field"><span>${esc(t("option.name", "Имя"))}</span><input type="text" value="${esc(layer.name)}" maxlength="128" data-change="layer-rename" data-id="${esc(layer.id)}" ${blocked ? "disabled" : ""}></label>
        <label class="field"><span>${esc(t("properties.opacity", "Непрозрачность"))}</span><div class="trange">
          <input type="range" min="0" max="255" value="${layer.opacity}" data-change="layer-opacity" data-id="${esc(layer.id)}" data-sync="layer-opacity" ${blocked ? "disabled" : ""} aria-label="${esc(t("properties.opacity", "Непрозрачность"))}">
          <input type="number" min="0" max="255" value="${layer.opacity}" data-change="layer-opacity" data-id="${esc(layer.id)}" data-sync="layer-opacity" ${blocked ? "disabled" : ""} aria-label="${esc(t("properties.opacity", "Непрозрачность"))}"></div></label>
        <label class="field"><span>${esc(t("properties.blend", "Режим наложения"))}</span><select data-change="layer-blend" data-id="${esc(layer.id)}" ${blocked ? "disabled" : ""}>${((S.snap && S.snap.blend_modes) || ["normal"]).map(b => `<option value="${esc(b)}" ${layer.blend_mode === b ? "selected" : ""}>${esc(b)}</option>`).join("")}</select></label>
        <div class="check-row">
          <label><input type="checkbox" ${layer.visible ? "checked" : ""} ${blocked ? "disabled" : ""} data-change="layer-vis" data-id="${esc(layer.id)}"> ${esc(t("layers.visibility", "Видимость"))}</label>
          <label><input type="checkbox" ${layer.locked ? "checked" : ""} ${blocked ? "disabled" : ""} data-change="layer-lock" data-id="${esc(layer.id)}"> ${esc(t("layers.locked", "Блокировка"))}</label>
          <label title="${esc(t("option.clipping", "Clipping"))}"><input type="checkbox" ${layer.clipping ? "checked" : ""} ${blocked ? "disabled" : ""} data-change="layer-prop" data-key="clipping" data-id="${esc(layer.id)}"> ${esc(t("option.clipping", "Clipping"))}</label>
        </div>
      </div>
      <div class="insp-card">
        <div class="insp-card-title">${icon("sliders")}${esc(t("insp.actions", "Действия"))}</div>
        <div class="meta-grid">
          <div class="meta-tile"><span class="k">${esc(t("insp.layer.kind", "Тип"))}</span><span class="v">${esc(kindLabel)}</span></div>
          <div class="meta-tile"><span class="k">${esc(t("insp.layer.order", "Порядок"))}</span><span class="v mono">${Number(layer.order || 0) + 1} / ${sibs.length}</span></div>
          <div class="meta-tile" style="grid-column:1/-1"><span class="k">${esc(t("insp.layer.id", "ID"))}</span><span class="v mono">${esc(layer.id)}</span></div>
        </div>
        <div class="btn-row">
          <button data-action="layer-duplicate" data-id="${esc(layer.id)}" ${editable && layer.kind !== "group" ? "" : "disabled"}>${icon("copy")}${esc(t("action.duplicate", "Дублировать"))}</button>
          <button data-action="layer-move" data-id="${esc(layer.id)}" data-dir="up" ${editable && idx < sibs.length - 1 ? "" : "disabled"} title="${esc(t("action.move_up", "Выше"))}">${icon("arrow-up")}</button>
          <button data-action="layer-move" data-id="${esc(layer.id)}" data-dir="down" ${editable && idx > 0 ? "" : "disabled"} title="${esc(t("action.move_down", "Ниже"))}">${icon("arrow-down")}</button>
          <button class="danger" data-action="layer-delete" data-id="${esc(layer.id)}" ${!blocked && !layer.background ? "" : "disabled"}>${icon("trash")}${esc(t("action.delete", "Удалить"))}</button>
        </div>
      </div>`;
  }
  if (tab === "frame") {
    const frames = timelineFrames(doc);
    const frame = frames.find(f => f.frame_id === c.active_frame_id);
    if (!frame) return `<div class="insp-empty">${icon("timeline")}<b>${esc(t("insp.empty.frame", "Кадр не выбран"))}</b></div>`;
    const cels = timelineCels(doc).filter(cl => cl.frame_id === frame.frame_id).length;
    const frameTags = timelineTags(doc).filter(tg => frame.index >= (tg.start_frame_index != null ? tg.start_frame_index : tg.start_index || 0) && frame.index <= (tg.end_frame_index != null ? tg.end_frame_index : tg.end_index || 0));
    const maxSlider = Math.max(2000, Number(frame.duration_ms) || 100);
    return `
      <div class="insp-doc-head" style="padding:8px 9px">
        <span class="insp-tool-icon">${icon("timeline")}</span>
        <div class="insp-doc-meta"><span class="insp-doc-name">${esc(t("insp.frame.title", "Кадр"))} #${frame.index + 1}</span><span class="insp-doc-sub">${frames.length} ${esc(language() === "ru" ? "всего" : "total")} · ${cels} cel</span></div>
      </div>
      <div class="insp-card">
        <label class="field"><span>${esc(t("properties.duration", "Длительность, мс"))}</span><div class="trange">
          <input type="range" min="10" max="${maxSlider}" step="10" value="${frame.duration_ms}" data-change="frame-duration" data-sync="frame-duration" ${blocked ? "disabled" : ""} aria-label="${esc(t("properties.duration", "Длительность, мс"))}">
          <input type="number" min="1" max="65535" value="${frame.duration_ms}" data-change="frame-duration" data-sync="frame-duration" ${blocked ? "disabled" : ""} aria-label="${esc(t("properties.duration", "Длительность, мс"))}"></div></label>
        <div class="meta-grid">
          <div class="meta-tile"><span class="k">${esc(t("insp.frame.cels", "Cel’ы"))}</span><span class="v mono">${cels}</span></div>
          <div class="meta-tile"><span class="k">${esc(t("insp.document.frames", "Кадров"))}</span><span class="v mono">${frame.index + 1} / ${frames.length}</span></div>
        </div>
      </div>
      <div class="insp-card">
        <div class="insp-card-title">${icon("tag")}${esc(t("insp.frame.tags", "Теги кадра"))}</div>
        <div class="btn-row">${frameTags.length ? frameTags.map(tg => `<span class="tag-chip" style="--tag-color:${esc(tg.color || "#9875F5")}">${icon("tag")}<span class="tag-name">${esc(tg.name)}</span></span>`).join("") : `<span class="muted" style="font-size:.68rem">${esc(t("insp.frame.no_tags", "Нет тегов"))}</span>`}</div>
      </div>
      <div class="insp-card">
        <div class="insp-card-title">${icon("sliders")}${esc(t("insp.frame.actions", "Действия кадра"))}</div>
        <div class="btn-row">
          <button data-action="frame-duplicate" ${blocked ? "disabled" : ""}>${icon("copy")}${esc(t("action.duplicate", "Дублировать"))}</button>
          <button data-action="frame-duration-edit" data-id="${esc(frame.frame_id)}" data-ms="${frame.duration_ms}" ${blocked ? "disabled" : ""}>${icon("sliders")}${esc(t("ctx.set_duration", "Задать длительность…"))}</button>
          <button class="danger" data-action="frame-delete" ${blocked || frames.length <= 1 ? "disabled" : ""}>${icon("trash")}${esc(t("action.delete", "Удалить"))}</button>
        </div>
      </div>`;
  }
  if (tab === "selection") {
    const sel = (doc.selection && doc.selection.selection) || {};
    const b = sel.bounds;
    if (!sel.non_empty || !b) {
      return `<div class="insp-empty">${icon("select")}<b>${esc(t("insp.selection.empty_title", "Нет активного выделения"))}</b><span>${esc(t("insp.selection.hint", "Создайте выделение инструментом «Выделение» на холсте."))}</span></div>`;
    }
    return `
      <div class="insp-card">
        <div class="insp-card-title">${icon("select")}${esc(t("properties.selection", "Выделение"))}</div>
        <div class="meta-grid">
          <div class="meta-tile"><span class="k">${esc(t("insp.document.size", "Размер"))}</span><span class="v mono">${b.width}×${b.height}</span></div>
          <div class="meta-tile"><span class="k">${esc(t("insp.selection.origin", "Позиция"))}</span><span class="v mono">x ${b.x} · y ${b.y}</span></div>
        </div>
      </div>
      <div class="insp-card">
        <div class="insp-card-title">${icon("move")}${esc(t("insp.selection.move", "Сдвиг на 1 px"))}</div>
        <div class="nudge-pad">
          <span></span><button data-action="sel-move" data-dx="0" data-dy="-1" ${blocked ? "disabled" : ""} title="↑" aria-label="Up">${icon("arrow-up")}</button><span></span>
          <button data-action="sel-move" data-dx="-1" data-dy="0" ${blocked ? "disabled" : ""} title="←" aria-label="Left">${icon("arrow-left")}</button>
          <button data-action="sel-move" data-dx="0" data-dy="1" ${blocked ? "disabled" : ""} title="↓" aria-label="Down">${icon("arrow-down")}</button>
          <button data-action="sel-move" data-dx="1" data-dy="0" ${blocked ? "disabled" : ""} title="→" aria-label="Right">${icon("arrow-right")}</button>
        </div>
      </div>
      <div class="insp-card">
        <div class="insp-card-title">${icon("sliders")}${esc(t("insp.selection.actions", "Операции с выделением"))}</div>
        <div class="btn-row">
          <button data-action="sel-invert" ${blocked ? "disabled" : ""}>${icon("select")}${esc(t("action.invert_selection", "Инвертировать"))}</button>
          <button data-action="sel-clear" ${blocked ? "disabled" : ""}>${icon("close")}${esc(t("action.clear_selection", "Снять выделение"))}</button>
          <button class="danger" data-action="sel-delete" ${blocked ? "disabled" : ""}>${icon("trash")}${esc(t("action.delete_selection", "Удалить содержимое"))}</button>
        </div>
      </div>`;
  }
  if (tab === "tool") {
    if (!doc) return `<div class="insp-empty">${icon("tools")}<span>${esc(t("insp.tool.none_doc", "Откройте документ, чтобы настроить инструмент."))}</span></div>`;
    const current = doc.view.current_tool || "pencil";
    return `
      <div class="insp-doc-head" style="padding:8px 9px">
        <span class="insp-tool-icon">${icon(TOOL_ICONS[current] || "pencil")}</span>
        <div class="insp-doc-meta"><span class="insp-doc-name">${esc(t("tool." + current, current))}</span><span class="insp-doc-sub">${esc(t("insp.tool.shortcut", "Клавиша"))}: ${esc(TOOL_KEYS[current] || "—")}</span></div>
      </div>
      <div class="insp-card">
        <div class="insp-card-title">${icon("sliders")}${esc(t("panel.tool_props", "Свойства инструмента"))}</div>
        ${toolOptionsHtml(doc)}
      </div>
      <div class="insp-card">
        <div class="insp-card-title">${icon("info")}${esc(t("insp.tool.about", "Описание"))}</div>
        <span class="secondary" style="font-size:.7rem;line-height:1.5">${esc(t("tool.desc." + current, current))}</span>
      </div>`;
  }
  return "";
}
function taskStatusInfo(status) {
  const s = String(status || "").toLowerCase();
  if (s === "running" || s === "in_progress") return { cls: "running", key: "ai.status.running", fb: "Выполняется" };
  if (s === "queued" || s === "pending") return { cls: "muted", key: "ai.status.queued", fb: "В очереди" };
  if (s === "completed" || s === "succeeded" || s === "done") return { cls: "success", key: "ai.status.completed", fb: "Готово" };
  if (s === "failed" || s === "error") return { cls: "error", key: "ai.status.failed", fb: "Ошибка" };
  if (s === "cancelled" || s === "canceled") return { cls: "muted", key: "ai.status.cancelled", fb: "Отменено" };
  if (s.includes("await") || s.includes("confirm")) return { cls: "warning", key: "ai.status.awaiting", fb: "Ожидает подтверждения" };
  return { cls: "muted", key: "", fb: s || "—" };
}
function numericProgress(task) {
  const p = task && task.progress;
  if (!p) return null;
  if (typeof p === "number" && Number.isFinite(p)) return p <= 1 ? p * 100 : p;
  if (typeof p === "object") {
    if (typeof p.percent === "number") return p.percent;
    if (typeof p.ratio === "number") return p.ratio * 100;
    if (typeof p.current === "number" && typeof p.total === "number" && p.total > 0) return (p.current / p.total) * 100;
  }
  return null;
}
function renderAiPanel() {
  const ai = (S.snap && S.snap.ai) || { tasks: [], recent_actions: [], errors: [] };
  const rawLease = leaseInfo(ai.lease);
  const lease = rawLease && rawLease.kind !== "ui" ? rawLease : null;
  const tasks = ai.tasks || [];
  const actions = ai.recent_actions || [];
  const errors = ai.errors || [];
  const attach = S.snap && S.snap.mcp_attach;
  const online = !!(attach && attach.enabled);
  const activeTasks = tasks.filter(x => !["completed", "succeeded", "done", "failed", "error", "cancelled", "canceled"].includes(String(x.status || "").toLowerCase()));
  const historyTasks = tasks.filter(x => ["completed", "succeeded", "done", "failed", "error", "cancelled", "canceled"].includes(String(x.status || "").toLowerCase()));
  const running = !!lease || activeTasks.some(x => String(x.status).toLowerCase() === "running");
  const conn = $("aiConnState"), connLabel = $("aiConnLabel");
  if (conn) conn.className = "ai-conn " + (running ? "running" : online ? "online" : "");
  if (connLabel) connLabel.textContent = running ? t("ai.status.running", "Выполняется") : online ? t("ai.connected", "Подключено") : t("ai.local", "Локально");
  let html = "";
  if (lease) {
    const label = lease.label || t("ai.agent_running", "Выполняет задачу…");
    const agent = lease.agent || lease.display_name || "";
    const stagedCount = Number(ai.staged_operation_count) || 0;
    html += `<div class="ai-card running">
      <div class="ai-panel-head" style="margin-bottom:0">
        <span class="ai-avatar">${icon("sparkles")}</span>
        <div style="min-width:0;flex:1"><div class="ai-title">${esc(agent || t("ai.assistant", "Pixora Assistant"))}</div><div class="ai-subtitle">${esc(t("ai.agent_running", "Выполняет задачу…"))}</div></div>
      </div>
      <div class="ai-card-top" style="margin-top:2px"><b style="flex:1">${esc(label)}</b><span class="badge running">${esc(t("ai.status.running", "Выполняется"))}</span></div>
      ${stagedCount > 0 ? `<div class="ai-progress indeterminate"><span></span></div>` : ""}
      <div class="ai-label secondary" style="font-size:.66rem">${esc(stagedCount > 0 ? t("ai.staged_ready", "Изменения ожидают коммита агентом. Просмотрите их перед подтверждением.") : t("ai.staged_waiting", "Агент ещё не передал изменения"))}</div>
      <div class="ai-stats">
        <span class="ai-stat">${esc(t("ai.changes", "Изменения"))}: <b>${stagedCount}</b></span>
        <span class="ai-stat">${esc(lease.kind || lease.holder_kind || "AI")}</span>
        ${lease.transaction_id ? `<span class="ai-stat mono" title="${esc(lease.transaction_id)}">${esc(String(lease.transaction_id).slice(-10))}</span>` : ""}
      </div>
      <div class="btn-row">
        <button data-action="ai-staged" title="${esc(t("ai.review", "Проверить изменения"))}">${icon("eye")}${esc(t("ai.review", "Проверить изменения"))}</button>
        <button class="danger" data-action="ai-takeover" title="${esc(t("ai.takeover_hint", "Забрать управление — отклонить незакоммиченные изменения AI."))}">${esc(t("action.takeover", "Забрать управление"))}</button>
      </div>
    </div>`;
  }
  for (const task of activeTasks) {
    const st = taskStatusInfo(task.status);
    const pct = numericProgress(task);
    const title = task.label || task.kind || task.task_id || "Task";
    html += `<div class="ai-card ${st.cls === "running" ? "running" : ""}">
      <div class="ai-card-top"><b style="flex:1">${esc(title)}</b><span class="badge ${st.cls}">${esc(t(st.key, st.fb))}</span></div>
      <div class="ai-meta">${esc(task.kind || "task")}${task.task_id ? " · " + esc(String(task.task_id).slice(-10)) : ""}</div>
      ${pct != null ? `<div class="ai-progress"><span style="width:${clamp(pct, 0, 100)}%"></span></div>` : (st.cls === "running" ? `<div class="ai-progress indeterminate"><span></span></div>` : "")}
      ${task.cancellable ? `<div class="btn-row"><button data-action="task-cancel" data-id="${esc(task.task_id)}">${esc(t("action.stop_task", "Остановить задачу"))}</button></div>` : ""}
      ${task.error ? `<div class="ai-meta" style="color:var(--error)">${esc(task.error.code || "")}: ${esc(task.error.message || "")}</div>` : ""}
      ${task.result ? `<details class="ai-details"><summary>${esc(t("ai.task_result", "Результат"))}</summary><pre>${esc(JSON.stringify(task.result, null, 2).slice(0, 1400))}</pre></details>` : ""}
    </div>`;
  }
  const hasHistory = actions.length || historyTasks.length || errors.length;
  if (!lease && !activeTasks.length && !hasHistory) {
    const cmd = online ? (attach.attach_command || (attach.instance_id ? "pixora-mcp --attach " + attach.instance_id : "")) : "";
    html += `<div class="ai-empty">
      <span class="ai-empty-orb">${icon("sparkles")}</span>
      <b>${esc(t("ai.empty_title", "AI готов к работе"))}</b>
      <p>${esc(t("ai.empty_hint", "Здесь появятся активные задачи, транзакции и история изменений документа."))}</p>
      ${online && cmd ? `<div style="width:100%;margin-top:2px"><div class="ai-meta" style="text-align:left;margin-bottom:4px">${esc(t("ai.attach_hint", "Подключите MCP-агента к этой сессии:"))}</div><div class="ai-connect-box"><code title="${esc(cmd)}">${esc(cmd)}</code><button class="icon-btn" data-action="copy-attach" data-copy="${esc(cmd)}" title="${esc(t("ai.copy_command", "Копировать команду"))}" aria-label="${esc(t("ai.copy_command", "Копировать команду"))}">${icon("copy")}</button></div></div>` : ""}
    </div>`;
  }
  if (hasHistory) {
    const items = [];
    actions.slice(0, 8).forEach((entry, i) => {
      const label = entry.label || entry.id || "AI change";
      const metaParts = [];
      if (entry.revision_after != null) metaParts.push("rev " + entry.revision_after);
      if (entry.origin && entry.origin.agent) metaParts.push(entry.origin.agent);
      const ts = entry.timestamp_ms || entry.created_at_ms;
      if (ts) metaParts.push(fmtClock(ts));
      items.push(`<div class="ai-history-item"><span class="ai-history-icon">${icon("check")}</span><div class="ai-history-main"><span class="ai-history-title">${esc(label)}</span><span class="ai-history-meta">${esc(t("ai.history_done", "Готово") + (metaParts.length ? " · " + metaParts.join(" · ") : ""))}</span></div>${i === 0 && entry.current ? `<button data-action="ai-undo" title="${esc(t("ai.history_undone_hint", "Отменить последнюю запись AI"))}">${esc(t("action.undo", "Отменить"))}</button>` : ""}</div>`);
    });
    historyTasks.slice(0, 8).forEach(task => {
      const st = taskStatusInfo(task.status);
      const iconName = st.cls === "success" ? "check" : st.cls === "error" ? "close" : st.cls === "warning" ? "warning" : "close";
      const cls = st.cls === "error" ? "failed" : st.cls === "warning" ? "awaiting" : st.cls === "success" ? "success" : "cancelled";
      const title = task.label || task.kind || task.task_id || "Task";
      const meta = [t(st.key, st.fb), task.task_id ? String(task.task_id).slice(-10) : ""].filter(Boolean).join(" · ");
      items.push(`<div class="ai-history-item"><span class="ai-history-icon ${cls}">${icon(iconName)}</span><div class="ai-history-main"><span class="ai-history-title">${esc(title)}</span><span class="ai-history-meta">${esc(meta)}</span></div></div>`);
    });
    errors.slice(-4).forEach(err => {
      const data = err.data || {};
      const desc = (err.type || "TaskFailed") + (data.code ? " · " + data.code : "");
      items.push(`<div class="ai-history-item"><span class="ai-history-icon failed">${icon("close")}</span><div class="ai-history-main"><span class="ai-history-title">${esc(t("ai.failed_title", "Ошибка задачи"))}</span><span class="ai-history-meta">${esc(desc)}</span></div></div>`);
    });
    html += `<div class="ai-section">${icon("history")}${esc(t("ai.history", "История"))}<span class="count">${actions.length + historyTasks.length + errors.length}</span></div><div>${items.join("")}</div>`;
  }
  $("aiPanel").innerHTML = html;
}
function renderBanner() {
  const banner = $("aiBanner"); if (!banner) return;
  const doc = activeDoc();
  const lease = leaseInfo(doc && doc.info && doc.info.lease);
  const wasHidden = banner.classList.contains("hidden");
  const shouldShow = !!(lease && lease.kind !== "ui");
  if (!shouldShow) {
    banner.classList.add("hidden"); banner.innerHTML = "";
    if (wasHidden === false) scheduleCanvas(30);
    return;
  }
  banner.classList.remove("hidden");
  if (wasHidden) scheduleCanvas(30);
  banner.innerHTML = `${icon("sparkles", "banner-ico")}<b>${esc(t("ai.lease_banner", "AI редактирует документ"))}</b>
    <span>${esc(lease.label || "")}</span>
    <span class="muted">${esc(lease.kind || lease.holder_kind || "")}${lease.transaction_id ? " " + esc(lease.transaction_id) : ""}</span>
    <span class="spacer"></span>
    <button data-action="ai-staged">${esc(t("ai.review", "Проверить изменения"))}</button>
    <button data-action="ai-takeover" class="danger">${esc(t("action.takeover", "Забрать управление"))}</button>`;
}
function renderStart() {
  const welcome = $("welcomeScreen"), work = $("studioWork");
  const doc = activeDoc();
  $("canvasWrap").classList.toggle("hidden", !doc);
  if (doc) {
    welcome.classList.add("hidden"); work.classList.remove("hidden");
    S.lastWelcomeHtml = null;
    return;
  }
  welcome.classList.remove("hidden"); work.classList.add("hidden");
  const roots = (S.snap && S.snap.settings && S.snap.settings.workspace_roots) || [];
  if (!S.recent.loaded && !S.recent.loading) loadRecent();
  const html = welcomeHtml(roots);
  if (S.lastWelcomeHtml !== html) { welcome.innerHTML = html; S.lastWelcomeHtml = html; }
}
function welcomeHtml(roots) {
  const entries = S.recent.entries || [];
  const hasRoots = roots.length > 0;
  const loading = S.recent.loading && !S.recent.loaded;
  let right = "";
  if (S.recent.error) {
    right = `<div class="welcome-empty"><span class="welcome-empty-art">${icon("warning")}</span><b>${esc(t("welcome.recent_error", "Не удалось загрузить список файлов"))}</b><p>${esc(S.recent.error)}</p><div class="btn-row"><button data-action="recent-refresh">${icon("refresh")}${esc(t("action.retry", "Обновить"))}</button></div></div>`;
  } else if (!hasRoots) {
    right = `<div class="welcome-empty"><span class="welcome-empty-art">${icon("folder-plus")}</span><b>${esc(t("welcome.no_roots_title", "Рабочая папка не подключена"))}</b><p>${esc(t("welcome.no_roots_hint", "Добавьте путь к папке в настройках, чтобы открывать и сохранять проекты."))}</p><div class="btn-row"><button class="primary" data-action="dialog-settings">${icon("settings")}${esc(t("welcome.open_settings", "Настройки папок"))}</button><button data-action="dialog-open">${icon("open")}${esc(t("welcome.open", "Открыть документ"))}</button></div></div>`;
  } else if (!entries.length) {
    right = loading
      ? `<div class="welcome-empty"><span class="welcome-empty-art">${icon("refresh")}</span><b>${esc(t("welcome.recent", "Недавние документы"))}</b><p>${esc(t("welcome.no_recent", "Файлов пока нет"))}</p></div>`
      : `<div class="welcome-empty"><span class="welcome-empty-art">${icon("image")}</span><b>${esc(t("welcome.empty_title", "Пока нет недавних документов"))}</b><p>${esc(t("welcome.empty_hint", "Создайте новый документ или откройте файл из рабочей папки — он появится в этом списке."))}</p><div class="btn-row"><button class="primary" data-action="dialog-new">${icon("new")}${esc(t("welcome.new", "Новый документ"))}</button><button data-action="dialog-open">${icon("open")}${esc(t("welcome.open", "Открыть документ"))}</button></div></div>`;
  } else {
    const tabs = (S.snap && S.snap.tabs) || [];
    right = `<div class="recent-grid">${entries.map(entry => {
      const pk = pathKeyOf(entry.root_id, entry.path);
      const openTab = entry.open_document_id ? tabs.find(tb => tb.document_id === entry.open_document_id) : null;
      const ext = String(entry.file_name || entry.path || "").split(".").pop().toLowerCase();
      const fallback = ext === "pixora" ? "doc" : "image";
      let thumbHtml;
      if (openTab) {
        const key = `doc:${entry.open_document_id}:${openTab.revision != null ? openTab.revision : entry.revision || 0}`;
        thumbHtml = thumbImgHtml(key, pk, { document_id: entry.open_document_id, params: { target: "document", scale: 1, max_width: 160, max_height: 160 } }, fallback);
      } else {
        const cached = S.pathThumbs[pk];
        thumbHtml = `<img data-path-thumb="${esc(pk)}"${cached ? ` src="${cached}"` : ""} alt="">${icon(fallback, "thumb-fallback")}`;
      }
      const meta = [];
      if (entry.width && entry.height) meta.push(`${entry.width}×${entry.height}`);
      if (entry.color_mode) meta.push(String(entry.color_mode).toUpperCase());
      meta.push(fmtBytes(entry.size));
      const folder = String(entry.path || "").includes("/") ? entry.path.split("/").slice(0, -1).join("/") : "";
      const sub = [folder, entry.root_name || "", fmtDate(entry.modified_ms)].filter(Boolean).join(" · ");
      return `<button class="recent-card" data-action="recent-open" data-root="${esc(entry.root_id)}" data-path="${esc(entry.path)}" title="${esc((entry.root_name || "") + " / " + entry.path)}">
        <span class="recent-thumb">${thumbHtml}${openTab ? `<span class="open-dot"></span>` : ""}</span>
        <span class="recent-info">
          <span class="recent-name">${esc(entry.title || entry.file_name || "Untitled")}</span>
          <span class="recent-meta">${esc(meta.join(" · "))}</span>
          <span class="recent-sub">${esc(sub)}</span>
          ${openTab ? `<span class="badge success recent-badge">${esc(t("welcome.open_now", "Открыт сейчас"))}</span>` : `<span class="badge recent-badge">${esc((ext || "file").toUpperCase())}</span>`}
        </span>
      </button>`;
    }).join("")}</div>`;
  }
  return `<div class="welcome-card">
    <div class="welcome-left">
      <div class="welcome-brand">
        <span class="welcome-logo" aria-hidden="true">${icon("logo")}</span>
        <div><div class="welcome-kicker">${esc(t("welcome.kicker", "Pixora Creative Studio"))}</div><h1>${esc(t("welcome.title", "Добро пожаловать в Pixora"))}</h1></div>
      </div>
      <p class="welcome-lead">${esc(t("welcome.subtitle", "Творческая студия пиксель-арта и анимации. Начните с чистого холста или продолжите работу над существующим проектом."))}</p>
      <div class="welcome-actions">
        <button class="welcome-action primary" data-action="dialog-new">
          <span class="wa-icon">${icon("new")}</span>
          <span class="wa-text"><b>${esc(t("welcome.new", "Новый документ"))}</b><span>${esc(t("welcome.new_hint", "Чистый холст, размер и цветовой режим на выбор"))}</span></span>
          <kbd>Ctrl N</kbd>
        </button>
        <button class="welcome-action" data-action="dialog-open">
          <span class="wa-icon">${icon("open")}</span>
          <span class="wa-text"><b>${esc(t("welcome.open", "Открыть документ"))}</b><span>${esc(t("welcome.open_hint", "Файл .pixora, PNG или ASE из рабочей папки"))}</span></span>
          <kbd>Ctrl O</kbd>
        </button>
      </div>
      <div class="welcome-secondary-actions">
        <button class="btn-soft" data-action="dialog-settings">${icon("settings")}<span>${esc(t("action.settings", "Настройки"))}</span></button>
        <button class="btn-soft" data-action="dialog-recovery">${icon("history")}<span>${esc(t("welcome.recovery", "Восстановление"))}</span></button>
        <button class="btn-soft" data-action="dialog-shortcuts">${icon("keyboard")}<span>${esc(t("dialog.shortcuts_title", "Горячие клавиши"))}</span></button>
      </div>
      <div class="welcome-tips">
        <span class="welcome-tip"><kbd>Ctrl</kbd>+<kbd>K</kbd> ${esc(t("cmdk.cat.commands", "Команды"))}</span>
        <span class="welcome-tip"><kbd>B</kbd><kbd>E</kbd><kbd>I</kbd> ${esc(t("start.tip_tools", "переключение инструментов"))}</span>
        <span class="welcome-tip"><kbd>Ctrl</kbd>+<kbd>Z</kbd> ${esc(t("start.tip_undo", "отменить"))}</span>
      </div>
      <div class="welcome-foot">${icon("shield")} <span>${esc(t("start.local_hint", "Всё работает локально — файлы остаются на этом компьютере."))}</span>${roots.length ? `<span>· ${roots.map(r => esc(r.display_name)).join(", ")}</span>` : ""}</div>
    </div>
    <div class="welcome-right">
      <div class="welcome-right-head">
        <div><h2>${esc(t("welcome.recent", "Недавние документы"))}</h2><p>${esc(t("welcome.recent_sub", "Файлы из рабочих папок, отсортированные по дате изменения"))}</p></div>
        <button class="icon-btn" data-action="recent-refresh" title="${esc(t("action.retry", "Обновить"))}" aria-label="${esc(t("action.retry", "Обновить"))}">${icon("refresh")}</button>
      </div>
      ${right}
    </div>
  </div>`;
}
function renderStatus() {
  const doc = activeDoc();
  const zoomEl = $("zoomLabel");
  const zoomValue = lastCanvas ? lastCanvas.zoom : V.zoom;
  if (zoomEl) zoomEl.textContent = Math.round(zoomValue * 100) + "%";
  const grid = $("btnGrid"), onion = $("btnOnion");
  if (grid) grid.classList.toggle("active", !!(doc && doc.view.grid_visible));
  if (onion) onion.classList.toggle("active", !!(doc && doc.view.onion_enabled));
  const statusEl = $("status"); if (!statusEl) return;
  if (!doc) {
    statusEl.innerHTML = `<span class="status-item">${icon("doc")}<b>Pixora ${esc((S.snap && S.snap.version) || "")}</b></span><span class="status-item">${esc(t("status.no_document", "Нет открытого документа"))}</span><span class="status-spacer"></span><span class="status-pill">${icon("shield")}${esc(t("ai.local_connection", "Локальный режим"))}</span>`;
    return;
  }
  const c = ctx(doc);
  const layer = docLayers(doc).find(l => l.id === c.active_layer_id);
  const frame = timelineFrames(doc).find(f => f.frame_id === c.active_frame_id);
  const lease = leaseInfo(doc.info.lease);
  const leaseText = lease ? (lease.kind === "ui" ? t("status.lease_gesture", "Ваш жест") : t("status.lease_ai", "AI редактирует")) : t("status.lease_free", "Свободно");
  const leaseCls = lease ? (lease.kind === "ui" ? "accent" : "danger") : "";
  const tasks = (S.snap.ai && S.snap.ai.tasks) || [];
  const activeTasks = tasks.filter(x => ["running", "queued"].includes(String(x.status || "").toLowerCase())).length;
  const modified = !!(doc.info.saved && doc.info.saved.is_modified);
  const savedPill = modified
    ? `<span class="status-pill dirty"><span style="width:6px;height:6px;border-radius:50%;background:currentColor"></span>${esc(t("status.modified", "Изменён"))}</span>`
    : `<span class="status-pill ok">${icon("check")}${esc(t("status.saved", "Сохранён"))}</span>`;
  const zoomPct = Math.round(zoomValue * 100);
  const dims = doc.info.canvas ? `${doc.info.canvas.width} × ${doc.info.canvas.height}` : "—";
  statusEl.innerHTML = `
    <span class="status-item">${icon("doc")}<b>${esc(dims)}</b><span>· ${esc(String(doc.info.color_mode || "rgba").toUpperCase())}</span></span>
    <span class="status-item">${icon("zoom")}${esc(t("status.zoom", "Масштаб"))} <b>${zoomPct}%</b></span>
    <span class="status-item">${icon("move")}<b>${esc(statusCursor || "—")}</b></span>
    <span class="status-item status-layer" title="${esc(t("status.layer", "Слой") + ": " + (layer ? layer.name : "—"))}">${icon("layers")}<span>${esc(layer ? layer.name : "—")}</span></span>
    <span class="status-item">${icon("timeline")}<span>${esc(frame ? "#" + (frame.index + 1) : "—")}</span></span>
    <span class="status-item">${icon("history")}rev <b>${doc.info.revision}</b></span>
    <span class="status-spacer"></span>
    ${activeTasks ? `<span class="status-pill accent">${icon("sparkles")}${esc(t("status.tasks", "Задачи"))}: ${activeTasks}</span>` : ""}
    ${leaseCls ? `<span class="status-pill ${leaseCls}">${icon("shield")}${esc(leaseText)}</span>` : ""}
    ${savedPill}
    <span class="status-doc" title="${esc(doc.info.source_path || doc.document_id)}">${esc(doc.info.source_path || doc.document_id)}</span>`;
}
function renderToasts() {
  const host = $("toasts"); if (!host) return;
  const server = ((S.snap && S.snap.toasts) || []).slice(-3).map(x => ({ id: "s" + x.id, message: x.message, tone: x.tone || "info", serverId: x.id }));
  const all = server.concat(S.localToasts.slice(-4)).slice(-3);
  host.innerHTML = all.map(x => {
    const tone = ["success", "error", "warning", "warn", "info"].includes(x.tone) ? x.tone : "info";
    const iconName = TOAST_ICONS[tone] || "info";
    return `<div class="toast ${esc(tone)}" role="alert">${icon(iconName, "toast-ico")}<span class="toast-msg">${esc(x.message)}</span>
      <button class="icon-btn" data-action="toast-dismiss" data-id="${esc(x.id)}" data-server="${x.serverId != null ? esc(x.serverId) : ""}" aria-label="${esc(t("action.close", "Закрыть"))}">${icon("close")}</button></div>`;
  }).join("");
}
