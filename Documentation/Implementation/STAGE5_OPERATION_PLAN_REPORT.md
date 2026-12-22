# Stage 5 — Operation Plan / Commit Planner: отчёт о реализации

> **Статус:** реализовано, проверено локально; PR `feature/stage5-operation-plan`.
> **Спецификация:** [`STAGE5_OPERATION_PLAN_SPEC.md`](STAGE5_OPERATION_PLAN_SPEC.md).

## 1. Итог

- Добавлена read-only двухфазная операция **`plan_operations`**: структурная валидация плана, сухой прогон на изолированном `DocumentMutator` с локальным детерминированным ID-генератором (без изменения документа/истории/revision/lease и без расхода `IdGenerator` AppHost), `valid/results/failed_step`, `impact` (counts/changed_sections/pixel_changes/dirty через структурный diff Stage 4), `destructive_steps`, `revision`/`revision_epoch`/`state_hash_before`, опциональный PNG-preview (Phase C артефакт `plan_preview.png`).
- Расширен **`apply_operations`**: опциональные `expected_revision_epoch` (`ep_...`) и `expected_state_hash` (16 lowercase hex) проверяются до любых изменений вместе с `expected_revision`; несовпадение → `REVISION_CONFLICT` (`revision_epoch_mismatch`/`state_hash_mismatch`) без мутации, включая staged-overlay (`transaction_id`).
- **MCP:** новый tool `plan_operations` (read-only, `documents:read`), `apply_operations` с guard-полями, каталог **68** инструментов, профили viewer 19 / artist·editor 68 / exporter 24 / admin 68 / read-only 19; preview планировщика упаковывается в image content + `resource_link` с удалением base64; strict schemas/docs-as-code; instructions обновлены.
- **Attached RPC:** `plan_operations` входит в `TWO_PHASE_OPERATIONS` (Phase B без `Mutex<DesktopApp>`).
- **Документация:** `12_APPLICATION_API.md` §12, `13_MCP_ARCHITECTURE.md` §16, `14_MCP_TOOLS_SPECIFICATION.md` §11.1–11.2, `16_MCP_SECURITY.md` §14, README, P9 guide, Implementation README, спецификация и отчёт Stage 5.

## 2. Файлы

- `crates/pixora-app/src/planner.rs` (новый): `PlanOp`, `parse_plan`, `plan_error`, `PlanIdGenerator`, guard-парсеры/валидатор, `PreparedPlan`/`prepare_plan`/`build_plan`.
- `crates/pixora-app/src/context/delta.rs`: `summarize_difference` (агрегированный структурный impact без dry-run ID).
- `crates/pixora-app/src/ops_transactions.rs`: использует общий `planner::{parse_plan, plan_error, PlanOp, validate_plan_guard}`; `apply_operations` проверяет `expected_revision_epoch`/`expected_state_hash`.
- `crates/pixora-app/src/two_phase.rs`, `operations.rs`, `lib.rs`: `plan_operations` в `TWO_PHASE_OPERATIONS`, `PreparedTask::Plan`, реестр (126 операций).
- `crates/pixora-app/tests/p15_operation_plan.rs` (новый, 3 теста).
- `crates/pixora-mcp/src/{catalog,server}.rs`: tool/schema/instructions; `crates/pixora-mcp/tests/p15_operation_plan.rs` (новый, 1 тест); обновлены `p7_catalog`, `p7_parity`, `p12_permissions_audit`, `p4_protocol`, `p4_stdio`, `p9_hardening`.
- Документация: `STAGE5_OPERATION_PLAN_SPEC.md`, этот отчёт, архитектурные документы `12/13/14/16`, README, P9 guide, `Documentation/Implementation/README.md`.

## 3. Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc`).
- `cargo test`: **513 passed, 0 failed, 9 ignored** (было 509; +4 теста Stage 5: App 3, MCP 1); archtests **12/12**.
- Покрыто: валидный план/impact/preview/детерминизм/неизменность документа; guard-коммит и все три вида mismatch без мутации; runtime-ошибка шага (`valid:false`, `failed_step`, `results`, без preview); structural-ошибки (empty/unsupported/forbidden nested keys); destructive-план (флаги, без применения); staged-overlay план и guard-применение (`state_hash_before` = overlay hash, устаревший guard → `state_hash_mismatch`); MCP preview-упаковка/base64 stripping/strict schema/viewer-доступ; parity/docs-as-code/профили 68.

## 4. Ограничения

- Dry-run ID генерируются локальным детерминированным генератором, поэтому `impact` намеренно не содержит списков добавленных/изменённых ID (только агрегированные counts/sections/pixel_changes/dirty), а `results` не содержит `data` шагов; фактические ID и `state_hash` после commit агент получает из ответа `apply_operations`/`get_document_context`.
- `plan_operations` не бронирует lease и не создаёт транзакцию: между plan и apply документ может измениться — guard-поля `expected_revision`/`expected_revision_epoch`/`expected_state_hash` обязательны для безопасного коммита (при их отсутствии `apply_operations` сохраняет прежнее поведение).
- Destructive-шаги внутри плана подчиняются действующей confirmation policy (например, `confirm:true` при `elicitation`); планировщик только явно перечисляет их в `destructive_steps`/`contains_destructive`.
- Preview планировщика — полный кадр 1:1 (без downscale/региона); при превышении `preview.max_bytes` возвращается `LIMIT_EXCEEDED` с рекомендацией отключить `include_preview`.
