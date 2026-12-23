# Stage 10 — Desktop UI preview через two-phase Phase B: отчёт о реализации

> **Обновление Stage 11:** ограничение «`canvas_raw`/`render_canvas` синхронны под `Mutex<DesktopApp>`» закрыто — Canvas View также переведён на two-phase Phase B с latest-wins, см. [`STAGE11_CANVAS_PHASE_B_REPORT.md`](STAGE11_CANVAS_PHASE_B_REPORT.md).

> **Статус:** реализовано, проверено локально; PR `feature/stage10-ui-phase-b-preview`.
> **Спецификация:** [`STAGE10_UI_PHASE_B_PREVIEW_SPEC.md`](STAGE10_UI_PHASE_B_PREVIEW_SPEC.md).

## 1. Итог

- **Phase B вне `Mutex<DesktopApp>` для UI preview:** `document/export_preview` и `ai/staged_preview` в web-shell теперь идут через split-путь операции `get_document_preview`: Phase A (`prepare_export_preview` / `prepare_staged_preview`) под короткой блокировкой, Phase B (`PreparedUiPreview::run_if_current` — pure `Compositor` + PNG-кодирование) без блокировки, Phase C (`finish_ui_preview` — артефакт/событие/audit/UI-сводка) под короткой блокировкой. Тяжёлый preview больше не блокирует остальные UI-запросы (`state`/`poll`/редактирование), Canvas View и attached MCP-вызовы.
- **Latest-wins и отмена устаревших запросов:** для каждой пары `(kind, document_id)` ведётся поколение (`Arc<AtomicU64>`); новый preview вытесняет старый. Вытесненный до Phase B запрос не рендерится (`CANCELLED`, `details.reason="preview_superseded"`); вытесненный во время/после Phase B отбрасывает готовый результат, завершается в audit как `CANCELLED` (без артефакта и `ArtifactCreated`) и возвращает `{superseded:true, preview_png_base64:null, ...}`.
- **Защита staged-сводки:** Phase C для staged preview проверяет, что `tab.lease_transaction_id()` всё ещё совпадает с захваченной транзакцией; takeover/commit/rollback во время Phase B не перезаписывает `tab.staged_preview` устаревшим PNG.
- **SPA:** sequence-guard’ы `exportPreviewSeq`/`stagedPreviewSeq` (инкремент также в `openModal`/`closeModal`), проверка `res.superseded` и неизменности активного документа — устаревшие ответы не перерисовывают диалог экспорта/модалку staged preview.
- **Совместимость:** сигнатуры и форма ответов `export_preview`/`staged_preview`, `web_command`, HTTP `/api/*`, коды ошибок и локализация, счётчик `get_document_preview`, 68 MCP-инструментов, 126 операций, 9 шаблонов, 8 промптов, формат `.pixora` — без изменений; новых зависимостей/`unsafe` нет.

## 2. Файлы

- `crates/pixora-desktop/src/controller.rs`: типы `UiPreviewKind`, `PreparedUiPreview` (`is_current`/`run`/`run_if_current`), `preview_generations`, методы `prepare_export_preview`, `prepare_staged_preview`, `finish_ui_preview`, `finish_api_envelope`; `export_preview`/`staged_preview` переведены на общие двухфазные helper’ы; очистка поколений в `close_document`.
- `crates/pixora-desktop/src/web.rs`: `handle_preview_request` (Phase A → Phase B без lock → Phase C) для `document/export_preview`/`ai/staged_preview`, `preview_api_response`; обновлён модульный комментарий.
- `crates/pixora-desktop/src/app.html`: guard-счётчики и обработка `superseded` для export/staged preview.
- `crates/pixora-desktop/src/lib.rs`: реэкспорт `PreparedUiPreview`, `UiPreviewKind`.
- `crates/pixora-desktop/tests/p19_ui_preview.rs` (новый, 3 теста).
- Документация: `STAGE10_UI_PHASE_B_PREVIEW_SPEC.md`, этот отчёт, `Documentation/Implementation/README.md`, `README.md`, `Documentation/Implementation/P9_RELEASE_GUIDE.md`, `Documentation/Architecture/12_APPLICATION_API.md`, `Documentation/Architecture/17_UI_ARCHITECTURE.md`, заметка в `AI_CONTEXT_API_STAGE4_REPORT.md`.

## 3. Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, doc).
- `cargo test`: **537 passed, 0 failed, 10 ignored** (85 сьютов; Stage 9: 534 passed / 10 ignored / 84 сьюта: +3 теста, +1 сьют); archtests **12/12**.
- `cargo test -p pixora-desktop --offline --test p19_ui_preview`: 3 passed (HTTP/controller parity, superseding/stale lease, lock release во время Phase B).
- Полный `pixora-desktop` прогон (включая p8/p9/p10/p13–p15): все зелёные; `p8_shell`/`p8_dialogs_web` подтверждают прежние ответы preview.
- Ручной ignored `cargo test -p pixora-desktop --test p8_benchmarks -- --ignored --nocapture` (debug, без CI-порогов): B12 export preview 256 median ~52.1 мс, staged preview 256 ~78.2 мс; семантика не изменилась, ключевой эффект этапа — отсутствие блокировки общего AppHost mutex на время рендера.

## 4. Ограничения

- Отмена вытесненного preview кооперативная между фазами: если запрос уже вошёл в Phase B, рендер и PNG-кодирование доходят до конца, после чего результат отбрасывается (без артефакта и без обновления UI-состояния). Внутри Phase B рендер не прерывается.
- `canvas_raw`/`render_canvas` (Canvas View) остаются синхронными под `Mutex<DesktopApp>`; их оптимизация (тайловый кэш/рендер вне lock) — отдельное направление.
- Проверка staged lease в Phase C использует UI-состояние `tab.lease_transaction_id()` (обновляется poll/событиями и takeover); при коммите/откате через attached RPC без промежуточного poll возможна кратковременная запись сводки, которая сбрасывается следующим poll по событиям транзакции.
- Автоматизированного браузерного E2E по-прежнему нет: SPA-изменения покрыты статическими проверками guard-маркеров в `p19_ui_preview` и ручным сценарием.
- Остальные ограничения Stage 9/P10/P6/P7 не меняются.
