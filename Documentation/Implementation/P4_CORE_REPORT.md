# Отчёт этапа P4 — MCP Vertical Slice 0

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P4-01…P4-10 закрыты, DoD P4 выполнен)
- **Основание:** [`P4_PLAN.md`](P4_PLAN.md), `Documentation/Architecture/13_MCP_ARCHITECTURE.md`, `14_MCP_TOOLS_SPECIFICATION.md`, `15_MCP_RESOURCES_PROMPTS.md`, `16_MCP_SECURITY.md`, `21_DEVELOPMENT_ROADMAP.md` (§P4), ADR-0010, ADR-0011, ADR-0005, ADR-0009, ADR-0015
- **Предусловие:** P3 завершён ([`P3_CORE_REPORT.md`](P3_CORE_REPORT.md), [`IADR-0004`](adr/IADR-0004-p3-application-api-decisions.md))
- **Решения и отклонения:** [`adr/IADR-0005-p4-mcp-vertical-slice-decisions.md`](adr/IADR-0005-p4-mcp-vertical-slice-decisions.md)

---

## 1. Что сделано

Реализован тонкий stateless MCP-адаптер в новом workspace-крейте `crates/pixora-mcp` (lib + bin `pixora-mcp`), работающий поверх Application API (`PixoraApp::execute`) без геометрии, рендера, истории и файловой логики:

- **`pixora-mcp` (Adapter layer):** normal-зависимости — только `pixora-app` + `pixora-observability`, dev — только `pixora-testkit`; внешних зависимостей и `unsafe` нет (`#![forbid(unsafe_code)]`, workspace lint). `pixora-app` реэкспортирует `Policy`, `ConfirmationPolicy`, `JsonValue`, ID-типы, `CoreError/CoreResult`, `ErrorCode`, `ToJson`, чтобы адаптер не зависел от `pixora-core` напрямую.
- **CLI и конфигурация (`main.rs`, `config.rs`):** `--transport stdio`, `--headless` (встроенный in-memory AppHost; режим по умолчанию), `--profile viewer|artist|exporter`, `--read-only`, `--workspace <dir>` (принимается как метка, файловых операций в P4 нет), `--log-level debug|info|warn|error`, `--version`, `--help`; поддерживается форма `--flag=value`. `--attach`, `--instance`, `--legacy-compat`, не-stdio транспорт, неизвестные аргументы/значения → сообщение в stderr и exit 2; EOF → exit 0.
- **Профили и principal:** `viewer` → `documents:read`; `artist` (default) → `documents:read/create/write` + `export`; `exporter` → `documents:read` + `export`; `--read-only` сужает выбранный профиль до `documents:read`; scope `lease:revoke` не выдаётся ни одному профилю. Principal: `id = "mcp_<profile>"`, `kind = mcp`, `display_name = "pixora-mcp (profile: <profile>[ (read-only)])"`.
- **Протокол `2026-07-28` (`jsonrpc.rs`, `server.rs`):** newline-delimited JSON-RPC 2.0; `_meta` (`io.modelcontextprotocol/protocolVersion`, `clientInfo`, `clientCapabilities`, `progressToken`); `server/discover` (разрешён без `_meta` для bootstrap; иначе версия проверяется), `ping`, `tools/list`, `tools/call`, `resources/list`, `resources/templates/list`, `resources/read`, `prompts/list`, `prompts/get`, `subscriptions/listen`, `tasks/get|cancel|update`, `notifications/progress`, `notifications/resources/list_changed|updated`, `notifications/subscriptions/acknowledged`, входящие `notifications/cancelled|initialized`. `initialize` → `-32601` (современная ревизия использует discovery); неизвестный метод → `-32601`.
- **Каталог 22 инструментов (`catalog.rs`):** `create_document`, `get_document_info`, `get_document_structure`, `get_canvas_info`, `create_layer`, `delete_layer`, `draw_pixel`, `draw_line`, `draw_rectangle`, `fill_area`, `erase_area`, `create_frame`, `duplicate_frame`, `undo`, `redo`, `begin_transaction`, `commit_transaction`, `rollback_transaction`, `get_document_preview`, `apply_operations`, `get_task_status`, `cancel_task`. Имена и аргументы совпадают с операциями API; для каждого инструмента — `title`, `description`, строгая `inputSchema` (`$schema` 2020-12, `type: object`, `additionalProperties: false`, `$defs` общих типов, явные bounds/enum/дефолты), общий `outputSchema` конверта, `annotations` (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint: false`), требуемый scope и флаг `task_capable` (только `apply_operations`). Destructive: `delete_layer`, `erase_area`.
- **JSON Schema subset-валидатор (`schema.rs`):** `$ref` (`#/$defs/...`), `type`, `properties`, `required`, `additionalProperties` (bool/схема), `minProperties`, `items`, `minItems`, `maxItems`, `enum`, `const`, `oneOf`, `minimum`, `maximum`, `minLength`, `maxLength`; `pattern`, `format`, `description`, `default`, `title` не проверяются адаптером (семантику/формат валидирует API). Ошибки аргументов → tool execution error `INVALID_ARGUMENT` с `details.{field, reason}`.
- **`tools/list`:** фильтрация по scope principal’а, детерминированный порядок, страница `clamp(policy.mcp.default_tools_page_size, 1, max_tools_page_size)`, курсор `base64url("tools:p4-slice-1:<sha256(scopes)>:<offset>")`, `resultType: "complete"`, `ttlMs: 300000`, `cacheScope: "private"`, `nextCursor` при наличии следующих страниц; невалидный/устаревший (другой scope/catalog) курсор → `-32602`.
- **`tools/call`:** проверка имени (неизвестный инструмент → `-32602`, `data.reason = "unknown_tool"`), scope (для read-only principal на write/create — tool error `READ_ONLY_PRINCIPAL`, иначе `PERMISSION_DENIED`), JSON Schema, MRTR для destructive, затем один вызов `PixoraApp::execute` с `Principal`, `OriginMeta { agent, task_id: None, correlation_id: "mcp:<id_key>" }`, `idempotency_key` и `expected_revision` из аргументов.
  - Успех/доменная ошибка API → `CallToolResult`: `resultType: "complete"`, `content: [{type:"text", text:<JSON structuredContent>}]`, `structuredContent` = конверт API + `meta.tool`, `isError = !ok`.
  - Локальные ошибки адаптера (scope/schema/подтверждения) → `CallToolResult` с `isError: true` и `ErrorEnvelope` (`ok:false`, `meta.request_id = "req_mcp_NNNNNN"`, `meta.tool`).
  - `get_document_preview` → `content = [image/png (base64 data), text JSON, resource_link {uri, name:"preview.png", mimeType:"image/png"}]`; из `structuredContent.data.preview` удаляется `bytes_base64` (остаются `artifact_id`, `resource_uri`, `png_bytes`); PNG совпадает с артефактом и `content[0].data`; `resource_uri = pixora://artifacts/art_…`.
- **MRTR (`confirm.rs`, `crypto.rs`):** собственные SHA-256, HMAC-SHA256 и base64url (без внешних крейтов). Политики: `Disabled` (без подтверждения), `Deny` (`PERMISSION_DENIED`, `reason: "confirmation_policy_deny"`), `ExplicitArg` (`confirm=true` в аргументах, иначе `NEEDS_CONFIRMATION`, `reason: "confirmation_required"`), `Elicitation` (без capability `elicitation` → `NEEDS_CONFIRMATION`, `reason: "elicitation_unsupported"`; `confirm=true` не обходит MRTR). При `Elicitation` первый вызов возвращает `resultType: "input_required"`, `inputRequests.confirm = {method:"elicitation/create", params:{mode:"form", message, requestedSchema}}` (`confirm: boolean`, `required: ["confirm"]`, `additionalProperties: false`), `requestState`. Повтор с `requestState` + `inputResponses.confirm`: `accept` с `content.confirm=true` → в аргументы API добавляется `confirm=true` и вызов выполняется; `decline`/`cancel`/`confirm=false` → `CONFIRMATION_DECLINED`; неверная подпись/привязка/формат → `CONFIRMATION_STATE_INVALID` с `reason` (`invalid_signature`, `malformed_state`, `principal_mismatch`, `tool_mismatch`, `args_mismatch`, `missing_request_state`, `missing_input_responses`, …); истёкший валидный токен → свежий `input_required` с новым `requestState`. Токен: `base64url(payload).base64url(HMAC-SHA256(secret, payload))`, payload `{v:1, p:principal_id, t:tool, h:sha256(canonical args без confirm/inputResponses/requestState), n, iat, exp}`, TTL `ServerConfig.confirmation_state_ttl_ms` (по умолчанию 120 000 мс), секрет per-instance (в тестах/embedding — `with_secret`/`with_secret_and_logger`).
- **Tasks extension (`io.modelcontextprotocol/tasks`):** capability определяется по `clientCapabilities.extensions["io.modelcontextprotocol/tasks"]`. `apply_operations(background=true)` с capability вызывает API с `background=true` и возвращает `CreateTaskResult` (`resultType: "task"`, `taskId`, `status`, `statusMessage`, ISO-8601 `createdAt`/`lastUpdatedAt`, `ttlMs`, `pollIntervalMs`); маппинг статусов `queued|running → working`, `input_required`, `completed`, `failed`, `cancelled`. Без capability `background` принудительно сбрасывается в `false`, возвращается обычный синхронный `CallToolResult`. `tasks/get {taskId}` → `get_task_status(include_result:true)`; для `completed` добавляется вложенный `result` — `CallToolResult` с данными результата плана, для `failed` — `error {code:-32603, message, data:{code, message, retryable, details}}`; неизвестная задача → `-32602` `data.code = "TASK_NOT_FOUND"`. `tasks/cancel` → `cancel_task`, при успехе или `TASK_NOT_CANCELLABLE` — ack `{resultType:"complete"}`. `tasks/update {taskId, inputResponses?}` — валидация и ack `{resultType:"complete"}` (заглушка). Инструменты `get_task_status`/`cancel_task` остаются в каталоге; `cancel_task` на терминальной задаче → tool error `TASK_NOT_CANCELLABLE`.
- **Progress/отмена:** при `_meta.progressToken` перед финальным ответом отправляется `notifications/progress {progressToken, progress, total, message}`: для `apply_operations` — `completed/total` (success) или `0/total` (`failed`), для остальных инструментов — `1/1` (`completed`) или `0/1` (`failed`); background-принятие — `1/1`, `message: "task accepted"`. Входящее `notifications/cancelled {requestId}` закрывает соответствующую подписку `subscriptions/listen` (удаление из реестра + API `unsubscribe`); синхронные in-flight вызовы не прерываются.
- **Resources (`resources.rs`):** `resources/list` — `pixora://workspace/documents`, 7 явных ресурсов на открытый документ (`summary`, `/layers`, `/timeline`, `/palette`, `/metadata`, `/preview`, `/history`), 6 alias’ов `pixora://document/current…` при наличии active-документа (`summary`, `/layers`, `/timeline`, `/palette`, `/metadata`, `/preview`), артефакты `pixora://artifacts/art_…` с `size`; `annotations {audience:["assistant"], priority}`, пагинация `resource_page_size` (курсор `base64url("res:<offset>")`), `ttlMs: 10000`, `cacheScope: "private"`. `resources/templates/list` — 8 шаблонов (`pixora://documents/{document_id}[/layers|/timeline|/palette|/metadata|/preview{?frame_index,scale,max_width,max_height}|/history]`, `pixora://artifacts/{artifact_id}`), `ttlMs: 300000`. `resources/read` — JSON-ресурсы (`mimeType: application/json`, канонический JSON в `text`, resolved `uri`, `_meta.document_id/revision`, `resolved_from` у alias, `ttlMs: 5000`), preview-PNG (`image/png`, `blob`, `_meta` с `document_id/revision/frame_index/width/height/effective_scale/background`, query только `frame_index|scale|max_width|max_height`, `ttlMs: 5000`), артефакты (`blob` для не-JSON, `text` для JSON, `_meta.artifact_id/media_type/bytes`, `ttlMs: 300000`). Ошибки — `-32602` с `data.code ∈ {RESOURCE_NOT_FOUND, FRAME_NOT_FOUND, LIMIT_EXCEEDED, INVALID_URI, INVALID_ARGUMENT}`; `NO_ACTIVE_DOCUMENT` → `RESOURCE_NOT_FOUND` + `reason: "no_active_document"`.
- **Subscriptions (`server.rs`):** `subscriptions/listen` требует `params.notifications` (объект); поддержаны `resourcesListChanged` и `resourceSubscriptions` (≤ `policy.mcp.max_subscription_uris`, только `pixora://…`); неподдержанные типы (`toolsListChanged`, `promptsListChanged`, `taskIds`, …) опускаются. Лимит `policy.mcp.max_subscriptions` → `-32000` (`data.code = "LIMIT_EXCEEDED"`). После API `subscribe` (`filter {include_tasks:false, include_workspace:true}`) первым сообщением отправляется `notifications/subscriptions/acknowledged` с `_meta["io.modelcontextprotocol/subscriptionId"] = <JSON-RPC id запроса listen>` и принятым подмножеством фильтра. После каждого запроса адаптер вызывает `poll_events(limit: 50)` и отправляет только запрошенные типы: `notifications/resources/list_changed` (`DocumentCreated`, `DocumentClosed`, `ArtifactCreated`, `resync_required`) и `notifications/resources/updated {uri}` по подписанным URI (alias `pixora://document/current…` — на doc-события; explicit `pixora://documents/{id}…` — при совпадении `document_id`; `pixora://workspace/documents` — на создание/закрытие/коммиты/undo-redo/artifacts; `pixora://artifacts/{id}` — на `ArtifactCreated` с тем же id). Входящее `notifications/cancelled {requestId}` снимает подписку и вызывает `unsubscribe`.
- **Prompts (`prompts.rs`):** `prompts/list` — 6 промптов (`create_pixel_art_character`, `create_game_asset`, `animate_character`, `inspect_sprite`, `optimize_sprite_palette`, `prepare_game_spritesheet`), `ttlMs: 600000`, `cacheScope: "public"`; `prompts/get` валидирует имя, обязательность/тип/enum/диапазоны аргументов, подставляет дефолты и возвращает `resultType: "complete"`, `description`, `messages: [{role:"user", content:{type:"text", text}}]`. Шаблоны статические (английский Markdown, инструкция отвечать на языке пользователя), не дают прав и не выполняют операции.
- **Транспорты (`transport.rs`):** `Transport` trait, `serve`, `StdioTransport` (newline-delimited, лимит строки 1 MiB, слишком длинная строка/невалидный UTF-8 → JSON-RPC `-32700` без падения, пустые строки игнорируются), `process_stdio`, `MemoryTransport` (`push_line/push_message/push_outcome/push_eof/take_outgoing/take_outgoing_messages/run`). stdout — только JSON-RPC; логи `Logger(StderrLogSink)` пишутся в stderr; `--log-level error/warn` подавляет info-логи.
- **Исправление ядра (найдено тестами P4):** `Change::RemoveLayer` не уплотнял `order` оставшихся siblings, поэтому удаление слоя из середины (например, `delete_layer` для среднего из трёх слоёв) оставляло разрыв `0, 2` и падало на валидации документа при commit. В `RemoveLayer` добавлено поле `reordered_siblings: Vec<(LayerId, u32, u32)>`, `DocumentMutator::remove_layer` вычисляет компактизацию по каждому затронутому родителю, `apply_in_place`/`revert_in_place` проверяют и восстанавливают `order` (undo возвращает исходные `0, 1, 2`), обновлены `memory_size`/`advance_versions`. Добавлен регрессионный тест `p2_history::removing_middle_layer_compacts_sibling_orders_and_undo_restores_them`.
- **Тесты:** новый `crates/pixora-mcp/tests` — `common/mod.rs` и 7 тестовых файлов (`p4_protocol` 3, `p4_security` 4, `p4_tasks` 3, `p4_resources` 3, `p4_stdio` 2, `p4_parity` 1, `p4_benchmarks` 1 ignored) + 6 unit-тестов (`crypto` 2, `util` 2, `confirm` 1, `catalog` 1). Archtests +2 (итого 9). Ядро: +1 регрессионный тест (`p2_history` 16).
- **Документация:** этот отчёт, [`P4_PLAN.md`](P4_PLAN.md), [`IADR-0005`](adr/IADR-0005-p4-mcp-vertical-slice-decisions.md), обновлены [`README.md`](README.md) и корневой [`README.md`](../../README.md).

Границы P4 соблюдены: attached-режим, HTTP/SSE-транспорт, legacy-совместимость `2025-11-25`, полный каталог 59 инструментов, полноценные resources/prompts, реальный асинхронный планировщик задач, UI, файловые форматы и оптимизации рендера **не реализовывались** (отложены на P5–P9 и перечислены в §5).

---

## 2. Закрытие задач P4-01…P4-10

| Задача | Содержание | Результат |
|---|---|---|
| **P4-01** | Крейт, зависимости, конфигурация, профили, CLI | `Cargo.toml` (+ member), `crates/pixora-mcp/Cargo.toml`, `src/{lib,config,main}.rs`; `Profile`, `ServerConfig`, `Principal mcp_<profile>`, scopes без `lease:revoke`; CLI-флаги, exit 2 на конфиг-ошибки, EOF → exit 0; тесты — `p4_stdio::stdio_cli_contract_and_read_only_process`, archtests `mcp_crate_depends_only_on_app_observability_and_testkit` |
| **P4-02** | JSON-RPC, `_meta`, discover, каталог, схемы, `tools/list` | `src/{jsonrpc,util,crypto,schema,catalog}.rs`, `server.rs`; 22 инструмента, `$defs`, subset-валидатор, discover, пагинация с курсором/`cacheScope`/`ttlMs`, версия протокола; тесты — `p4_protocol::discover_protocol_version_profiles_and_catalog_pagination`, `strict_schema_validation_and_api_error_mapping`, unit `catalog`, `util` |
| **P4-03** | `tools/call`, конверты, preview, progress, отмена | `server.rs` (`handle_tools_call`, `preview_tool_result`, `standard_tool_result`, `progress_notification`, `handle_cancelled_notification`); preview с image+text+resource_link и без дубля base64; тесты — `p4_protocol::headless_vertical_slice_through_mcp`, `p4_tasks::progress_notifications_for_sync_and_background_tools_calls`, `p4_stdio::stdio_vertical_slice_roundtrip_and_stderr_logs` |
| **P4-04** | MRTR-подтверждения, stateless `requestState` | `src/{confirm,crypto}.rs`, `server.rs::handle_confirmation`; 4 политики, elicitation `input_required`/accept/decline/cancel, HMAC-токен, истечение → свежий токен; тесты — `p4_security::{mrtr_elicitation_accept_decline_cancel_for_destructive_tools, confirmation_policies_explicit_arg_deny_and_disabled, mrtr_state_token_binding_tampering_cross_secret_and_expiry}`, unit `confirm`/`crypto` |
| **P4-05** | Tasks extension, фоновые планы | `server.rs` (`handle_tasks_get/cancel/update`, `create_task_result`, `task_error_value`, `map_task_status`, gating `background` по capability); тесты — `p4_tasks::{tasks_extension_background_plan_poll_result_and_tool_facade, background_plan_failure_and_missing_tasks_capability}` |
| **P4-06** | Resources | `src/resources.rs`; `resources/list`, `resources/templates/list`, `resources/read`, alias’ы, preview-query, артефакты, ошибки; тесты — `p4_resources::resources_list_templates_and_reads` |
| **P4-07** | `subscriptions/listen` и уведомления | `server.rs` (`handle_subscriptions_listen`, `poll_subscriptions`, `handle_cancelled_notification`); ack первым, только подписанные URI/типы, лимиты, маппинг событий, `resync_required`; тесты — `p4_resources::subscriptions_listen_acknowledged_filters_updates_and_cancellation` |
| **P4-08** | Промпты | `src/prompts.rs`; 6 шаблонов, валидация аргументов/дефолтов; тесты — `p4_resources::prompts_list_and_get_render_templates_and_validate_arguments` |
| **P4-09** | Транспорты, CLI-процесс, security/lease/idempotency, parity, B16, archtests | `src/transport.rs`, `tests/{common/mod,p4_protocol,p4_security,p4_tasks,p4_resources,p4_stdio,p4_parity,p4_benchmarks}.rs`; archtests 9/9 (+2 правила для `pixora-mcp`); исправление `Change::RemoveLayer` + регрессионный тест `p2_history`; B16 снят (§6.1) |
| **P4-10** | Интеграция, проверки, отчёт, IADR, README | `.\scripts\check.ps1` — **All checks passed**; этот отчёт, `P4_PLAN.md`, `IADR-0005`, обновлены индексы и корневой README |

---

## 3. Карта созданных/изменённых файлов P4

```
Cargo.toml                                             # + crates/pixora-mcp в workspace members
Cargo.lock                                             # без новых внешних пакетов

crates/pixora-mcp/Cargo.toml                           # Adapter: pixora-app + pixora-observability; dev: pixora-testkit
crates/pixora-mcp/src/lib.rs                           # #![forbid(unsafe_code)], реэкспорты
crates/pixora-mcp/src/main.rs                          # CLI: флаги, профили, stderr-логи, exit codes, stdio-запуск
crates/pixora-mcp/src/config.rs                        # Profile, ServerConfig, scopes(), principal(), tools_page_size()
crates/pixora-mcp/src/jsonrpc.rs                       # версии, коды, success/error/notification, error_envelope
crates/pixora-mcp/src/util.rs                          # iso8601_ms, encode/decode_cursor, копия объекта без ключей
crates/pixora-mcp/src/crypto.rs                        # SHA-256, HMAC-SHA256, hex, base64url, default_secret
crates/pixora-mcp/src/schema.rs                        # subset-валидатор JSON Schema 2020-12
crates/pixora-mcp/src/catalog.rs                       # 22 ToolDef, JSON-схемы, $defs, outputSchema, тест каталога
crates/pixora-mcp/src/confirm.rs                       # requestState issue/verify, args_digest, input_required/inputResponses
crates/pixora-mcp/src/transport.rs                     # Transport, StdioTransport, process_stdio, MemoryTransport, serve
crates/pixora-mcp/src/server.rs                        # McpServer: dispatch, tools/MRTR/Tasks/progress/subscriptions
crates/pixora-mcp/src/resources.rs                     # resources/list|templates/list|read, alias’ы, preview, артефакты
crates/pixora-mcp/src/prompts.rs                       # prompts/list|get, 6 шаблонов, валидация аргументов

crates/pixora-mcp/tests/common/mod.rs                  # McpTest, серверы, JSON/assert-хелперы
crates/pixora-mcp/tests/p4_protocol.rs                 # 3 теста: discover/профили/пагинация, схемы/ошибки, vertical slice
crates/pixora-mcp/tests/p4_security.rs                 # 4 теста: MRTR, политики, токены/истечение, lease/idempotency/rollback
crates/pixora-mcp/tests/p4_tasks.rs                    # 3 теста: Tasks extension, ошибки/без capability, progress
crates/pixora-mcp/tests/p4_resources.rs                # 3 теста: resources, subscriptions, prompts
crates/pixora-mcp/tests/p4_stdio.rs                    # 2 теста: реальный процесс по stdio, CLI/read-only
crates/pixora-mcp/tests/p4_parity.rs                   # 1 тест: 28 вызовов MCP ↔ прямой API
crates/pixora-mcp/tests/p4_benchmarks.rs               # ignored: B16 (direct API / handle_value / handle_line)

crates/pixora-app/src/lib.rs                           # реэкспорты Policy/ConfirmationPolicy/JsonValue/IDs/ошибок
crates/pixora-core/src/history/change.rs               # RemoveLayer.reordered_siblings, apply/revert, memory_size/versions
crates/pixora-core/src/history/mutator.rs              # remove_layer: компактизация order оставшихся siblings
crates/pixora-core/tests/p2_history.rs                 # регрессионный тест удаления среднего слоя + undo/redo

crates/pixora-archtests/tests/dependency_rules.rs      # pixora-mcp в обязательных; 2 новых archtest-правила (итого 9)

Documentation/Implementation/P4_PLAN.md                # этот план (статус: завершён)
Documentation/Implementation/P4_CORE_REPORT.md         # этот отчёт
Documentation/Implementation/adr/IADR-0005-p4-mcp-vertical-slice-decisions.md
Documentation/Implementation/README.md                 # статус этапов, IADR-0005
README.md                                              # статус, структура, P4, команды, следующие шаги
```

---

## 4. Реализованные контракты (кратко)

### 4.1. CLI

```
pixora-mcp --transport stdio [--headless] [--profile viewer|artist|exporter]
           [--read-only] [--workspace <dir>] [--log-level debug|info|warn|error]
pixora-mcp --version | --help
```

- Код 0: EOF на stdin, `--version` (`pixora-mcp 0.1.0`), `--help`.
- Код 2: `--attach`/`--instance` («not available in P4»), `--legacy-compat` (P7), `--transport` ≠ `stdio`, неизвестный профиль/уровень лога/флаг, отсутствующее значение; сообщение — в stderr, stdout пуст.
- stderr — структурированные JSON-логи (`ts_ms`, `level`, `target: "pixora-mcp"`, `message`, `fields`): `server_started`, `tools/call` (tool, ok, error_code?, document_id?, client?), `subscription_cancelled`, `method_not_found`, `notification`. Секреты/`requestState`/PNG-base64 в логи не попадают.

### 4.2. Протокол и ошибки

- Запрос: JSON-объект с `jsonrpc: "2.0"`, `id` (отсутствие `id` — notification, ответа нет), `method`, `params` (объект; `null`/отсутствие = `{}`).
- `-32700` parse error (включая невалидный UTF-8 и превышение лимита строки в `StdioTransport`), `-32600` invalid request (не объект, неверный `jsonrpc`, нет `method`, `params` не объект, батч-массивы не поддержаны), `-32601` unknown method/`initialize`, `-32602` invalid params (версия протокола, курсор, имя инструмента, имя промпта, `resources/read` без `uri`, `tasks/get` без `taskId`, невалидные фильтры подписки), `-32603` internal, `-32000` лимит подписок.
- `_meta`: `protocolVersion` обязателен и должен быть `2026-07-28` для всех запросов, кроме `server/discover` (без `_meta` допустим; при наличии — проверяется); ошибка содержит `data.supportedVersions` и `data.reason` (`protocol_version_required` / `unsupported_protocol_version`). `clientInfo` → `OriginMeta.agent` (`name/version`), `clientCapabilities.elicitation` (объект) и `clientCapabilities.extensions["io.modelcontextprotocol/tasks"]` (наличие ключа); `progressToken` — строка/число.

### 4.3. Каталог 22 инструментов

| # | Инструмент | Scope | Аннотации (RO/D/I) | MRTR | Tasks |
|---:|---|---|---|---|---|
| 1 | `create_document` | `documents:create` | –/–/– | – | – |
| 2 | `get_document_info` | `documents:read` | ✓/–/✓ | – | – |
| 3 | `get_document_structure` | `documents:read` | ✓/–/✓ | – | – |
| 4 | `get_canvas_info` | `documents:read` | ✓/–/✓ | – | – |
| 5 | `create_layer` | `documents:write` | –/–/– | – | – |
| 6 | `delete_layer` | `documents:write` | –/✓/– | ✓ | – |
| 7 | `draw_pixel` | `documents:write` | –/–/– | – | – |
| 8 | `draw_line` | `documents:write` | –/–/– | – | – |
| 9 | `draw_rectangle` | `documents:write` | –/–/– | – | – |
| 10 | `fill_area` | `documents:write` | –/–/– | – | – |
| 11 | `erase_area` | `documents:write` | –/✓/– | ✓ | – |
| 12 | `create_frame` | `documents:write` | –/–/– | – | – |
| 13 | `duplicate_frame` | `documents:write` | –/–/– | – | – |
| 14 | `undo` | `documents:write` | –/–/– | – | – |
| 15 | `redo` | `documents:write` | –/–/– | – | – |
| 16 | `begin_transaction` | `documents:write` | –/–/✓ | – | – |
| 17 | `commit_transaction` | `documents:write` | –/–/✓ | – | – |
| 18 | `rollback_transaction` | `documents:write` | –/–/✓ | – | – |
| 19 | `get_document_preview` | `documents:read` | ✓/–/✓ | – | – |
| 20 | `apply_operations` | `documents:write` | –/–/✓ (`idempotency_key`) | – | ✓ |
| 21 | `get_task_status` | `documents:read` | ✓/–/✓ | – | – |
| 22 | `cancel_task` | `documents:write` | –/–/✓ | – | – |

- `tools/list` для `viewer`/`--read-only`: 5 инструментов (`get_document_info`, `get_document_structure`, `get_canvas_info`, `get_document_preview`, `get_task_status`); для `exporter`: read-only набор без write/create. Любой вызов write/create инструмента read-only principal’ом → tool error `READ_ONLY_PRINCIPAL`.
- Аргументы `document_id` у read-tools (`get_document_info`, `get_canvas_info`, `get_document_preview`) имеют `default: "active"`, у `get_document_structure` — обязателен; `transaction_id`/`expected_revision`/`idempotency_key`/`context_id` передаются в API как опции/параметры; для destructive `confirm` присутствует в схеме (по умолчанию `false`).
- `outputSchema` — общий конверт `{ok, data?, error?, meta}` с `additionalProperties: false`.

### 4.4. Preview

- `get_document_preview` — read-only (`documents:read`), принимает `document_id` (default `active`), `target` (`document|frame|layer|region|spritesheet`), `frame_id`/`frame_index`, `layer_id`, `region`, `scale` 1..16, `max_width`/`max_height` 64..4096, `background` (`transparent|checker|#RRGGBB[AA]`), `onion_skin`, `include_reference_layers`, `transaction_id`, `context_id`, `sheet`.
- Результат: см. §1; при `transaction_id` владельца возвращается staged-превью (`data.staged: true`), при чужом/неактивном — ошибка API tool error (`TRANSACTION_NOT_OWNER`/`TRANSACTION_EXPIRED`/…).
- В тестах подтверждено: PNG байты детерминированы, совпадают у staged/committed preview и артефакта; undo изменения контента меняет PNG, повторный redo возвращает идентичный PNG.

### 4.5. Resources/prompts

- `resources/list` в тестовом сценарии (1 indexed-документ + 1 preview-артефакт): 15 записей (workspace + 7 doc + 6 alias + artifact); при `resource_page_size=3` — 5 страниц.
- `resources/read` для документа/алиаса возвращает `contents[0].uri = pixora://documents/<doc>…`; для alias — `_meta.resolved_from`; для preview с query — URI сохраняет query, `_meta.width/height/frame_index/effective_scale/background="transparent"`; без query `scale` по умолчанию 1 (8×8 → 8×8), с `scale=2&max_width=64&max_height=64` → 16×16 и другой PNG.
- Ошибки: отсутствующий документ/артефакт → `RESOURCE_NOT_FOUND`; `bogus`-сегмент, неверная схема/authority, query у не-preview, лишние/неизвестные/дублирующиеся/отрицательные/нечисловые query-параметры → `INVALID_URI`; `frame_index=99` → `FRAME_NOT_FOUND`; fresh server без документов: alias → `RESOURCE_NOT_FOUND` + `reason: "no_active_document"`, `resources/list` содержит только `pixora://workspace/documents`.
- `prompts/get`: невалидные аргументы → `-32602` с `data.{prompt?, field, reason}`; дефолты (`canvas_width=32`, `canvas_height=32`, `color_mode=indexed`, `palette_colors=8`, `style=16-bit pixel art`, `asset_type=item`, `background=transparent`, `frames=4`, `frame_duration_ms=120`, `loop=true`, `direction=forward`, `export=none`, `document_id=active`, `focus=overview`, `max_colors=16`, `style=balanced`, `preserve_transparency=true`, `layout=horizontal`, `scale=1`, `padding=0`, `data_format=hash`).

### 4.6. Подписки (сводка маппинга)

| Событие API | `list_changed` | alias `pixora://document/current…` / explicit `/documents/{id}…` | `pixora://workspace/documents` | `pixora://artifacts/{id}` |
|---|---|---|---|---|
| `DocumentCreated` | ✓ | ✓ (по doc) | ✓ | – |
| `DocumentClosed` | ✓ | ✓ (по doc) | ✓ | – |
| `DocumentCommitted`, `UndoRedoApplied`, `TransactionCommitted` | – | ✓ (по doc) | ✓ | – |
| `ArtifactCreated` | ✓ | – | ✓ | ✓ при совпадении id |
| `resync_required` | ✓ (если подписан) | все подписанные URI | все подписанные URI | все подписанные URI |

Неподдержанные типы уведомлений не отправляются; ack содержит только `resourcesListChanged: true` (если запрошен) и `resourceSubscriptions` (если непустой).

---

## 5. Отклонения, решения и ограничения P4

Полный перечень решений — в [`IADR-0005`](adr/IADR-0005-p4-mcp-vertical-slice-decisions.md); кратко:

1. **Только stdio + встроенный headless AppHost.** `--headless` — режим по умолчанию; `--attach`/`--instance` и Streamable HTTP/SSE не реализованы (exit 2 / «not available in P4»); `--workspace` — метка без файлового доступа (`std::fs` запрещён archtest’ом). Attached-режим, HTTP и локальный RPC-мост — P7.
2. **Legacy `2025-11-25` не реализован.** `--legacy-compat` → ошибка exit 2; поддержана только ревизия `2026-07-28` (compatibility-слой — P7).
3. **Срез каталога — 22 инструмента, а не 59.** Полный каталог `14_MCP_TOOLS_SPECIFICATION.md` (кисти/эллипсы/полигоны/выделение/палитры/файлы/экспорт и т. д.) — P7; имена инструментов среза совпадают с операциями API.
4. **Ресурсы — подмножество.** 7 явных ресурсов на документ + 6 alias’ов (alias `/history` не отдаётся: `pixora://document/current/history` → `INVALID_URI`; явный `/history` работает), workspace documents и артефакты. Нет отдельных ресурсов по пользователям/слоям/кадрам/выделению; `resources/list` фильтрует документы и артефакты по правам principal’а через API (`get_workspace_state`, `list_artifacts`). Preview-ресурс всегда `target=frame`, фон `transparent`, без onion/spritesheet; query — только `frame_index|scale|max_width|max_height`.
5. **Промпты — упрощённые статические шаблоны.** 6 промптов из плана P4 с английским Markdown-текстом и инструкцией отвечать на языке пользователя; канонические полные тексты/дополнительные промпты `15_MCP_RESOURCES_PROMPTS.md` — P7. Лишние аргументы `arguments` игнорируются (валидируются только известные параметры промпта).
6. **JSON Schema subset-валидатор.** Поддержаны ключевые ограничения (см. §1); `pattern`/`format` не проверяются адаптером (например, `#RRGGBB`, префиксы ID, `transaction_id`-формат валидирует API); `outputSchema` не валидирует ответы; вложенные `$ref` — только на `$defs` корневой схемы; `anyOf/allOf/not/if-then-else` не поддержаны; `additionalProperties`-схема поддержана, но в каталоге используется `false`.
7. **Задачи — синхронный baseline.** `background=true` в API выполняется in-process синхронно и сразу создаёт терминальный `TaskRecord` (`completed|failed`); поэтому `CreateTaskResult` несёт `completed|failed`, а `tasks/get` для `working`/`input_required` не тестируется на реальном асинхронном исполнении. `tasks/update` — заглушка-ack; `notifications/tasks` не отправляются; реального планировщика/очередей/прогресса задач нет (P5/P7).
8. **Отмена и прогресс ограничены.** `notifications/cancelled` закрывает только `subscriptions/listen` (remove + `unsubscribe`); синхронные in-flight `tools/call` не прерываются, `CancelToken` API не подключается. `notifications/progress` синтетические: одно уведомление перед финальным ответом (а не поток по мере выполнения).
9. **MRTR-токены stateless и без журнала одноразовости.** Подписанный HMAC `requestState` можно повторно предъявить в пределах TTL (nonce не хранится); защита строится на HMAC, привязке к principal/tool/args и TTL. Секрет per-instance генерируется без внешних крейтов из времени/pid/`RandomState`; для embedding/тестов доступен `with_secret` (в production-хранилище секретов — P7/P9). Поддержаны только два destructive-инструмента (`delete_layer`, `erase_area`); `inputResponses` разбирается только для `confirm` (`accept/decline/cancel`).
10. **Подписки опрашиваются по запросам.** Очередь уведомлений двигается вызовом `poll_events` после каждого входящего запроса, без фонового pusher’а и без `notification_coalesce_ms`; при простое уведомления не приходят до следующего запроса. Поддержаны только `resourcesListChanged`/`resourceSubscriptions`; `toolsListChanged`/`promptsListChanged`/`tasksListChanged`/`taskIds` опускаются. Маппинг событий на URI — консервативный (см. §4.6); staged-изменения не порождают `DocumentCommitted` и уведомлений не дают.
11. **Profiles — только launch-time.** Аутентификация/токены/OAuth, смена scope на лету, rate limiting/квоты (поля `Policy.rate_limit`/`mcp.max_inflight_requests` не enforced) и персистентный аудит-журнал — P7/P9; аудит вызовов сейчас — записи `AuditRecord` в `PixoraApp` (OriginMeta с agent/correlation) + JSON-логи адаптера.
12. **Headless-состояние volatile.** Документы, история, задачи, артефакты, подписки и idempotency-окно живут в памяти процесса; перезапуск `pixora-mcp` теряет документы (stateless-перезапуск проверяется в пределах процесса/будущего attached-режима; персистенция — P6, attached — P7). `active`-alias и `idempotency_key` работают в пределах жизни процесса.
13. **Представление preview в `structuredContent`.** В отличие от прямого API (`data.preview.bytes_base64`), MCP-ответ удаляет `bytes_base64` из `structuredContent.data.preview` (PNG передаётся в `content[0].data` и доступен как артефакт); parity-тест восстанавливает байты и сравнивает конверты. В `meta` preview-ответа нет `transaction_id` (есть `staged: true` и `revision`) — особенность API-конверта, не адаптера.
14. **`notifications` и JSON-RPC.** Батчи JSON-RPC не поддержаны; `params: null` трактуется как пустой объект; `server/discover` без `_meta` — единственное исключение из обязательности `protocolVersion`; `clientInfo`/`clientCapabilities` необязательны (при отсутствии capability ведут себя как false).

---

## 6. Результаты проверок

Полный локальный прогон `.\scripts\check.ps1` (Windows PowerShell, stable Rust) — **All checks passed**:

| Проверка | Результат |
|---|---|
| `cargo fmt --all -- --check` | зелёная |
| `cargo clippy --workspace --all-targets -- -D warnings` | зелёная (0 предупреждений) |
| `cargo test --workspace --all-targets --locked` | **287 passed, 0 failed, 5 ignored** |
| `cargo doc --workspace --no-deps --locked` | зелёная, без предупреждений |
| `pixora-archtests` | **9/9** (слои/циклы/зависимости core, `pixora-app`, `pixora-mcp` + чистота исходников) |

Детализация тестов:

- `pixora-mcp`: unit **6**; `p4_parity` **1**; `p4_protocol` **3**; `p4_resources` **3**; `p4_security` **4**; `p4_stdio` **2**; `p4_tasks` **3**; `p4_benchmarks` — 0 (+1 ignored). Итого **22 passed + 1 ignored**;
- `pixora-core`: unit **138**; `p1_model_ir` **8** (+1 ignored); `p1_model_validation` **11**; `p2_history` **16** (+1 регрессионный тест P4); `p2_render` **11** → **184 passed + 1 ignored**;
- `pixora-app`: unit **3**; `p3_api` **6**; `p3_tools` **7**; `p3_tool_goldens` **5**; `p3_benchmarks` — 0 (+1 ignored) → **21 passed + 1 ignored**;
- `pixora-observability`: **11**;
- `pixora-testkit`: unit **38**; `golden_fixture` **1**; `p2_render_goldens` **1**; `p1_benchmarks`/`p2_benchmarks` — 0 (+1 ignored каждый) → **40 passed + 2 ignored**;
- `pixora-archtests`: **9**.

`pixora-core` по-прежнему без зависимостей (`[dependencies]` пуст), `#![forbid(unsafe_code)]`; `pixora-mcp` не имеет внешних зависимостей, не зависит от `pixora-core` напрямую, не использует `std::fs`/`std::net`/`std::process::Command`; `Cargo.lock` новых внешних пакетов не содержит.

### 6.1. Smoke-бенчмарки P4 (B16, debug-профиль, без CI-порогов)

Запуск: `cargo test -p pixora-mcp --test p4_benchmarks -- --ignored --nocapture` (Windows, 19.12.2026; числа зависят от машины и не являются обещаниями производительности):

| Бенчмарк | Итераций | median, нс | p95, нс | Комментарий |
|---|---:|---:|---:|---|
| `p4_b16_direct_api_draw_pixel_64x64` | 80 | 511 900 | 1 184 100 | прямой `PixoraApp::execute("draw_pixel")` (auto-tx) |
| `p4_b16_mcp_handle_value_draw_pixel_64x64` | 80 | 650 800 | 1 311 600 | MCP `tools/call` in-memory (`handle_value`, без сериализации) |
| `p4_b16_mcp_handle_line_draw_pixel_64x64` | 80 | 720 600 | 1 473 500 | полный JSON round-trip `handle_line` (`tools/call draw_pixel`) |
| `p4_b16_mcp_handle_line_draw_line_64x64` | 60 | 1 477 400 | 2 299 500 | полный JSON round-trip `handle_line` (`tools/call draw_line`) |

Наблюдения: оверхед адаптера на `draw_pixel` в debug-сборке — около +27% для in-memory `handle_value` и +41% для полного JSON round-trip (`handle_line`); абсолютная разница ~0.14–0.21 мс на вызов при доминировании auto-transaction commit/истории (~0.5 мс). `draw_line` дороже из-за растрирования и большего объёма изменений. Для сравнения с P3 B4: `draw_pixel` 64×64 в P3 имел median ~537 000 нс — числа того же порядка (машина/шум). Кандидаты на оптимизацию (P5/P9): сериализация ответов и конвертов, уменьшение числа клонов при `structuredContent` + `text`, оптимизация auto-tx/истории в ядре.

---

## 7. Исправленные по ходу P4 дефекты

1. **`Change::RemoveLayer` и порядок siblings (ядро).** Удаление слоя из середины дерева оставляло несмежные `order` у оставшихся siblings → `DocumentValidated`-ошибка `INVALID_ARGUMENT` на commit (проявлялась, например, при MRTR `delete_layer` среднего из трёх слоёв). Исправлено: `reordered_siblings` в `Change::RemoveLayer`, компактизация в `DocumentMutator::remove_layer`, проверка/восстановление при apply/revert; регрессионный тест в `p2_history` (staged → commit → undo → redo → следующий commit).
2. **Progress при ошибке одиночного инструмента.** Для не-`apply_operations` ошибок отправлялось `progress = 1` с `message = "failed"`; исправлено на `0/1` (тест `p4_tasks::progress_notifications_for_sync_and_background_tools_calls`).
3. **`details.field` для лишних `inputResponses`/`requestState` у не-destructive инструментов.** Ранее всегда указывалось `"inputResponses"`; теперь возвращается фактически переданное поле (тест `p4_security`).
4. **Валидация preview-query в ресурсах.** Ошибки разбора query (`scale=abc`, лишние/дублирующиеся параметры) теперь классифицируются как `INVALID_URI` (а не `INVALID_ARGUMENT`), что соответствует контракту ресурсов.

---

## 8. Открытые вопросы и риски для следующих этапов

- **P5 (Full Tool Engine · Animation · Rendering cache):** адаптер уже вызывает `PixoraApp::execute` по имени операции, поэтому расширение каталога (P5/P7) сводится к добавлению `ToolDef`/схем и, при необходимости, расширению `PixoraApp` DTO. Основные риски P5 — производительность примитивов/истории (B6 суперлинеен, B16 показывает доминирование auto-tx), полнота playback/onion и preview-кэша; MCP-срез должен поддерживаться актуальным при изменении API (контрактные тесты `p4_parity`).
- **P6 (File Format Engine):** `open/save/export`, реальные roots/пути и `--workspace` как ограничение ФС; после P6 headless-перезапуск сможет восстанавливать документы с диска, а `resources/read` для `/metadata`/`/preview` — отражать `source_path`. Полный PNG-кодек/сжатие уменьшит размеры preview-артефактов.
- **P7 (Full MCP):** attached-режим, Streamable HTTP/SSE, legacy `2025-11-25`, полный каталог 59 инструментов, полные resources/prompts, реальный TaskBridge (`working`/`input_required`/`notifications/tasks`/`tasks/update`), кооперативная отмена in-flight вызовов через `CancelToken`, серверная валидация `pattern`/`format`, аутентификация/токены, rate limiting и персистентный аудит/секреты; `notifications/tasks` и фоновый pusher подписок (сейчас опрос по запросам).
- **P8/P9:** Desktop UI (синхронизация UI↔MCP через lease/события уже подготовлена API), hardening, fuzzing JSON-RPC/схем, нагрузочные тесты и release-baseline.

---

## 9. Следующий шаг

Этап **P5 — Full Tool Engine · Animation · Rendering cache** (по `21_DEVELOPMENT_ROADMAP.md`): полный набор интерактивных инструментов и `ToolSession`-поток с rich preview/модификаторами/отменой, `PlaybackPlanner`/`PlaybackSession` и полный onion skin, оптимизации рендера/кэша и API-полнота без файловых форматов; перед реализацией — `P5_PLAN.md`, при необходимости — новый IADR; срез `pixora-mcp` поддерживать актуальным (контрактные `p4_protocol`/`p4_parity`).
