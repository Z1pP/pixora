# ADR-0010. MCP-архитектура, ревизия `2026-07-28`, транспорты и handles

- **Статус:** Accepted
- **Дата:** 19.12.2026
- **Область:** MCP, Adapters, Security
- **Связанные документы:** `13_MCP_ARCHITECTURE.md`, `14_MCP_TOOLS_SPECIFICATION.md`, `15_MCP_RESOURCES_PROMPTS.md`, `16_MCP_SECURITY.md`, `12_APPLICATION_API.md`, `21_DEVELOPMENT_ROADMAP.md`
- **Связанные ADR:** ADR-0005 (транзакции/TTL/идемпотентность), ADR-0009 (API/AppHost), ADR-0011 (UI↔MCP), ADR-0015 (preview), ADR-0016 (расширяемость)
- **Внешняя база:** открытая спецификация Model Context Protocol, ревизия `2026-07-28` (stateless-архитектура, `server/discover`, `tools/resources/prompts`, `subscriptions/listen`, MRTR, progress/cancellation, Streamable HTTP без сессий, stdio) и расширение Tasks (`io.modelcontextprotocol/tasks`); предыдущая ревизия `2025-11-25` — только для compatibility-слоя.

---

## 1. Контекст

MCP — ключевая особенность Pixora: AI-агенты должны создавать, редактировать и экспортировать пиксельную графику через стандартизированный протокол. Требования:

- MCP Server **не содержит собственной реализации графических операций** — только адаптер к Application API; не имеет доступа к внутренним структурам Core.
- Поддержка современных stateless-клиентов MCP (ревизия `2026-07-28`): протокольных сессий нет, каждый запрос самодостаточен и несёт `_meta` с версией и capabilities; `server/discover` обязателен.
- Транспорты: **stdio** (локальный MCP-хост запускает процесс) и **Streamable HTTP** (локальный loopback endpoint; один POST, JSON или request-scoped SSE; без GET-сессии/`Mcp-Session-Id`/`Last-Event-ID`).
- Долгие операции (массовые планы, экспорт) не должны держать вызов/соединение; нужны прогресс, отмена, устойчивость к переподключению (Tasks extension).
- Разрушительные операции и перезапись файлов требуют подтверждения пользователя (MRTR/`InputRequiredResult`, elicitation), а не серверных запросов к клиенту.
- Безопасность: агент не доверенный; никакого произвольного доступа к ФС/сети; локальная работа без обязательного интернета; bearer-токены/профили/scopes/roots/лимиты/аудит.
- Совместимость с существующими клиентами, которые ещё используют `2025-11-25`, не должна влиять на ядро и modern-путь.
- MCP-архитектура должна быть проверена **на раннем этапе** (P4) минимальным вертикальным срезом.

---

## 2. Проблема

Как спроектировать MCP-адаптер и протокольную/транспортную обвязку, чтобы:

1. соответствовать современной stateless-ревизии MCP и корректно работать без серверных сессий;
2. обеспечить доступ ко всем операциям Pixora через Application API без дублирования логики;
3. поддерживать stdio и Streamable HTTP с единой семантикой;
4. корректно обрабатывать межвызовное состояние (документы, транзакции, задачи, контексты, артефакты) без протокольных сессий;
5. поддержать долгие операции, подтверждения и подписки на изменения в stateless-модели;
6. обеспечить локальную безопасность и будущую совместимость с legacy-клиентами;
7. сохранить каталог инструментов управляемым и удобным для LLM?

---

## 3. Рассмотренные варианты

### Вариант A. Legacy-first `2025-11-25`: `initialize`, серверные сессии (`Mcp-Session-Id`), GET SSE, server-initiated requests

- **Преимущества:** совместимость с существующими клиентами; привычные механики.
- **Недостатки:** протокольные сессии и handshake противоречат актуальной stateless-архитектуре MCP; серверное состояние соединения (сессии, буферы событий, соответствие session↔principal) усложняет масштабирование/перезапуск; server-initiated requests заменены MRTR в актуальной ревизии; GET SSE/`Last-Event-ID` добавляют состояние и поверхность атаки. Отвергнуто как основа; сохраняется как опциональный compatibility-слой.

### Вариант B. Только stdio

- **Преимущества:** проще всего; локальный запуск хостом; нет сети/аутентификации HTTP.
- **Недостатки:** несколько клиентов/несколько агентов не могут подключиться к одному AppHost без множества процессов; MCP-клиенты/инструменты, умеющие только HTTP, не подключатся; встроенный endpoint Desktop невозможен; браузерные/внешние локальные клиенты — нет. Нужен как минимум ещё HTTP.

### Вариант C. Только Streamable HTTP

- **Преимущества:** один сервер для многих клиентов; единый endpoint.
- **Недостатки:** локальные MCP-хосты (IDE/чат-клиенты) обычно запускают stdio-серверы; stdio проще и безопаснее для Desktop-attached сценария (нет портов/токенов); headless-режим у MCP-хоста естественен со stdio. Нужны оба.

### Вариант D. Хранение межвызовного состояния в адаптере/соединении (in-memory сессии)

- **Преимущества:** простое обращение с «текущим документом/транзакцией» без явной передачи ID.
- **Недостатки:** противоречит stateless-модели; перезапуск адаптера/смена воркера теряет состояние; несколько соединений/процессов не разделяют состояние; скрытые зависимости в промптах/агентах; адаптер превращается в stateful-сервер. Отвергнуто.

### Вариант E. Тонкий stateless-адаптер `pixora-mcp` поверх Application API: modern `2026-07-28`, явные handles, stdio + loopback Streamable HTTP, Tasks extension, MRTR, legacy — отдельный shim (принято)

- **Суть:** адаптер — только транспорт/протокол/схемы/policy/маппинг; всё состояние — в `Pixora.AppHost` (через локальный RPC) или во встроенном AppHost (headless); межвызовные сущности — явные handle’ы (`document_id`, `transaction_id`, `task_id`, `context_id`, `artifact_id`; `"active"` — только alias с resolved ID); base-ревизия протокола `2026-07-28`; `server/discover`, `_meta` в каждом запросе, `tools/list|call`, `resources/*`, `prompts/*`, `subscriptions/listen` (acknowledged первым, `subscriptionId`), `notifications/progress`, `notifications/cancelled`, MRTR для подтверждений, Tasks extension для долгих операций; транспорты stdio и Streamable HTTP (modern: один POST `/mcp`, JSON или request-scoped SSE, без GET/сессий/Last-Event-ID, bearer, Origin/Host-проверки, заголовки `MCP-Protocol-Version`/`Mcp-Method`/`Mcp-Name`); legacy `2025-11-25` — опциональный shim (флаг, выключен по умолчанию); каталог инструментов курируемый (59: 55 из ТЗ + 4 вспомогательных), с пагинацией/кэшированием списка (`ttlMs`/`cacheScope`).
- **Преимущества:** соответствует актуальной спецификации и stateless-модели; перезапуск адаптера безопасен (handles живут в AppHost); одинаково работает для attached/headless; один код обработчиков для обоих транспортов; подтверждения без серверного состояния (AEAD `requestState`); долгие операции durable; тонкий адаптер гарантирует паритет с API/UI; локальная безопасность (loopback/bearer/ACL); курируемый каталог не раздувается; legacy-клиенты не влияют на ядро.
- **Недостатки:** каждый вызов должен передавать handle’ы (более многословные вызовы/промпты); `"active"`-alias требует аккуратности (рекомендуется явный ID); MRTR/`requestState` нужно реализовать/защитить (AEAD, TTL, привязка); Tasks/persistent handles/TTL добавляют сложность; два транспорта + legacy-слой = больше тестов; адаптер всё же содержит policy/схемы/маппинг (не «нулевой» код), нужно следить за тонкостью.

---

## 4. Принятое решение

### 4.1. Архитектура и ответственность

- **`pixora-mcp`** — тонкий адаптер: транспорт/фрейминг, протокол MCP (`server/discover`, `tools/*`, `resources/*`, `prompts/*`, `subscriptions/listen`, `notifications/*`, MRTR, Tasks), JSON Schema-валидация аргументов, маппинг MCP ↔ Application API, policy (principal/scopes/rate limits/подтверждения), аудит, формирование ответов (включая `image` content для preview и `resource_link`).
- Адаптер **не содержит** геометрии/растеризации/blend/истории/рендера/экспорта/файловой логики и **не хранит** документы/историю/транзакции/задачи/кэши; не импортирует Core; state-мутаций нет. Каждый handler — тонкая обёртка над одной/несколькими операциями API (массовые — через `apply_operations`).
- **Владелец состояния — `Pixora.AppHost`** (ADR-0009): документы, история, транзакции/lease, задачи (`TaskManager`/`TaskJournal`), контексты, артефакты, аудит, кэши. При attached-режиме адаптер подключается по локальному аутентифицированному RPC (per-user токен/ACL, только DTO API); при headless — AppHost встроен в процесс адаптера; встроенный loopback HTTP endpoint может подниматься самим AppHost (режим Desktop B).

### 4.2. Профиль протокола

- **Базовая ревизия — `2026-07-28`.** Каждый запрос несёт `_meta`: `io.modelcontextprotocol/protocolVersion`, `/clientInfo`, `/clientCapabilities`; неподдерживаемая версия → JSON-RPC ошибка с `supportedVersions`. Modern-режим не выполняет `initialize`/handshake.
- **Capabilities сервера:** `tools.listChanged`, `resources.subscribe` + `resources.listChanged`, `prompts.listChanged=false`, `extensions: {"io.modelcontextprotocol/tasks": {}}`; `serverInfo {name:"pixora-mcp", version}`; `instructions` — краткие правила для агента. Capabilities/набор инструментов могут зависеть от scopes principal’а (авторизация в запросе), но не от соединения.
- **`server/discover`** — обязателен; в HTTP может быть доступен без bearer (не раскрывает приватных данных).
- **`tools/list|call`:**
  - `tools/list`: пагинация (cursor/nextCursor), детерминированный порядок, страница 50 (max 100), `ttlMs`/`cacheScope` (`private` при фильтрации по scopes), `inputSchema` (JSON Schema 2020-12, `additionalProperties:false`, без P1-параметров), `outputSchema`, аннотации (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint:false`); неизвестные/P1-поля → `INVALID_ARGUMENT`.
  - `tools/call`: `resultType:"complete"`, `content` (текстовая копия JSON; для `get_document_preview` — `image` png + текст + опционально `resource_link`), `structuredContent = ResultEnvelope` API, `isError`; ошибки аргументов/домена → `isError:true` с `error {code, message, details?, retryable}` и теми же кодами, что в API; JSON-RPC protocol errors — только для неизвестного инструмента/структурно невалидных `params`/неподдерживаемой версии/внутренних сбоев.
- **`resources/*`:** `resources/list`, `resources/templates/list`, `resources/read` (`15`): JSON-ресурсы (сводка, слои, таймлайн, палитра, метаданные, история, workspace), PNG-превью, артефакты; алиасы `pixora://document/current...` резолвятся в явные `pixora://documents/doc_...` (resolved URI в ответе); ошибки несуществующего/невидимого ресурса — `-32602` (не пустой `contents`).
- **`prompts/list|get`:** 6 промптов-сценариев (`15` §6); только текст-инструкция, без бизнес-логики/доп. прав.
- **`subscriptions/listen`:** долгоживущий поток; `notifications/subscriptions/acknowledged` с `_meta["io.modelcontextprotocol/subscriptionId"]` первым сообщением; фильтры `toolsListChanged`, `resourcesListChanged`, `resourceSubscriptions`, `taskIds` (Tasks); сервер не шлёт незапрошенные типы; `notifications/resources/updated` (только по подписанным URI, после commit/undo/redo, не для staged), `notifications/resources/list_changed`, `notifications/tools/list_changed` (зарезервировано), `notifications/tasks` (опционально); graceful closure ответом на исходный запрос; переподключение = новая подписка.
- **`notifications/progress`** с `progressToken` из `_meta` запроса — прогресс в рамках запроса; **`notifications/cancelled`** от клиента — кооперативная отмена (CancelToken → откат незакоммиченного/остановка экспорта); сервер шлёт `notifications/cancelled` только для закрытия `subscriptions/listen` (по спецификации).
- **MRTR / `InputRequiredResult`:** для подтверждений destructive-операций/перезаписи/частичного импорта (и, при необходимости, уточнений): `resultType:"input_required"`, `inputRequests {confirm: {method:"elicitation/create", params:{mode:"form", message, requestedSchema}}}` (только если клиент заявил `elicitation`), `requestState` — AEAD/HMAC-токен (principal, метод, tool, args_digest, nonce, issued_at/expires_at, purpose); повтор с `params.inputResponses` + `requestState` и новым JSON-RPC id; проверка целостности/TTL/привязки/прав заново; decline/cancel → `CONFIRMATION_DECLINED`; подделка → `CONFIRMATION_STATE_INVALID`; клиент без elicitation → `NEEDS_CONFIRMATION` (никогда не шлётся `elicitation/create`).
- **Tasks extension (`io.modelcontextprotocol/tasks`):** для `apply_operations` (`background=true`), `export_*` (`background_task=true`), `open_document`/`save_document` (по порогу): `CreateTaskResult` (`resultType:"task"`, `taskId`, `status:"working"`, `ttlMs`, `pollIntervalMs`); `tasks/get` → `DetailedTask` (`working`/`input_required` с `inputRequests`/`completed` с `result` = `CallToolResult`/`failed` с JSON-RPC `error`/`cancelled`); `tasks/update {taskId, inputResponses}`; `tasks/cancel {taskId}` (кооперативная отмена через `cancel_task`); `notifications/tasks` при подписке; `taskId` = `task_...` из `TaskJournal`; статусы TaskManager (`queued`/`running` → `working`) и единые инструменты `get_task_status`/`cancel_task` для клиентов без Tasks.

### 4.3. Явные handles (stateless)

| Handle | Владелец/срок | Проверка при каждом вызове |
|---|---|---|
| `document_id` (`doc_...`) | AppHost; до закрытия | Существование/видимость principal’у/scopes |
| `transaction_id` (`tx_...`) | TransactionManager; TTL + `max_lifetime`; привязан к principal+документу | Владелец == principal; состояние Open/Staging; TTL; lease не отозван |
| `task_id` (`task_...`) | TaskManager; TTL; привязан к principal | Владелец == principal (иначе `TASK_NOT_FOUND`) |
| `context_id` (`ctx_...`) | AppHost; TTL; привязан к principal+документу | Владелец/документ открыт |
| `artifact_id` (`art_...`) | Artifact Store; TTL/лимит объёма; привязан к principal | Владелец/право доступа |
| `"active"` (alias документа) | Резолвится AppHost в контексте principal’а; всегда возвращается resolved `doc_...` | При отсутствии — `NO_ACTIVE_DOCUMENT` |

- Handles — имена, а не capabilities: знание чужого ID не даёт доступа; ошибки не раскрывают существование чужих сущностей (`TASK_NOT_FOUND`, `Resource not found`).
- Adapter не использует «текущее соединение» для определения документа/транзакции; контекст по умолчанию — handle в AppHost, привязанный к principal’у. `"active"` рекомендуется только для удобства; промпты/инструкции требуют явный `document_id`.

### 4.4. Транспорты

**stdio:**
- Запуск MCP-хостом: `pixora-mcp --transport stdio [--attach auto|--instance <id>|--headless] [--workspace <dir>] [--profile <name>] [--read-only]`; токен attached-подключения — из защищённого per-user файла/окружения, не из argv/логов.
- Newline-delimited JSON-RPC 2.0: одно сообщение — одна строка UTF-8 без встроенных переводов строк; ограничение длины строки; `stdin` — только запросы/уведомления, `stdout` — только ответы/уведомления (логи исключительно в `stderr`, с redaction).
- EOF на `stdin` → graceful shutdown: прекратить приём, отменить in-flight (CancelToken), отозвать собственные незакоммиченные транзакции/задачи адаптера (attached AppHost продолжает работать; транзакции других принципалов не трогаются), закрыть подписки, выйти с кодом 0 (по таймауту — принудительно).
- `notifications/cancelled` → отмена запроса; ответ на отменённый запрос не отправляется.
- `subscriptions/listen` — долгоживущий запрос; уведомления идут в stdout с `_meta.subscriptionId`; закрытие подписки — `notifications/cancelled` с id запроса.

**Streamable HTTP (modern `2026-07-28`):**
- Один POST endpoint `POST /mcp`; bind только loopback (`127.0.0.1` и/или `[::1]`), конфигурация с внешним интерфейсом отклоняется; TLS/удалённый доступ не поддерживаются в v1.0.
- Запрос: `Content-Type: application/json`, `Accept: application/json, text/event-stream`, тело — одно JSON-RPC сообщение; `Authorization: Bearer <token>` (обязателен, кроме опционального `server/discover`), `MCP-Protocol-Version` (если есть — должен совпадать/поддерживаться), `Mcp-Method` (== `method` тела), `Mcp-Name` (== `params.name` для `tools/call`), `Origin`/`Host` проверяются (Host — loopback+порт; Origin при наличии — только из allowlist; CORS выключен, никакого `Access-Control-Allow-Origin: *`).
- Ответ: JSON или request-scoped SSE (прогресс/уведомления в рамках запроса, затем финальный JSON-RPC ответ); `subscriptions/listen` — всегда долгоживущий SSE; уведомления без id → `202 Accepted`. **Нет** GET-endpoint, `Mcp-Session-Id`, `Last-Event-ID`, протокольных сессий. Закрытие SSE-потока клиентом = отмена запроса/подписки. При shutdown — graceful closure подписок.
- HTTP-ошибки: `401` (нет/неверный/отозванный токен, `WWW-Authenticate: Bearer`), `403` (Origin/Host), `404`, `405`, `413`, `415`, `429` (`Retry-After`); JSON-RPC protocol errors в теле; ответы с данными — `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`.
- Токены: ≥256 бит, привязаны к principal/профилю/scopes/roots; хранятся в виде хэша; несколько токенов (в т.ч. read-only), отзыв/ротация; токен не принимается в query/cookie и не логируется.

### 4.5. Legacy compatibility layer (`2025-11-25`)

- Включается **только явным флагом** (`--legacy-compat 2025-11-25`/настройка Desktop), выключен по умолчанию; modern-путь и обработчики инструментов не зависят от него.
- Добавляет только транспорт/протокол: `initialize`/`initialized` (handshake), `Mcp-Session-Id` (случайный ≥256 бит, выдаётся после аутентификации, привязан к principal/токену, TTL, `DELETE`, аннулирование при отзыве токена), GET SSE + `Last-Event-ID` (ограниченный буфер событий), server-initiated requests (`elicitation/create`, `sampling/createMessage`, `roots/list`) вместо MRTR с теми же политиками подтверждения, `resources/subscribe|unsubscribe` → внутренне те же подписки, legacy-форма Tasks → тот же TaskManager.
- Все правила безопасности (bearer, Origin/Host, loopback, scopes, roots, подтверждения, лимиты, аудит) действуют идентично; тесты legacy — отдельный набор; план устаревания — удаление после спада legacy-клиентов.

### 4.6. Безопасность, лимиты, аудит (сводка; подробно — `16`)

- Principal/профили: `viewer` (read-only), `artist` (по умолчанию), `exporter`; scopes (`documents:read/create/write/close`, `files:read/write`, `export`, `artifacts:read`, `tasks:read/cancel`, `workspace:read`); `lease:revoke` **никогда** не выдаётся MCP-профилям (только UI/пользователь); профиль может сужаться флагами `--read-only`/roots, но не расширяться агентом.
- WorkspaceRoot: только относительные пути внутри разрешённых корней (канонизация, защита от `..`/симлинков/опасных имён/ADS/device-путей), `overwrite=false` по умолчанию; абсолютные пути/содержимое вне roots не раскрываются; файловые операции — только через API/FileService.
- Подтверждения: destructive-инструменты (`delete_layer`, `delete_frame`, `delete_selection_content`, `erase_area`, `remove_palette_color`, `close_document(discard)`, перезапись `overwrite=true`, частичное восстановление) — по политике `elicitation` (по умолчанию) / `explicit_arg` / `disabled` (только явно доверенный headless) / `deny`; `confirm=true` не обходит `elicitation`.
- Лимиты: размер сообщений/строк/массивов, in-flight, rate limits (мутации/экспорт/preview/чтения), лимиты документов/планов/staging/preview/файлов/распаковки, TTL транзакций/задач/контекстов/артефактов, лимиты подписок/уведомлений; backpressure и коалесцирование.
- Prompt injection/утечки: содержимое документов/файлов — данные, не инструкции; ошибки без stack trace/абсолютных путей/секретов; `TASK_NOT_FOUND`/`Resource not found` для чужих; логи с redaction; агент не может исполнять код/ходить в сеть.
- Аудит: аутентификация, каждый вызов инструмента/операции (args_digest, result, duration, document/task/transaction/undo, origin), файловые операции, подтверждения (accept/decline/state), lease/takeover, задачи, отказы policy/лимитов; без пикселей/секретов/сырых аргументов; append-only/ротация; доступ только пользователю.

### 4.7. Каталог инструментов

- **59 уникальных инструментов** (`14`): 55 из ТЗ (9 групп; `get_pixel` один раз) + `apply_operations`, `get_history`, `get_task_status`, `cancel_task`. Курируемый каталог; новые инструменты — через версию каталога/`tools/list_changed`, плагинные инструменты автоматически не появляются (ADR-0016).
- Все инструменты имеют полные JSON Schema (вход/выход), описания, ошибки, примеры и лимиты; P1-параметры в схемы v1.0 не включаются.
- `apply_operations` — атомарный/пакетный план (одна транзакция/запись Undo, `operation_index` при ошибке, `background` → Task).
- Preview — `get_document_preview` (ADR-0015): PNG в `image` content + `structuredContent` + `resource_link`, цели document/frame/layer/region/spritesheet, лимиты/даунскейл, `transaction_id` для staged.

### 4.8. Ранняя проверка (P4)

- Первый вертикальный срез MCP реализуется на **P4** (сразу после Application API/headless tools, до полноты Tool/Animation/Formats/UI): тонкий адаптер, stdio, modern-протокол, минимальный каталог (create_document, get_*info/structure/canvas, create_layer, draw_pixel/line/rectangle, fill_area, begin/commit/rollback, get_document_preview с `transaction_id`, undo/redo, apply_operations, delete_layer/erase_area для проверки MRTR), реальный MCP-хост/конформанс-клиент, in-memory тесты, выводы → обновление ADR/API до P7 (полный каталог, HTTP, Tasks, ресурсы/промпты, legacy).
- Основания: раннее выявление проблем API/DTO/транзакций/preview/ошибок, проверка пригодности протокола и удобства для агента до полной реализации.

---

## 5. Последствия

### Положительные

- Соответствие актуальной stateless-ревизии MCP `2026-07-28`: нет хрупких серверных сессий; перезапуск/смена адаптера не ломает handles; AppHost — единственный владелец состояния.
- Единый Application API гарантирует одинаковое поведение MCP и UI/API (parity); адаптер тонкий, Core изолирован.
- Гибкость развёртывания: Desktop+attached stdio, Desktop+loopback HTTP, headless stdio/HTTP, встроенный endpoint; локальная работа без интернета.
- Безопасность by design: loopback/bearer/ACL, scopes/roots, профили, MRTR-подтверждения с AEAD-состоянием, строгие лимиты, аудит, отсутствие сети/исполнения кода.
- Долгие операции не блокируют: Tasks extension + `get_task_status`/`cancel_task`, прогресс/отмена.
- Курируемый каталог 59 инструментов и ресурсы/промпты делают работу агента предсказуемой; ранний P4 снижает риск.
- Legacy-клиенты поддержаны опциональным слоем без влияния на ядро.

### Отрицательные / издержки

- Многословность: handle’ы нужно передавать в каждом вызове; агент должен хранить/использовать ID (смягчается промптами/инструкциями и `"active"`-alias).
- Объём реализации/тестирования: два транспорта, modern + legacy-слой, MRTR/`requestState`, Tasks, подписки, ресурсы/промпты, 59 инструментов, security/аудит — значительная работа (P4/P7).
- AEAD/`requestState`, TTL, права на handles, stateless-проверки — дополнительная сложность и поверхность для ошибок (митигируется тестами безопасности).
- Headless-режим без файлов не переживает рестарт процесса (созданные в памяти документы теряются) — ограничение документируется; attached AppHost сохраняет состояние.
- Два набора протокольных тестов (modern/legacy) и риск дрейфа схем с документацией (docs-as-code тесты).

### Меры снижения

- Ранний вертикальный срез P4 + conformance-тесты по JSON-схемам `2026-07-28` + тест с реальным MCP-хостом/клиентом.
- Единый источник схем инструментов/ресурсов/промптов (генерация из моделей); docs-as-code проверки соответствия `14`/`15` фактическому каталогу.
- Тонкость обработчиков проверяется код-ревью и тестами (handler = маппинг + вызов API); запрет импорта Core в адаптер (архитектурные тесты).
- Тест-наборы: stateless/переподключение, MRTR (accept/decline/cancel/tamper/expired/no-capability), подписки (acknowledged/subscriptionId/незапрошенные типы/graceful closure), отмена/прогресс, Tasks (все статусы), HTTP-безопасность (401/403/400/413/429/заголовки/Origin), legacy-слой.
- Чёткая документация ограничений (headless-персистентность, loopback-only, P1-параметры) и план устаревания legacy.

---

## 6. Возможность пересмотра

- **Триггеры:** выход новой ревизии MCP (изменения протокола/MRTR/Tasks/транспортов) — новой ревизии посвящается пересмотр; изменение состава/удобства инструментов по обратной связи агентов; отказ от legacy-клиентов (удаление shim); потребность в удалённом доступе (TLS/OAuth/multi-user AppHost) — отдельный ADR + security review; необходимость новых транспортов (например, WebSocket/in-process MCP) или иных способов подтверждений; профилирование overhead локального RPC/JSON.
- **Что можно изменить без ломки:** значения лимитов/rate limits/TTL (политики), порядок/пагинацию `tools/list`, описания/тексты промптов, набор ресурсов (аддитивно), внутреннее представление `requestState` (AEAD→другой AEAD), механизм локального RPC/обнаружения, включение/выключение legacy-слоя, добавление новых инструментов/полей (аддитивно, с версией каталога).
- **Что потребует нового ADR/версии:** переход на другую ревизию MCP с несовместимостями, отказ от stateless-handles в пользу сессий, изменение модели подтверждений (без MRTR), удаление Tasks/generic tools, изменение модели прав/principal или транспортов, изменение семантики `apply_operations`/preview.
