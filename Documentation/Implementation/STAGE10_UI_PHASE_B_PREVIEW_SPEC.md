# Stage 10 — Desktop UI preview через two-phase Phase B: техническая спецификация

> **Статус:** реализовано (ветка `feature/stage10-ui-phase-b-preview`).
> **База:** Stage 9 (`main`, `16388f7`). **Связанные:** `AI_CONTEXT_API_STAGE4_REPORT.md` (исходное ограничение: UI preview синхронен под `Mutex<DesktopApp>`), `STAGE4_AI_CONTEXT_API_SPEC.md` §10.3, `12_APPLICATION_API.md` §12, `17_UI_ARCHITECTURE.md` §7, `STAGE10_UI_PHASE_B_PREVIEW_REPORT.md`.

## 1. Цель и границы

Закрыть зафиксированное в Stage 4 ограничение: Desktop UI preview (`document/export_preview` и `ai/staged_preview`) выполнялся целиком под `Mutex<DesktopApp>`, поэтому тяжёлый рендер и PNG-кодирование блокировали остальные UI-действия, attached MCP-вызовы и `state`/`poll`.

Что делается:

- HTTP web-shell маршрутизирует `document/export_preview` и `ai/staged_preview` через двухфазный split операции `get_document_preview`: Phase A под короткой блокировкой контроллера, Phase B (pure `Compositor` + PNG-кодирование) без блокировки, Phase C под короткой блокировкой (артефакт/событие/audit/UI-сводка).
- Введён latest-wins механизм для одинаковых preview-запросов `(kind, document_id)`: новый запрос вытесняет старый; вытесненные запросы не рендерятся, если вытеснение произошло до Phase B, и отбрасывают результат, если произошло во время/после Phase B.
- Staged preview в Phase C проверяет, что AI lease всё ещё соответствует транзакции, для которой был снят staged-снимок; takeover/commit/rollback во время Phase B не приводит к записи устаревшей сводки в `tab.staged_preview`.
- Клиентский SPA игнорирует устаревшие ответы preview (sequence-guard) и ответы с `superseded: true`.

**Нецели:** изменение Application API операций/схем/каталога MCP (68 инструментов, 126 операций, 9 шаблонов, 8 промптов); изменение формата `.pixora`/PNG; перенос `canvas_raw`/`render_canvas` на двухфазный путь (Canvas View использует тайловый кэш и остаётся синхронным под контроллером); вытесняющая отмена внутри pure Phase B (рендер не прерывается на середине, только пропускается до старта или отбрасывается после); реальный браузерный E2E.

## 2. Controller API (`pixora-desktop::controller`)

Новые публичные типы (реэкспортированы из `pixora_desktop`):

- `UiPreviewKind::{Export, Staged}` — `as_str()` возвращает имя web-endpoint’а (`document/export_preview` / `ai/staged_preview`).
- `PreparedUiPreview` — owned Phase-A capture (`Send`):
  - `kind() -> UiPreviewKind`, `document_id() -> &str`, `transaction_id() -> Option<&str>`;
  - `is_current() -> bool` — не был ли подготовлен более новый preview того же kind/document;
  - `run() -> PreparedOutcome` — Phase B без доступа к контроллеру;
  - `run_if_current() -> PreparedOutcome` — Phase B, но если запрос уже вытеснен, возвращает `Err(CANCELLED)` с `details.reason = "preview_superseded"` без рендера.

Методы `DesktopApp`:

- `prepare_export_preview(command_params: &JsonValue) -> Result<PreparedUiPreview, UiError>` — Phase A для web-endpoint’а: `document_id` (или active document) + `params`; захватывает снимок через `PixoraApp::prepare_operation("get_document_preview", ...)`.
- `prepare_staged_preview(command_params: &JsonValue) -> Result<PreparedUiPreview, UiError>` — Phase A для `ai/staged_preview`: проверяет наличие вкладки и активного AI lease (`NO_ACTIVE_DOCUMENT` / `CONFLICT`), захватывает staged-overlay через `transaction_id` и `include_staged=true`.
- `finish_ui_preview(pending, outcome) -> Result<JsonValue, UiError>` — Phase C: `PixoraApp::finish_operation` (артефакт `preview.png` + `ArtifactCreated` + audit), формирование ответа endpoint’а и обновление `tab.staged_preview` (для staged).
- `export_preview(doc_id, params)` и `staged_preview(doc_id)` остаются синхронными обёртками `prepare_* → run_if_current → finish_ui_preview` для тестов и встроенных хостов (поведение и форма ответа сохранены).

Учёт и аудит:

- Счётчик UI `get_document_preview` увеличивается один раз в Phase A (`prepare_ui_preview`).
- Phase C всегда завершает `PreparedOperation` через `finish_operation`: успешный запрос даёт audit `ok`; вытесненный/устаревший — audit `error` с `CANCELLED` (без артефакта и `ArtifactCreated`).
- `preview_generations: BTreeMap<(u8, String), Arc<AtomicU64>>` хранит счётчики поколений по `(kind, document_id)`; записи документа удаляются при `close_document`.

## 3. Latest-wins и устаревшие запросы

- Каждый `prepare_*` атомарно увеличивает поколение для `(kind, document_id)`.
- Export preview и staged preview имеют независимые поколения; разные документы не вытесняют друг друга.
- Если к моменту `run_if_current` поколение изменилось, Phase B не выполняется (`CANCELLED`, `preview_superseded`).
- Если запрос был актуален на старте Phase B, но был вытеснен до Phase C, `finish_ui_preview` отбрасывает готовый `PreparedOutcome`, завершает операцию `CANCELLED` (артефакт не создаётся) и возвращает спокойный ответ:

```json
{ "superseded": true, "preview_png_base64": null, "data": null }
```

для export и

```json
{ "superseded": true, "preview_png_base64": null, "transaction_id": "tx_..." }
```

для staged.

- Для staged preview Phase C дополнительно требует, чтобы `tab.lease_transaction_id()` всё ещё совпадал с захваченным `transaction_id`. Если AI lease отозван/завершён (takeover, commit, rollback) во время Phase B, результат считается устаревшим: `CANCELLED`, `tab.staged_preview` не перезаписывается, ответ `superseded: true`.
- Нормальные (не вытесненные) ответы сохраняют прежнюю форму:
  - export: `{preview_png_base64, data}` (из `data.preview` удалён `bytes_base64`, добавлены `artifact_id`/`resource_uri` как раньше);
  - staged: `{preview_png_base64, transaction_id}` и обновлённая сводка `tab.staged_preview` (без `bytes_base64`).

## 4. Web shell (`pixora-desktop::web`)

- `handle_web_request` до захвата `Mutex<DesktopApp>` перехватывает `document/export_preview` и `ai/staged_preview` и вызывает `handle_preview_request`:
  1. lock → `prepare_export_preview` / `prepare_staged_preview` → unlock;
  2. `pending.run_if_current()` без блокировки;
  3. lock → `finish_ui_preview` + чтение языка → unlock;
  4. JSON-ответ `{ok:true,data}` / `{ok:false,error}` (HTTP 200) как для остальных UI endpoint’ов.
- Ошибки Phase A (нет документа/lease) и Phase B (например, `scale` вне диапазона) возвращаются локализованным `UiError` с прежними кодами (`NO_ACTIVE_DOCUMENT`, `CONFLICT`, `VALUE_OUT_OF_RANGE`, ...), с постановкой ошибки в UI-toast как раньше.
- `serve`/`serve_until` уже обслуживают соединения в отдельных потоках, поэтому освобождённый mutex позволяет параллельно выполнять `state`/`poll`, другие UI-запросы и attached RPC во время рендера preview.

## 5. SPA (`app.html`)

- Добавлены счётчики `exportPreviewSeq` и `stagedPreviewSeq`; `openModal`/`closeModal` инкрементируют оба, инвалидируя незавершённые запросы при закрытии/смене диалога.
- Кнопка Preview в диалоге экспорта: захватывает `seq`, после `await api("document/export_preview", ...)` игнорирует ответ при `seq !== exportPreviewSeq`, `res.superseded`, отсутствии `preview_png_base64` или смене активного документа; проверяет наличие DOM-элементов перед записью.
- Кнопка AI staged preview: аналогичный guard по `stagedPreviewSeq`, `res.superseded` и неизменности активного документа `document_id`; ошибка показывается только для актуального запроса.
- Тексты/локализация не менялись.

## 6. Тесты и критерии приёмки

Новый файл `crates/pixora-desktop/tests/p19_ui_preview.rs` (3 теста):

1. `http_preview_endpoints_use_phase_b_split_and_match_direct_results`:
   - HTTP export preview (24×24, scale 2) совпадает с прямым `DesktopApp::export_preview` по `preview_png_base64`, размерам, ревизии; `data.preview.bytes_base64` удалён; PNG 48×48; внешний `bytes_base64` отсутствует; счётчик `get_document_preview` растёт;
   - HTTP staged preview совпадает с прямым `staged_preview`, возвращает `transaction_id`, PNG 24×24 с red staged-пикселем (5,5), `document.staged_preview` заполнен;
   - Phase B ошибка (`scale=99`) → `VALUE_OUT_OF_RANGE`; нет AI lease → `CONFLICT`; нет документа → `NO_ACTIVE_DOCUMENT`;
   - SPA содержит guard-маркеры (`exportPreviewSeq`, `stagedPreviewSeq`, `res.superseded`).
2. `preview_superseding_and_lease_changes_discard_stale_phase_b_results`:
   - `PreparedUiPreview: Send`; два export prepare: первый `!is_current`, `run_if_current()` → `CANCELLED` (`preview_superseded`) без рендера, второй — `Ok`; finish первого → `superseded:true`, `null`-поля; finish второго → PNG; в `list_artifacts` ровно 1 артефакт;
   - staged: первый запрос рендерится (`Ok`), затем вытесняется вторым до finish; finish первого → `superseded:true`, `document.staged_preview` не заполняется, артефакт не создаётся; finish второго → PNG и сводка;
   - staged Phase B + takeover до finish → `superseded:true`, `document.staged_preview` очищен/не перезаписан, артефакт не создаётся; повторный `staged_preview` → `CONFLICT`;
   - audit содержит ≥3 записей `get_document_preview` с `outcome=error`, `error_code=CANCELLED`.
3. `web_preview_runs_phase_b_without_holding_controller_lock`:
   - документ 256×256, preview scale 8 (выход 2048×2048) в отдельном потоке через `handle_web_request`; главный поток в цикле `try_lock` наблюдает окно, где счётчик `get_document_preview` уже увеличен (Phase A завершена), audit-запись ещё не создана (Phase C не завершена), worker ещё не завершён, а mutex свободен → Phase B выполняется без удержания `Mutex<DesktopApp>`; после join проверяются PNG, размеры и +1 счётчик/audit.

Регрессия и критерии:

- Все существующие тесты `pixora-desktop` (включая `p8_dialogs_web`, `p8_shell`, `p8_ai_activity`, `p8_benchmarks` как ignored) зелёные; `web_command`/прямые методы возвращают прежние результаты.
- `scripts/check.ps1` — fmt, clippy `-D warnings`, tests `--locked`, doc — зелёные; archtests 12/12; новых зависимостей/`unsafe` нет; контракт 68 tools / 126 ops / 9 шаблонов / 8 промптов не менялся.

## 7. Открытые вопросы

Нет. Принятые решения: latest-wins per `(kind, document_id)`; вытесненный запрос завершается `CANCELLED` в audit и тихим `{superseded:true}` в UI; отмена внутри Phase B не вытесняющая (проверка до и после рендера); staged lease проверяется по UI-состоянию lease (обновляется poll/событиями и takeover); `canvas_raw` остаётся синхронным.
