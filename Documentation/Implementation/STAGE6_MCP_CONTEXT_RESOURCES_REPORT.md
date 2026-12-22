# Stage 6 — MCP resources/prompts для AI Context: отчёт о реализации

> **Статус:** реализовано, проверено локально; PR `feature/stage6-context-resources`.
> **Спецификация:** [`STAGE6_MCP_CONTEXT_RESOURCES_SPEC.md`](STAGE6_MCP_CONTEXT_RESOURCES_SPEC.md).

## 1. Итог

- Добавлен read-only MCP-ресурс **`context`**:
  - явный URI `pixora://documents/{document_id}/context` и алиас `pixora://document/current/context`;
  - query-параметры `detail=summary|standard|full`, `token_budget=<int>`, `sections=<comma-separated>`; строгая валидация (неизвестные/дубликаты/неизвестные секции/синтаксис → `INVALID_URI`, диапазон `token_budget` проверяет приложение → `INVALID_ARGUMENT`);
  - тонкая обёртка над `get_document_context`: `resource:"context"`, `resolved_uri` (явный URI + исходный query), `_meta {document_id, revision, revision_epoch, state_hash, context_seq, staged, resolved_from?}`, `ttlMs: 5000`, `cacheScope:"private"`;
  - только закоммиченное состояние (staged-overlay — через инструмент с `transaction_id`); те же редакция/права `documents:read`; base64/пиксели не включаются; строки документа — недоверенные данные, `analysis` — advisory.
- `resources/list`: 8 явных ресурсов на документ (+`/context`) и 7 алиасов (+`current/context`), приоритет `context` 0.9; `resources/templates/list`: **9** шаблонов (+`pixora://documents/{document_id}/context{?detail,token_budget,sections}`).
- **Уведомления:** подписки на explicit/alias/query context URI получают `notifications/resources/updated` по существующим событиям `DocumentCommitted`/`UndoRedoApplied`/`TransactionCommitted`; staged-изменения уведомлений не порождают (проверено на `begin_transaction` + staged `draw_pixel`, затем commit/undo).
- Добавлены два промпта (всего **8**, порядок: 6 старых + новые):
  - **`plan_and_apply_edit`** (`task_description` required; `document_id=active`, `detail=standard`, `include_preview=true`): context resource → `plan_operations` (valid/impact/destructive/preview) → guard-`apply_operations` (`expected_revision`/`expected_revision_epoch`/`expected_state_hash`) → `get_image_diff`/`inspect_region`/`get_document_preview`; обработка `WRITE_LEASE_HELD`, `REVISION_CONFLICT`, `resync_required`, confirmation policy для destructive-шагов.
  - **`review_visual_changes`** (`document_id=active`, `since_revision?`, `revision_epoch?`, `since_state_hash?`): строго read-only обзор через `get_document_changes`/`get_image_diff`/`inspect_region`/`get_document_preview`/`get_history` + context resource; корректная обработка `resync_required=true` и `revision_ahead`; отчёт с фактами/метриками/находками.
- `server/discover` `instructions` дополнены context resource/query и новыми промптами. Каталог инструментов и реестр операций не менялись: **68** инструментов, **126** операций; Application API/Core/Desktop не менялись.

## 2. Файлы

- `crates/pixora-mcp/src/resources.rs`: `ResourceKind::Context`, `CONTEXT_SECTIONS`, `parse_context_query`, разрешение query для `context`, ветка чтения `Context` (вызов `get_document_context` + обёртка/метаданные), `context` в `document_resource_specs`/`alias_resource_specs`, 9-й шаблон, маппинг `VALUE_OUT_OF_RANGE` → `INVALID_ARGUMENT`, обобщённый hint для `LIMIT_EXCEEDED`.
- `crates/pixora-mcp/src/prompts.rs`: определения и render-ветки `plan_and_apply_edit` и `review_visual_changes`.
- `crates/pixora-mcp/src/server.rs`: `instructions_text` дополнен context resource/prompts.
- `crates/pixora-mcp/tests/p4_resources.rs`: обновлены счётчики/наборы (17 ресурсов, 9 шаблонов, 8 промптов).
- `crates/pixora-mcp/tests/p7_catalog.rs`: docs-as-code `15` — 9 шаблонов, 8 промптов.
- `crates/pixora-mcp/tests/p16_context_resources.rs` (новый, 2 теста).
- Документация: `15_MCP_RESOURCES_PROMPTS.md` (§2–§7: таблицы, §3.10, §5.1, промпты §6.11–6.12), `13_MCP_ARCHITECTURE.md` (§17, счётчики промптов), `16_MCP_SECURITY.md` (§15), `19_TESTING_ARCHITECTURE.md`, README, P9 guide, Implementation README, спецификация и отчёт Stage 6.

## 3. Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc`).
- `cargo test`: **515 passed, 0 failed, 9 ignored** (было 513; +2 новых теста Stage 6); archtests **12/12**.
- Покрыто: context resource alias/explicit, envelope/`_meta`/`ttlMs`/`cacheScope`, `state_hash` (16 lowercase hex) и `revision_epoch` (`ep_...`), совпадение с `get_document_context`, query `detail`/`token_budget`/`sections`, alias с query, обновление после commit, staged-невидимость, уведомления на commit/undo для explicit/alias/query URI, 12 невалидных query, `token_budget` вне диапазона, неизвестный документ, alias без активного документа; промпты — список/аргументы/дефолты/кастомные значения/ключевые инструкции/валидация ошибок; docs-as-code `15` и счётчики каталога.

## 4. Ограничения

- Ресурс `context` отражает только committed-состояние; staged-overlay доступен только через инструмент `get_document_context` с `transaction_id` владельца.
- Уведомления `context` привязаны к существующим событиям commit/undo/redo/tx commit; изменения editing context/lease/`context_seq` без нового commit подхватываются по TTL 5s или явным перечитыванием (новые события/подписки не вводились).
- Query в resolved URI сохраняется «как передано» (без нормализации порядка параметров/percent-decoding).
- Промпты — статические текстовые шаблоны: они задают процесс и ограничения, но не принуждают агента к исполнению; аргумент `since_state_hash` валидируется как строка 1..64 (формат 16 lowercase hex проверяет инструмент `get_document_changes`).
- Каталог инструментов не расширялся: AI Context доступен через существующие 4 read-only инструмента, `plan_operations`/`apply_operations` и новый ресурс/промпты.
