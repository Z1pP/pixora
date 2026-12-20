# Отчёт этапа P7 — Full MCP

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P7-01…P7-07 закрыты; ограничения зафиксированы в §5)
- **Основание:** [`P7_PLAN.md`](P7_PLAN.md), `Documentation/Architecture/13_MCP_ARCHITECTURE.md`, `14_MCP_TOOLS_SPECIFICATION.md`, `15_MCP_RESOURCES_PROMPTS.md`, `16_MCP_SECURITY.md`, `19_TESTING_ARCHITECTURE.md` (§5–6), `21_DEVELOPMENT_ROADMAP.md` (§P7)
- **Предусловие:** P6 завершён ([`P6_CORE_REPORT.md`](P6_CORE_REPORT.md), [`IADR-0007`](adr/IADR-0007-p6-file-format-engine-decisions.md))
- **Решения и отклонения:** [`adr/IADR-0008-p7-full-mcp-decisions.md`](adr/IADR-0008-p7-full-mcp-decisions.md)

---

## 1. Что сделано

MCP-адаптер `pixora-mcp` доведён до полного каталога из 59 инструментов, полного modern-протокола `2026-07-28`, подтверждений (MRTR + политики), rate limit/квот, workspace root, loopback Streamable HTTP и headless HTTP-режима CLI. Все вызовы инструментов остаются тонкой обёрткой над `PixoraApp::execute`; `pixora-core` не импортируется, файлового I/O и `unsafe` в адаптере нет, внешние зависимости отсутствуют.

### 1.1. Каталог 59 инструментов (`crates/pixora-mcp/src/catalog.rs`)

- Добавлены 37 недостающих `ToolDef`: `open_document`, `close_document`, `save_document`, `rename_layer`, `move_layer`, `set_layer_visibility`, `set_layer_opacity`, `set_layer_blend_mode`, `get_layers`, `draw_ellipse`, `draw_polygon`, `get_pixel`, `sample_color`, `create_selection`, `clear_selection`, `invert_selection`, `move_selection`, `delete_selection_content`, `delete_frame`, `set_frame_duration`, `create_animation_tag`, `get_timeline`, `get_animation_info`, `create_palette`, `add_palette_color`, `remove_palette_color`, `set_foreground_color`, `set_background_color`, `get_palette`, `export_png`, `export_gif`, `export_spritesheet`, `export_json_metadata`, `export_ase`, `get_layer_info`, `get_frame_info`, `get_history`.
- Каталог возвращается в детерминированном порядке `14_MCP_TOOLS_SPECIFICATION.md` (`TOOL_ORDER`, сортировка после сборки); `CATALOG_VERSION = "p7-full-1"`.
- Добавлены общие `$defs`: `Direction` (`forward|reverse|ping_pong|ping_pong_reverse`); `begin_transaction`/`apply_operations` получили `task_id`; `apply_operations.idempotent=false` по аннотации `14`.
- Условно-destructive инструменты (`open_document`, `close_document`, `save_document`, `export_*`) получили необязательное поле `confirm` (default `false`) для политики `explicit_arg`; при передаче в API оно удаляется.
- `create_selection.shape` реализован как `oneOf` из пяти строгих объектов (`rectangle`/`ellipse`/`polygon`/`color_range`/`all`); `export_spritesheet` включает `frames`, `background` oneOf, все layout/padding/trim/POT параметры; `export_*` — полные схемы `14`; `open_document.options` — открытый объект с адаптерной проверкой ключей.
- Фильтрация по scopes: `viewer`/`--read-only` — 14 read-only инструментов; `artist` — 59; `exporter` — 19 (14 read + 5 `export_*`); `export_*` требуют scope `export`, `open_document` — `documents:create`, `close_document`/`save_document` — `documents:write`; `set_foreground_color`/`set_background_color` гейтятся `documents:write` на уровне адаптера (API требует `documents:read`).
- `tools/list`: `ttlMs=300000`, `cacheScope:"private"`, пагинация по `policy.mcp.default_tools_page_size`/`max_tools_page_size` (50+9 по умолчанию, 59 при page size 100), курсор привязан к `CATALOG_VERSION` и хэшу scopes.

### 1.2. Подтверждения и политики (`crates/pixora-mcp/src/server.rs`)

- **Статические destructive:** `delete_layer`, `delete_frame`, `delete_selection_content`, `erase_area`, `remove_palette_color` — требуют подтверждения всегда при включённой политике.
- **Условные destructive:**
  - `open_document` — при `options.allow_partial=true` или `options.recover_partial=true`;
  - `close_document` — при `discard=true` (аннотация `destructiveHint:true` у `close_document` соответствует `14`);
  - `save_document` и `export_png|export_gif|export_spritesheet|export_json_metadata|export_ase` — при `overwrite=true`.
- **`needs_confirmation(tool, args)`** не зависит от `confirm` в аргументах: в режиме `elicitation` `confirm=true` не обходит MRTR; без capability `elicitation` возвращается tool error `NEEDS_CONFIRMATION` (`details.reason="elicitation_unsupported"`).
- **Режимы:** `elicitation` — `InputRequiredResult` с `requestState` (HMAC-SHA256, TTL, привязка principal/tool/args digest), accept/decline/cancel; истёкший TTL выдаёт новый токен, подмена/чужой principal/другие args → `CONFIRMATION_STATE_INVALID`; `explicit_arg` — подтверждение через `confirm=true` (и `discard=true` для `close_document`), иначе `NEEDS_CONFIRMATION`/`confirmation_required`; `deny` — `PERMISSION_DENIED`/`confirmation_policy_deny`; `disabled` — выполнение без подтверждения.
- **`prepare_api_args`:** для статических destructive при `Proceed` в API ставится `confirm=true` (требуется `delete_layer`/`delete_frame` в API); для условных инструментов удаляются адаптерные `confirm`, `background_task` и `background` (у `save_document`), чтобы не протекать в API и не ломать parity.
- **Сообщения подтверждений:** конкретизированы для `delete_frame`, `delete_selection_content`, `remove_palette_color`, `close_document`, `open_document`, `save_document`/`export_*`; сохранены точные тексты P4 для `delete_layer`/`erase_area`.
- **`validate_adapter_arguments`:** для `open_document.options` разрешены только `allow_partial`, `recover_partial`, `keep_groups`, `import_tilemaps`, `preserve_indexed`, `background`; неизвестный ключ → tool error `INVALID_ARGUMENT` (`details.field="options.<key>"`).
- `requestState`/`inputResponses` в `tools/call` допустимы только для вызовов, реально требующих подтверждения; для остальных — `INVALID_ARGUMENT`.
- `options_for_tool` пробрасывает `task_id` из аргументов в `OriginMeta.task_id` (используется `begin_transaction`/`apply_operations` для origin/аудита/истории).
- Tasks extension P4 сохранён: `apply_operations(background=true)` при capability `io.modelcontextprotocol/tasks` возвращает `CreateTaskResult`; `tasks/get|update|cancel`, `get_task_status`, `cancel_task` работают как прежде.

### 1.3. Rate limit и квоты

- **Запросы/с:** `check_request_rate` в `handle_value` (окно 1 с по `app.now_ms()`, лимит `policy.rate_limit.requests_per_second`). При превышении — JSON-RPC ошибка `-32000` (`Rate limit exceeded`) с `data {code:"RATE_LIMITED", retry_after_ms, retryable:true, details:{scope:"requests_per_second", limit, retry_after_ms}}`; уведомления лимит не расходуют.
- **Категории/мин:** `mutations_per_minute` (все не-read-only инструменты, кроме export/preview), `exports_per_minute` (`export_*`), `previews_per_minute` (`get_document_preview`), окно 60 с по `app.now_ms()`. Проверка выполняется после подтверждения/валидации перед исполнением, поэтому отклонённый вызов не меняет документ; при превышении — tool execution error `RATE_LIMITED`, `isError:true`, `retryable:true`, `error.details {category, scope:"rate", limit, retry_after_ms}`.
- **HTTP:** транспортный `RATE_LIMITED` (JSON-RPC ошибка) → `429 Too Many Requests` с `Retry-After` (секунды, ceil); tool-level `RATE_LIMITED` остаётся HTTP 200 с `isError:true`.
- Лимиты берутся из `Policy.rate_limit`; `Policy::for_tests()` оставляет высокие значения для функциональных/parity тестов, P7 security-тесты сужают их точечно.

### 1.4. Workspace root и CLI (`crates/pixora-mcp/src/main.rs`)

- `McpServer::with_secret_and_logger` применяет `config.workspace_root` к `PixoraApp::set_workspace_root` (при ошибке — предупреждение в лог `workspace_root_rejected`).
- CLI `build_app` дополнительно применяет `--workspace <dir>` до старта сервера и завершает процесс с exit 2 при ошибке (например, путь указывает на файл).
- CLI: `--transport stdio|http` (default `stdio`), `--headless` (встроенный AppHost по умолчанию), `--profile viewer|artist|exporter`, `--read-only`, `--workspace <dir>`, `--bind <127.0.0.1|[::1]>` (default `127.0.0.1`), `--port <0..65535>` (default `0` = ephemeral), `--log-level`, `--version`, `--help`.
- HTTP-токен читается только из env `PIXORA_MCP_TOKEN` (не из argv/query/файла); требуется ≥32 символов; отсутствие/короткий токен → exit 2 с сообщением в stderr без значения токена. `server_started` логирует `transport`, `bind`, `port`, `profile`, `read_only`, `server` и никогда не логирует токен.
- `--attach`/`--instance` → ошибка `Attached AppHost mode is not available in headless builds...`; `--legacy-compat <version>` принимает только `2025-11-25` и возвращает явную ошибку о выключенном legacy-слое; неизвестный транспорт/уровень/профиль/флаг — exit 2.
- HTTP bind только loopback (`127.0.0.1`/`::1`), non-loopback отклоняется до `bind()`.

### 1.5. Streamable HTTP (`crates/pixora-mcp/src/http.rs`)

- Публичные типы: `HttpConfig` (token, `allow_unauthenticated_discover`, `max_body_bytes`=1 МиБ, `max_header_bytes`=16 КиБ, `allowed_origins`), `HttpRequest`, `HttpResponse`, `HttpServer` (`bind`, `bind_loopback`, `from_listener`, `local_addr`, `serve_one`, `serve`), `handle_http_request`, `validate_loopback_bind`, константы `HTTP_ENDPOINT_PATH`, `DEFAULT_HTTP_MAX_*`.
- **Обработка запроса:**
  1. путь только `/mcp` (иначе 404); метод только `POST` (GET/OPTIONS/прочие → 405 + `Allow: POST`);
  2. `Host` обязателен и только loopback (`127.0.0.1`/`localhost`/`[::1]` с опциональным корректным портом), иначе 403;
  3. `Origin` (если присутствует) только loopback `http(s)://` или явный allowlist `HttpConfig.allowed_origins`, иначе 403; `Access-Control-Allow-Origin` никогда не выставляется;
  4. `Mcp-Session-Id`/`Last-Event-ID` → 400 JSON-RPC `-32600`;
  5. `MCP-Protocol-Version` (если есть) должен входить в `SUPPORTED_PROTOCOL_VERSIONS` и совпадать с `_meta["io.modelcontextprotocol/protocolVersion"]` (при наличии), иначе 400 `-32600`;
  6. `Content-Type` только `application/json*` (иначе 415); тело > `max_body_bytes` → 413; невалидный UTF-8/JSON → 400 `-32700`; не-объект/без `method` → 400 `-32600`;
  7. `Mcp-Method` (если есть) совпадает с `method`; `Mcp-Name` (если есть) допустим только для `tools/call` и совпадает с `params.name`, иначе 400;
  8. аутентификация: `server/discover` разрешён без токена (bootstrap), остальные запросы требуют `Authorization: Bearer <token>`; сравнение constant-time (`crypto::constant_time_eq`); при неудаче — 401 + `WWW-Authenticate: Bearer`, без деталей и без эха токена; query-токен игнорируется;
  9. вызов `McpServer::handle_value`; пустой вывод (JSON-RPC notification) → 202 Accepted с пустым телом;
  10. транспортный `RATE_LIMITED` → 429 + `Retry-After` (ceil `retry_after_ms/1000`, минимум 1);
  11. ответ: SSE (`text/event-stream`, события `event: message\ndata: <json>\n\n`), если `Accept` содержит только `text/event-stream`, либо outputs > 1 (progress + response), либо метод `subscriptions/listen`; иначе `application/json` с JSON-RPC сообщением. Для `subscriptions/listen` после формирования SSE сервер отправляет внутреннюю отмену подписки (`notifications/cancelled`), чтобы request-scoped поток не оставлял висящую подписку (проверено против `max_subscriptions=2`).
  12. общие заголовки ответов: `Content-Type`, `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`, `Content-Length`; статусы 200/202/400/401/403/404/405/413/415/429 (TCP-парсер также 431 при превышении лимита заголовков).
- **TCP-транспорт:** ручной парсинг HTTP/1.1 (request line, заголовки до 128 шт. и `max_header_bytes`, `Content-Length`, запрет `Transfer-Encoding`, таймауты чтения/записи 10 с, `Connection: close`); последовательный accept loop; `serve_one` для тестов; `HttpServer::bind`/`bind_loopback`/`from_listener` отклоняют non-loopback адреса.
- **HTTP-тесты** покрывают чистый handler, реальный TCP roundtrip (200 и 401) и реальный процесс `pixora-mcp --transport http --port 0` с чтением `server_started` из stderr и запросом по полученному порту.

### 1.6. Archtests

- `crates/pixora-archtests/tests/dependency_rules.rs`: в `mcp_sources_stay_a_thin_adapter_without_core_or_file_io` запрет `std::net` смягчён **только** для файла `crates/pixora-mcp/src/http.rs` (loopback Streamable HTTP). Для всех остальных файлов `pixora-mcp/src` и для `http.rs` по-прежнему запрещены `pixora_core`, `pixora_desktop`, `pixora_cli`, `pixora_testkit`, `std::process::Command`, `std::fs`. Границы зависимостей крейтов не менялись; archtests 9/9.

### 1.7. Тесты P7

- **`p7_catalog.rs` (4):**
  - `catalog_matches_tool_specification_docs_as_code` — парсит `14_MCP_TOOLS_SPECIFICATION.md` (`include_str!`), сверяет 59 имён и порядок, `readOnlyHint`/`destructiveHint`/`idempotentHint`, наборы properties (разрешено только дополнительное `confirm` у 8 условных инструментов) и `required`; проверяет строгость схем/`$defs`/`outputSchema`.
  - `resources_templates_and_prompts_match_spec_15` — парсит `15_MCP_RESOURCES_PROMPTS.md`, сверяет 8 `uriTemplate` из `resources/templates/list` и 6 имён из `prompts/list` (с пагинацией).
  - `catalog_exposure_matches_profiles_and_scopes` — `viewer`/`--read-only` (14), `artist` (59), `exporter` (19), отказы `PERMISSION_DENIED`/`READ_ONLY_PRINCIPAL`.
  - `tools_list_pagination_supports_50_and_100_page_sizes` — 50+9 с курсором, 59 при page size 100, `ttlMs=300000`, `cacheScope="private"`, порча курсора → `-32602`.
- **`p7_parity.rs` (1):** сценарий `all_59_tools_match_direct_application_api` с двумя приложениями (`ConfirmationPolicy::Disabled`, независимые `TempWorkspace` roots) последовательно вызывает все 59 инструментов через `tools/call` и напрямую через `PixoraApp::execute`, сравнивая `isError`, `content` (text/image/resource_link), `structuredContent` (с удалением `meta.tool` и preview `bytes_base64`), покрытие 59/59; включает файловые export/save/open/close, фоновый `apply_operations` + `get_task_status`/`cancel_task` (ошибка `TASK_NOT_CANCELLABLE`).
- **`p7_security.rs` (7):**
  - условные destructive (`export_png`/`save_document`/`open_document`/`close_document`): `NEEDS_CONFIRMATION` без elicitation, `input_required` с capability, `confirm=true` не обходит elicitation, decline не меняет файл, accept выполняет, `recover_partial` тоже требует подтверждения;
  - новые статические destructive (`delete_frame`, `delete_selection_content`, `remove_palette_color`) требуют подтверждения;
  - политики `explicit_arg` (`confirm=true`, `close_document` + `discard=true`), `deny` (`PERMISSION_DENIED`), `disabled` (выполнение без подтверждения);
  - rate limits: `requests_per_second=2` (JSON-RPC `-32000`/`RATE_LIMITED`, `retry_after_ms`, сброс через 1000 мс), `mutations_per_minute=2` (отказ не меняет ревизию, сброс через 60 с), `exports_per_minute=1`, `previews_per_minute=1`;
  - path traversal/абсолютные пути/UNC/`/etc/passwd`/`C:\` для `open_document`/`save_document`/`export_png`/`export_ase` → `PATH_NOT_ALLOWED`, в ошибках нет абсолютного root; `open_document.options` с неизвестным ключом → `INVALID_ARGUMENT options.<key>`; без root — `PATH_NOT_ALLOWED`;
  - scopes `viewer`/`exporter` (сидирование документа UI-principal’ом), запреты `create_document`/`draw_pixel`/`save_document`/`open_document`/`close_document`/`export_png` для соответствующих профилей;
  - prompt injection в title/именах слоёв возвращается как инертные данные, политика destructive не меняется (`NEEDS_CONFIRMATION` сохраняется).
- **`p7_http.rs` (5):** auth 401/`WWW-Authenticate`, query-token игнорируется, `server/discover` без токена, Host/Origin/allowlist, 404/405/415/413/400 (`-32700`/`-32600`), `Mcp-Session-Id`/`Last-Event-ID`, `MCP-Protocol-Version`/`Mcp-Method`/`Mcp-Name`, 202 notifications; SSE single/multi/progress/`subscriptions/listen` с освобождением подписки; 429 + `Retry-After` и tool-level `RATE_LIMITED` HTTP 200; non-loopback bind отклоняется, реальный TCP 200/401; CLI HTTP — отсутствие/короткий токен → exit 2, запуск с `--port 0`, парсинг `server_started`, запрос `tools/list`, отсутствие токена в логе, пустой stdout.
- **`p7_benchmarks.rs` (ignored):** B16 — direct API vs stdio `handle_line` vs HTTP handler (`draw_pixel` 64×64) и `tools/list` 59 через stdio/HTTP; числа в §6.
- **Обновлены P4-тесты:** `p4_protocol.rs` (59 инструментов, 14 read-only у viewer, последний инструмент `cancel_task`), `p4_stdio.rs` (59 и 14, новые CLI-ошибки `--bind`/`--port`/transport/attach/legacy/read-only). P4 parity/security/tasks/resources не менялись и остались зелёными.

---

## 2. Закрытие задач P7-01…P7-07

| Задача | Содержание | Результат |
|---|---|---|
| **P7-01** | Каталог 59 инструментов, схемы, аннотации, профили, пагинация | `catalog.rs` (59 + `TOOL_ORDER` + `Direction` + `task_id` + `confirm`), `jsonrpc.rs` (`CATALOG_VERSION="p7-full-1"`), `p7_catalog.rs` (4 теста, docs-as-code 14/15) |
| **P7-02** | Подтверждения, политики, валидация адаптера, `task_id` origin | `server.rs` (`statically_destructive`, `needs_confirmation`, `prepare_api_args`, `validate_adapter_arguments`, `options_for_tool`, сообщения), `p7_security.rs` (+ P4 security) |
| **P7-03** | Rate limit запросов и категорий, HTTP 429 | `server.rs` (`RateState`, `RateCategory`, `check_request_rate`, `check_category_rate`, `rate_limited_error`), `http.rs` (`rate_limit_error`, `Retry-After`), `p7_security.rs`, `p7_http.rs` |
| **P7-04** | Workspace root, Streamable HTTP, CLI | `config`-интеграция в `McpServer`, `http.rs` (handler + TCP + SSE), `main.rs` (`--transport http`, `--bind`, `--port`, `PIXORA_MCP_TOKEN`, `--workspace`), `lib.rs` экспорт, archtest-исключение только для `http.rs` |
| **P7-05** | Тесты P7 + обновление P4-ожиданий + B16 | `p7_catalog.rs` (4), `p7_parity.rs` (1, все 59), `p7_security.rs` (7), `p7_http.rs` (5), `p7_benchmarks.rs` (ignored), правки `p4_protocol.rs`/`p4_stdio.rs`; всего `pixora-mcp` 40 passed + 2 ignored |
| **P7-06** | Документация, IADR, README | `P7_PLAN.md`, этот отчёт, `adr/IADR-0008-p7-full-mcp-decisions.md`, обновлены `Documentation/Implementation/README.md` и корневой `README.md` |
| **P7-07** | Финальные проверки и замер B16 | `fmt --check`, `clippy -D warnings`, `test --workspace --all-targets --locked` (**393 passed, 0 failed, 8 ignored**), `cargo doc`, `scripts/check.ps1` (**All checks passed**), archtests 9/9; B16 снят (§6) |

---

## 3. Карта созданных/изменённых файлов P7

```
crates/pixora-mcp/src/catalog.rs        # 59 ToolDef (37 новых), Direction, confirm/task_id, TOOL_ORDER, тесты каталога
crates/pixora-mcp/src/jsonrpc.rs        # CATALOG_VERSION = "p7-full-1"
crates/pixora-mcp/src/server.rs         # needs_confirmation/prepare_api_args/validate_adapter_arguments, rate limiting, workspace root, task_id, сообщения
crates/pixora-mcp/src/http.rs           # NEW: Streamable HTTP transport (HttpConfig/Request/Response/Server, handle_http_request, SSE, TCP, тесты)
crates/pixora-mcp/src/main.rs           # CLI: stdio|http, --bind/--port, PIXORA_MCP_TOKEN, --workspace, ошибки attach/legacy
crates/pixora-mcp/src/lib.rs            # pub mod http + реэкспорт HTTP-типов
crates/pixora-mcp/tests/p7_catalog.rs   # NEW: docs-as-code 14/15, профили, пагинация (4)
crates/pixora-mcp/tests/p7_parity.rs    # NEW: parity всех 59 инструментов MCP ↔ API (1)
crates/pixora-mcp/tests/p7_security.rs  # NEW: подтверждения/политики, rate limits, path jail, scopes, prompt injection (7)
crates/pixora-mcp/tests/p7_http.rs      # NEW: HTTP/SSE/заголовки/429/TCP/CLI (5)
crates/pixora-mcp/tests/p7_benchmarks.rs # NEW: ignored B16 stdio/HTTP/каталог (5 замеров)
crates/pixora-mcp/tests/p4_protocol.rs  # обновлены ожидания: 59 инструментов, 14 read-only
crates/pixora-mcp/tests/p4_stdio.rs     # обновлены ожидания: 59/14 и новая CLI-семантика
crates/pixora-archtests/tests/dependency_rules.rs # std::net разрешён только в http.rs

Documentation/Implementation/P7_PLAN.md
Documentation/Implementation/P7_CORE_REPORT.md
Documentation/Implementation/adr/IADR-0008-p7-full-mcp-decisions.md
Documentation/Implementation/README.md
README.md
```

---

## 4. Реализованные контракты (кратко)

### 4.1. MCP-инструменты и подтверждения

- **Порядок каталога:** точно как `14` (`create_document` … `cancel_task`), 59 уникальных имён.
- **Аннотации:** `readOnlyHint`/`destructiveHint`/`idempotentHint` совпадают с `14` (при отсутствии `idempotentHint` в доке значение не проверяется; `close_document.destructive=true` как в `14`, фактическое подтверждение — только при `discard=true`).
- **Условное подтверждение:** `confirm` принимается в аргументах всех 8 условных инструментов; в `elicitation`-режиме не является подтверждением; в `explicit_arg` требуется `confirm=true` (для `close_document` достаточно `discard=true`); в `disabled`/`deny` — выполнение/запрет соответственно.
- **Очистка аргументов:** `confirm` никогда не уходит в API условных инструментов; `background_task` и `background` (у `save_document`) не уходят в API; статическим destructive в API передаётся `confirm=true` при `Proceed`.
- **`open_document.options`:** whitelist `allow_partial|recover_partial|keep_groups|import_tilemaps|preserve_indexed|background`; иные ключи → `INVALID_ARGUMENT`.

### 4.2. Rate limit

- **JSON-RPC (запросы/с):** `{"error":{"code":-32000,"message":"Rate limit exceeded","data":{"code":"RATE_LIMITED","retry_after_ms":N,"retryable":true,"details":{"scope":"requests_per_second","limit":L,"retry_after_ms":N}}}}`.
- **Tool execution error (категории):** `isError:true`, `structuredContent.error.code="RATE_LIMITED"`, `retryable:true`, `details:{category:"mutations|exports|previews", scope:"rate", limit:L, retry_after_ms:N}`.
- **HTTP 429:** `Retry-After` в секундах (`ceil(retry_after_ms/1000)`), тело — исходная JSON-RPC ошибка; tool-level лимиты остаются HTTP 200.

### 4.3. HTTP

- **Endpoint:** `POST /mcp` (единственный); `server/discover` доступен без bearer при `allow_unauthenticated_discover=true` (по умолчанию).
- **Успех:** `200 OK` с `application/json` (одно сообщение) или `text/event-stream` (SSE, request-scoped); notifications — `202 Accepted` с пустым телом.
- **Ошибки:** 400 (`-32700`/`-32600` + `reason` для protocol version), 401 + `WWW-Authenticate: Bearer`, 403 (Host/Origin), 404 (путь), 405 + `Allow: POST`, 413 (тело), 415 (Content-Type), 429 + `Retry-After`, 431 (заголовки TCP-парсера).
- **Лимиты транспорта:** тело по умолчанию 1 МиБ, заголовки 16 КиБ (128 заголовков), таймауты сокета 10 с; `serve` последовательный.

### 4.4. CLI

- `pixora-mcp --transport http --bind 127.0.0.1 --port 0 --headless --log-level info` с `PIXORA_MCP_TOKEN=<≥32 символов>`; в `server_started` пишутся `bind`/`port` и профиль, токен не пишется.
- `--workspace <dir>` создаёт/проверяет writable root (`PATH_NOT_ALLOWED` для файловых путей без root).
- `--legacy-compat 2025-11-25` и `--attach`/`--instance` завершаются exit 2 с явным сообщением (см. §5).

---

## 5. Отклонения и ограничения P7

1. **Attached-режим и встроенный endpoint AppHost не реализованы.** В репозитории пока нет отдельного процесса AppHost/Desktop (P8); `pixora-mcp` работает как встроенный headless-сервер (`--headless` подразумевается). `--attach`/`--instance`, локальный RPC через named pipe/UDS, обнаружение экземпляра и локальный ACL-токен остаются на P8/P9; CLI отклоняет эти флаги с exit 2. Встроенный HTTP-endpoint в AppHost также будет подключён в P8 поверх `http.rs` (обработчик уже transport-independent).
2. **Legacy `2025-11-25` выключен.** Флаг `--legacy-compat 2025-11-25` распознаётся, но слой не реализован и возвращает явную ошибку; `initialize`, `Mcp-Session-Id` и GET SSE в modern-режиме запрещены (400/405). Это осознанное отклонение от строки P7 roadmap «legacy-слой (флаг, …)»: архитектура (`13` §8.3) помечает legacy как опциональный/выключенный по умолчанию слой; modern-путь полностью независим.
3. **Фоновые Tasks для `open_document`/`save_document`/`export_*`.** Схемы принимают `background_task`/`background` по `14`, но API P6 выполняет импорт/сохранение/экспорт синхронно; адаптер удаляет эти поля и возвращает обычный `complete`-результат. `CreateTaskResult`/`TaskRecord`/`tasks/get|cancel|update` полностью работают для `apply_operations(background=true)`. Асинхронные file-задачи — расширение P8/P9.
4. **HTTP SSE — request-scoped и однопоточный.** `subscriptions/listen` по HTTP отдаёт SSE с `notifications/subscriptions/acknowledged` и закрывает поток (graceful closure), освобождая подписку на сервере; длительное прослушивание изменений через один HTTP-поток и параллельные POST-запросы не поддерживаются текущим последовательным `HttpServer`. По stdio подписки живут до отмены/EOF (P4). Пул потоков/keep-alive SSE — кандидат на P8/P9.
5. **Условные подтверждения консервативнее `16` §4.1.** Адаптер не читает ФС и не проверяет `is_modified`/существование файла: `save_document`/`export_*` с `overwrite=true`, `close_document` с `discard=true`, `open_document` с `allow_partial=true`/`recover_partial=true` требуют подтверждения всегда (при включённой политике). `overwrite=false` на существующий файл без подтверждения возвращает `FILE_EXISTS` от API. Это строже минимальных условий и безопаснее; уточнение условий возможно после появления файлового API-запроса «exists» без нарушения тонкости адаптера.
6. **Rate limiter — фиксированные окна в памяти экземпляра.** Счётчики живут в `McpServer` (на principal/процесс), окна 1 с/60 с по `app.now_ms()`; нет token-bucket/распределённого состояния, нет отдельного лимита на 401/соединения и нет семафора in-flight (последовательный HTTP-сервер и так обслуживает одно соединение за раз). При перезапуске адаптера счётчики сбрасываются.
7. **Токен HTTP только из env `PIXORA_MCP_TOKEN`.** Файловый/ACL-токен AppHost, ротация и отзыв токенов в рантайме не реализованы (появятся с AppHost в P8); в `HttpConfig` токен можно задать программно. Минимальная длина в CLI — 32 символа.
8. **Экспортные инструменты возвращают стандартный tool result.** `content[0]` — текстовый JSON и `structuredContent` с `output(s)` (файл/артефакт); дополнительные `resource_link`/`image` добавляются только у `get_document_preview` (как в P4). Это сохраняет parity и совместимо с клиентами, читающими `structuredContent`.
9. **Прочие ограничения P6 сохраняются:** синхронный экспорт, stored DEFLATE, PNG без 16-bit/Adam7, GIF только экспорт, ограничения ASE/tilemap, in-memory документы/артефакты — см. `P6_CORE_REPORT.md` §5 и `IADR-0007`.
10. **`apply_operations.idempotent` изменён на `false`** для соответствия аннотации `14` (`idempotentHint:false`; идемпотентность обеспечивается `idempotency_key`); поведение выполнения/идемпотентности API не менялось.

---

## 6. Проверки и бенчмарк B16

### 6.1. Smoke-бенчмарк B16 (`p7_benchmarks.rs`, ignored)

Команда: `cargo test -p pixora-mcp --test p7_benchmarks -- --ignored --nocapture`.
Условия: debug test profile, Windows, `BenchHarness::with_update_baselines(..., false)`, без CI-порогов; числа зависят от окружения.

| Замер | iterations | min, нс | median, нс | p95, нс | mean, нс |
|---|---:|---:|---:|---:|---:|
| `p7_b16_direct_api_draw_pixel_64x64` | 100 | 310 400 | 666 000 | 1 491 200 | 775 851 |
| `p7_b16_stdio_handle_line_draw_pixel_64x64` | 100 | 488 300 | 820 100 | 1 666 900 | 969 411 |
| `p7_b16_http_handler_draw_pixel_64x64` | 100 | 513 800 | 837 000 | 1 747 000 | 974 781 |
| `p7_b16_stdio_tools_list_59` | 60 | 13 086 200 | 14 008 200 | 16 091 800 | 14 226 966 |
| `p7_b16_http_tools_list_59` | 60 | 17 424 800 | 18 659 900 | 20 679 500 | 18 816 578 |

Наблюдения: адаптер добавляет к `draw_pixel` ~23% median-латентности поверх прямого API (stdio `handle_line`) и ~26% через HTTP handler (включая проверку Host/Origin/заголовков/токена и парсинг тела); разница stdio/HTTP в пределах шума. `tools/list` 59 инструментов — доминирует сериализация крупных JSON Schema (каждый inputSchema несёт общие `$defs`); HTTP добавляет ~33%. Возможная оптимизация — кэширование сериализованного каталога/сокращение дублирования `$defs` — кандидат на P9.

### 6.2. Итоговые проверки

- `cargo fmt --all -- --check` — чисто.
- `cargo clippy --workspace --all-targets --locked -- -D warnings` — чисто.
- `cargo test --workspace --all-targets --locked` — **393 passed, 0 failed, 8 ignored** (P6: 375/7; +18 P7-тестов: lib +1, `p7_catalog` +4, `p7_parity` +1, `p7_security` +7, `p7_http` +5; +1 ignored `p7_benchmarks`).
- `cargo doc --workspace --no-deps --locked` — без ошибок.
- `.\scripts\check.ps1` — **All checks passed** (включая archtests 9/9).
- `pixora-mcp`: **40 passed + 2 ignored** (`p7_benchmarks`/`p4_benchmarks`); `pixora-archtests`: **9/9**; внешние зависимости не добавлялись, `pixora-core` dependency-free.

---

## 7. Следующий шаг

P8 — Desktop UI (`21_DEVELOPMENT_ROADMAP.md` §P8): UI поверх `PixoraApp` in-process, AI Activity, встроенный loopback HTTP-endpoint/attached-режим с AppHost (переиспользуя `pixora-mcp::http`), интеграция подписок/задач; P9 — hardening, legacy-слой (при необходимости), оптимизации B16/B1–B17. См. `Documentation/Implementation/README.md`.
