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
