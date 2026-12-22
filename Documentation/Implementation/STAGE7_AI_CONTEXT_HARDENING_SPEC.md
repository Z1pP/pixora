# Stage 7 — AI Context E2E hardening & acceptance: техническая спецификация

> **Статус:** реализовано (ветка `feature/stage7-ai-context-hardening`).
> **База:** Stage 6 (`main`, `138f498`). **Связанные:** `STAGE4_AI_CONTEXT_API_SPEC.md`, `STAGE5_OPERATION_PLAN_SPEC.md`, `STAGE6_MCP_CONTEXT_RESOURCES_SPEC.md`, `STAGE7_AI_CONTEXT_ACCEPTANCE_MATRIX.md`.

## 1. Цель и границы

Подтвердить, что агентский контур Stages 4–6 (AI Context API → operation planner → MCP resources/prompts → attached RPC) работает целиком и устойчиво к отказам, **не расширяя публичный контракт**:

- сквозные сценарии через MCP (in-memory protocol, реальный stdio-бинарь, loopback HTTP) и attached Desktop RPC: context resource → delta → `plan_operations` (включая preview) → guard-`apply_operations` → `get_image_diff`/`inspect_region` → undo/redo;
- инъекция сбоев: `REVISION_CONFLICT` (`revision_ahead`/`revision_epoch_mismatch`/`state_hash_mismatch`), `resync_required`, чужие/просроченные транзакции, `WRITE_LEASE_HELD` и takeover, malformed query/plan/guard, недоступный документ;
- детерминированная матрица контекста (detail × token_budget × sections) и matrix-тесты malformed-планов/guard’ов без побочных эффектов;
- двухфазная изоляция и `Send`-конкурентность `PreparedOperation` (context/delta/plan/inspect/diff);
- ручные smoke-бенчмарки на многослойном/многокадровом документе без CI-порогов.

**Нецели:** новые операции/инструменты/ресурсы/промпты (каталог остаётся **68** инструментов, реестр — **126** операций), изменения Application API/Core/Desktop UI, новые события/подписки (live-уведомления `context_seq`), перенос UI-preview на фоновый Phase B, post-1.0 кодеки/производительность. Ожидается, что hardening не потребует изменений production-кода; если тест выявит дефект — исправление входит в этап.

## 2. Матрица покрытия

### 2.1. Приложение (`crates/pixora-app/tests/p16_ai_context_acceptance.rs`, 3 теста)

1. **`context_budget_matrix_is_deterministic_bounded_and_redacted`**
   - документ 16×16: 2 слоя, 2 кадра, тег, несколько пикселей/линия/прямоугольник;
   - 48 детерминированных комбинаций `detail` (`summary|standard|full`) × `token_budget` (128..4000, политика `for_tests`) × случайного подмножества 1..6 секций из 12;
   - для каждого успешного снимка: `budget.detail/requested_tokens` совпадают, `estimated_tokens = ceil(bytes/4)` без `budget`, `estimated <= requested`, `sections_requested` в каноническом порядке `ContextSection`, `sections_included`/`omitted_sections` только из запрошенных, ключи секций совпадают с `sections_included`, `analysis.advisory=true`/`kind=derived`, `budget.truncated == (reductions non-empty)`, нет `bytes_base64`/`user_data`/`source_path`; повторный идентичный запрос даёт идентичный JSON;
   - ошибки бюджета: `LIMIT_EXCEEDED` с `details.minimum_required_tokens > 0`; ошибки валидации: неизвестный/дублирующийся раздел, `detail=verbose`, `token_budget` вне диапазона/неверного типа.
2. **`plan_and_guard_malformed_matrix_has_no_side_effects`**
   - malformed-планы `plan_operations`: отсутствие/не-массив/пустой/превышающий лимит (65 > 64) `operations`, элемент не объект, отсутствующий/нестроковый `op`, `params` не объект, неизвестная/read-only операция, все 7 запрещённых вложенных ключей (`document_id`, `transaction_id`, `expected_revision`, `expected_revision_epoch`, `expected_state_hash`, `idempotency_key`, `context_id`) → ожидаемые `INVALID_ARGUMENT`/`LIMIT_EXCEEDED`/`UNSUPPORTED_OPERATION`, состояние документа неизменно;
   - malformed-guard’ы (`expected_revision_epoch`, `expected_state_hash`: uppercase/короткий/длинный/не-hex) отклоняются и `plan_operations`, и `apply_operations` без мутаций;
   - несовпадение epoch/revision/state hash: `REVISION_CONFLICT` с `revision_epoch_mismatch`/`state_hash_mismatch` для planner и для `apply_operations` в режимах atomic, `atomic=false` и `background=true`; ни один режим не меняет документ (guard проверяется до мутации/создания задачи);
   - успешный guard-коммит создаёт ровно одну ревизию/Undo-запись; undo/redo восстанавливают точные `state_hash`; истёкшая транзакция (`ttl_ms=100` + `advance_ms(200)`) отклоняет `plan_operations`/`apply_operations` с `TRANSACTION_EXPIRED`, rollback идемпотентно очищает запись, состояние не меняется.
3. **`two_phase_context_and_plan_snapshots_are_send_and_isolated`**
   - `PreparedOperation: Send`; одновременно готовятся `plan_operations` (preview), `get_document_context`, `get_document_changes`, `inspect_region`, `get_image_diff`;
   - между Phase A и Phase B живой документ мутирует; все 5 `run()` выполняются в отдельных потоках и возвращают снимок Phase A (revision/epoch/state_hash/no_change/impact/identities), не видя позднюю мутацию;
   - Phase C создаёт артефакты preview/image, не меняет кэши рендера и не откатывает живой документ; последующий guard-коммит по актуальным guard’ам применяет 2 операции; non-two-phase операция через prepared-путь возвращает `UNSUPPORTED_OPERATION`.

### 2.2. MCP (`crates/pixora-mcp/tests/p17_ai_context_e2e.rs`, 3 теста; `p4_stdio.rs`, +1 тест)

1. **`ai_context_plan_apply_verify_undo_redo_e2e`** (in-memory MCP)
   - `prompts/get plan_and_apply_edit` → чтение `pixora://document/current/context?detail=standard` → `get_document_changes` no-op → `plan_operations` с preview и guards (image/text/resource_link, base64 stripped, `impact`/`predicted_revision`/artifact) → dry-run не меняет context → 3 варианта stale guard (`REVISION_CONFLICT`, retryable) → guard-`apply_operations` → context/дельта/`resync_required` → `get_image_diff` (image content, 9 пикселей, bbox 2×2 3×3) → `inspect_region` (opaque/transparent/colors) → undo (state_hash = baseline, diff identical) → redo (state_hash = applied, имя слоя/история восстановлены).
2. **`ai_context_fault_injection_matrix_through_mcp`**
   - 9 malformed query context-ресурса (`INVALID_URI`), отсутствующий документ/алиас без active (`RESOURCE_NOT_FOUND`/`no_active_document`);
   - schema/domain ошибки `plan_operations` (пустой/неполный план, uppercase hash, невалидный epoch, неизвестный документ);
   - UI-lease: MCP-мутации получают retryable `WRITE_LEASE_HELD` с `holder.kind=ui`/`conflicting_transaction_id`, context показывает lease, planner read-only работает по committed-состоянию, чужой `transaction_id` → `TRANSACTION_NOT_OWNER`, UI `revoke_write_lease` → MCP применяет тот же план с исходными guards.
3. **`ai_context_workflow_over_loopback_http_transport`**
   - тот же контур через `handle_http_request`: `create_document` → `resources/read` alias `context?detail=summary` → `plan_operations` → guard-`apply_operations` → `get_image_diff` (bbox/changed_pixels), статус 200 и отсутствие tool error.
4. **`stdio_ai_context_plan_apply_verify_and_undo_roundtrip`** (`p4_stdio.rs`, реальный бинарь `pixora-mcp`)
   - stdio JSON-RPC: create → `resources/read` context alias → `plan_operations` → guard-`apply_operations` → `get_image_diff` → `undo` → повторное чтение context (state_hash = baseline), чистый stdout/stderr при `--log-level error`.

### 2.3. Attached Desktop (`crates/pixora-desktop/tests/p15_attached_ai_workflow.rs`, 2 теста)

1. **`attached_ai_plan_apply_verify_undo_workflow_with_concurrent_readers`**
   - реальный attached RPC host над `Arc<Mutex<DesktopApp>>`; editor-токен: create → context → `plan_operations` (preview-артефакт) → guard-`apply_operations` → `get_document_context`/`get_document_changes` → `get_image_diff`/`inspect_region` → undo/redo;
   - два параллельных клиента на отдельных соединениях читают `get_document_context` во время планирования/коммита: все ответы `ok`, revision только `{base, base+1}`, `state_hash` 16 hex;
   - проверка audit-записей `mcp_editor` по всем операциям и совпадение `state_hash` в UI-principal.
2. **`attached_lease_conflict_resync_and_malformed_guard_faults`**
   - admin-профиль (`mcp_admin`) держит транзакцию и staged-пиксель; editor (`mcp_editor`) — другой principal: context/plan/apply с чужим `transaction_id` → `TRANSACTION_NOT_OWNER`; planner по committed-состоянию валиден; apply с guards → `WRITE_LEASE_HELD` (`holder.kind=mcp`, `conflicting_transaction_id`); stale state hash → `REVISION_CONFLICT state_hash_mismatch` (guard раньше lease); malformed guard/forbidden nested → `INVALID_ARGUMENT`; `get_document_changes` с чужим epoch → успешный `resync_required=true`;
   - UI takeover (`revoke_write_lease`) сбрасывает staged-слой admin; editor применяет тот же план с исходными guards (revision+1); старый `transaction_id` admin больше не авторизует context/rollback; итоговый `state_hash` совпадает для обоих принципалов.

### 2.4. Ручные бенчмарки (`crates/pixora-app/tests/p16_ai_context_benchmarks.rs`, ignored)

Документ 128×128 rgba, 4 слоя, 4 кадра, тег, серия коммитов; `BenchHarness` (manual run, без CI-порогов):

`get_document_context` standard/full, `get_document_changes` no-change, `plan_operations` (2 операции, preview выкл/вкл), `inspect_region` 64×64, `get_image_diff` historical revision → current. Запуск: `cargo test -p pixora-app --test p16_ai_context_benchmarks -- --ignored --nocapture`.

## 3. Критерии приёмки

- Все новые наборы зелёные: `p16_ai_context_acceptance` (3), `p17_ai_context_e2e` (3), `p15_attached_ai_workflow` (2), `p4_stdio` (+1), `p16_ai_context_benchmarks` компилируется/запускается вручную.
- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc`).
- Каталог/контракт не менялись: 68 инструментов, 126 операций, 9 шаблонов, 8 промптов, 17 ресурсов в тестовом сценарии; archtests 12/12; без новых зависимостей/`unsafe`.
- Матрица приёмки Stage 7 заполнена и связана с тестами; отчёт содержит фактические числа тестов и ручных бенчмарков.

## 4. Открытые вопросы

Нет. Принятые решения: Stage 7 — только acceptance/hardening (без новых публичных возможностей); live-уведомления `context_seq`, фоновый UI-preview и post-1.0 кодеки остаются отдельными будущими направлениями.
