# IADR-0005. Решения этапа P4: MCP Vertical Slice 0 — тонкий адаптер, `2026-07-28`, MRTR, Tasks, resources и подписки

- **Статус:** Accepted (19.12.2026)
- **Область:** `pixora-mcp`, `pixora-app` (реэкспорты), `pixora-core::history` (`RemoveLayer`), `pixora-archtests`, тесты/бенчмарки P4
- **Связанные документы:** [`P4_PLAN.md`](../P4_PLAN.md), [`P4_CORE_REPORT.md`](../P4_CORE_REPORT.md), `Documentation/Architecture/13_MCP_ARCHITECTURE.md`, `14_MCP_TOOLS_SPECIFICATION.md`, `15_MCP_RESOURCES_PROMPTS.md`, `16_MCP_SECURITY.md`, `21_DEVELOPMENT_ROADMAP.md` (§P4), ADR-0010, ADR-0011, ADR-0005, ADR-0009, ADR-0015
- **Связанные IADR:** IADR-0001 (стек/нулевые зависимости), IADR-0004 (P3: Application API, preview, транзакции/lease, события)

---

## 1. Контекст

P4 — ранняя проверка MCP-архитектуры (`2026-07-28`, stateless, тонкий адаптер, Application API, preview, транзакции, ошибки) на минимальном вертикальном срезе до полной реализации инструментов, форматов и UI. Архитектурные документы задавали направление и полный целевой объём (59 инструментов, полный набор ресурсов/промптов, HTTP/SSE, attached-режим, legacy-слой), но оставляли степени свободы для вертикального среза:

- как обеспечить правило `Adapters → Application → Core` без внешних зависимостей и без геометрии/рендера/истории/файловой логики в адаптере;
- какой минимальный, но связный каталог инструментов и JSON-схем взять, как валидировать аргументы без внешних крейтов;
- как трактовать `_meta`/`protocolVersion`, ошибки protocol vs tool, пагинацию каталога, кэш-подсказки;
- как представить preview (PNG + `structuredContent` + `resource_link`) без дублирования base64;
- как сделать MRTR-подтверждения stateless и безопасными для destructive-инструментов (`delete_layer`, `erase_area`), не добавляя состояния/БД;
- как проверить Tasks extension при синхронном baseline фоновых задач в API;
- как ограничить и смоделировать resources, prompts, `subscriptions/listen` и уведомления в срезе;
- какие ограничения допустимы в P4 и что переносится в P5–P9.

Ниже зафиксированы принятые решения, найденный и исправленный дефект ядра, а также ограничения, чтобы P5–P9 имели стабильный контракт.

---

## 2. Принятые решения

### 2.1. Крейт `pixora-mcp` и границы слоёв

- Создан workspace-крейт **`pixora-mcp`** (слой Adapter, lib + bin `pixora-mcp`). Нормальные зависимости — **только** `pixora-app` и `pixora-observability`; dev-зависимость — только `pixora-testkit`; внешних зависимостей и `unsafe` нет (`#![forbid(unsafe_code)]`, workspace lint).
- `pixora-app` реэкспортирует `Policy`, `ConfirmationPolicy`, `JsonValue`, `DocumentId`/`LayerId`/…/`TransactionId`, `CoreError`/`CoreResult`, `ErrorCode`, `ToJson`, чтобы адаптер не зависел от `pixora-core` напрямую. `pixora-core` остаётся dependency-free.
- Адаптер содержит только протокол/схемы/подтверждения/маппинг; каждый инструмент — тонкая функция, вызывающая ровно одну операцию `PixoraApp::execute` (или `apply_operations`). Никакой геометрии, рендера, истории, работы с ФС, сетью или процессами.
- Archtests дополнены: `pixora-mcp` в обязательных крейтах; `mcp_crate_depends_only_on_app_observability_and_testkit` (normal = `{pixora-app, pixora-observability}`, dev = `{pixora-testkit}`, только `pixora-*`, запрет `pixora-core`); `mcp_sources_stay_a_thin_adapter_without_core_or_file_io` (запрет `pixora_core`, `pixora_desktop`, `pixora_cli`, `pixora_testkit`, `std::net`, `std::process::Command`, `std::fs` в `crates/pixora-mcp/src`). Итого `pixora-archtests`: 9 тестов.

### 2.2. CLI, профили и principal

- `pixora-mcp` поддерживает: `--transport stdio` (значение по умолчанию; любое другое → exit 2), `--headless` (встроенный in-memory AppHost; режим по умолчанию), `--profile viewer|artist|exporter`, `--read-only`, `--workspace <dir>` (сохраняется как метка `workspace_root`, файловых операций в P4 нет), `--log-level debug|info|warn|error`, `--version`, `--help`; поддерживается синтаксис `--flag=value`.
- `--attach`, `--instance`, `--legacy-compat`, не-stdio транспорт, неизвестные аргументы/профили/уровни лога и отсутствующие значения → сообщение в stderr и код выхода 2; EOF на stdin → код 0. `--version`/`--help` → код 0.
- Профили только сужают scopes (`Policy.mcp.*` и scopes API):
  - `viewer` → `{documents:read}`;
  - `artist` (по умолчанию) → `{documents:read, documents:create, documents:write, export}`;
  - `exporter` → `{documents:read, export}`;
  - `--read-only` сужает любой профиль до `{documents:read}`.
  - Scope `lease:revoke` не выдаётся ни одному MCP-профилю (takeover остаётся действием пользователя/UI).
- Principal: `id = "mcp_<profile>"`, `kind = mcp`, `display_name = "pixora-mcp (profile: <profile>)"` (+ `" (read-only)"`). Это даёт стабильные ключи идемпотентности, задач, артефактов, контекстов и подтверждений.
- `--workspace` — только метка до P6; `std::fs` в адаптере запрещён.

### 2.3. Протокол `2026-07-28`, `_meta` и ошибки

- Транспорт — newline-delimited JSON-RPC 2.0 (одно сообщение — одна строка). Батч-массивы не поддержаны; `params: null`/отсутствие трактуются как `{}`; `params`-не-объект → `-32602`; невалидный JSON/UTF-8/слишком длинная строка (лимит 1 MiB в `StdioTransport`) → `-32700`; не-объект/неверный `jsonrpc`/отсутствие `method` → `-32600`; неизвестный метод и `initialize` → `-32601`.
- `_meta` (`params._meta`): `io.modelcontextprotocol/protocolVersion` обязателен для всех запросов, кроме `server/discover` (bootstrap: отсутствие `_meta`/версии допустимо, при наличии — проверяется). Поддерживается только `2026-07-28`; отсутствие/несовпадение → `-32602` с `data.supportedVersions` и `data.reason` (`protocol_version_required` / `unsupported_protocol_version`). `clientInfo` (`name`/`version` → `OriginMeta.agent = "name/version"`) и `clientCapabilities` (`elicitation` — объект; `extensions["io.modelcontextprotocol/tasks"]` — наличие ключа) необязательны; некорректный тип → `-32602`. `progressToken` принимается только строкой/числом.
- `server/discover` возвращает `protocolVersions`, `capabilities` (`tools.listChanged: true`, `resources.{subscribe:true, listChanged:true}`, `prompts.listChanged:false`, `extensions: {"io.modelcontextprotocol/tasks": {}}`), `serverInfo {name:"pixora-mcp", version: env!("CARGO_PKG_VERSION")}`, `instructions`. `ping` → `{}`.
- Ошибки протокола (JSON-RPC error): `-32700` parse, `-32600` invalid request, `-32601` unknown method/`initialize`, `-32602` invalid params (версия, курсор, имя инструмента, имя/аргументы промпта, отсутствие обязательных параметров `resources/read`/`tasks/*`, невалидные фильтры подписки, неизвестная задача/подписка), `-32603` internal, `-32000` лимит подписок (`data.code = "LIMIT_EXCEEDED"`, `data.limit`).
- Ошибки выполнения инструментов (JSON-RPC `result` с `isError: true`): доменные ошибки API (конверт `ErrorEnvelope` как есть + `meta.tool`), ошибки валидации схемы/scope/подтверждений (локальный `ErrorEnvelope` с `meta.request_id = "req_mcp_NNNNNN"`, `meta.tool = <tool>`). `data.reason`/`details.field` помогают клиенту без раскрытия чужих данных.

### 2.4. Каталог 22 инструментов, схемы и `tools/list`

- Каталог среза фиксирован в `catalog.rs` (22 инструмента, порядок детерминирован): `create_document`, `get_document_info`, `get_document_structure`, `get_canvas_info`, `create_layer`, `delete_layer`, `draw_pixel`, `draw_line`, `draw_rectangle`, `fill_area`, `erase_area`, `create_frame`, `duplicate_frame`, `undo`, `redo`, `begin_transaction`, `commit_transaction`, `rollback_transaction`, `get_document_preview`, `apply_operations`, `get_task_status`, `cancel_task`. Имя инструмента = имя операции API; это упрощает parity и трассировку.
- Метаданные `ToolDef`: `title`, `description`, строгая `inputSchema` (`$schema` 2020-12, `type: object`, `additionalProperties: false`, `properties`, `required`, `$defs`), общий `outputSchema` конверта (`ok`, `data?`, `error?`, `meta?`), `annotations` (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint:false`), `required_scope`, `task_capable`. Destructive: только `delete_layer` и `erase_area` (оба с `confirm` в схеме). `task_capable`: только `apply_operations`.
- Аргументы включают `_controls` API там, где это нужно: `transaction_id`, `expected_revision`, `idempotency_key`, `context_id`; для `get_document_info`/`get_canvas_info`/`get_document_preview` — `document_id` с `default: "active"`; для `get_document_structure` — обязателен. Значения `pattern` в схемах приведены для клиентов/агентов, но адаптер их не проверяет (форматы ID/цветов валидирует API).
- JSON Schema subset-валидатор: `$ref` на `#/$defs/...`, `type`, `properties`, `required`, `additionalProperties` (bool или схема), `minProperties`, `items`, `minItems`, `maxItems`, `enum`, `const`, `oneOf` (ровно одна ветка), `minimum`, `maximum`, `minLength`, `maxLength`. Дескриптивные ключи (`description`, `default`, `title`, `pattern`, `$schema`) игнорируются; `format`, `anyOf/allOf/not/if-then-else`, `patternProperties`, внешние `$ref` не поддержаны; `outputSchema` не валидируется. Ошибка → `INVALID_ARGUMENT` с `details.{field: <путь>, reason}`.
- `tools/list`: фильтрация по `principal.has_scope(required_scope)`, страница `clamp(policy.mcp.default_tools_page_size, 1, policy.mcp.max_tools_page_size)`, курсор `base64url("tools:<CATALOG_VERSION>:<sha256(sorted scopes)>:<offset>")` (проверяются версия каталога, hash scopes и границы offset; чужой/устаревший курсор → `-32602`), `resultType: "complete"`, `ttlMs: 300000`, `cacheScope: "private"`, `nextCursor?`. Набор инструментов зависит только от scopes, не от соединения/истории вызовов.
- Итог для профилей: `viewer`/`--read-only` — 5 read-only инструментов; `artist` — все 22; `exporter` — 5 read-only (write/create отсутствуют, т. к. в срезе нет инструментов с required_scope `export`).

### 2.5. `tools/call`, конверты и preview

- Порядок обработки: `params.name`/`params.arguments` (объект) → неизвестный инструмент (`-32602`, `data.reason: "unknown_tool"`, `data.tool`) → scope (read-only principal на write/create → tool error `READ_ONLY_PRINCIPAL`; иначе `PERMISSION_DENIED`) → JSON Schema → запрет `inputResponses`/`requestState` у не-destructive (`INVALID_ARGUMENT`, `details.field` = фактическое поле) → MRTR для destructive → принудительный сброс `background` без Tasks capability → `PixoraApp::execute`.
- `CallOptions`: `Principal` из профиля; `OriginMeta { agent: clientInfo, task_id: None, correlation_id: "mcp:<id_key>" }`; `idempotency_key` и `expected_revision` из аргументов (отрицательный `expected_revision` не передаётся). Ошибки API возвращаются как есть в `structuredContent` + `meta.tool`; локальные ошибки не попадают в аудит API (только лог адаптера).
- Успех/ошибка API → `CallToolResult`: `resultType: "complete"`, `content: [{type:"text", text:<JSON structuredContent>}]`, `structuredContent`: конверт API (`{ok, data|error, meta}`) + `meta.tool`; `isError = !ok`.
- `get_document_preview`: `content = [image/png {data: base64}, text {text: JSON structured без байтов}, resource_link {uri, name:"preview.png", mimeType:"image/png"}]`; `structuredContent` = конверт API + `meta.tool`, из `data.preview` удаляется `bytes_base64` (остаются `artifact_id`, `resource_uri`, `png_bytes`, `width/height/media_type`). PNG совпадает с `content[0].data` и с артефактом; `resource_link.uri == data.resource_uri == pixora://artifacts/art_…`. Это устраняет дублирование большого base64 в `structuredContent`/тексте и сохраняет изображение для MCP-хоста.
- Логи адаптера: `Logger(StderrLogSink)` пишет JSON-записи в stderr (`server_started`, `tools/call`, `subscription_cancelled`, `method_not_found`, `notification`); в `tools/call` — `tool`, `ok`, `error_code?`, `document_id?`, `client?`. Секреты/`requestState`/PNG-base64 не логируются.

### 2.6. MRTR: политики, stateless `requestState`, привязки

- Политика берётся из `Policy.mcp.confirmation_policy` (API и адаптер используют один экземпляр `Policy`):
  - `Disabled` — destructive-инструменты выполняются без подтверждения (адаптер не шлёт elicitation, API не требует `confirm`);
  - `Deny` — всегда `PERMISSION_DENIED` (`reason: "confirmation_policy_deny"`), API не вызывается;
  - `ExplicitArg` — требуется `confirm: true` в аргументах инструмента, иначе `NEEDS_CONFIRMATION` (`reason: "confirmation_required"`, `operation: <tool>`); elicitation не используется;
  - `Elicitation` (по умолчанию) — MRTR-поток; `confirm: true` в аргументах **не обходит** его.
- При `Elicitation` без `clientCapabilities.elicitation` → `NEEDS_CONFIRMATION` (`reason: "elicitation_unsupported"`). С capability:
  - первый вызов (без `requestState`/`inputResponses`) → `resultType: "input_required"`, `inputRequests.confirm = {method: "elicitation/create", params: {mode: "form", message, requestedSchema}}`; `requestedSchema = {type: "object", properties: {confirm: {type: "boolean", ...}}, required: ["confirm"], additionalProperties: false}`; `requestState` — подписанный токен. Сообщения: `delete_layer` — `"Delete layer <layer_id> (including child layers and cels)? This can be undone with Undo."`; `erase_area` — `"Erase pixels in the requested rectangle? This can be undone with Undo."`.
  - повтор с `requestState` + `inputResponses`: `inputResponses.confirm.action`:
    - `accept` + `content.confirm == true` → вызов API с добавленным `confirm=true` (только если токен валиден); результат — обычный `CallToolResult`;
    - `decline` → `CONFIRMATION_DECLINED` (`reason: "decline"`); `cancel` → `CONFIRMATION_DECLINED` (`reason: "cancel"`); `accept` с `confirm=false` → `CONFIRMATION_DECLINED` (`reason: "confirm_false"`); API не вызывается;
    - неизвестное действие/нет `content` → `CONFIRMATION_STATE_INVALID`.
  - неверный/просроченный/чужой токен: `CONFIRMATION_STATE_INVALID` с `reason` (`malformed_state`, `invalid_signature`, `unsupported_state_version`, `principal_mismatch`, `tool_mismatch`, `args_mismatch`, `missing_request_state`, `missing_input_responses`); истёкший валидный токен → **свежий** `input_required` с новым `requestState` (новые `n`/`iat`/`exp`), без выполнения операции.
- Формат `requestState`: `base64url(payload).base64url(HMAC-SHA256(secret, payload))` (unpadded base64url; стандартный алфавит/`=` отвергаются). Payload (канонический JSON): `{v:1, p:<principal_id>, t:<tool>, h:<sha256_hex(canonical args)>, n:<nonce>, iat:<ms>, exp:<ms>}`. `canonical args` — объект аргументов инструмента без ключей `confirm`, `inputResponses`, `requestState` (эти поля приходят на уровне `params`, а не `arguments`). Проверка: подпись constant-time, версия, principal, tool, digest, затем `now >= exp`.
- TTL — `ServerConfig.confirmation_state_ttl_ms` (по умолчанию 120 000 мс); секрет — `[u8; 32]` per-instance (`McpServer::new`/`with_logger` генерируют из времени/pid/`RandomState` + SHA-256 без внешних крейтов; `with_secret`/`with_secret_and_logger` — для встраивания/тестов). Токен привязан к секрету инстанса: другой инстанс с другим секретом отвергает его (`invalid_signature`), с тем же секретом — принимает (stateless).
- Токен **не одноразовый**: журнал использованных nonce не ведётся (stateless-требование); в пределах TTL валидный accept можно повторить (повторное destructive-действие может вернуть доменную ошибку, например `LAYER_NOT_FOUND`). Одноразовость/аудит подтверждений — при необходимости в P7/P9.
- `erase_area` в API не требует `confirm`, но адаптер считает его destructive и применяет MRTR (добавляемый `confirm=true` API игнорирует). `delete_layer` API дополнительно проверяет `confirm=true` при политике ≠ `Disabled`.

### 2.7. Tasks extension (`io.modelcontextprotocol/tasks`)

- Capability Tasks определяется наличием `clientCapabilities.extensions["io.modelcontextprotocol/tasks"]` (объект). `apply_operations` — единственный `task_capable` инструмент.
- `apply_operations(background=true)`:
  - с capability: адаптер вызывает API `apply_operations` с `background=true` (API выполняет план синхронно in-process и создаёт `TaskRecord`), затем `get_task_status(include_result:false)` и возвращает `CreateTaskResult`: `{resultType:"task", taskId, status, statusMessage, createdAt, lastUpdatedAt, ttlMs, pollIntervalMs}` (ISO-8601 UTC с миллисекундами). Маппинг статусов: `queued|running → working`, `input_required → input_required`, `completed|failed|cancelled` — как есть; `ttlMs = Policy.tasks.ttl_ms`, `pollIntervalMs = max(1, Policy.tasks.default_poll_interval_ms)`. При ошибке выполнения плана API всё равно возвращает `Ok` с `status: "failed"` — `CreateTaskResult` приходит со `status: "failed"`. Ошибка самого API до создания задачи (например, `DOCUMENT_NOT_FOUND` или `INVALID_ARGUMENT`) → `CallToolResult` с `isError: true`.
  - без capability: адаптер принудительно выставляет `background=false` и возвращает обычный синхронный `CallToolResult` с результатом плана (`data.atomic/completed/results`), без `task_id`.
- `tasks/get {taskId}` → API `get_task_status(task_id, include_result:true)`; ответ `{taskId, status, statusMessage?, createdAt, lastUpdatedAt, ttlMs, pollIntervalMs, result?|error?}`:
  - `status == "completed"` и есть `result`: `result` — вложенный `CallToolResult` (`resultType: "complete"`, `isError: false`, `content:[text JSON]`, `structuredContent` = `{ok:true, data:<результат плана>, meta:{api_version, request_id, tool:"apply_operations", warnings:[]}}`), `request_id` — новый локальный `req_mcp_…`;
  - `status == "failed"` и есть `error`: `error = {code:-32603, message, data:{code, message, retryable, details}}`;
  - иначе — `statusMessage` (`working` → `"Task is running"`, `cancelled` → `"Task was cancelled"`, `input_required` → `"Task in progress"`).
  - ошибка API (`TASK_NOT_FOUND`, `PERMISSION_DENIED`, …) → JSON-RPC error (`TASK_NOT_FOUND`/`INVALID_ARGUMENT`/`PERMISSION_DENIED`/`TASK_NOT_CANCELLABLE` → `-32602`, прочие → `-32603`) с `data.{code, details, retryable}`.
- `tasks/cancel {taskId, reason?}` → API `cancel_task`; успех или `TASK_NOT_CANCELLABLE` → `result` `{resultType: "complete"}` (по спеке отмена кооперативная; для завершённой/несокращаемой задачи ack допустим); прочие ошибки → JSON-RPC error. Для синхронного baseline API `cancellable=false` у фоновых задач, поэтому `tasks/cancel` фактически всегда ack для существующей задачи.
- `tasks/update {taskId, inputResponses?}` — валидация `taskId` (обязателен) и `inputResponses` (если есть — объект), иначе `-32602`; ответ `{resultType: "complete"}` (заглушка: возобновления `input_required` задач в P4 нет).
- Инструменты `get_task_status` и `cancel_task` остаются в каталоге (для клиентов без Tasks и единообразия): `get_task_status` возвращает `TaskRecord` API (`task_id, kind, status, created_at, ..., result/error`), `cancel_task` на терминальной задаче — tool error `TASK_NOT_CANCELLABLE` с `details.{task_id, status}`.

### 2.8. Progress и отмена

- `notifications/progress` отправляется только при наличии `_meta.progressToken` и всегда **перед** финальным ответом (JSON-RPC response), в одном сообщении: `{progressToken, progress, total, message}`.
  - `apply_operations` (sync): `total = число операций` (≥1), `progress = data.completed` при успехе, `0` при ошибке; `message = "completed" | "failed"`.
  - прочие инструменты: `1/1` при успехе, `0/1` при ошибке (`isError: true`); `message = "completed" | "failed"`.
  - background-принятие (`CreateTaskResult`): `1/1`, `message = "task accepted"`. При ошибке вызова в task-ветке прогресс не отправляется.
- Промежуточного/инкрементального прогресса нет — одно уведомление на вызов (синхронный baseline).
- `notifications/cancelled {requestId, reason?}` от клиента: если `requestId` соответствует активной подписке `subscriptions/listen` — подписка удаляется, вызывается API `unsubscribe(subscription_id)`, пишется лог `subscription_cancelled`. Неизвестный `requestId` игнорируется. In-flight синхронные `tools/call` не прерываются (нет `CancelToken`-интеграции); серверные `notifications/cancelled` не отправляются.

### 2.9. `subscriptions/listen` и уведомления ресурсов

- Запрос требует `params.notifications` (объект). Поддержаны только `resourcesListChanged?: bool` и `resourceSubscriptions?: string[]`; остальные типы (`toolsListChanged`, `promptsListChanged`, `taskIds`, …) не отклоняют запрос, но опускаются в ack. Строки `resourceSubscriptions`: непустые, ≤ 2048 символов, `pixora://…`, без дублей после дедупликации; лимит — `Policy.mcp.max_subscription_uris` (проверяется до дедупликации) → `-32602` `data.code="LIMIT_EXCEEDED"`, `data.limit`.
- Лимит одновременных подписок — `Policy.mcp.max_subscriptions`; превышение → JSON-RPC `-32000` (`SERVER_ERROR`) с `data.code="LIMIT_EXCEEDED"`, `data.limit`. Некорректные типы фильтров → `-32602`.
- При открытии: API `subscribe` с `filter: {include_tasks:false, include_workspace:true}` (нужны workspace-события); подписка регистрируется в адаптере; первым (и пока единственным) сообщением отправляется **notification** `notifications/subscriptions/acknowledged` с `params.notifications` = принятое подмножество (`resourcesListChanged: true` если запрошен; `resourceSubscriptions` если непуст) и `params._meta["io.modelcontextprotocol/subscriptionId"] = <JSON-RPC id запроса listen>` (исходный id, число или строка). Финального JSON-RPC response на `subscriptions/listen` нет, пока подписка активна.
- После каждого входящего запроса (не notification) адаптер для каждой активной подписки вызывает `poll_events(subscription_id, limit: 50)` и добавляет уведомления в конец ответного потока: сначала `notifications/resources/list_changed` (если в батче есть `DocumentCreated`/`DocumentClosed`/`ArtifactCreated` или `resync_required` и клиент подписан на `resourcesListChanged`), затем `notifications/resources/updated {uri}` по отсортированному множеству затронутых подписанных URI. Все уведомления несут `_meta["io.modelcontextprotocol/subscriptionId"]`.
- Маппинг событий (события API: `type`, `document_id`, `data.artifact_id`):
  - `DocumentCreated`, `DocumentClosed`: list_changed + alias `pixora://document/current…` (doc-события) + explicit `pixora://documents/<event doc>…` + `pixora://workspace/documents`.
  - `DocumentCommitted`, `UndoRedoApplied`, `TransactionCommitted`: alias + explicit (по doc) + workspace (без list_changed).
  - `ArtifactCreated`: list_changed + workspace + `pixora://artifacts/<artifact_id>` при совпадении; doc-ресурсы не обновляются.
  - `resync_required` (курсор отстал от журнала): list_changed (если подписан) + updated по всем URI подписки.
  - Staged-события (`TransactionStaged` и т. п.) не маппятся на обновление ресурсов; `TransactionStaged` не входит в список doc-событий.
- Входящее `notifications/cancelled` с `requestId == id запроса listen` закрывает подписку (удаление + `unsubscribe`); после этого уведомления по ней не отправляются, слот лимита освобождается.
- Опрос привязан к входящим запросам (нет фонового pusher’а и коалесинга `notification_coalesce_ms`); при простое клиента уведомления ждут следующего запроса. `notifications/tasks` не реализованы.

### 2.10. Resources: состав, alias’ы, чтение и ошибки

- `resources/list` (пагинация `ServerConfig.resource_page_size`, по умолчанию 50, максимум 200; курсор `base64url("res:<offset>")`; `resultType:"complete"`, `ttlMs: 10000`, `cacheScope:"private"`): `pixora://workspace/documents`; для каждого документа из `get_workspace_state` — 7 явных ресурсов (`pixora://documents/<doc>`, `/layers`, `/timeline`, `/palette`, `/metadata`, `/preview`, `/history`); при наличии active-документа — 6 alias’ов `pixora://document/current…` (summary, layers, timeline, palette, metadata, preview; `/history` у alias не поддержан — `INVALID_URI`); артефакты из `list_artifacts` (`pixora://artifacts/art_…`, `size` = число байт). Поля: `uri`, `name`, `title`, `description`, `mimeType`, `size?`, `annotations {audience:["assistant"], priority}`.
- `resources/templates/list`: 8 шаблонов RFC 6570-стиля (`pixora://documents/{document_id}`, `/layers`, `/timeline`, `/palette`, `/metadata`, `/preview{?frame_index,scale,max_width,max_height}`, `/history`, `pixora://artifacts/{artifact_id}`), `resultType:"complete"`, `ttlMs: 300000`, `cacheScope:"private"`.
- `resources/read {uri}` → `{resultType:"complete", contents:[item], ttlMs, cacheScope:"private"}`; `item = {uri: <resolved>, mimeType, text|blob, _meta?}`:
  - JSON-ресурсы (`application/json`): `text` — канонический JSON; `_meta.{document_id, revision}`, у alias дополнительно `resolved_from`; ответы содержат `resource`, `resolved_uri`, а для summary — поля `get_document_info` + `resolved_uri`; layers — `layers/total/truncated/hint`; timeline — `frame_count/total_duration_ms/fps_estimate/frames/tags/truncated/hint`; palette — активная палитра первого кадра (`get_palettes` + `get_palette(entry_limit=256)`), `palettes`, `note`; metadata — `title`, ISO-8601 `created_at`/`modified_at`, `app_version`, `settings`, `revision`; history — `state`, `entries` (до `min(20, Policy.limits.max_resource_history_entries)`), `next_cursor?`, `hint`; workspace — `get_workspace_state` + `resource: "workspace_documents"`, `resolved_uri`, `truncated` (документов ≥ 200).
  - Preview (`image/png`): всегда `get_document_preview` с `target:"frame"`, `frame_index:0` (или из query), фон `transparent`; query-параметры только `frame_index|scale|max_width|max_height` (положительные/ноль целые; повтор/мусор → `INVALID_URI`); `blob` — base64 PNG; `_meta.{document_id, revision, frame_index, width, height, effective_scale, background:"transparent"}`; resolved URI сохраняет query; alias с query разрешается в explicit URI с тем же query. `ttlMs: 5000`.
  - Артефакт: `get_artifact(include_bytes:true)`; для `application/json` тело декодируется в `text`, иначе (и при ошибке декодирования) — `blob`; `_meta.{artifact_id, media_type, bytes}`; `ttlMs: 300000`. URI артефакта не переписывается.
- Ошибки `resources/read` — JSON-RPC `-32602` с `data.{uri, code, message?}`:
  - `NO_ACTIVE_DOCUMENT` → `code: "RESOURCE_NOT_FOUND"`, `reason: "no_active_document"`;
  - `FRAME_NOT_FOUND` → `code: "FRAME_NOT_FOUND"`;
  - `LIMIT_EXCEEDED` (например, `max_resource_bytes`) → `code: "LIMIT_EXCEEDED"` + `hint` (+ `details`);
  - `DOCUMENT_NOT_FOUND`, `ARTIFACT_NOT_FOUND`, `LAYER_NOT_FOUND`, `PALETTE_NOT_FOUND`, `TAG_NOT_FOUND`, `NOT_FOUND`, `PERMISSION_DENIED`, `TRANSACTION_*` → `code: "RESOURCE_NOT_FOUND"` (+ `domain_code`), неотличимо от несуществующего;
  - `INVALID_ARGUMENT`/`INVALID_COORDINATES`/`OUT_OF_BOUNDS` → `code: "INVALID_ARGUMENT"`; `INVALID_URI` (включая ошибки query) → `code: "INVALID_URI"`; прочие → `-32603` `INTERNAL_ERROR` с `domain_code`/`retryable`.
  - Невалидная схема/authority/путь (до API) → `-32602` `code: "INVALID_URI"`.
- Свежий сервер без документов: `resources/list` отдаёт только workspace-документ; чтение alias’ов → `RESOURCE_NOT_FOUND` + `reason` (после появления active alias’ы включаются).

### 2.11. Prompts: 6 шаблонов и валидация

- `prompts/list`: 6 промптов (`create_pixel_art_character`, `create_game_asset`, `animate_character`, `inspect_sprite`, `optimize_sprite_palette`, `prepare_game_spritesheet`) с `title`, `description`, `arguments[{name, description, required}]`; `resultType:"complete"`, `ttlMs: 600000`, `cacheScope:"public"`.
- `prompts/get {name, arguments?}`: имя обязательно и должно быть из списка; `arguments` — объект (иначе `-32602` `data.field="arguments"`); известные аргументы проверяются по типу/обязательности/enum/диапазону (`canvas_width/height 8..256`, `palette_colors/max_colors/entries 2..64`, `frames 2..16`, `frame_duration_ms 10..2000`, `scale 1..16`, `padding 0..64`, `duration_ms 1..65535`, строки 1..2000/1..200/1..64/1..32); дефолты из §4.5 отчёта; неизвестные аргументы игнорируются. Ошибки → `-32602` с `data.{prompt?, field, reason}`.
- Результат: `resultType:"complete"`, `description`, `messages:[{role:"user", content:{type:"text", text:<Markdown>}}]`. Тексты — статические английские инструкции (планирование, `create_document`, `begin_transaction`/`commit_transaction`, рисование примитивами, `get_document_preview` с `transaction_id`, отчёт с `document_id`/`revision`/`undo_entry_id` и т. п., отвечать на языке пользователя); промпт не даёт прав и не отключает подтверждения. Полные канонические тексты — P7.

### 2.12. Исправление ядра: `RemoveLayer` и порядок siblings

- Инвариант `Document::validate`: для каждого родителя `order` детей — перестановка `0..n-1`. Ранее `Change::RemoveLayer` удалял поддерево, не меняя `order` оставшихся siblings; удаление среднего слоя оставляло разрыв и приводило к `INVALID_ARGUMENT` на commit (обнаружено тестом MRTR `delete_layer` для среднего из трёх слоёв).
- Решение: в `Change::RemoveLayer` добавлено поле `reordered_siblings: Vec<(LayerId, u32, u32)>` (`layer_id, old_order, new_order`). `DocumentMutator::remove_layer` группирует оставшихся siblings по родителям, для родителей, потерявших прямого ребёнка, сортирует по `(order, id)` и назначает новые `0..m-1`, записывая только изменённые. `apply_in_place` после удаления проверяет `order == old_order` и ставит `new_order`; `revert_in_place` проверяет `order == new_order`, возвращает `old_order` и затем вставляет удалённые слои/cels на исходные позиции — undo восстанавливает исходные смежные порядки. `memory_size`/`advance_versions` обновлены (новое поле игнорируется в оценке памяти и не влияет на версии).
- Регрессионный тест: `crates/pixora-core/tests/p2_history.rs::removing_middle_layer_compacts_sibling_orders_and_undo_restores_them` (3 siblings → удаление среднего → commit → undo → redo → последующий commit с rename).

### 2.13. Транспорты и тестовая инфраструктура

- `Transport { read_line, write_line }`; `serve` читает фреймы до EOF, пишет каждое сообщение отдельной строкой; `StdioTransport<R: BufRead, W: Write>` с лимитом строки (переполнение → `-32700`, остаток строки до `\n` отбрасывается; невалидный UTF-8 → `-32700`; `\r\n` поддерживается; пустые строки пропускаются). `process_stdio` использует `BufReader(stdin)`/`BufWriter(stdout)` с flush после каждой записи. stdout не используется для логов.
- `MemoryTransport`: очереди входящих `ReadOutcome` (`push_line/push_message/push_outcome/push_eof`) и исходящих строк (`take_outgoing/take_outgoing_messages/run`), `run(&mut McpServer)` вызывает `serve`.
- `McpServer`: `new(config, app)` (секрет из энтропии, `StderrLogSink` info), `with_secret`, `with_logger`, `with_secret_and_logger`, `app()/app_mut()/config()/principal()`, `handle_line(&str) -> Vec<String>` (parse ошибка → `-32700`), `handle_value(JsonValue) -> Vec<JsonValue>` (для запроса — dispatch + `poll_subscriptions`; для notification — обработка без ответа и без poll). Для тестов доступны `McpTest` (`tests/common/mod.rs`): `VirtualClock(TEST_EPOCH_MS)`, `DeterministicIdGenerator`, `ServerConfig` с `confirmation_state_ttl_ms`, `policy.mcp.default_tools_page_size`, `resource_page_size` и т. д.
- `p4_stdio` запускает реальный бинарник `env!("CARGO_BIN_EXE_pixora-mcp")` с пайпами и проверяет: новый линейный обмен, absence of non-JSON в stdout, JSON-логи в stderr, коды выхода CLI, read-only профиль. Тест не зависит от сети/внешних крейтов.

### 2.14. Тесты, parity и B16

- Тестовый набор P4: `p4_protocol` (3), `p4_security` (4), `p4_tasks` (3), `p4_resources` (3), `p4_stdio` (2), `p4_parity` (1), `p4_benchmarks` (1 ignored) + 6 unit-тестов. Parity-тест сравнивает 28 вызовов (включая preview с восстановлением `bytes_base64` из `content[0].data`) на двух одинаково засеянных серверах через `PixoraApp::execute` и `tools/call`; конверты должны совпадать после удаления `meta.tool` (и `bytes_base64` из preview). B16 — 4 ignored-замера (direct API, `handle_value`, `handle_line` draw_pixel/draw_line); результаты и оговорки — в отчёте §6.1.

---

## 3. Последствия и ограничения

1. **Срез намеренно неполный:** 22 инструмента против 59 в полном каталоге; 6 промптов; 8 шаблонов ресурсов и 7+6 ресурсов документа; только stdio и встроенный headless AppHost. Всё остальное — P5 (инструменты/анимация/кэш) и P7 (полный MCP, attached, HTTP/SSE, legacy).
2. **Stateless-подтверждения без одноразовости:** `requestState` можно повторно использовать в пределах TTL; защита — HMAC, привязка и TTL. Секрет per-instance без внешнего KMS; для нескольких инстансов за балансировщиком (P7 HTTP) понадобится общий секрет/хранилище.
3. **Задачи синхронны:** `background=true` не даёт реального параллельного выполнения; `CreateTaskResult` чаще всего сразу `completed|failed`; `tasks/update` — ack; отмена задач фактически no-op для терминальных задач. Контракт `tasks/*` готов к замене на реальный TaskManager в P5/P7.
4. **Отмена и прогресс ограничены:** отменяются только подписки; прогресс — одно уведомление перед ответом.
5. **Подписки без фонового pusher’а:** уведомления выдаются после входящих запросов; `resources/updated` для document/artifact — консервативный маппинг; `toolsListChanged`/`tasks` не поддержаны.
6. **Валидация схемы неполная:** `pattern`/`format`/`anyOf` и т. п. не проверяются; семантика — на API. `outputSchema` — документационный.
7. **Volatile headless:** перезапуск процесса теряет документы/задачи/артефакты/подписки/idempotency; attached-режим и персистенция — P6/P7.
8. **API-контракт не менялся, кроме реэкспортов и исправления `RemoveLayer`:** новые поля DTO не добавлялись; `RemoveLayer` — внутреннее изменение `pixora-core::history` (бинарная совместимость не требуется, но формат `Change` в памяти изменился).
9. **`pixora-mcp` не имеет внешних зависимостей:** SHA-256/HMAC/base64url реализованы вручную и покрыты известными тест-векторами; при появлении внешних крейтов в P5+/P7 можно заменить реализацию без изменения протокола.

---

## 4. Рассмотренные альтернативы

- **Внешние крейты (`serde`, `ring`, `hmac`, `base64`, `jsonschema`)** — отклонены: в P0–P4 workspace сознательно без внешних зависимостей; собственные JSON/крипто/схема-примитивы компактны и достаточны для среза. `sha2`/`hmac` можно ввести в P7 при пересмотре политики зависимостей.
- **Хранить `requestState` в памяти (nonce/journal)** — отклонено: требование stateless и простота; одноразовость не является обязательной для P4 (риск повторного accept в пределах TTL принят и задокументирован).
- **Возвращать `bytes_base64` и в `structuredContent`, и в `content`** — отклонено: дублирование больших данных; PNG передаётся как `image` content и через артефакт, а `structuredContent` сохраняет метаданные (`png_bytes`, `artifact_id`, `resource_uri`).
- **Включить `notifications` в `tools/list`/`resources/list` через `subscriptions/listen` с фоновым потоком** — отклонено в P4: stdio-цикл синхронный, фоновый pusher и таймеры — усложнение; опрос после запросов достаточен для проверки протокола и покрыт тестами. P7 (HTTP/SSE + TaskBridge/EventBridge) заменит это на pusher.
- **Считать `delete_layer` единственным destructive** — отклонено: `erase_area` также destructive по семантике (стирание пикселей), поэтому оба проходят MRTR.
- **Автоматически включать `background` при наличии Tasks capability** — отклонено: `background` остаётся явным аргументом инструмента; capability лишь разрешает режим.

---

## 5. Статус и связанные документы

- **Статус:** Accepted; решения реализованы и покрыты тестами P4 (см. [`P4_CORE_REPORT.md`](../P4_CORE_REPORT.md)).
- **Пересмотр:** при P5 (изменение API/инструментов) — синхронизировать срез и контрактные тесты; при P6 — `--workspace`/персистенция; при P7 — attached/HTTP/legacy, полный каталог/ресурсы/промпты, реальные задачи/отмена, аутентификация/rate limiting; изменения оформлять новым IADR со ссылкой `Supersedes`/`Amends`.
