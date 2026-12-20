# План этапа P7 — Full MCP

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P7-01…P7-07 закрыты; отчёт — [`P7_CORE_REPORT.md`](P7_CORE_REPORT.md))
- **Основание:** [`../Architecture/21_DEVELOPMENT_ROADMAP.md`](../Architecture/21_DEVELOPMENT_ROADMAP.md) (§P7), `13_MCP_ARCHITECTURE.md`, `14_MCP_TOOLS_SPECIFICATION.md`, `15_MCP_RESOURCES_PROMPTS.md`, `16_MCP_SECURITY.md`, `19_TESTING_ARCHITECTURE.md` (§5–6)
- **Предусловие:** P6 завершён (см. [`P6_CORE_REPORT.md`](P6_CORE_REPORT.md))
- **Итог:** фактические контракты, отклонения и ограничения — в [`P7_CORE_REPORT.md`](P7_CORE_REPORT.md) §4–5 и [`IADR-0008`](adr/IADR-0008-p7-full-mcp-decisions.md).

---

## 1. Цель и границы этапа

**Цель:** довести `pixora-mcp` до полной спецификации MCP `2026-07-28`: каталог из 59 инструментов, полный протокол (`server/discover`, `tools/*`, `resources/*`, `prompts/*`, `subscriptions/listen`, progress/cancel, MRTR, Tasks extension), stdio и loopback Streamable HTTP, безопасность/подтверждения/rate limit/аудит, docs-as-code тесты, parity MCP ↔ API для всех 59 инструментов и smoke-бенчмарк B16.

**Входит в P7:**

- **Каталог 59 инструментов:** 55 уникальных инструментов ТЗ + `apply_operations`, `get_history`, `get_task_status`, `cancel_task`; схемы/аннотации/scopes по `14`; `outputSchema`; детерминированный порядок; фильтрация профилями `viewer` (14), `artist` (59), `exporter` (19); `tools/list` пагинация 50/100, `ttlMs`, `cacheScope`; docs-as-code проверки против `14` и `15`.
- **Подтверждения:** статические destructive (`delete_layer`, `delete_frame`, `delete_selection_content`, `erase_area`, `remove_palette_color`) и условные (`open_document` с `options.allow_partial`/`recover_partial`; `save_document`/`export_*` с `overwrite=true`; `close_document` с `discard=true`); режимы `elicitation`/`explicit_arg`/`disabled`/`deny`; MRTR с HMAC `requestState`; `confirm=true` не обходит elicitation; adapter-only поля (`confirm`, `background_task`, `background`) не передаются в API условных инструментов; `task_id` из аргументов попадает в `origin`.
- **Rate limit/квоты:** общий лимит запросов/с (`requests_per_second`) как JSON-RPC ошибка `-32000`/`RATE_LIMITED` с `retryable` и `retry_after_ms`; лимиты категорий (`mutations_per_minute`, `exports_per_minute`, `previews_per_minute`) как tool execution error `RATE_LIMITED` (`retryable:true`, `details {category, scope:"rate", limit, retry_after_ms}`); HTTP 429 + `Retry-After` для транспортного лимита.
- **Workspace root:** `ServerConfig.workspace_root` применяется к `PixoraApp` в `McpServer`; CLI `--workspace <dir>` реально настраивает writable root; ошибки настройки возвращаются в stderr без утечки секретов.
- **Streamable HTTP (modern):** `src/http.rs` — `HttpConfig`, `HttpRequest`, `HttpResponse`, `HttpServer`, чистый `handle_http_request` + loopback TCP-сервер; только `POST /mcp`; JSON или request-scoped SSE (`Accept: text/event-stream`, multi-output, `subscriptions/listen`); bearer-токен constant-time (кроме опционального `server/discover`); `Host`/`Origin` проверки (loopback/allowlist, без CORS); `MCP-Protocol-Version`/`Mcp-Method`/`Mcp-Name`; запрет `Mcp-Session-Id`/`Last-Event-ID`/GET; лимиты тела/заголовков; статусы 200/202/400/401/403/404/405/413/415/429/431; `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`.
- **CLI:** `--transport stdio|http`, `--bind 127.0.0.1|[::1]`, `--port 0..65535`, `PIXORA_MCP_TOKEN` (≥32 символов, не логируется, не принимается из argv/query), headless HTTP-режим; `--workspace` применяется; `--legacy-compat`/`--attach`/`--instance` явно отклоняются (см. ограничения).
- **Тесты P7:** `p7_catalog.rs`, `p7_parity.rs`, `p7_security.rs`, `p7_http.rs`, `p7_benchmarks.rs` (ignored); обновление ожиданий `p4_protocol.rs`/`p4_stdio.rs` (59/14 инструментов, новая CLI-семантика); archtest: `std::net` разрешён только в `crates/pixora-mcp/src/http.rs`, запреты `std::fs`/`std::process::Command`/`pixora-core` сохранены.
- **Документация:** `P7_PLAN.md`, `P7_CORE_REPORT.md`, `adr/IADR-0008-p7-full-mcp-decisions.md`; обновление `Documentation/Implementation/README.md` и корневого `README.md`.

**Не входит в P7 (зафиксировано в отчёте и IADR-0008):**

- attached-режим (`--attach`/`--instance`, локальный RPC через pipe/UDS, обнаружение экземпляра AppHost) и встроенный HTTP-endpoint в AppHost/Desktop — появятся вместе с AppHost/Desktop в P8; в P7 используется встроенный headless-сервер;
- legacy-слой `2025-11-25` (initialize/сессии/GET SSE/server-initiated requests) — флаг явно выключен; modern `2026-07-28` — единственный поддерживаемый протокол;
- фоновые Tasks для `open_document`/`save_document`/`export_*` (API P6 синхронный; поля `background_task`/`background` принимаются и не передаются в API; `CreateTaskResult`/TaskRecord реализованы для `apply_operations(background=true)`);
- долгоживущие SSE-потоки HTTP и параллельные соединения (HTTP-сервер последовательный; SSE request-scoped, закрывается gracefully после ответа; `subscriptions/listen` освобождает подписку);
- точные условия подтверждения по состоянию файла/документа (адаптер не читает ФС: `overwrite=true`/`discard=true`/`allow_partial` требуют подтверждения всегда — строже `16` §4.1).

---

## 2. Задачи

### P7-01. Каталог 59 инструментов и единый `ToolDef`

- Расширить `crates/pixora-mcp/src/catalog.rs` до 59 инструментов в порядке `14`; добавить общие `$defs` (`Direction`), `confirm` для условно-destructive инструментов, `task_id` для `begin_transaction`/`apply_operations`; `apply_operations.idempotent=false` по аннотации `14`; canonical order сортировкой по `TOOL_ORDER`.
- Обновить `CATALOG_VERSION` (`p7-full-1`), модульные тесты каталога; проверить `inputSchema`/`outputSchema`/annotations/required, отсутствие дубликатов.

### P7-02. Подтверждения, policy и валидация адаптера

- В `server.rs`: `statically_destructive`, `needs_confirmation`, `prepare_api_args`, `validate_adapter_arguments` (`open_document.options` whitelist).
- В `handle_tools_call`: подтверждение только при необходимости; `requestState`/`inputResponses` принимаются только для требующих подтверждения вызовов; при `Proceed` адаптерные поля удаляются, статическим destructive ставится `confirm=true` для API; `options_for_tool` пробрасывает `task_id` в `origin`.
- Сообщения подтверждений для `delete_frame`, `delete_selection_content`, `remove_palette_color`, `close_document`, `open_document`, `save_document`/`export_*`.

### P7-03. Rate limit и квоты

- В `McpServer` — `RateState`; `check_request_rate` в `handle_value` (фиксированное окно 1 с по `app.now_ms()`); JSON-RPC ошибка `-32000` с `data.code="RATE_LIMITED"`, `retryable`, `retry_after_ms`.
- `check_category_rate`/`rate_category` перед исполнением инструмента: `mutations` (не-read-only, кроме export/preview), `exports` (`export_*`), `previews` (`get_document_preview`); tool execution error `RATE_LIMITED` с деталями и `retryable:true`; отклонённый вызов не меняет документ.
- HTTP-слой: транспортный `RATE_LIMITED` → `429 Too Many Requests` + `Retry-After`; tool-level `RATE_LIMITED` остаётся HTTP 200 с `isError:true`.

### P7-04. Workspace root и Streamable HTTP + CLI

- `ServerConfig.workspace_root` применяется в `McpServer::with_secret_and_logger` (с логом `workspace_root_rejected` при ошибке); CLI дополнительно проверяет/устанавливает root до запуска сервера.
- Реализовать `crates/pixora-mcp/src/http.rs`: парсинг HTTP/1.1 (заголовки/Content-Length/лимиты), loopback bind/`bind_loopback`, `handle_http_request`, SSE-формирование, статусы/ошибки, TCP accept loop (`serve_one`/`serve`), тесты модуля.
- `main.rs`: `--transport http`, `--bind`, `--port`, токен из env, проверка loopback/длины токена, логирование `server_started` без токена; `--workspace` реально применяется; archtest исключительно для `http.rs` разрешает `std::net`.

### P7-05. Тесты P7

- `p7_catalog.rs`: docs-as-code по `14` (имена/порядок/аннотации/properties/required), docs-as-code по `15` (8 шаблонов ресурсов, 6 промптов), профили `viewer`/`artist`/`exporter`, `--read-only`, пагинация 50/100.
- `p7_parity.rs`: сценарий, вызывающий все 59 инструментов через `tools/call` и напрямую через API на двух идентичных приложениях с независимыми workspace roots; сравнение `isError`, `content`, `structuredContent` (с `meta.tool` и preview-спецобработкой); проверка покрытия 59/59.
- `p7_security.rs`: условные destructive подтверждения (export/save/open/close), `confirm=true` не обходит elicitation, decline/accept, новые статические destructive, режимы `explicit_arg` (включая `close_document` с `discard=true`), `deny`, `disabled`; rate limits (requests/mutations/exports/previews); path traversal/абсолютные пути/UNC/отсутствие root/неизвестные `open_document.options`; scopes viewer/exporter; prompt injection в данных не меняет policy.
- `p7_http.rs`: 401/403/404/405/413/415/400/429, bearer (включая query-token), Host/Origin/allowlist, заголовки протокола/метода/имени, `Mcp-Session-Id`/`Last-Event-ID`, SSE (single/multi/progress/`subscriptions/listen` + освобождение подписки), реальный TCP roundtrip/401, отказ non-loopback bind, CLI HTTP (env token, ошибки, лог без токена, живой запрос).
- `p7_benchmarks.rs`: ignored B16 — direct API, stdio `handle_line` draw_pixel, HTTP handler draw_pixel, `tools/list` 59 через stdio и HTTP.
- Обновить `p4_protocol.rs`/`p4_stdio.rs` под 59 инструментов, 14 read-only и новую CLI-семантику.

### P7-06. Документация, IADR, README

- `P7_PLAN.md`, `P7_CORE_REPORT.md`, `IADR-0008`; обновить `Documentation/Implementation/README.md` и корневой `README.md` (статус, структура, команды, ограничения).

### P7-07. Финальные проверки

- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc --workspace --no-deps --locked`, `.\scripts\check.ps1`; ручной прогон `p7_benchmarks -- --ignored --nocapture` для фиксации чисел B16.

---

## 3. DoD P7 (фактическое закрытие)

1. **Каталог и docs-as-code:** 59 инструментов в порядке `14`, схемы/аннотации/required совпадают с `14` (кроме добавленного `confirm` у условно-destructive), 8 шаблонов и 6 промптов совпадают с `15` — закрыто (`p7_catalog.rs`).
2. **Parity:** все 59 инструментов вызваны через MCP и сопоставлены с прямым API — закрыто (`p7_parity.rs`, 59/59).
3. **Реальные транспорты:** stdio (P4-тесты + `p4_stdio`) и loopback HTTP (чистый handler, реальный TCP, реальный процесс `pixora-mcp --transport http`) — закрыто (`p7_http.rs`); SSE request-scoped и `subscriptions/listen` закрываются gracefully.
4. **Безопасность:** подтверждения/MRTR для всех destructive и условных операций, политики `explicit_arg`/`deny`/`disabled`, rate limits, path traversal/root-jail, scopes, prompt injection — закрыто (`p7_security.rs`, `p4_security.rs`).
5. **Tasks/MRTR/подписки:** жизненные циклы P4 сохранены (`p4_tasks.rs`, `p4_resources.rs`, `p4_security.rs`); фоновые задачи файловых/экспортных операций — явное ограничение (см. §1).
6. **B16:** smoke-замеры stdio/HTTP/каталога сняты и зафиксированы в `P7_CORE_REPORT.md` §6.
7. **Ограничения:** attached RPC/AppHost endpoint, legacy-слой, фоновые file-export задачи и долгоживущие SSE явно задокументированы в `P7_CORE_REPORT.md` §5 и `IADR-0008`.
8. **Проверки:** `fmt`, `clippy -D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc`, `scripts/check.ps1` — зелёные; archtests 9/9.

---

## 4. Риски и меры

| Риск | Влияние | Мера |
|---|---|---|
| Расхождение каталога и `14` | Агент видит неверные схемы | Docs-as-code тест сравнивает имена/порядок/аннотации/properties/required; `TOOL_ORDER` — единственный источник порядка |
| Условные destructive обходятся `confirm=true` | Потеря данных/перезапись без согласия | `needs_confirmation` не зависит от `confirm`; Elicitation всегда требует MRTR; `explicit_arg` включает `confirm=true` только при политике |
| Секреты в логах/ответах | Утечка bearer-токена | Токен только из env, не логируется; 401 без эха токена; CLI-тест проверяет отсутствие токена в stderr |
| DNS rebinding/CSRF | Доступ к loopback endpoint | Bind только loopback; проверка `Host`/`Origin`; без CORS; `Mcp-Session-Id`/GET запрещены |
| DoS большими телами/запросами | Исчерпание ресурсов | Лимиты тела/заголовков (413/431), таймауты сокета, rate limits с `Retry-After`, лимиты API |
| `../`/абсолютные пути через MCP-файлы | Выход за root | Валидация схем + root-jail API; тесты `../`, `C:\`, `/etc`, UNC, отсутствие root; ошибки без абсолютного root |
| Параллельные parity-приложения расходятся по ID | Ложные падения/скрытые баги | Детерминированные ID/часы, идентичная последовательность вызовов, отдельные temp roots |
| Однопоточный HTTP/SSE | Блокировки при долгих потоках | Request-scoped SSE с graceful close; ограничение задокументировано, перенос на пул потоков/AppHost — P8/P9 |

---

## 5. Ссылки

- Отчёт: [`P7_CORE_REPORT.md`](P7_CORE_REPORT.md)
- Решения: [`adr/IADR-0008-p7-full-mcp-decisions.md`](adr/IADR-0008-p7-full-mcp-decisions.md)
- Предыдущий этап: [`P6_CORE_REPORT.md`](P6_CORE_REPORT.md), [`IADR-0007`](adr/IADR-0007-p6-file-format-engine-decisions.md)
- Следующий этап: P8 — Desktop UI (`21_DEVELOPMENT_ROADMAP.md`)
