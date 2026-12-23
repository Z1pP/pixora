# Stage 4 — AI Context API: отчёт о реализации

> **Обновление Stage 10:** ограничение «UI in-process preview остаётся синхронным под `Mutex<DesktopApp>`» закрыто — Desktop web-shell выполняет `document/export_preview` и `ai/staged_preview` через two-phase Phase B без удержания контроллера, с latest-wins и stale lease guard, см. [`STAGE10_UI_PHASE_B_PREVIEW_REPORT.md`](STAGE10_UI_PHASE_B_PREVIEW_REPORT.md).

> **Статус:** реализовано и проверено; ожидает независимого ревью/мерджа отдельным PR `feature/stage4-ai-context-api` (стек поверх Stage 3).
> **Спецификация:** [`STAGE4_AI_CONTEXT_API_SPEC.md`](STAGE4_AI_CONTEXT_API_SPEC.md) (согласована; открытые вопросы §10 закрыты принятыми предложениями).

## 1. Итог

Реализован headless-first AI Context API в `pixora-app` поверх `pixora-core`:
- единый компактный снимок документа/editing context/lease (`get_document_context`) с секциями, `detail`, детерминированным `token_budget` (`pixora-token-v1`), redaction allowlist и отдельной производной advisory-секцией `analysis`;
- точный структурный delta (`get_document_changes`) с проверками `revision_epoch`/`state_hash`, `resync_required`, глобальной квотой `max_changes` и поддержкой staged-overlay владельца;
- визуальная обратная связь: `get_image_diff` (визуальный diff с нормализацией прозрачных пикселей), `inspect_region` (PNG 1:1 + статистика/цвета `#RRGGBBAA`), исторический `get_document_preview` по `revision`+`revision_epoch`;
- двухфазное выполнение тяжёлых read-only операций: `prepare_operation` (Phase A под блокировкой) → `PreparedOperation::run` (Phase B вне блокировки, pure `Compositor`, без `PixoraApp`/кэшей) → `finish_operation` (Phase C: артефакт/событие/envelope/idempotency/audit);
- `HistoryEngine` получил bounded `RevisionLedger` с `revision_epoch` (`ep_...`, новый `IdKind::HistoryEpoch`), `snapshot_at_revision`, `retained_revision_range`, `ledger_stats`, count+byte cap и структурной оценкой памяти;
- отдельная версия ephemeral-состояния `context_seq` в `PixoraApp` (editing contexts/FG-BG, tool sessions, lease/tx/staged metadata, saved state, active document/workspace, playback context, repair/housekeeping), не меняющая document revision;
- MCP-адаптер: 4 новых read-only tool + аддитивное расширение preview, итого 67 инструментов, профили 18/67/23/67/18, строгие схемы, `visual_tool_result` (image content/resource_link/base64 stripping), rate category `Previews`, обновлённые instructions;
- Desktop attached RPC: split-путь для `TWO_PHASE_OPERATIONS` (DesktopApp mutex отпускается на Phase B), principal/scopes/audit сохранены; провод `pixora-attach/1` не менялся.

## 2. Реализованные контракты и политика

- **Application API операции (read-only, `documents:read`, `ConfirmationKind::None`):** `get_document_context`, `get_document_changes`, `get_image_diff`, `inspect_region`; всего 125 операций в реестре. `get_capabilities.data.ai_context` публикует версии/секции/detail/лимиты.
- **`AiContextPolicy` в `Policy.ai_context` (defaults):** `max_revision_history=32`, `max_revision_history_bytes=67_108_864`, token budgets `2000/256/16000`, `max_history_entries=20`, `max_palette_entries=256`, delta `200/1000`, `max_palette_entry_changes=32`, colors `64/256`, region/diff pixels `4_194_304`, changed regions `16/64`; `validate()` проверяет инварианты; `for_tests()` — валидные уменьшенные значения.
- **`revision_epoch`:** `HistoryEpochId` (`ep_` + суффикс от `IdGenerator`; production `SystemIdGenerator` — 26 Crockford), генерируется при создании `HistoryEngine`, стабилен при commit/undo/redo, меняется при новом engine; `HistoryEngine::with_clock_and_epoch` используется App.
- **Delta:** порядок проверок `epoch mismatch` → `revision_ahead` (`REVISION_CONFLICT`) → `evicted/0` → `state_hash_mismatch` → `no_change` → diff; `resync_required` — успешный ответ с полной invalidation; `max_changes` — глобальная квота с приоритетом `layers → frames → palettes → tags → cels → history_entries`, `added → removed → modified`; точные `counts`/`truncated`/`omitted`/`change_budget`.
- **Визуальные операции:** checked arithmetic (`checked_add`/`checked_mul`/`try_from`) и лимиты проверяются до рендера/аллокаций; прозрачные пиксели нормализуются к `(0,0,0,0)`; цвета новых DTO только `#RRGGBBAA`; артефакты создаются только в Phase C и только при `include_preview`/`include_image`.
- **Redaction/prompt injection:** allowlist-DTO исключает `user_data`/`metadata.custom`/`extensions`/`source_path`/секреты/чужие principal/staged; строки документа — недоверенные JSON-данные; MCP instructions явно предупреждают; canary-тесты (`TOP_SECRET_CANARY`, `IGNORE PREVIOUS INSTRUCTIONS`).

## 3. Изменённые и новые файлы

**Core (`pixora-core`):**
- `src/history/ledger.rs` (новый): `RevisionKind`, `RevisionRecord`, `RevisionLedger`, `LedgerStats`, `estimate_record_bytes`.
- `src/history/engine.rs`, `src/history/mod.rs`: ledger hooks (`Initial/Commit/Undo/Redo`), `with_clock_and_epoch`, `revision_epoch`, `snapshot_at_revision`, `retained_revision_range`, `ledger_stats`.
- `src/policy/mod.rs`: `AiContextPolicy` (default/for_tests/validate/to_json).
- `src/util/id.rs`, `src/util/mod.rs`, `src/ports/id_generator.rs`: `IdKind::HistoryEpoch`, `HistoryEpochId`, `next_history_epoch_id`.
- `tests/p14_revision_ledger.rs` (новый, 4 теста).

**Application (`pixora-app`):**
- `src/two_phase.rs` (новый): `PreparedOperation`, `PreparedOutcome`, `PreparedData`, `PendingImage`, `TWO_PHASE_OPERATIONS`, `prepare_operation`, `finish_operation`, Phase C artifact/idempotency/audit.
- `src/context/{mod,facts,delta,visual}.rs` (новые): capture/context/analysis/budget, delta, visual diff/region.
- `src/preview.rs` (новый): общий pure-render helper и Phase B preview pipeline; `src/ops_preview.rs` сокращён до общих парсеров/`store_artifact`.
- `src/app.rs`: two-phase intercept в `execute`, `context_seq` + `bump_context_seq`, удалён старый preview-route из `execute_inner`; `src/ops_document.rs` capabilities/`ai_context`/epoch; hooks `context_seq` в документах/файлах/tool/playback/transaction/recovery; `src/operations.rs` +4 операции; `src/lib.rs` экспорт two-phase типов.
- `tests/p14_ai_context.rs` (новый, 5 тестов), `tests/p14_ai_context_hardening.rs` (новый, 4 теста), `tests/p12_permissions_audit.rs` (125 операций).

**MCP (`pixora-mcp`):**
- `src/catalog.rs`: 67 инструментов (`TOOL_ORDER`, `$defs: HistoryEpochId/StateHash`, `dependentRequired`, 4 новых tool, preview `revision`/`revision_epoch`).
- `src/server.rs`: `visual_tool_result` (preview/image, base64 stripping, resource_link), `Previews` rate category, обновлённые instructions.
- Тесты: `tests/p14_ai_context.rs` (новый, 2 теста); обновлены счётчики/профили/parity в `p7_catalog`, `p7_parity`, `p4_protocol`, `p4_stdio`, `p12_permissions_audit`, `p9_hardening`.

**Desktop (`pixora-desktop`):**
- `src/attached_rpc.rs`: split prepare/run/finish для two-phase операций.
- `tests/p14_attached_ai_context.rs` (новый, 1 тест).

**Документация:**
- `Documentation/Implementation/STAGE4_AI_CONTEXT_API_SPEC.md` (согласованная спецификация).
- `Documentation/Implementation/AI_CONTEXT_API_STAGE4_REPORT.md` (этот отчёт).
- `Documentation/Architecture/12_APPLICATION_API.md`, `13_MCP_ARCHITECTURE.md`, `14_MCP_TOOLS_SPECIFICATION.md` (секции 10.5–10.8 + preview revision/epoch + счётчики 67), `16_MCP_SECURITY.md`, `README.md`, `Documentation/Implementation/P9_RELEASE_GUIDE.md`.

## 4. Проверки

- `scripts/check.ps1`: **All checks passed** (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc --workspace --no-deps --locked`).
- `cargo test`: **509 passed, 0 failed, 9 ignored** (было 493 passed; +16 новых тестов: Core 4, App 9, MCP 2, Desktop 1); archtests **12/12**.
- Новые проверки: epoch/ledger/eviction/Arc-sharing/estimate; context facts/budget/redaction/prompt-injection canary; `context_seq` ephemeral vs revision; delta категории/resync/ahead/quota; visual diff transparency normalization/checked overflow/limits/semi-transparent/цвета `#RRGGBBAA`; staged context/delta/diff; historical preview epoch/evicted; two-phase capture/Phase C artifact/audit; MCP image unpacking/rate category/schema; attached RPC split path.

## 5. Отклонения/уточнения относительно текста спецификации

- Сигнатура `PreparedOperation::run(&self)` (вместо `run(self)` в псевдокоде спецификации): позволяет вызвать `prepared.run()` и затем передать тот же `prepared` в `finish_operation(prepared, outcome)` без клонирования снимков; Phase B по-прежнему использует только immutable captured данные и `PreparedOperation: Send`.
- Для staged-снимка контекста metadata вынесена в дополнительное поле `staged_metadata {transaction_id, base_revision, operation_count, staging_bytes, has_changes}` (не конфликтует с boolean `staged`); `lease.transaction_id` отдаётся только владельцу.
- `get_document_preview` для committed/historical теперь рендерит pure `Compositor` в Phase B (без `app.render`), сохраняя golden/JSON; кэши `RenderService` для preview не обновляются (требование Phase B).
- В `Policy::for_tests()` значения `AiContextPolicy` уменьшены (валидные инварианты), production-defaults соответствуют согласованной спецификации.
- In-process UI preview остаётся синхронным (открытый вопрос §10.3 закрыт предложением «оставить без изменений»); двухфазный API доступен для MCP/attached/будущего UI.

## 6. Ограничения

- Revision ledger in-memory и удерживает `Arc<DocumentSnapshot>`/`Arc<CelContent>`/tile refs в окне ревизий; `estimated_bytes` — структурная оценка, не RSS; пиксельная память контролируется `TileArena::stats()` и существующими бюджетами.
- `state_hash` — не криптографический FNV-1a 64-bit и не включает selection; идентификация состояния — `revision`+`revision_epoch` (+ `state_hash` как проверка persistent-состояния); selection-only commit меняет revision, но не `state_hash`.
- UI in-process preview не использует фоновый Phase B; тяжёлый preview в UI по-прежнему синхронен под `Mutex<DesktopApp>`.
- `get_document_context` без `context_id` может лениво материализовать default editing context (инкремент `context_seq` один раз) — существующее поведение `context_for`, задокументировано.
- Context `analysis` — только детерминированные advisory-правила Stage 4, без LLM/семантических оценок.
