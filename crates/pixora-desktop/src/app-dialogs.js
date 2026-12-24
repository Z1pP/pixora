"use strict";

// ---------------------------------------------------------------------------
// Modal dialogs
// ---------------------------------------------------------------------------
let renderedModalRef = null;
function openModal(kind, title, bodyHtml, onSubmit, submitLabel, wide = false, iconName = null, submitClass = "primary") {
  exportPreviewSeq += 1;
  stagedPreviewSeq += 1;
  S.modal = { kind, title, bodyHtml, onSubmit, submitLabel, wide, iconName, submitClass };
  renderedModalRef = null;
  renderModal();
  setTimeout(() => {
    const first = document.querySelector("#modalRoot input:not([type=hidden]):not([disabled]), #modalRoot select, #modalRoot button.primary");
    if (first) { try { first.focus(); if (first.select) first.select(); } catch (_) {} }
  }, 0);
}
function closeModal() {
  exportPreviewSeq += 1; stagedPreviewSeq += 1;
  S.modal = null;
  renderModal();
}
function renderModal() {
  const root = $("modalRoot"); if (!root) return;
  if (!S.modal) {
    if (renderedModalRef !== null) { root.innerHTML = ""; renderedModalRef = null; }
    return;
  }
  if (renderedModalRef === S.modal) return;
  renderedModalRef = S.modal;
  const m = S.modal;
  const ic = m.iconName ? `<span class="modal-ico">${icon(m.iconName)}</span>` : "";
  root.innerHTML = `<div class="modal-backdrop" data-modal-backdrop="1">
    <div class="modal ${m.wide ? "wide" : ""}" role="dialog" aria-modal="true" aria-label="${esc(m.title)}">
      <div class="modal-head">${ic}<h2>${esc(m.title)}</h2>
        <button type="button" class="icon-btn" data-modal-cancel="1" aria-label="${esc(t("action.close", "Закрыть"))}">${icon("close")}</button>
      </div>
      <form id="modalForm" autocomplete="off">
        <div class="modal-body">${m.bodyHtml || ""}</div>
        <div class="actions">
          <button type="button" data-modal-cancel="1">${esc(m.onSubmit ? t("action.cancel", "Отмена") : t("action.close", "Закрыть"))}</button>
          ${m.onSubmit ? `<button type="submit" class="${esc(m.submitClass || "primary")}">${esc(m.submitLabel || t("action.confirm", "Подтвердить"))}</button>` : ""}
        </div>
      </form>
    </div></div>`;
  const form = $("modalForm");
  if (form) form.onsubmit = async ev => {
    ev.preventDefault();
    const data = {};
    for (const el of form.querySelectorAll("[name]")) {
      if (el.type === "checkbox") data[el.name] = el.checked;
      else if (el.type === "number") data[el.name] = el.value === "" ? null : Number(el.value);
      else if (el.type === "radio") { if (el.checked) data[el.name] = el.value; }
      else data[el.name] = el.value;
    }
    if (S.modal && S.modal.onSubmit) {
      const submitBtn = form.querySelector('button[type="submit"]');
      if (submitBtn) { submitBtn.disabled = true; submitBtn.classList.add("loading"); }
      try { await S.modal.onSubmit(data); }
      catch (e) { showError(e); }
      finally {
        if (submitBtn && document.body.contains(submitBtn)) { submitBtn.disabled = false; submitBtn.classList.remove("loading"); }
      }
    }
  };
  root.querySelectorAll("[data-modal-cancel]").forEach(btn => { btn.onclick = closeModal; });
  const backdrop = root.querySelector("[data-modal-backdrop]");
  if (backdrop) backdrop.addEventListener("mousedown", ev => { if (ev.target === backdrop) closeModal(); });
}
function confirmDialog(title, message, onConfirm, confirmLabel, iconName = "help") {
  openModal("confirm", title, `<p>${esc(message)}</p>`, async () => { closeModal(); await onConfirm(); }, confirmLabel || t("action.confirm", "Подтвердить"), false, iconName === "help" ? "warning" : iconName, "primary danger");
}
function postNativeIpc(message) {
  if (window.ipc && typeof window.ipc.postMessage === "function") window.ipc.postMessage(message);
}
window.pixoraRequestClose = function () {
  const modifiedTabs = ((S.snap && S.snap.tabs) || []).filter(tab => tab.modified);
  if (!modifiedTabs.length) { postNativeIpc("pixora:close"); return "close"; }
  if (S.modal && S.modal.kind === "close_app") return "prompt";
  const names = modifiedTabs.map(tab => tab.title || "Untitled").join(", ");
  openModal("close_app", t("panel.confirm", "Confirmation"),
    `<p>${esc(t("dialog.confirm_close_app", "There are unsaved changes. Close the app without saving?"))}</p><p class="secondary" style="font-size:.72rem">${esc(names)}</p>`,
    async () => { closeModal(); postNativeIpc("pixora:close"); },
    t("action.close_without_saving", "Close without saving"), false, "warning", "primary danger");
  return "prompt";
};
window.addEventListener("beforeunload", ev => {
  if (window.ipc) return;
  const tabs = (S.snap && S.snap.tabs) || [];
  if (tabs.some(tab => tab.modified)) { ev.preventDefault(); ev.returnValue = ""; }
});
function toastPromise(promise) { return promise.catch(e => { showError(e); return null; }); }

// ---------------------------------------------------------------------------
// Dialog openers
// ---------------------------------------------------------------------------
function dialogNew() {
  openModal("new_document", t("panel.new_document", "Новый документ"), `
    <div class="field"><span>${esc(t("dialog.preset", "Быстрый размер"))}</span>
      <div class="preset-row">${[[16, 16], [32, 32], [64, 64], [128, 128], [256, 256]].map(([w, h]) => `<button type="button" class="preset-chip" data-new-preset="${w}">${w}×${h}</button>`).join("")}</div>
    </div>
    <div class="modal-split">
      <label class="field"><span>${esc(t("option.width", "Ширина"))}</span><input name="width" type="number" min="1" max="4096" value="64" required></label>
      <label class="field"><span>${esc(t("option.height", "Высота"))}</span><input name="height" type="number" min="1" max="4096" value="64" required></label>
    </div>
    <label class="field"><span>${esc(t("option.name", "Имя"))}</span><input name="name" type="text" maxlength="256" value="Untitled"></label>
    <label class="field"><span>${esc(t("option.color_mode", "Цветовой режим"))}</span><select name="color_mode">
      <option value="rgba">${esc(t("dialog.color_mode.rgba", "RGBA — полноцветный"))}</option>
      <option value="indexed">${esc(t("dialog.color_mode.indexed", "Indexed — индексированная палитра"))}</option>
      <option value="grayscale">${esc(t("dialog.color_mode.grayscale", "Grayscale — оттенки серого"))}</option>
    </select></label>
    <p class="secondary" style="font-size:.68rem;margin:0">${esc(t("dialog.new.note", "Документ создаётся с прозрачным фоном и одним слоем."))}</p>`,
    async d => {
      await api("document/new", { width: Number(d.width), height: Number(d.height), color_mode: d.color_mode, name: d.name, background: "transparent" });
      closeModal(); S.recent.loaded = false; await refreshState(true);
    }, t("action.new", "Создать"), false, "new");
  const root = $("modalRoot");
  root.querySelectorAll("[data-new-preset]").forEach(btn => { btn.onclick = () => { const form = $("modalForm"); if (!form) return; form.elements.width.value = btn.dataset.newPreset; form.elements.height.value = btn.dataset.newPreset; }; });
}
async function dialogOpen(subdir = "", rootId = null) {
  let roots = (S.snap.settings && S.snap.settings.workspace_roots) || [];
  let files = { entries: [], root_id: rootId || (roots[0] && roots[0].root_id) || null, subdir };
  if (roots.length) {
    const rid = rootId || roots[0].root_id;
    try { files = await api("roots/files", { root_id: rid, subdir }); }
    catch (e) { showError(e); files.root_id = rid; }
  }
  const currentRoot = files.root_id || rootId || (roots[0] && roots[0].root_id);
  const entriesHtml = files.entries.length
    ? files.entries.map(en => `<div class="file-row">
        <button type="button" class="file-open" data-file="${esc(en.path)}" data-dir="${en.is_dir ? 1 : 0}">${icon(en.is_dir ? "folder" : (String(en.name).toLowerCase().endsWith(".pixora") ? "doc" : "image"))}<span>${esc(en.name)}${en.is_dir ? "/" : ""}</span></button>
        ${en.is_dir ? "" : `<span class="tag">${esc(fmtBytes(en.size))}</span>`}${!en.is_dir && en.modified_ms ? `<span class="muted" style="font-size:.6rem">${esc(fmtDate(en.modified_ms))}</span>` : ""}
      </div>`).join("")
    : `<div class="muted" style="padding:10px;font-size:.72rem">${esc(roots.length ? t("dialog.open.empty", "В этой папке нет подходящих файлов") : t("start.no_roots", "Workspace root не настроен. Добавьте путь в настройках."))}</div>`;
  const body = `
    <div class="field"><span>${esc(t("dialog.open.roots", "Рабочие папки"))}</span>
      <div class="row">${roots.map(r => `<button type="button" data-root="${esc(r.root_id)}" class="${currentRoot === r.root_id ? "active" : ""}">${icon("folder")}${esc(r.display_name)}</button>`).join("") || `<span class="muted" style="font-size:.7rem">${esc(t("start.no_roots", "Workspace root не настроен. Добавьте путь в настройках."))}</span>`}</div>
    </div>
    <div class="field"><span>${esc(t("option.root_path", "Путь workspace root"))}</span>
      <div class="row"><input type="text" id="newRootPath" placeholder="C:\\path\\to\\workspace" style="flex:1"><button type="button" id="btnAddRoot">${icon("folder-plus")}${esc(t("dialog.open.add_root", "Добавить папку"))}</button></div></div>
    <div class="field"><span>${esc(t("panel.files", "Файлы workspace"))}${files.subdir ? ` · /${esc(files.subdir)}` : ""}</span>
      <div class="save-file-list" style="max-height:280px">
        ${files.subdir ? `<div class="file-row"><button type="button" class="file-open" id="goUp">${icon("arrow-up")}<span>..</span></button><span class="muted" style="font-size:.65rem">${esc(files.subdir)}</span></div>` : ""}
        ${entriesHtml}
      </div>
    </div>`;
  openModal("open_file", t("panel.open_document", "Открыть документ"), body, null, null, true, "open");
  const root = $("modalRoot");
  root.querySelectorAll("[data-root]").forEach(btn => btn.onclick = async () => { closeModal(); await dialogOpen("", btn.dataset.root); });
  const addBtn = root.querySelector("#btnAddRoot");
  if (addBtn) addBtn.onclick = async () => {
    const pathEl = root.querySelector("#newRootPath"); const path = pathEl ? pathEl.value.trim() : "";
    if (!path) return;
    try { const created = await api("roots/add", { path, writable: true }); await refreshState(false); closeModal(); S.recent.loaded = false; await dialogOpen("", created && created.root_id ? created.root_id : null); }
    catch (e) { showError(e); }
  };
  const goUp = root.querySelector("#goUp");
  if (goUp) goUp.onclick = async () => { const parts = files.subdir.split("/").filter(Boolean); parts.pop(); closeModal(); await dialogOpen(parts.join("/"), files.root_id); };
  root.querySelectorAll("[data-file]").forEach(btn => btn.onclick = async () => {
    const path = btn.dataset.file;
    if (btn.dataset.dir === "1") { closeModal(); await dialogOpen(path, files.root_id); return; }
    await openWorkspaceFile(files.root_id, path);
  });
}
function splitSaveSource(sourcePath) {
  const parts = String(sourcePath || "").replace(/\\/g, "/").split("/").filter(Boolean);
  const file = parts.length ? parts.pop() : "";
  return { dir: parts.join("/"), file };
}
function defaultSaveFilename(doc) {
  const fromSource = splitSaveSource(doc.info && doc.info.source_path).file;
  if (fromSource) return fromSource;
  const raw = (doc.info && doc.info.title) || "hero";
  let name = String(raw).replace(/[<>:"/\\|?*\x00-\x1f]+/g, "_").trim() || "hero";
  if (!/\.[A-Za-z0-9]+$/.test(name)) name += ".pixora";
  return name;
}
function normalizedSaveFilename(value) {
  let name = String(value || "").trim();
  if (!name) return "";
  if (!/\.[A-Za-z0-9]+$/.test(name)) name += ".pixora";
  return name;
}
function displayFsPath(value) {
  let text = String(value || "");
  if (text.startsWith("\\\\?\\")) text = text.slice(4);
  return text;
}
function joinDisplayPath(rootPath, subdir, filename) {
  const cleanRoot = displayFsPath(rootPath);
  const sep = cleanRoot.includes("\\") ? "\\" : "/";
  const base = cleanRoot.replace(/[\\/]+$/, "");
  const tail = [String(subdir || "").replace(/\\/g, "/"), String(filename || "")].filter(Boolean).join("/").split("/").filter(Boolean).join(sep);
  return tail ? base + sep + tail : base;
}
function parentSaveSubdir(subdir) {
  const parts = String(subdir || "").split("/").filter(Boolean); parts.pop(); return parts.join("/");
}
async function dialogSaveAs(subdir = null, rootId = null, filename = null) {
  const doc = activeDoc(); if (!doc) return;
  const roots = (S.snap && S.snap.settings && S.snap.settings.workspace_roots) || [];
  const desiredRoot = rootId || doc.source_root_id || null;
  const selectedRoot = roots.find(r => r.root_id === desiredRoot && r.writable !== false) || roots.find(r => r.writable !== false) || roots[0] || null;
  const src = splitSaveSource(doc.info && doc.info.source_path);
  let currentSubdir = subdir !== null ? subdir : (rootId ? "" : src.dir);
  const currentFilename = filename !== null ? filename : (src.file || defaultSaveFilename(doc));
  let files = { entries: [], root_id: selectedRoot ? selectedRoot.root_id : null, subdir: currentSubdir };
  if (selectedRoot && selectedRoot.writable !== false) {
    try { files = await api("roots/files", { root_id: selectedRoot.root_id, subdir: currentSubdir }); }
    catch (e) {
      if (currentSubdir) { try { files = await api("roots/files", { root_id: selectedRoot.root_id, subdir: "" }); } catch (e2) { showError(e2); } }
      else showError(e);
    }
  }
  currentSubdir = files.subdir || "";
  const folderDisplay = selectedRoot ? joinDisplayPath(selectedRoot.path, currentSubdir, "") : t("start.no_roots", "Workspace root не настроен. Добавьте путь в настройках.");
  const targetDisplay = selectedRoot ? joinDisplayPath(selectedRoot.path, currentSubdir, normalizedSaveFilename(currentFilename) || currentFilename) : "";
  const rootButtons = roots.map(r => `<button type="button" data-save-root="${esc(r.root_id)}" class="${selectedRoot && r.root_id === selectedRoot.root_id ? "active" : ""}" ${r.writable === false ? "disabled" : ""}>${icon("folder")}${esc(r.display_name)}${r.writable === false ? " · " + esc(t("root.readonly", "Только чтение")) : ""}</button>`).join("");
  const entriesHtml = files.entries.length
    ? files.entries.map(en => {
        const isDir = !!en.is_dir;
        return `<button type="button" class="save-entry" data-save-entry="${esc(en.path)}" data-save-dir="${isDir ? 1 : 0}">
          <span class="layer-ico">${icon(isDir ? "folder" : "doc")}</span>
          <span class="entry-name">${esc(en.name)}${isDir ? "/" : ""}</span>
          ${isDir ? "" : `<span class="tag">${esc(fmtBytes(en.size))}</span>`}</button>`;
      }).join("")
    : `<div class="muted" style="padding:8px;font-size:.72rem">${esc(selectedRoot ? t("files.empty", "Пусто") : t("start.no_roots", "Workspace root не настроен. Добавьте путь в настройках."))}</div>`;
  const body = `
    <div class="modal-section-label">${esc(t("save.choose_root", "Папка сохранения"))}</div>
    <div class="field"><div class="row">${rootButtons || `<span class="muted" style="font-size:.7rem">${esc(t("start.no_roots", "Workspace root не настроен. Добавьте путь в настройках."))}</span>`}</div></div>
    <div class="field"><span>${esc(t("option.root_path", "Путь workspace root"))}</span>
      <div class="row"><input type="text" id="saveNewRootPath" placeholder="C:\\path\\to\\folder" style="flex:1"><button type="button" id="saveAddRoot">${icon("folder-plus")}${esc(t("save.add_root", "Добавить папку"))}</button></div>
    </div>
    <div class="field"><span>${esc(t("option.save_folder", "Текущая папка"))}</span>
      <div class="path-box" id="saveFolderPath">${esc(folderDisplay)}</div>
      <div class="row" style="margin-top:4px">
        <button type="button" id="saveGoUp" ${currentSubdir ? "" : "disabled"}>${icon("arrow-up")}${esc(t("files.parent", "На уровень выше"))}</button>
        <span class="muted" style="font-size:.66rem">${esc(t("panel.files", "Файлы workspace"))}</span>
      </div>
      <div class="save-file-list">${entriesHtml}</div>
    </div>
    <label class="field"><span>${esc(t("option.filename", "Имя файла"))}</span><input name="filename" type="text" value="${esc(currentFilename)}" required></label>
    <div class="field"><span>${esc(t("option.save_target", "Итоговый путь"))}</span><div class="path-box" id="saveTargetPath">${esc(targetDisplay)}</div></div>
    <label class="check-row"><label><input name="overwrite" type="checkbox"> ${esc(t("option.overwrite", "Перезаписать"))}</label></label>`;
  openModal("save_as", t("panel.save_as", "Сохранить как"), body, async d => {
    if (!selectedRoot || selectedRoot.writable === false) { localToast(t("start.no_roots", "Workspace root не настроен. Добавьте путь в настройках."), "error"); return; }
    let filename = String(d.filename || "").trim();
    if (!filename || /[<>:"/\\|?*\x00-\x1f]/.test(filename)) { localToast(t("dialog.invalid_filename", "Введите имя файла без разделителей пути и недопустимых символов."), "error"); return; }
    filename = normalizedSaveFilename(filename);
    const rel = currentSubdir ? currentSubdir + "/" + filename : filename;
    try {
      await api("document/save", { document_id: doc.document_id, path: rel, root_id: selectedRoot.root_id, overwrite: !!d.overwrite });
      closeModal(); S.recent.loaded = false; await refreshState(true);
      localToast(t("toast.saved", "Документ сохранён") + ": " + filename, "success");
    } catch (e) {
      if (e.code === "FILE_EXISTS") {
        await dismissServerToastsByCode("FILE_EXISTS"); closeModal();
        confirmDialog(t("panel.confirm", "Confirmation"), t("dialog.confirm_overwrite", "Файл уже существует. Перезаписать его?"), async () => {
          await doAction(() => api("document/save", { document_id: doc.document_id, path: rel, root_id: selectedRoot.root_id, overwrite: true }));
          S.recent.loaded = false;
        });
      } else showError(e);
    }
  }, t("action.save", "Сохранить"), true, "save");
  const root = $("modalRoot");
  const filenameInput = root.querySelector('input[name="filename"]');
  const targetEl = root.querySelector("#saveTargetPath");
  const updateTarget = () => {
    if (!targetEl) return;
    if (!selectedRoot) { targetEl.textContent = ""; return; }
    const name = filenameInput ? filenameInput.value.trim() : "";
    targetEl.textContent = joinDisplayPath(selectedRoot.path, currentSubdir, normalizedSaveFilename(name) || name);
  };
  if (filenameInput) { filenameInput.addEventListener("input", updateTarget); }
  root.querySelectorAll("[data-save-root]").forEach(btn => btn.onclick = async () => {
    if (btn.disabled) return;
    const keepName = filenameInput ? filenameInput.value : "";
    closeModal(); await dialogSaveAs("", btn.dataset.saveRoot, keepName);
  });
  root.querySelectorAll("[data-save-entry]").forEach(btn => btn.onclick = async () => {
    if (btn.dataset.saveDir === "1") {
      const keepName = filenameInput ? filenameInput.value : "";
      closeModal(); await dialogSaveAs(btn.dataset.saveEntry, files.root_id, keepName);
    } else if (filenameInput) {
      filenameInput.value = String(btn.dataset.saveEntry || "").split("/").pop() || btn.dataset.saveEntry;
      updateTarget(); filenameInput.focus();
    }
  });
  const goUp = root.querySelector("#saveGoUp");
  if (goUp) goUp.onclick = async () => { const keepName = filenameInput ? filenameInput.value : ""; closeModal(); await dialogSaveAs(parentSaveSubdir(currentSubdir), files.root_id, keepName); };
  const addRoot = root.querySelector("#saveAddRoot");
  if (addRoot) addRoot.onclick = async () => {
    const pathEl = root.querySelector("#saveNewRootPath"); const path = pathEl ? pathEl.value.trim() : ""; if (!path) return;
    const keepName = filenameInput ? filenameInput.value : "";
    try { const created = await api("roots/add", { path, writable: true }); closeModal(); await refreshState(false); S.recent.loaded = false; await dialogSaveAs("", created && created.root_id ? created.root_id : null, keepName); }
    catch (e) { showError(e); }
  };
}
function exportDialog() {
  const doc = activeDoc(); if (!doc) return;
  const body = `
    <div class="modal-section-label">${esc(t("dialog.export.target", "Параметры экспорта"))}</div>
    <div class="modal-split">
      <label class="field"><span>${esc(t("option.format", "Формат"))}</span><select name="format" id="exportFormat">
        <option value="png">${esc(t("dialog.export.format.png", "PNG — текущий кадр"))}</option>
        <option value="gif">${esc(t("dialog.export.format.gif", "GIF — анимация"))}</option>
        <option value="spritesheet">${esc(t("dialog.export.format.spritesheet", "Sprite Sheet + JSON"))}</option>
        <option value="json_metadata">${esc(t("dialog.export.format.json_metadata", "JSON Metadata"))}</option>
        <option value="ase">${esc(t("dialog.export.format.ase", "ASE / Aseprite"))}</option></select></label>
      <label class="field"><span>${esc(t("option.scale", "Scale"))}</span><input name="scale" type="number" min="1" max="16" value="1"></label>
    </div>
    <div data-export-group="png gif spritesheet">
      <div class="row">
        <label class="inline-check"><input name="optimize_frames" type="checkbox"> ${esc(language() === "ru" ? "Оптимизировать кадры" : "Optimize frames")}</label>
        <label>${esc(t("option.pretty", "Форматировать JSON"))} <input name="pretty" type="checkbox" checked></label>
      </div>
    </div>
    <div data-export-group="gif">
      <div class="row">
        <label>${esc(t("option.loop", "Циклы"))} <input name="loop" type="number" min="0" max="65535" value="0" style="width:74px"></label>
        <label>Max colors <input name="max_colors" type="number" min="2" max="256" value="256" style="width:74px"></label>
        <label>Dither <select name="dither"><option value="none">none</option><option value="floyd_steinberg">Floyd–Steinberg</option><option value="bayer">Bayer</option></select></label>
      </div>
    </div>
    <div data-export-group="spritesheet">
      <div class="row">
        <label>${esc(t("option.sheet_type", "Раскладка листа"))} <select name="sheet_type">${["horizontal", "vertical", "rows", "columns", "packed"].map(s => `<option>${s}</option>`).join("")}</select></label>
        <label>${esc(t("option.columns", "Колонок"))} <input name="columns" type="number" min="1" max="4096" value="4" style="width:70px"></label>
        <label>${esc(t("option.shape_padding", "Отступ ячеек"))} <input name="shape_padding" type="number" min="0" max="1024" value="0" style="width:70px"></label>
        <label>${esc(t("option.data_format", "JSON формат"))} <select name="data_format"><option value="hash">hash</option><option value="array">array</option></select></label>
      </div>
    </div>
    <div data-export-group="json_metadata">
      <div class="row">
        <label>${esc(t("option.pretty", "Форматировать JSON"))} <input name="pretty" type="checkbox" checked></label>
        <label>${esc(t("option.include_cels", "Включать cel’ы"))} <input name="include_cels" type="checkbox" checked></label>
      </div>
    </div>
    <div class="modal-section-label">${esc(t("dialog.export.output", "Файл и перезапись"))}</div>
    <label class="field"><span>${esc(t("option.path", "Относительный путь (пусто = artifact)"))}</span><input name="path" type="text" placeholder="exports/hero.png"></label>
    <label class="check-row"><label><input name="overwrite" type="checkbox"> ${esc(t("option.overwrite", "Перезаписать"))}</label></label>
    <div class="modal-section-label">${esc(t("dialog.export.preview", "Предпросмотр"))}</div>
    <div class="export-preview-box">
      <div class="row"><button type="button" id="btnExportPreview">${icon("eye")}${esc(t("action.preview", "Превью"))}</button><span id="exportPreviewInfo" class="muted" style="font-size:.68rem">${esc(t("dialog.export.preview_hint", "Нажмите «Превью», чтобы увидеть результат"))}</span></div>
      <div id="exportPreview"></div>
    </div>`;
  openModal("export", t("panel.export", "Экспорт"), body, async d => {
    const params = {};
    if (d.path) params.path = d.path;
    if (d.overwrite) params.overwrite = true;
    if (d.format === "png" || d.format === "gif" || d.format === "spritesheet") { if (d.scale && d.scale !== 1) params.scale = d.scale; }
    if (d.format === "gif") { params.loop = d.loop ?? 0; params.max_colors = d.max_colors ?? 256; params.dither = d.dither || "none"; params.optimize_frames = !!d.optimize_frames; params.palette = "auto"; params.background = "transparent"; }
    if (d.format === "spritesheet") { params.type = d.sheet_type; params.columns = d.columns ?? 4; params.shape_padding = d.shape_padding ?? 0; params.data_format = d.data_format; }
    if (d.format === "json_metadata") { params.pretty = !!d.pretty; params.include_cels = !!d.include_cels; }
    if (d.format === "ase") { params.compression_level = 6; }
    try {
      const res = await api("document/export", { document_id: doc.document_id, format: d.format, params });
      const out = res.output || res.outputs || {};
      const where = out.path || (out.artifact_id ? "artifact " + out.artifact_id : JSON.stringify(out).slice(0, 160));
      closeModal();
      localToast(t("toast.exported", "Экспорт завершён") + ": " + where, "success", 6000);
      await refreshState(false);
    } catch (e) {
      if (e.code === "FILE_EXISTS") {
        await dismissServerToastsByCode("FILE_EXISTS"); closeModal();
        confirmDialog(t("panel.confirm", "Confirmation"), t("dialog.confirm_export_overwrite", "Целевой файл уже существует. Перезаписать его?"), async () => {
          params.overwrite = true;
          await doAction(async () => { await api("document/export", { document_id: doc.document_id, format: d.format, params }); });
        });
      } else showError(e);
    }
  }, t("action.export_run", "Экспортировать"), true, "export");
  const root = $("modalRoot");
  const form = $("modalForm");
  const formatSel = root.querySelector("#exportFormat");
  const applyFormat = () => {
    const fmt = formatSel ? formatSel.value : "png";
    root.querySelectorAll("[data-export-group]").forEach(el => {
      el.style.display = el.dataset.exportGroup.split(" ").includes(fmt) ? "" : "none";
    });
    const preview = root.querySelector("#exportPreview"); if (preview) preview.innerHTML = "";
    const info = root.querySelector("#exportPreviewInfo"); if (info) info.textContent = t("dialog.export.preview_hint", "Нажмите «Превью», чтобы увидеть результат");
  };
  if (formatSel) { formatSel.addEventListener("change", applyFormat); applyFormat(); }
  const btn = root.querySelector("#btnExportPreview");
  if (btn) btn.onclick = async () => {
    const format = form.elements.format.value;
    const params = format === "spritesheet"
      ? { target: "spritesheet", sheet: { type: form.elements.sheet_type.value, columns: Number(form.elements.columns.value), shape_padding: Number(form.elements.shape_padding.value) } }
      : { target: "frame", scale: Math.min(4, Number(form.elements.scale.value) || 1) };
    const seq = ++exportPreviewSeq;
    const info = root.querySelector("#exportPreviewInfo"); if (info) info.textContent = "…";
    try {
      const res = await api("document/export_preview", { document_id: doc.document_id, params });
      if (seq !== exportPreviewSeq || !res || res.superseded || !res.preview_png_base64) return;
      if (!activeDoc() || activeDoc().document_id !== doc.document_id) return;
      const host = root.querySelector("#exportPreview"); if (!host) return;
      host.innerHTML = `<img class="preview-img" src="data:image/png;base64,${res.preview_png_base64}" alt="Export preview">`;
      if (info) info.textContent = `${res.data.width}×${res.data.height}`;
    } catch (e) { if (seq === exportPreviewSeq) { if (info) info.textContent = fmtError(e); showError(e); } }
  };
}
function settingsDialog() {
  if (!S.snap) return;
  const st = S.snap.settings;
  const roots = st.workspace_roots || [];
  const themes = S.snap.themes || ["dark", "light", "system"];
  const languages = S.snap.languages || ["ru", "en"];
  const body = `
    <div class="modal-section-label">${esc(t("dialog.settings.appearance", "Внешний вид"))}</div>
    <div class="settings-section">
      <label class="field"><span>${esc(t("option.theme", "Тема"))}</span><select name="theme">${themes.map(v => `<option value="${v}" ${st.theme === v ? "selected" : ""}>${esc(t("theme." + v, v))}</option>`).join("")}</select></label>
      <label class="field"><span>${esc(t("option.language", "Язык"))}</span><select name="language">${languages.map(v => `<option value="${v}" ${st.language === v ? "selected" : ""}>${v === "ru" ? "Русский" : "English"}</option>`).join("")}</select></label>
      <label class="field"><span>${esc(t("option.ui_scale", "Масштаб UI"))}</span><input name="ui_scale" type="number" min="0.75" max="2" step="0.05" value="${st.ui_scale}"></label>
      <div class="field"><span>${esc(t("option.accessibility", "Доступность"))}</span><div class="settings-check-row"><label><input name="reduce_motion" type="checkbox" ${st.reduce_motion ? "checked" : ""}> ${esc(t("option.reduce_motion", "Уменьшить анимации"))}</label><label><input name="high_contrast" type="checkbox" ${st.high_contrast ? "checked" : ""}> ${esc(t("option.high_contrast", "Высокий контраст"))}</label><label><input name="large_targets" type="checkbox" ${st.large_targets ? "checked" : ""}> ${esc(t("option.large_targets", "Крупные области нажатия"))}</label></div></div>
    </div>
    <div class="modal-section-label">${esc(t("dialog.settings.canvas", "Холст и анимация"))}</div>
    <div class="settings-check-row">
      <label><input name="show_grid" type="checkbox" ${st.show_grid ? "checked" : ""}> ${esc(t("option.grid", "Сетка"))}</label>
      <label><input name="onion_enabled" type="checkbox" ${st.onion_enabled ? "checked" : ""}> ${esc(t("option.onion", "Onion skin"))}</label>
      <label><input name="confirmation_dialogs" type="checkbox" ${st.confirmation_dialogs ? "checked" : ""}> ${esc(t("panel.confirm", "Подтверждение"))}</label>
    </div>
    <div class="settings-check-row">
      <label><input name="autosave_enabled" type="checkbox" ${st.autosave_enabled ? "checked" : ""}> ${esc(t("option.autosave", "Автосохранение документов с путём на диске"))}</label>
      <label class="inline-field">${esc(t("option.autosave_interval", "Интервал автосохранения, с"))}<input name="autosave_interval_secs" type="number" min="5" max="3600" value="${st.autosave_interval_secs}"></label>
    </div>
    <div class="settings-section">
      <label class="field"><span>${esc(t("option.onion_prev", "Кадров до"))}</span><input name="onion_prev_frames" type="number" min="0" max="8" value="${st.onion_prev_frames}"></label>
      <label class="field"><span>${esc(t("option.onion_next", "Кадров после"))}</span><input name="onion_next_frames" type="number" min="0" max="8" value="${st.onion_next_frames}"></label>
      <label class="field"><span>Onion type</span><select name="onion_type">${["merge", "red_blue_tint"].map(v => `<option value="${v}" ${st.onion_type === v ? "selected" : ""}>${v}</option>`).join("")}</select></label>
      <label class="field"><span>Onion position</span><select name="onion_position">${["behind", "in_front"].map(v => `<option value="${v}" ${st.onion_position === v ? "selected" : ""}>${v}</option>`).join("")}</select></label>
    </div>
    <div class="modal-section-label">${esc(t("dialog.settings.workspace", "Рабочие папки и MCP"))}</div>
    <div class="field"><span>${esc(t("option.root_path", "Путь workspace root"))}</span>
      <div class="row"><input type="text" id="settingsRootPath" placeholder="C:\\path" style="flex:1"><label class="inline-check"><input type="checkbox" id="settingsRootWritable" checked> ${esc(t("option.writable", "Доступен для записи"))}</label><button type="button" id="btnSettingsAddRoot">${icon("folder-plus")}${esc(t("action.add", "Добавить"))}</button></div></div>
    <div class="list">${roots.map(r => `<div class="root-item"><span class="layer-ico">${icon("folder")}</span><span class="name" title="${esc(displayFsPath(r.path))}">${esc(r.display_name)} · ${esc(displayFsPath(r.path))}</span><span class="tag">${r.writable ? esc(t("root.primary", "Основной")) : esc(t("root.readonly", "Только чтение"))}</span><button type="button" class="icon-btn sm danger" data-remove-root="${esc(r.root_id)}" aria-label="${esc(t("action.delete", "Удалить"))}">${icon("close")}</button></div>`).join("")}</div>
    <div class="insp-card" style="gap:5px"><div class="prop-row"><span class="secondary" style="font-size:.68rem">MCP profile / confirmation policy</span><span class="badge">${esc(st.mcp_profile)} · ${esc(st.mcp_confirmation_policy)}</span></div>
      <div class="prop-row"><span class="secondary" style="font-size:.68rem">Attached AppHost</span><span class="badge ${S.snap.mcp_attach && S.snap.mcp_attach.enabled ? "success" : ""}">${S.snap.mcp_attach && S.snap.mcp_attach.enabled ? esc(S.snap.mcp_attach.instance_id || "enabled") : "disabled"}</span></div>
      ${S.snap.mcp_attach && S.snap.mcp_attach.enabled ? `<div class="ai-connect-box"><code>${esc(S.snap.mcp_attach.attach_command || S.snap.mcp_attach.endpoint || "")}</code></div>` : ""}
    </div>
    <div class="prop-row"><span class="muted" style="font-size:.66rem">${esc(t("dialog.settings.layout_hint", "Раскладка панелей и рабочая среда сохраняются локально в браузере."))}</span><button type="button" id="btnSettingsResetLayout">${icon("refresh")}${esc(t("dialog.settings.reset_layout", "Сбросить раскладку панелей"))}</button></div>`;
  openModal("settings", t("panel.settings", "Настройки"), body, async d => {
    await api("settings/update", {
      theme: d.theme, language: d.language, ui_scale: d.ui_scale, high_contrast: !!d.high_contrast, reduce_motion: !!d.reduce_motion, large_targets: !!d.large_targets,
      show_grid: !!d.show_grid, onion_enabled: !!d.onion_enabled, onion_prev_frames: d.onion_prev_frames, onion_next_frames: d.onion_next_frames,
      onion_type: d.onion_type, onion_position: d.onion_position, confirmation_dialogs: !!d.confirmation_dialogs,
      autosave_enabled: !!d.autosave_enabled, autosave_interval_secs: d.autosave_interval_secs
    });
    closeModal(); await refreshState(true);
  }, t("action.apply", "Применить"), true, "settings");
  const root = $("modalRoot");
  const addBtn = root.querySelector("#btnSettingsAddRoot");
  if (addBtn) addBtn.onclick = async () => {
    const pathEl = root.querySelector("#settingsRootPath"); const path = pathEl ? pathEl.value.trim() : ""; if (!path) return;
    try { await api("roots/add", { path, writable: root.querySelector("#settingsRootWritable").checked }); await refreshState(false); S.recent.loaded = false; closeModal(); settingsDialog(); }
    catch (e) { showError(e); }
  };
  root.querySelectorAll("[data-remove-root]").forEach(btn => btn.onclick = async () => {
    try { await api("roots/remove", { root_id: btn.dataset.removeRoot }); await refreshState(false); S.recent.loaded = false; closeModal(); settingsDialog(); }
    catch (e) { showError(e); }
  });
  const resetBtn = root.querySelector("#btnSettingsResetLayout");
  if (resetBtn) resetBtn.onclick = () => { resetLayout(); };
}
async function recoveryDialog() {
  let entries = [];
  try { const res = await api("recovery/list", {}); entries = res.entries || []; } catch (e) { showError(e); }
  const body = entries.length
    ? `<div class="list">${entries.map(en => {
      const history = Array.isArray(en.history) ? en.history : [];
      const historyRows = history.map(h => `<div class="row" style="margin:2px 0"><span class="tag">rev ${esc(h.revision)} · ${esc(fmtBytes(h.bytes))}</span>
        <button type="button" class="btn-soft" data-recovery-restore="${esc(en.entry_id)}" data-recovery-revision="${esc(h.revision)}">${icon("history")}${esc(t("action.restore", "Восстановить"))}</button>
        <button type="button" class="icon-btn sm danger" data-recovery-discard="${esc(en.entry_id)}" data-recovery-revision="${esc(h.revision)}" aria-label="${esc(t("action.delete", "Удалить"))}">${icon("close")}</button></div>`).join("");
      return `<div class="root-item" style="flex-wrap:wrap"><span class="layer-ico">${icon("doc")}</span><span class="name" title="${esc(en.source_path || "")}">${esc(en.title || "Untitled")} · rev ${en.revision} · ${esc(fmtBytes(en.bytes))}${en.source_path ? " · " + esc(en.source_path) : ""}${history.length ? " · +" + history.length + " " + esc(t("recovery.history", "снимков")) : ""}</span>
        <button type="button" class="primary" data-recovery-restore="${esc(en.entry_id)}">${esc(t("action.restore", "Восстановить"))}</button>
        <button type="button" class="danger" data-recovery-discard="${esc(en.entry_id)}">${esc(t("action.discard", "Удалить запись"))}</button>${history.length ? `<div style="flex-basis:100%;display:flex;flex-direction:column;gap:2px;margin-left:24px">${historyRows}</div>` : ""}</div>`;
    }).join("")}</div>`
    : `<div class="welcome-empty" style="min-height:160px;border:none"><span class="welcome-empty-art">${icon("history")}</span><b>${esc(t("dialog.recovery_title", "Восстановление"))}</b><p>${esc(t("dialog.recovery_empty", "Журнал восстановления пуст: восстанавливать нечего."))}</p></div>`;
  openModal("recovery", t("dialog.recovery_title", "Восстановление"), body, null, null, true, "history");
  const root = $("modalRoot");
  const recoveryParams = btn => {
    const params = { entry_id: btn.dataset.recoveryRestore || btn.dataset.recoveryDiscard };
    if (btn.dataset.recoveryRevision) params.revision = Number(btn.dataset.recoveryRevision);
    return params;
  };
  root.querySelectorAll("[data-recovery-restore]").forEach(btn => btn.onclick = async () => {
    try { await api("recovery/restore", recoveryParams(btn)); closeModal(); S.recent.loaded = false; await refreshState(true); }
    catch (e) { showError(e); }
  });
  root.querySelectorAll("[data-recovery-discard]").forEach(btn => btn.onclick = async () => {
    try { await api("recovery/discard", recoveryParams(btn)); closeModal(); await recoveryDialog(); await refreshState(false); }
    catch (e) { showError(e); }
  });
}
function shortcutsDialog() {
  const row = (label, keys) => `<div class="shortcut-row"><span>${esc(label)}</span><span class="keys">${keys.map(k => `<kbd>${esc(k)}</kbd>`).join("")}</span></div>`;
  const toolRows = TOOL_ORDER.map(id => row(t("tool." + id, id), TOOL_KEYS[id].split("+"))).join("");
  const body = `<div class="shortcut-grid">
    <div class="shortcut-group">
      <h4>${esc(t("shortcuts.file", "Файл и история"))}</h4>
      ${row(t("action.new", "Новый"), ["Ctrl", "N"])}
      ${row(t("action.open", "Открыть"), ["Ctrl", "O"])}
      ${row(t("action.save", "Сохранить"), ["Ctrl", "S"])}
      ${row(t("action.save_as", "Сохранить как"), ["Ctrl", "Shift", "S"])}
      ${row(t("action.export", "Экспорт"), ["Ctrl", "E"])}
      ${row(t("action.undo", "Отменить"), ["Ctrl", "Z"])}
      ${row(t("action.redo", "Повторить"), ["Ctrl", "Y"])}
      ${row(t("shortcuts.delete", "Удалить содержимое выделения"), ["Delete"])}
    </div>
    <div class="shortcut-group">
      <h4>${esc(t("shortcuts.canvas", "Холст и воспроизведение"))}</h4>
      ${row(t("shortcuts.palette", "Палитра команд"), ["Ctrl", "K"])}
      ${row(t("shortcuts.workspace", "Переключение рабочей среды"), ["Ctrl", "Alt", "1–3"])}
      ${row(t("shortcuts.pan", "Панорамирование"), ["MMB", "Alt"])}
      ${row(t("shortcuts.zoom", "Масштаб под курсором"), ["Wheel"])}
      ${row(t("zoom.fit", "Вписать"), ["Ctrl", "0"])}
      ${row(t("shortcuts.play", "Воспроизведение / пауза"), ["Space"])}
      ${row(t("shortcuts.frames", "Предыдущий / следующий кадр"), [",", "."])}
      ${row(t("shortcuts.escape", "Отмена жеста / закрыть диалог"), ["Esc"])}
    </div>
  </div>
  <h4 class="modal-section-label" style="margin-top:4px">${esc(t("shortcuts.tools", "Инструменты"))}</h4>
  <div class="shortcut-tools">${toolRows}</div>`;
  openModal("shortcuts", t("dialog.shortcuts_title", "Горячие клавиши"), body, null, null, true, "keyboard");
}
function aboutDialog() {
  const body = `
    <div class="insp-doc-head" style="padding:14px">
      <span class="welcome-logo" style="width:48px;height:48px;border-radius:13px">${icon("logo")}</span>
      <div class="insp-doc-meta"><span class="insp-doc-name" style="font-size:.95rem">Pixora Creative Studio</span><span class="insp-doc-sub">Version ${esc((S.snap && S.snap.version) || "1.0.0")} · Pixel Art &amp; Animation Studio</span></div>
    </div>
    <p>${esc(t("dialog.about.desc", "Pixora — локальная студия пиксель-арта и анимации. Рисование, слои, таймлайн и AI-инструменты работают через Application API."))}</p>
    <div class="meta-grid">
      <div class="meta-tile"><span class="k">Application API</span><span class="v mono">${esc((S.snap && S.snap.capabilities && S.snap.capabilities.api_version) || "1.0")}</span></div>
      <div class="meta-tile"><span class="k">License</span><span class="v">MIT OR Apache-2.0</span></div>
    </div>`;
  openModal("about", t("action.about", "О программе"), body, null, null, false, "info");
}
