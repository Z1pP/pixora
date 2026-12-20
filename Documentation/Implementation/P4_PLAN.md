# План этапа P4 — MCP Vertical Slice 0

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P4-01…P4-10 закрыты; отчёт — [`P4_CORE_REPORT.md`](P4_CORE_REPORT.md))
- **Основание:** [`../Architecture/21_DEVELOPMENT_ROADMAP.md`](../Architecture/21_DEVELOPMENT_ROADMAP.md) (§P4), `13_MCP_ARCHITECTURE.md`, `14_MCP_TOOLS_SPECIFICATION.md`, `15_MCP_RESOURCES_PROMPTS.md`, `16_MCP_SECURITY.md`, ADR-0010, ADR-0011, ADR-0005, ADR-0009, ADR-0015
- **Предусловие:** P3 завершён (см. [`P3_CORE_REPORT.md`](P3_CORE_REPORT.md))
- **Итог:** фактические контракты, отклонения и ограничения — в [`P4_CORE_REPORT.md`](P4_CORE_REPORT.md) §5 и [`IADR-0005`](adr/IADR-0005-p4-mcp-vertical-slice-decisions.md).

---

## 1. Цель и границы этапа

**Цель:** как можно раньше проверить MCP-архитектуру (`2026-07-28`, stateless, тонкий адаптер, Application API, preview, транзакции, ошибки, MRTR, Tasks, подписки) на минимальном вертикальном срезе — до полной реализации инструментов, форматов и UI.

**Входит в P4:**

- новый workspace-крейт `pixora-mcp` (lib + bin `pixora-mcp`): тонкий stateless-адаптер поверх `PixoraApp::execute` без геометрии, рендера, истории и файловой логики; нормальные зависимости — только `pixora-app` + `pixora-observability`, dev — `pixora-testkit`, `#![forbid(unsafe_code)]`, без внешних зависимостей.
- CLI `pixora-mcp`: `--transport stdio`, `--headless` (встроенный in-memory AppHost; режим по умолчанию), `--profile viewer|artist|exporter`, `--read-only`, `--workspace <dir>` (метка; файлы — P6), `--log-level`, `--version`, `--help`; `--attach`/`--instance`/`--legacy-compat`/не-stdio транспорт — явная ошибка с кодом 2.
- транспорт: newline-delimited JSON-RPC stdio (stdout — только протокол, логи — JSON в stderr, лимит строки 1 MiB, EOF → exit 0) и in-memory `MemoryTransport` для тестов.
- протокол MCP `2026-07-28`: `_meta` (`io.modelcontextprotocol/protocolVersion`, `clientInfo`, `clientCapabilities`), `server/discover`, `ping`, ошибки protocol vs tool, `tools/list` (курсоры, `cacheScope`, `ttlMs`, фильтрация по scopes), `tools/call` (`resultType: "complete"`, `content`, `structuredContent`, `isError`), `notifications/progress`, `notifications/cancelled` (закрытие `subscriptions/listen`), `subscriptions/listen`, `resources/*`, `prompts/*`, `tasks/get|cancel|update` (Tasks extension).
- каталог вертикального среза из **22 инструментов** (имена совпадают с операциями API): документ, слои (`create_layer`, destructive `delete_layer`), рисование (`draw_pixel`, `draw_line`, `draw_rectangle`, `fill_area`, destructive `erase_area`), кадры (`create_frame`, `duplicate_frame`), история (`undo`, `redo`), транзакции (`begin/commit/rollback_transaction`), `get_document_preview`, `apply_operations`, `get_task_status`, `cancel_task`.
- JSON Schema 2020-12 subset-валидатор аргументов (`$ref/$defs`, типы, `properties/required/additionalProperties`, `items/min/maxItems`, `enum/const/oneOf`, `minimum/maximum`, `min/maxLength`, `minProperties`) + строгие схемы с `additionalProperties: false` и общим `outputSchema`-конвертом.
- preview-ответ: `content = [image/png (base64), text JSON, resource_link pixora://artifacts/art_…]`, `structuredContent` без дублирования `preview.bytes_base64`; staged-preview по `transaction_id`.
- MRTR-подтверждения для destructive-инструментов (`delete_layer`, `erase_area`): `ConfirmationPolicy::{Elicitation, ExplicitArg, Deny, Disabled}`, stateless HMAC-`requestState`, `input_required` с `elicitation/create`, повтор с `inputResponses` + `requestState`, accept/decline/cancel, истечение → свежий токен, привязка к principal/tool/args/TTL.
- Tasks extension (`io.modelcontextprotocol/tasks`): `apply_operations(background=true)` → `CreateTaskResult` (`resultType: "task"`), `tasks/get` с вложенным `CallToolResult`/ошибкой, `tasks/cancel`/`tasks/update` (ack), без capability — принудительно синхронный вызов.
- resources-slice: `resources/list` (workspace, 7 явных ресурсов на документ, 6 alias’ов `pixora://document/current…`, артефакты), `resources/templates/list` (8 шаблонов), `resources/read` (JSON `text` + PNG `blob`, preview-query `frame_index/scale/max_width/max_height`); коды `RESOURCE_NOT_FOUND`/`FRAME_NOT_FOUND`/`LIMIT_EXCEEDED`/`INVALID_URI`.
- subscriptions: `subscriptions/listen` с `notifications.resourcesListChanged`/`resourceSubscriptions`, первым сообщением `notifications/subscriptions/acknowledged` с `_meta["io.modelcontextprotocol/subscriptionId"]`, только поддержанные типы, лимиты `max_subscriptions`/`max_subscription_uris`, уведомления `notifications/resources/list_changed` и `notifications/resources/updated`, отмена через `notifications/cancelled` → API `unsubscribe`.
- prompts-slice: 6 статических шаблонов (`create_pixel_art_character`, `create_game_asset`, `animate_character`, `inspect_sprite`, `optimize_sprite_palette`, `prepare_game_spritesheet`), валидация аргументов/дефолтов/enum/int-range, `prompts/list`, `prompts/get`.
- профили: `viewer` → `documents:read`; `artist` (default) → read/create/write/export; `exporter` → read/export; `--read-only` сужает до read; `lease:revoke` не выдаётся никогда; principal `mcp_<profile>`.
- минимальный аудит/логи: каждый `tools/call` пишет структурированную запись в stderr (tool, ok, error_code?, document_id?, client?) без секретов и пикселей; OriginMeta (agent/correlation_id) передаётся в API.
- тесты: `p4_protocol` (discover/версии/профили/пагинация/схемы/вертикальный срез), `p4_security` (MRTR, политики, lease/idempotency/revision/rollback планов), `p4_tasks` (Tasks + progress), `p4_resources` (resources/subscriptions/prompts), `p4_stdio` (реальный процесс + CLI), `p4_parity` (MCP ↔ прямой API), `p4_benchmarks` (B16, ignored), unit-тесты (crypto/confirm/util/catalog).
- archtests: `pixora-mcp` в обязательных крейтах; правила зависимостей и чистоты исходников адаптера; всего 9 тестов.
- исправление найденного на P4 дефекта ядра: `Change::RemoveLayer` не уплотнял `order` оставшихся siblings после удаления слоя из середины (ломалась валидация документа); добавлено поле `reordered_siblings`, компактизация в `DocumentMutator::remove_layer`, revert/apply-проверки и регрессионный тест.

**Не входит в P4 (отложено, зафиксировано в отчёте и IADR-0005):**

- attached-режим (`--attach`/`--instance`, локальный RPC к живому AppHost), Streamable HTTP/SSE, legacy-совместимость `2025-11-25` — P7;
- полный каталог 59 инструментов, полные resources/prompts и `notifications/tasks`, серверная валидация `pattern`/`format` — P7 (полный MCP);
- реальный асинхронный планировщик задач, прогресс/отмена in-flight синхронных вызовов — P5/P7;
- полный Tool Engine, animation/playback/onion-UI, preview-кэш, оптимизации рендера — P5;
- файловые форматы `.pixora`/PNG-декодер/ASE/GIF, `open/save/export`, реальные roots/пути — P6;
- Desktop UI — P8; rate limiting/hardening/release — P9.

---

## 2. Задачи

### P4-01. Крейт `pixora-mcp`, зависимости, конфигурация, профили, CLI

- `Cargo.toml` workspace + `crates/pixora-mcp/Cargo.toml` (`pixora-app`, `pixora-observability`; dev `pixora-testkit`), `#![forbid(unsafe_code)]`; `pixora-app` реэкспортирует `Policy`, `ConfirmationPolicy`, `JsonValue`, ID-типы, `CoreError/CoreResult`, `ErrorCode`, `ToJson`.
- `ServerConfig { profile, read_only, policy, workspace_root, confirmation_state_ttl_ms (120000), max_line_bytes (1 MiB), resource_page_size (50) }`; `Profile::{Viewer, Artist, Exporter}`; `scopes()`, `principal()` (`mcp_<profile>`, display `pixora-mcp (profile: …)`), `tools_page_size()`.
- `main.rs`: разбор аргументов (включая `--flag=value`), `--transport stdio` (иначе exit 2), `--headless` по умолчанию, `--attach/--instance/--legacy-compat/--transport http` → понятная ошибка exit 2, `--workspace` — метка, `--log-level`, `--version`, `--help`; лог `server_started` JSON в stderr; EOF → exit 0.

### P4-02. JSON-RPC, `_meta`, `server/discover`, каталог, схемы, `tools/list`

- `jsonrpc.rs`: `PROTOCOL_VERSION = "2026-07-28"`, `SUPPORTED_PROTOCOL_VERSIONS`, `CATALOG_VERSION = "p4-slice-1"`, коды `-32700/-32600/-32601/-32602/-32603/-32000`, `success_response`/`error_response`/`notification`, `error_envelope`.
- `_meta`: `protocolVersion` обязателен для всех запросов кроме `server/discover` (bootstrap без `_meta` допустим); несовпадение/отсутствие → `-32602` с `data.supportedVersions`; `clientInfo`/`clientCapabilities` (`elicitation`, `extensions["io.modelcontextprotocol/tasks"]`), `progressToken`.
- `server/discover`: `protocolVersions`, `capabilities` (tools.listChanged, resources.{subscribe,listChanged}, prompts.listChanged=false, extensions tasks), `serverInfo {name:"pixora-mcp", version: "0.1.0"}`, `instructions`.
- `catalog.rs`: 22 `ToolDef { name, title, description, input_schema, output_schema, read_only, destructive, idempotent, required_scope, task_capable }`; `to_mcp_json` с `annotations` (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint:false`); `$defs` общих типов (DocumentId/LayerId/FrameId/…/ColorValue/Point/Rect/HexColor/BlendMode/Ink/IdempotencyKey).
- `schema.rs`: subset-валидатор JSON Schema 2020-12 (см. §1); `pattern`/`format` не проверяются адаптером (семантику валидирует API).
- `tools/list`: фильтрация по scope, детерминированный порядок, страница `clamp(policy.mcp.default_tools_page_size, 1, max_tools_page_size)`, курсор `base64url("tools:p4-slice-1:<sha256(scopes)>:<offset>")`, `resultType:"complete"`, `ttlMs: 300000`, `cacheScope:"private"`, `nextCursor?`; невалидный/устаревший курсор → `-32602`.

### P4-03. `tools/call`, конверты, preview, progress, отмена

- Неизвестный инструмент — JSON-RPC `-32602` (`data.reason = "unknown_tool"`); невалидные `params.name/arguments` — `-32602`; `initialize` → `-32601` (используется `server/discover`).
- Тонкий обработчик: `args` → проверка scope (`READ_ONLY_PRINCIPAL`/`PERMISSION_DENIED` tool error) → JSON Schema → MRTR (для destructive) → `PixoraApp::execute(name, api_args, &CallOptions)` с `Principal`, `OriginMeta { agent: clientInfo, correlation_id: "mcp:<id_key>" }`, `idempotency_key`, `expected_revision`.
- Успех/доменная ошибка API → `CallToolResult`: `resultType:"complete"`, `content:[{type:"text", text:<JSON structuredContent>}]`, `structuredContent` = конверт API + `meta.tool`, `isError` = `!ok`. Ошибки схемы/scope/подтверждений — локальный `ErrorEnvelope` (`meta.request_id = "req_mcp_NNNNNN"`).
- `get_document_preview`: `content = [image/png base64, text JSON, resource_link {uri, name:"preview.png", mimeType:"image/png"}]`; в `structuredContent.data.preview` удаляется `bytes_base64` (остаются `artifact_id`, `resource_uri`, `png_bytes`, …); `data.preview` PNG совпадает с `content[0].data` и артефактом.
- `notifications/progress`: при `_meta.progressToken` перед финальным ответом отправляется уведомление; для `apply_operations` — `completed/total` (ошибка → `0/total`, `"failed"`), для остальных — `1/1`/`0/1`; background-принятие — `1/1`, `"task accepted"`.
- `notifications/cancelled` от клиента закрывает соответствующую подписку `subscriptions/listen` (remove + API `unsubscribe`); синхронные in-flight вызовы не прерываются (ограничение P4).

### P4-04. MRTR-подтверждения и stateless `requestState`

- `confirm.rs` + `crypto.rs`: собственные SHA-256, HMAC-SHA256, base64url (без внешних крейтов), per-instance секрет (`with_secret` для тестов).
- Политики (`Policy.mcp.confirmation_policy`): `Disabled` — выполнять без подтверждения; `Deny` — `PERMISSION_DENIED` (`reason: "confirmation_policy_deny"`); `ExplicitArg` — требуется `confirm=true` в аргументах, иначе `NEEDS_CONFIRMATION` (`reason: "confirmation_required"`); `Elicitation` — без capability `elicitation` → `NEEDS_CONFIRMATION` (`reason: "elicitation_unsupported"`), `confirm=true` не обходит MRTR.
- `Elicitation`: первый вызов возвращает `resultType: "input_required"`, `inputRequests.confirm = {method:"elicitation/create", params:{mode:"form", message, requestedSchema{confirm:boolean, required:["confirm"], additionalProperties:false}}}`, `requestState`.
- `requestState` = `base64url(payload).base64url(HMAC-SHA256(secret, payload))`; payload `{v:1, p:principal_id, t:tool, h:sha256(canonical args without confirm/inputResponses/requestState), n:nonce, iat, exp}`; TTL `ServerConfig.confirmation_state_ttl_ms`.
- Повтор с `requestState` + `inputResponses.confirm` (`accept` с `content.confirm=true` → в API добавляется `confirm=true`; `decline`/`cancel`/`confirm=false` → `CONFIRMATION_DECLINED`); неверная подпись/привязка/формат → `CONFIRMATION_STATE_INVALID` с `reason`; истёкший валидный токен → свежий `input_required` с новым `requestState`; destructive-инструменты: `delete_layer`, `erase_area`; `inputResponses/requestState` у не-destructive → tool error `INVALID_ARGUMENT` с `details.field`.

### P4-05. Tasks extension и фоновые планы

- `apply_operations` поддерживает `background=true`; при наличии `clientCapabilities.extensions["io.modelcontextprotocol/tasks"]` адаптер вызывает API с `background=true`, получает `task_id` и возвращает `CreateTaskResult` (`resultType:"task"`, `taskId`, `status` по маппингу `queued|running|input_required|completed|failed|cancelled → working|input_required|completed|failed|cancelled`, `statusMessage`, ISO-8601 `createdAt`/`lastUpdatedAt`, `ttlMs`, `pollIntervalMs`).
- Без Tasks capability `background` принудительно сбрасывается в `false` → обычный синхронный `CallToolResult`.
- `tasks/get {taskId}` → `get_task_status(include_result:true)`; для `completed` — вложенный `result` = `CallToolResult` (`structuredContent` с `data` результата `apply_operations` и `meta.tool`), для `failed` — `{code:-32603, message, data:{code, message, retryable, details}}`; иначе `statusMessage`; неизвестная задача → `-32602` `data.code = "TASK_NOT_FOUND"`.
- `tasks/cancel {taskId}` → `cancel_task`; успех или `TASK_NOT_CANCELLABLE` → ack `{resultType:"complete"}`; прочие ошибки → JSON-RPC error.
- `tasks/update {taskId, inputResponses?}` — валидация и ack `{resultType:"complete"}` (заглушка до P7).
- Инструменты `get_task_status`/`cancel_task` остаются в каталоге; `cancel_task` на терминальной задаче — tool error `TASK_NOT_CANCELLABLE` (`details.task_id`, `details.status`).

### P4-06. Resources

- `resources/list`: `pixora://workspace/documents`, для каждого открытого документа 7 ресурсов (`summary`, `/layers`, `/timeline`, `/palette`, `/metadata`, `/preview`, `/history`), при наличии active — 6 alias’ов `pixora://document/current…`, артефакты `pixora://artifacts/art_…`; поля `uri/name/title/description/mimeType/annotations{audience:["assistant"], priority}`, `size?`; пагинация `resource_page_size` (курсор `base64url("res:<offset>")`), `ttlMs: 10000`, `cacheScope:"private"`.
- `resources/templates/list`: 8 шаблонов (summary/layers/timeline/palette/metadata/preview/history + artifact), `ttlMs: 300000`, `cacheScope:"private"`.
- `resources/read`: JSON-ресурсы — `contents[0].text` (канонический JSON, `mimeType: application/json`, resolved `uri`, `_meta` с `document_id`/`revision` и др.), PNG-ресурсы — `contents[0].blob` base64 (`image/png`, `_meta` с `document_id`/`revision`/`frame_index`/`width`/`height`/`effective_scale`/`background`); preview-query `frame_index|scale|max_width|max_height` (иные/дублирующиеся/нечисловые/отрицательные параметры → `INVALID_URI`); alias разрешается в explicit URI (`pixora://documents/doc_…`), `_meta.resolved_from` у alias; артефакты — blob для не-JSON и text для JSON (`ttlMs: 300000`), остальные документные ресурсы `ttlMs: 5000`.
- Ошибки `resources/read`: `-32602` с `data.code ∈ {RESOURCE_NOT_FOUND, FRAME_NOT_FOUND, LIMIT_EXCEEDED, INVALID_URI, INVALID_ARGUMENT}`; `NO_ACTIVE_DOCUMENT` → `RESOURCE_NOT_FOUND` + `reason: "no_active_document"`.

### P4-07. `subscriptions/listen` и уведомления

- `subscriptions/listen` требует `params.notifications` (объект), поддержаны `resourcesListChanged` (bool) и `resourceSubscriptions` (массив `pixora://…`, ≤ `policy.mcp.max_subscription_uris`); неподдержанные типы (`toolsListChanged`, `promptsListChanged`, `taskIds`, …) опускаются.
- Лимит одновременных подписок `policy.mcp.max_subscriptions` → `-32000` `data.code = "LIMIT_EXCEEDED"`, `data.limit`; некорректные фильтры → `-32602`.
- Первым сообщением — `notifications/subscriptions/acknowledged` с фактически принятым подмножеством и `params._meta["io.modelcontextprotocol/subscriptionId"] = <JSON-RPC id запроса listen>`; API `subscribe` с фильтром `{include_tasks:false, include_workspace:true}`.
- После каждого запроса адаптер опрашивает `poll_events(limit: 50)` по каждой подписке и шлёт `notifications/resources/list_changed` / `notifications/resources/updated {uri}` только по подписанным URI и только запрошенные типы; маппинг событий: `DocumentCreated/DocumentClosed/ArtifactCreated` → list_changed; `DocumentCommitted/UndoRedoApplied/TransactionCommitted/DocumentClosed/DocumentCreated` → alias `pixora://document/current…`, explicit `pixora://documents/{id}…`, `pixora://workspace/documents`; `ArtifactCreated` → `pixora://artifacts/{id}`, `pixora://workspace/documents`; `resync_required` → list_changed (если подписан) + updated по всем URI подписки.
- `notifications/cancelled {requestId}` закрывает подписку и вызывает API `unsubscribe`; неизвестный `requestId` игнорируется.

### P4-08. Промпты

- `prompts/list` (6 промптов, `ttlMs: 600000`, `cacheScope:"public"`): `create_pixel_art_character`, `create_game_asset`, `animate_character`, `inspect_sprite`, `optimize_sprite_palette`, `prepare_game_spritesheet`; каждый с `title`, `description`, `arguments[{name, description, required}]`.
- `prompts/get`: проверка имени, типа/обязательности/enum/int-range аргументов, подстановка дефолтов; ошибки → `-32602` с `data.{prompt?, field, reason}`; результат — `resultType:"complete"`, `description`, `messages:[{role:"user", content:{type:"text", text:<markdown-шаблон>}}]`; шаблоны на английском, инструкция отвечать на языке пользователя; никаких прав/операций не дают.

### P4-09. Тесты, parity, реальный stdio-процесс, B16, archtests

- `tests/common/mod.rs`: `McpTest`, `artist_server`, `viewer_server`, `limited_page_server`, `build_server`, JSON-хелперы, `tool_call_*`, `resolve/s/n/b/f`, `create_document`.
- `p4_protocol.rs` (3): discover/версии/профили/пагинация/скоупы; strict schema + protocol vs tool errors; headless vertical slice (indexed-документ, tx, рисование, staged-preview PNG, commit, undo/redo, duplicate_frame).
- `p4_security.rs` (4): MRTR elicitation accept/decline/cancel/confirm=false/erase_area/non-destructive extras; ExplicitArg/Deny/Disabled; tamper/args/tool/principal/missing/истечение/свежий токен/другой секрет; UI-lease (`WRITE_LEASE_HELD`, `TRANSACTION_NOT_OWNER`, `revoke_write_lease`), `REVISION_CONFLICT`, idempotent replay/`IDEMPOTENCY_CONFLICT`, rollback и `apply_operations` atomic/non-atomic.
- `p4_tasks.rs` (3): CreateTaskResult + `tasks/get` + `get_task_status` + `tasks/cancel|update` + `cancel_task`; failed background task и отсутствие Tasks capability; `notifications/progress` (sync/error/background).
- `p4_resources.rs` (3): список/пагинация/шаблоны/чтение всех ресурсов, alias, preview query, артефакт, ошибки, fresh server; subscriptions ack/filters/updates/cancel/limits; prompts list/get и валидация.
- `p4_stdio.rs` (2): реальный процесс `pixora-mcp` (discover → tools/list → create → tx → draw → staged preview → artifact resource → commit → info → layer → MRTR delete accept → undo ×3 → previews → redo → malformed JSON → EOF exit 0; stdout только JSON-RPC, stderr JSON-логи без утечек); CLI-контракт (коды выхода, сообщения, `--version/--help`, warning-level, read-only процесс).
- `p4_parity.rs` (1): одинаково засеянные API и MCP-серверы, 28 вызовов (create/layers/draw/fill/preview/staged/tx/commit/undo/redo/apply_operations/rollback/error) — сравнение конвертов и данных, preview PNG и `resource_link`.
- `p4_benchmarks.rs` (ignored, B16): прямой API vs MCP `handle_value` vs `handle_line` round-trip.
- Archtests: +`mcp_crate_depends_only_on_app_observability_and_testkit`, +`mcp_sources_stay_a_thin_adapter_without_core_or_file_io` (исключены `pixora_core`, `std::net`, `std::process::Command`, `std::fs`, desktop/cli/testkit), `pixora-mcp` в обязательных крейтах → 9 тестов.

### P4-10. Интеграция, проверки, отчёт P4, IADR-0005, README

- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc --workspace --no-deps --locked`, `.\scripts\check.ps1`.
- Документы: `P4_PLAN.md`, `P4_CORE_REPORT.md`, `adr/IADR-0005-p4-mcp-vertical-slice-decisions.md`; обновить `Documentation/Implementation/README.md` и корневой `README.md`.

---

## 3. DoD P4

1. Реальный stdio-процесс `pixora-mcp` проходит вертикальный сценарий (`server/discover` → `tools/list` → `create_document` → `begin_transaction` → рисование → staged `get_document_preview` → `commit_transaction` → `get_document_info` → `undo` → preview → redo) и завершается по EOF с кодом 0; stdout содержит только JSON-RPC, stderr — только структурированные JSON-логи.
2. `MemoryTransport`/`handle_value`/`handle_line` работают в in-memory тестах; `p4_protocol` покрывает версии протокола, профили, пагинацию, схемы и ошибки protocol vs tool.
3. MRTR для `delete_layer`/`erase_area`: elicitation accept/decline/cancel, `ExplicitArg`/`Deny`/`Disabled`, stateless HMAC-токен с привязкой principal/tool/args/TTL, истечение и свежий токен; подтверждения не обходятся `confirm=true`.
4. Tasks extension: `apply_operations(background=true)` → `CreateTaskResult`, `tasks/get` с результатом/ошибкой, `tasks/cancel`/`tasks/update`, без capability — принудительно синхронно; progress-уведомления приходят до финального ответа.
5. Resources (list/templates/read с alias/preview/artifact/ошибками), subscriptions (`acknowledged` первым, только подписанные URI/типы, лимиты, отмена → `unsubscribe`) и prompts (6 шаблонов + валидация) покрыты тестами.
6. Lease/idempotency/revision/rollback-семантика через MCP совпадает с API (`p4_security`); parity MCP ↔ прямой API (`p4_parity`) подтверждена; B16-замеры сняты и зафиксированы.
7. `pixora-mcp` — тонкий адаптер: normal-зависимости только `pixora-app` + `pixora-observability`, dev — `pixora-testkit`, без внешних зависимостей и `unsafe`; `src` не содержит `pixora_core`/`std::fs`/`std::net`/`std::process::Command`. `pixora-core` остаётся dependency-free; archtests 9/9.
8. Найденный дефект ядра (`RemoveLayer` и порядок siblings) исправлен с регрессионным тестом; все прежние тесты зелёные.
9. `fmt`/`clippy -D warnings`/`test --workspace --all-targets --locked`/`doc`/`check.ps1` зелёные; отчёт P4, IADR-0005 и README обновлены.

---

## 4. Риски и меры

| Риск | Влияние | Мера |
|---|---|---|
| Несоответствие MCP `2026-07-28`/конформанс | Клиент не сможет подключиться | Строгий разбор `_meta`/ошибок, `server/discover`, тесты protocol-level и реальный stdio-процесс |
| Расползание объёма среза | Сроки, неполное покрытие | Жёсткий список 22 инструментов, resources/prompts — подмножества, остальное — P7 |
| MRTR-подмена/повтор токена | Несанкционированные destructive-операции | HMAC-SHA256, привязка principal/tool/args, TTL, per-instance секрет, тесты подмены/истечения/чужого сервера |
| Ложные подтверждения destructive-операций | Обход `Elicitation` | `confirm=true` не обходит elicitation; без capability — `NEEDS_CONFIRMATION`; API повторно требует `confirm=true` |
| Синхронные задачи/отмена | Иллюзия асинхронности у клиента | Явно задокументировано: background — синхронный baseline; отмена — только подписки; `tasks/*` контракт готов к P7 |
| Утечки секретов/пикселей в логи | Безопасность/объём | stderr-логи без base64 PNG и `requestState`; тест проверяет отсутствие утечек |
| Дефекты API, найденные адаптером | Некорректные документы | Немедленное исправление в ядре с регрессионным тестом (найдено: `RemoveLayer` siblings) |
| Оверхед адаптера | Производительность | B16: сравнение direct API / handle_value / handle_line; оптимизации — P5/P9 |
| Ограничения headless | Перезапуск теряет состояние | Зафиксировано в отчёте/IADR; attached/персистенция — P6/P7 |

---

## 5. Ссылки

- Отчёт: [`P4_CORE_REPORT.md`](P4_CORE_REPORT.md)
- Решения: [`adr/IADR-0005-p4-mcp-vertical-slice-decisions.md`](adr/IADR-0005-p4-mcp-vertical-slice-decisions.md)
- Предыдущий этап: [`P3_CORE_REPORT.md`](P3_CORE_REPORT.md), [`IADR-0004`](adr/IADR-0004-p3-application-api-decisions.md)
