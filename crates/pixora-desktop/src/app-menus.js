"use strict";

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
