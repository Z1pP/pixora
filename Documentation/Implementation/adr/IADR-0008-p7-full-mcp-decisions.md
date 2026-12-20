# IADR-0008. Решения этапа P7: Full MCP

- **Статус:** Accepted (19.12.2026)
- **Область:** `pixora-mcp` (`catalog.rs`, `server.rs`, `http.rs`, `main.rs`, `lib.rs`, `jsonrpc.rs`), `pixora-archtests` (исключение `std::net` только для `http.rs`), тесты `p7_*`/`p4_*`
- **Связанные документы:** [`P7_PLAN.md`](../P7_PLAN.md), [`P7_CORE_REPORT.md`](../P7_CORE_REPORT.md), `Documentation/Architecture/13_MCP_ARCHITECTURE.md`, `14_MCP_TOOLS_SPECIFICATION.md`, `15_MCP_RESOURCES_PROMPTS.md`, `16_MCP_SECURITY.md`, `19_TESTING_ARCHITECTURE.md`, `21_DEVELOPMENT_ROADMAP.md` (§P7)
- **Связанные IADR:** IADR-0001 (стек/нулевые зависимости), IADR-0004 (Application API/scopes/аудит/артефакты), IADR-0005 (P4 MCP: протокол, MRTR, Tasks, resources/prompts), IADR-0006 (рендер/анимация P5), IADR-0007 (файловый слой/экспорт P6)

---

## 1. Контекст

P4 оставил `pixora-mcp` вертикальным срезом из 22 инструментов с stdio-транспортом, MRTR-подтверждениями только для `delete_layer`/`erase_area`, ресурсами/подписками/6 промптами и Tasks extension для `apply_operations`. P7 требует полный каталог 59 инструментов по `14`, полный протокол `2026-07-28`, Streamable HTTP (loopback, bearer, Origin/Host, JSON/SSE, без сессий/GET), rate limit/квоты, проверку подтверждений для всех destructive и условных операций, workspace root, docs-as-code тесты, parity всех 59 инструментов и B16. Ограничения: нулевые внешние зависимости, `#![forbid(unsafe_code)]`, `pixora-mcp` зависит только от `pixora-app` + `pixora-observability` (dev — `pixora-testkit`), не импортирует `pixora-core` и не выполняет файловый I/O.

Степени свободы: как встроить 37 новых инструментов без дублирования/рассинхронизации схем; как обрабатывать условно-destructive операции без чтения ФС адаптером; как совместить `confirm`-политики с API P6; где и как считать rate limit; как реализовать HTTP/SSE на std без асинхронного рантайма; какую часть attached/legacy-слоёв реализовать при отсутствии отдельного AppHost/Desktop (P8).

---

## 2. Принятые решения

### 2.1. Единый каталог 59 инструментов и docs-as-code

- `ToolDef` остаётся единственным источником имени/схем/аннотаций/scopes/task-capable. 37 новых инструментов описаны вручную по `14`; каталог сортируется по `TOOL_ORDER` (59 имён в порядке спецификации), поэтому порядок `tools/list` детерминирован и не зависит от порядка push.
- `CATALOG_VERSION` обновлён на `p7-full-1`; курсоры `tools/list` привязаны к версии каталога и хэшу scopes.
- Схемы сохраняют строгий `additionalProperties:false`, общие `$defs` (добавлен `Direction`), явные bounds/описания; `begin_transaction`/`apply_operations` получили `task_id`; `apply_operations.idempotent=false` по `14` (`idempotentHint:false`, идемпотентность — через `idempotency_key`).
- Условно-destructive инструменты (`open_document`, `close_document`, `save_document`, `export_*`) получили необязательное поле `confirm` (default false), отсутствующее в таблицах `14`, — это адаптерное расширение для политики `explicit_arg`. Docs-as-code тест `p7_catalog` разрешает ровно это отличие и сверяет имена, порядок, аннотации, properties и required с `14`, а также 8 шаблонов ресурсов и 6 промптов с `15`.
- `open_document.options` остаётся открытым объектом (`additionalProperties:true` по `14`), но адаптер проверяет ключи по whitelist (`allow_partial`, `recover_partial`, `keep_groups`, `import_tilemaps`, `preserve_indexed`, `background`) и возвращает `INVALID_ARGUMENT` с `field="options.<key>"` для неизвестных — иначе API молча игнорировал бы опечатки.
- `set_foreground_color`/`set_background_color` в API требуют `documents:read` (меняют только контекст), но в каталоге гейтятся `documents:write`, чтобы viewer оставался строго read-only (14 инструментов); exporter получает 19 (14 read + 5 `export_*`), artist — 59.

### 2.2. Подтверждения: статические и условные, без обхода elicitation

- Введены два класса: **статические** (`delete_layer`, `delete_frame`, `delete_selection_content`, `erase_area`, `remove_palette_color`) — требуют подтверждения всегда; **условные** — `open_document` при `options.allow_partial` или `options.recover_partial`, `close_document` при `discard=true`, `save_document`/`export_*` при `overwrite=true`.
- `needs_confirmation(tool, args)` не смотрит на `confirm`; в режиме `elicitation` `confirm=true` не обходит MRTR (без capability — `NEEDS_CONFIRMATION`/`elicitation_unsupported`).
- В `explicit_arg` подтверждением считается `confirm=true`; для `close_document` дополнительно `discard=true` (по `16` §4.3). `deny` запрещает все destructive/условные; `disabled` выполняет без подтверждения.
- **Консервативная проверка условий:** адаптер не читает ФС и не запрашивает состояние документа для проверки `is_modified`/существования файла; `overwrite=true`, `discard=true`, `allow_partial/recover_partial=true` требуют подтверждения всегда. Это строже `16` §4.1 (где перезапись/удаление несохранённого/частичное восстановление требуют подтверждения только при реальном риске), но исключает TOCTOU и файловый I/O в адаптере; `overwrite=false` на существующий файл без подтверждения возвращает `FILE_EXISTS` от API. `close_document` без `discard=true` и без изменений не требует подтверждения.
- `prepare_api_args` при `Proceed`: статическим destructive ставит `confirm=true` (нужно API для `delete_layer`/`delete_frame`); у условных удаляет `confirm`, `background_task` и `background` (`save_document`), чтобы адаптерные поля не попадали в API и parity не зависел от них. `options_for_tool` переносит `task_id` из аргументов в `OriginMeta.task_id` (origin/аудит/история).
- `requestState`/`inputResponses` разрешены только для вызовов, где `needs_confirmation=true`; иначе tool error `INVALID_ARGUMENT`.

### 2.3. Rate limit: фиксированные окна в адаптере

- Общий лимит `requests_per_second` проверяется в `handle_value` до dispatch (только JSON-RPC-запросы с `id`, не уведомления): при превышении — JSON-RPC `-32000` с `data.code="RATE_LIMITED"`, `retry_after_ms`, `retryable:true`, `details.scope="requests_per_second"`.
- Категорийные лимиты (`Mutations` — не-read-only инструменты кроме export/preview; `Exports` — `export_*`; `Previews` — `get_document_preview`) проверяются в `handle_tools_call` после валидации/подтверждения перед исполнением: tool execution error `RATE_LIMITED` с `retryable:true` и `details {category, scope:"rate", limit, retry_after_ms}`; отклонённый вызов не расходует квоту и не меняет документ.
- Окна фиксированные (1 с / 60 с) по `app.now_ms()`; состояние — в `McpServer::rate_state` (на экземпляр/principal/процесс). Это простая детерминированная модель без фоновых таймеров; при перезапуске счётчики сбрасываются.
- HTTP-слой распознаёт транспортный `RATE_LIMITED` в выводе `handle_value` и возвращает `429 Too Many Requests` + `Retry-After` (ceil `retry_after_ms/1000`, минимум 1); tool-level `RATE_LIMITED` остаётся HTTP 200 с `isError:true`.

### 2.4. Streamable HTTP на std без внешних зависимостей

- Новый модуль `crates/pixora-mcp/src/http.rs`; archtest `mcp_sources_stay_a_thin_adapter_without_core_or_file_io` смягчает запрет `std::net` **только** для `http.rs`; запреты `pixora_core`, `std::fs`, `std::process::Command` и др. сохранены для всех файлов. CLI-адрес bind валидируется через `http::validate_loopback_bind`, чтобы `main.rs` не импортировал `std::net`.
- `handle_http_request` — чистая функция над `&HttpRequest`; TCP-сервер (`HttpServer`) реализует ручной парсинг HTTP/1.1 (заголовки/Content-Length/лимиты/таймауты), последовательный accept loop и `serve_one` для тестов. Bind допускается только на `127.0.0.1`/`::1`.
- Проверки: путь только `/mcp`, метод только `POST` (404/405), `Host` и `Origin` только loopback/allowlist (403, без CORS-заголовков), `Mcp-Session-Id`/`Last-Event-ID` запрещены (400), `Content-Type: application/json*` (415), лимиты тела/заголовков (413/431), `MCP-Protocol-Version`/`Mcp-Method`/`Mcp-Name` согласованы с телом (400), bearer constant-time (401 + `WWW-Authenticate: Bearer`), исключение — `server/discover` без токена согласно `13` §5.2/`16` §9.2.
- Ответ: `202` с пустым телом для уведомлений; JSON для одиночного ответа; SSE (`event: message`/`data: <json>`) при `Accept: text/event-stream` без `application/json`, при >1 сообщениях (progress + response) и всегда для `subscriptions/listen`. SSE request-scoped: после формирования ответа сервер закрывает поток и освобождает подписку (`notifications/cancelled`), чтобы последовательные HTTP-запросы не исчерпывали `max_subscriptions`.
- Заголовки ответов: `Content-Type`, `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`, `Content-Length`; для 405 — `Allow: POST`, для 429 — `Retry-After`, для 401 — `WWW-Authenticate: Bearer`; `Access-Control-Allow-Origin` не выставляется никогда.
- CLI: `--transport http` запускает headless HTTP-сервер; токен только из env `PIXORA_MCP_TOKEN` (≥32 символа), проверяется до bind, не пишется в логи/ответы; `--bind` только loopback, `--port 0` — ephemeral с записью фактического порта в `server_started`.

### 2.5. Workspace root в адаптере

- `McpServer::with_secret_and_logger` применяет `config.workspace_root` через `PixoraApp::set_workspace_root` (ошибка логируется `workspace_root_rejected`); CLI дополнительно настраивает root в `build_app` до старта сервера и завершает процесс с exit 2 при ошибке. Это делает `--workspace` функциональным для `open_document`/`save_document`/`export_*`, не добавляя файлового I/O в адаптер.

### 2.6. Осознанные ограничения и отложенные части

- **Attached-режим и встроенный endpoint AppHost** отложены до P8: отдельного процесса AppHost/Desktop ещё нет; `--attach`/`--instance` отклоняются с exit 2; `http.rs` спроектирован transport-independent для повторного использования в AppHost.
- **Legacy `2025-11-25`** не реализован: флаг распознаётся и возвращает явную ошибку; modern-путь не зависит от legacy. `13` §8.3 допускает выключенный по умолчанию опциональный слой; полноценный legacy-shim (initialize/сессии/GET SSE) — отдельная задача P9 при необходимости.
- **Фоновые Tasks для файловых/экспортных операций** не создаются: API P6 синхронен; поля `background_task`/`background` принимаются схемами и снимаются адаптером; Tasks extension полностью работает для `apply_operations(background=true)`.
- **HTTP SSE** не поддерживает долгоживущие потоки и параллельные соединения: `HttpServer::serve` последовательный, SSE закрывается после ответа; подписки по stdio сохраняют долгоживущую семантику P4.
- **TLS/удалённый доступ/OAuth/CORS** не поддерживаются (loopback v1.0); токен-файл/ACL/ротация — с AppHost в P8.

### 2.7. Тесты и B16

- Docs-as-code тесты читают `14`/`15` через `include_str!` и сверяют каталог/шаблоны/промпты без внешних зависимостей.
- Parity-сценарий поднимает два независимых `McpTest` (API-эталон и MCP-адаптер) с `ConfirmationPolicy::Disabled` и отдельными `TempWorkspace`, проходит все 59 инструментов и сравнивает `structuredContent`/`content`/`isError`; покрытие проверяется по множеству имён (59/59).
- HTTP проверяется на трёх уровнях: чистый handler, реальный TCP roundtrip (`serve_one`) и реальный процесс CLI с `--port 0`/env-токеном.
- B16 (`p7_benchmarks.rs`, ignored) фиксирует direct API / stdio / HTTP для `draw_pixel` и `tools/list` 59; числа — в `P7_CORE_REPORT.md` §6.1 (debug-профиль, без CI-порогов).

---

## 3. Последствия и ограничения

1. Каталог и `TOOL_ORDER` должны обновляться синхронно; `p7_catalog` падает при любом расхождении с `14`, `catalog_len()` остаётся 59.
2. Условные инструменты имеют адаптерное поле `confirm`, отсутствующее в `14`; клиенты, Strict-валидирующие схемы против `14`, увидят его как необязательное расширение. Альтернатива — не принимать `confirm` для условных операций — отвергнута, так как `explicit_arg` должен работать без elicitation.
3. Консервативные подтверждения могут запрашивать подтверждение перезаписи даже для нового файла и `discard` для немодифицированного документа; это осознанный компромисс в пользу безопасности и тонкости адаптера.
4. Rate limit — локальный для экземпляра; при нескольких адаптерах/HTTP-клиентах к одному AppHost (P8) потребуется общий limiter в AppHost.
5. `http.rs` — единственный модуль `pixora-mcp`, импортирующий `std::net`; archtest это фиксирует. При добавлении сети в других модулях тест упадёт.
6. HTTP-сервер последовательный: один медленный клиент блокирует accept на время таймаута (10 с); для Desktop endpoint в P8 потребуется пул потоков/неблокирующий цикл.
7. `--legacy-compat`/`--attach`/`--instance` сейчас всегда ошибка exit 2; в P8/P9 поведение будет заменено реализацией без изменения modern-контракта.

---

## 4. Рассмотренные альтернативы

- **Генерировать `ToolDef` из JSON-схем `14` во время сборки** — отклонено: усложняет сборку/нулевые зависимости и не покрывает аннотации/scopes/семантику; вместо этого docs-as-code тест в `p7_catalog` сверяет рантайм-каталог с `14`/`15`.
- **Дублировать каждый инструмент как отдельный обработчик** — отклонено: нарушает принцип «один инструмент = один вызов `PixoraApp::execute`»; адаптер остаётся тонким, а P7-тесты доказывают parity всех 59.
- **Определять `close_document(discard)`/`overwrite` по состоянию ФС/документа** — отклонено на P7: требует файлового I/O или нового API-запроса в адаптере; выбрана консервативная проверка аргументов, уточнение — после появления `exists`/`is_modified`-запроса или в AppHost P8.
- **Считать rate limit в API (`PixoraApp`)** — отклонено: лимиты MCP-адаптера (per-principal/запросы/категории) относятся к адаптеру и должны возвращать MCP-форму `RATE_LIMITED`; API-лимиты (размеры/квоты) остаются в API.
- **Внешний HTTP-крейт (hyper/axum/tiny_http)** — отклонено: нарушает нулевые зависимости/offline-сборку; ручной HTTP/1.1 для loopback достаточен и полностью покрыт тестами.
- **Асинхронный Tokio-сервер/долгоживущие SSE** — отложено: тянет внешние зависимости и усложняет модель; request-scoped SSE + graceful closure закрывает DoD P7, полноценный пул потоков/AppHost endpoint — P8.
- **Реализовать legacy `2025-11-25` и attached RPC в P7 без AppHost** — отклонено на этом этапе: ценность без Desktop/AppHost низкая, а объём/риски высоки; зафиксировано как явное ограничение с сохранением modern-контракта и независимости слоёв.
- **Создавать задачи для экспорта/импорта в адаптере** — отклонено: API синхронен, фиктивные TaskRecord вводили бы в заблуждение; поля `background_task`/`background` принимаются и снимаются, Tasks extension работает для `apply_operations`.
- **Разрешать `std::net` во всех файлах `pixora-mcp`** — отклонено: archtest точечно разрешает только `http.rs`, сохраняя запрет сети в остальном адаптере.
- **Возвращать `resource_link`/`image` для экспортных инструментов** — отложено: ломает parity-форму `content[0]` и не требуется `14`; preview сохраняет `image`+`resource_link`.

---

## 5. Статус и связанные документы

- **Статус:** Accepted; решения реализованы и покрыты тестами P7 (см. [`P7_CORE_REPORT.md`](../P7_CORE_REPORT.md)).
- **Пересмотр:** P8 — attached RPC/обнаружение экземпляра, встроенный HTTP-endpoint AppHost, пул потоков/долгоживущие SSE, общий rate limiter, UI-подтверждения; P9 — legacy-слой (при необходимости), оптимизация `tools/list`/B16, hardening. Изменения оформлять новым IADR со ссылкой `Supersedes`/`Amends`.
