# Stage 5 — Operation Plan / Commit Planner: техническая спецификация

> **Статус:** реализовано и согласовано по умолчанию (ветка `feature/stage5-operation-plan`).
> **База:** Stage 4 (`main`, `d6f02ec`). **Связанные:** `12_APPLICATION_API.md` §12, `13_MCP_ARCHITECTURE.md` §16, `14_MCP_TOOLS_SPECIFICATION.md` §11.1–11.2, `16_MCP_SECURITY.md` §14, `STAGE4_AI_CONTEXT_API_SPEC.md`.

## 1. Цель

Дать агенту безопасный цикл **plan → validate → preview → commit** для пакетных изменений документа:
- `plan_operations` — read-only dry-run план операций (валидация шагов, структурный impact, destructive-шаги, база `revision`/`revision_epoch`/`state_hash_before`, опциональный PNG-preview) **без изменения документа, истории, revision, lease и без расхода ID AppHost**;
- `apply_operations` — guard-коммит того же плана с `expected_revision`, `expected_revision_epoch`, `expected_state_hash` из ответа планировщика; любое изменение базы между plan и apply → `REVISION_CONFLICT` без мутации.

Нецели: LLM-планирование/вызов моделей, новые мутирующие операции, автоматическое подтверждение destructive-операций (действует существующая confirmation policy), MCP resources/prompts (Stage 6), изменение формата `.pixora`.

## 2. `plan_operations` (Application API, read-only)

**Вход:** `document_id?` (`"active"`), `operations` — тот же формат/ограничения, что у `apply_operations` (`1..=limits.max_plan_operations`, только мутирующие операции; вложенные `document_id`, `transaction_id`, `expected_revision`, `expected_revision_epoch`, `expected_state_hash`, `idempotency_key`, `context_id` запрещены), `transaction_id?` (владелец: план поверх текущего staged-overlay), `context_id?`, `expected_revision?`, `expected_revision_epoch?` (`ep_...`), `expected_state_hash?` (16 lowercase hex), `include_preview?` (default false).

**Двухфазность:** операция входит в `TWO_PHASE_OPERATIONS`.
- **Phase A (lock):** структурная валидация плана, резолв editing context, захват `CapturedDocument` (committed snapshot или staged-overlay владельца), проверка `expected_revision`/`expected_revision_epoch`.
- **Phase B (без lock):** проверка `expected_state_hash` (для staged hash вычисляется здесь), симуляция плана на `DocumentMutator` поверх копии базового документа с локальным детерминированным `IdGenerator` (`plan000001`, ...), сбор `results`/`failed_step`, `impact` через структурный diff Stage 4 (`changed`, `changed_sections`, `counts` layers/frames/tags/palettes/cels, `pixel_changes`, `dirty`), опциональный preview полного кадра (активный кадр контекста или первый; transparent, 1:1, pure `Compositor`, лимит `preview.max_bytes`).
- **Phase C (короткий lock):** при `include_preview=true` и валидном плане — `store_artifact` (`plan_preview.png`), `ArtifactCreated`, `artifact_id`/`resource_uri`, envelope/аудит.

**Выход (`data`):**
```json
{
  "plan_version": "1.0",
  "document_id": "doc_...",
  "revision": 42,
  "revision_epoch": "ep_...",
  "state_hash_before": "0123456789abcdef",
  "staged": false,
  "base_revision": null,
  "transaction_id": null,
  "valid": true,
  "no_change": false,
  "predicted_revision": 43,
  "operations_total": 2,
  "completed_count": 2,
  "failed_count": 0,
  "results": [ { "index": 0, "op": "rename_layer", "ok": true } ],
  "failed_step": null,
  "impact": {
    "changed": true,
    "document_changed": false,
    "canvas_changed": false,
    "selection_changed": false,
    "changed_sections": ["layers", "cels", "analysis"],
    "counts": {
      "layers": { "added": 0, "removed": 0, "modified": 1 },
      "frames": { "added": 0, "removed": 0, "modified": 0 },
      "tags": { "added": 0, "removed": 0, "modified": 0 },
      "palettes": { "added": 0, "removed": 0, "modified": 0 },
      "cels": { "added": 1, "removed": 0, "modified": 0 }
    },
    "pixel_changes": { "changed": true, "layer_count": 1, "frame_count": 1 },
    "dirty": { "layers": ["lyr_..."], "frames": ["frm_..."], "structure_changed": false, "palette_changed": false, "selection_changed": false }
  },
  "destructive_steps": [],
  "contains_destructive": false,
  "preview": { "media_type": "image/png", "bytes_base64": "...", "width": 16, "height": 16, "png_bytes": 123 },
  "artifact_id": "art_...",
  "resource_uri": "pixora://artifacts/art_...",
  "warnings": []
}
```

**Семантика:**
- Runtime-ошибка шага → успешный ответ (`ok:true`) с `valid:false`, `failed_step: {index, op, error}` (error содержит `operation_index`, `completed_count`, `rolled_back:true`, `op`, `document_id`), `impact:null`, `preview:null`, `completed_count` = число успешных шагов до ошибки; документ не менялся.
- Структурные ошибки плана/guard-форматов → обычный `ErrorEnvelope` (`INVALID_ARGUMENT`, `LIMIT_EXCEEDED`, `UNSUPPORTED_OPERATION`).
- Guard-предусловия `expected_revision`/`expected_revision_epoch` (Phase A) и `expected_state_hash` (Phase B) при несовпадении → `REVISION_CONFLICT` (`details.reason`: `revision_epoch_mismatch`/`state_hash_mismatch`; revision — существующий конфликт); для staged `state_hash_before` — хэш overlay.
- `predicted_revision` = `revision + 1` для собственного будущего commit при изменениях и без `transaction_id`, иначе `revision` (staged-применение только stage-ит overlay).
- `destructive_steps`/`contains_destructive` — по `operations::is_statically_destructive`; destructive-шаги внутри плана должны удовлетворять confirmation policy (например, `confirm:true` при `elicitation`).
- Dry-run не расходует `IdGenerator` AppHost, не создаёт транзакцию/lease/запись истории; `context_seq` может увеличиться только при ленивом создании default editing context (как у остальных read-only операций). `results` не содержат выходных данных шагов (только `index/op/ok/error`), чтобы не раскрывать dry-run ID.

## 3. Guard-коммит `apply_operations` (аддитивно)

Добавлены опциональные параметры:
- `expected_revision_epoch?` — `ep_...`; несовпадение с текущим поколением истории → `REVISION_CONFLICT` (`details.reason:"revision_epoch_mismatch"`).
- `expected_state_hash?` — 16 lowercase hex; несовпадение с `state_hash` базового состояния (committed snapshot или текущего staged-overlay при `transaction_id`) → `REVISION_CONFLICT` (`details.reason:"state_hash_mismatch"`).

Проверка выполняется **до** любых изменений (включая background/atomic/non-atomic), вместе с существующим `expected_revision`; ошибка не мутирует документ/транзакцию. Для `transaction_id` проверяется `read_view_scoped` (ownership/lease/state) и хэш staged-overlay.

## 4. MCP и Desktop

- Новый read-only tool **`plan_operations`** (`documents:read`, `readOnlyHint:true`, `destructiveHint:false`, `idempotentHint:true`), строгая JSON Schema 2020-12; `apply_operations` расширен `expected_revision_epoch`/`expected_state_hash`.
- Каталог **68 инструментов**; профили: `viewer` 19, `artist`/`editor` 68, `exporter` 24, `admin` 68, read-only 19.
- Preview планировщика упаковывается общим `visual_tool_result` (image content + `resource_link`, удаление `bytes_base64` из `structuredContent`); при `preview:null` — text-only. Rate category — общий requests/s.
- MCP `instructions` дополнены workflow `plan_operations → apply_operations` с guard-параметрами.
- Attached RPC: `plan_operations` в `TWO_PHASE_OPERATIONS` (Phase B без `Mutex<DesktopApp>`); провод `pixora-attach/1` не менялся.
- Desktop UI не меняется (новые операции доступны через API/attached/MCP).

## 5. Политика/лимиты/ошибки

- Используются существующие `limits.max_plan_operations`, `transactions.max_staging_bytes`/`max_staging_commands`, `preview.max_bytes`, `ai_context.max_palette_entry_changes`, `ArtifactPolicy`; новая политика не требуется.
- Коды ошибок — существующий каталог: `INVALID_ARGUMENT`, `UNSUPPORTED_OPERATION`, `LIMIT_EXCEEDED`, `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `REVISION_CONFLICT`, транзакционные ошибки, `PERMISSION_DENIED`, ошибки шагов (возвращаются в `failed_step.error`).

## 6. Тесты и критерии приёмки

- **App (`p15_operation_plan`):** валидный план (impact/counts/sections/pixel_changes/dirty/predicted_revision), preview-артефакт, неизменность документа/revision, детерминизм dry-run; guard-коммит `expected_revision`+`expected_revision_epoch`+`expected_state_hash`, ошибки epoch/state hash/revision без мутации; runtime-ошибка шага (`valid:false`, `results`/`failed_step`, без preview), structural-ошибки; destructive-план (`destructive_steps`/`contains_destructive`, без применения); план и guard-применение на staged-overlay (`transaction_id`, `state_hash_before` = overlay hash, устаревший guard → `state_hash_mismatch`).
- **MCP (`p15_operation_plan`):** схема/каталог 68, профили 19/68/24/68/19, preview image content/resource_link/base64 stripping, `apply_operations` с guards и `REVISION_CONFLICT`, `valid:false` как успешный planner-ответ, strict schema validation, viewer доступ к planner.
- **Parity/docs-as-code:** `p7_parity` покрывает `plan_operations`; `14_MCP_TOOLS_SPECIFICATION.md` синхронизирован; `p7_catalog`/`p12_permissions_audit`/`p4_protocol`/`p4_stdio`/`p9_hardening` обновлены под 68 инструментов.
- **Общие:** `scripts/check.ps1` (fmt/clippy -D warnings/tests/doc), archtests 12/12, без новых зависимостей/`unsafe`.

## 7. Открытые вопросы

Нет: приняты существующий формат плана `apply_operations`, имена без `pixora_`-префикса, guard-поля `expected_revision_epoch`/`expected_state_hash`, read-only scope для планировщика, preview 1:1 без downscale (ошибка `LIMIT_EXCEEDED` при превышении `preview.max_bytes`).
