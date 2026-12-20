# ADR-0009. Application API и `Pixora.AppHost`

- **Статус:** Accepted
- **Дата:** 19.12.2026
- **Область:** Application Layer, System Design, Hosting, Topology
- **Связанные документы:** `12_APPLICATION_API.md`, `01_SYSTEM_DESIGN.md`, `02_CORE_ARCHITECTURE.md`, `13_MCP_ARCHITECTURE.md`, `17_UI_ARCHITECTURE.md`
- **Связанные ADR:** ADR-0005 (транзакции), ADR-0006 (история), ADR-0010 (MCP), ADR-0011 (UI↔MCP), ADR-0015 (preview), ADR-0016 (расширяемость)

---

## 1. Контекст

Требование Pixora: UI и AI-агенты (MCP) должны работать с одним и тем же ядром через **единый публичный API приложения**, где выполняются валидация, проверка прав, транзакции и регистрация изменений. При этом:

- Desktop UI — настольное приложение (in-process, интерактивные жесты, быстрый рендер-канал);
- `pixora-mcp` — процесс, запускаемый MCP-хостом через stdio (его `stdin/stdout` принадлежат протоколу) или работающий как HTTP-сервис; ему нужен доступ к тем же документам, истории, транзакциям и lease, что видит пользователь в UI;
- агент должен иметь возможность работать **headless** (без GUI) — CI, серверные агенты, тесты;
- ядро не должно зависеть от UI, MCP, JSON-RPC, HTTP, ОС-окон; контракты — транспортно- и языко-независимые (DTO);
- внутренние структуры Core не должны «протекать» через API/MCP;
- API должен быть стабильным контрактом для будущих CLI, плагинов, batch-сценариев (ADR-0016).

---

## 2. Проблема

Как организовать границу между адаптерами (UI, MCP, CLI, тесты) и ядром, чтобы:

1. все операции имели одну семантику, валидацию, права, транзакции и историю;
2. UI и MCP физически не могли разойтись в поведении;
3. приложение поддерживало и in-process UI, и внешний MCP-адаптер, и полностью headless-режим;
4. контракт был версионируемым, тестируемым и пригодным для будущих расширений;
5. долгие операции, события, превью и подписки были частью контракта, а не обходными путями?

---

## 3. Рассмотренные варианты

### Вариант A. UI и MCP напрямую вызывают сервисы Core

- **Преимущества:** меньше слоёв, быстрее старт.
- **Недостатки:** валидация/права/транзакции/история дублируются или пропускаются; внутренние типы Core протекают в адаптеры (связанность, ломка при рефакторинге ядра); UI и MCP легко расходятся; нет единого места для policy/TTL/идемпотентности/аудита; MCP получает доступ к внутренностям (прямое нарушение главного принципа). Отвергнуто.

### Вариант B. REST/GraphQL API как единственный публичный контракт (для всего, включая UI)

- **Преимущества:** язык-нейтральность, готовые инструменты, сетевые клиенты.
- **Недостатки:** для in-process UI и интерактивных жестов/потоков тайлов слишком тяжело (сериализация/HTTP-слои на каждый пиксель/тайл); события/подписки/сессии инструментов/playback плохо ложатся на request/response; локальная безопасность/производительность страдают; для MCP всё равно нужен отдельный адаптер. REST/GraphQL может быть **надстройкой** для будущих внешних клиентов, но не основой для UI.

### Вариант C. Единый `PixoraApp` (in-process контракт) + `Pixora.AppHost` как владелец состояния; адаптеры — UI in-process, `pixora-mcp` attached через локальный RPC или headless со встроенным AppHost (принято)

- **Суть:** `PixoraApp` — Application API с фасадами Command/Query/Preview/Subscription/Task/Workspace/Interactive и JSON-совместимыми DTO; `Pixora.AppHost` — runtime-контейнер (Core + `PixoraApp` + Workspace + Tasks + Policy + EventBus + Audit + опциональный loopback HTTP MCP endpoint). UI вызывает `PixoraApp` in-process; `pixora-mcp` (attached) общается с AppHost по локальному аутентифицированному RPC с теми же DTO; headless-режим встраивает AppHost в процесс адаптера; тесты используют `PixoraApp`/in-memory MCP.
- **Преимущества:** одна семантика/права/транзакции/история; Core изолирован от адаптеров; UI получает быстрый in-process путь и потоковые события/тайлы; MCP-адаптер тонкий и stateless; headless-режим естественен; локальный RPC 1:1 повторяет DTO API; тесты могут работать на всех уровнях (API, RPC, MCP); будущие CLI/плагины используют тот же контракт.
- **Недостатки:** больше компонентов (AppHost, локальный RPC, обнаружение экземпляра, версия API, аутентификация RPC); DTO-контракт требует дисциплины (JSON-совместимость, версионирование, описания схем); локальный RPC нужен мост событий/задач/отмены; headless и attached режимы имеют разные нюансы состояния (жизнь документов после рестарта адаптера, TTL).

---

## 4. Принятое решение

### 4.1. `PixoraApp` — публичный контракт (`12_APPLICATION_API.md`)

- Фасады одного контракта и одной реализации:
  - **Command/Write:** `execute(operation, params, options)`, типизированные обёртки (операции `12` §6), `apply_operations`; все мутации — через транзакции (ADR-0005), валидацию, policy, историю.
  - **Query/Read:** `get_document_info`, `get_document_structure`, `get_layers`, `get_layer_info`, `get_canvas_info`, `get_frame_info`, `get_timeline`, `get_animation_info`, `get_pixel`, `get_palette`, `get_palettes`, `get_selection`, `get_history`, `get_undo_redo_state`, `get_workspace_state`, `get_task_status`, `get_artifact`, `get_capabilities`; пагинация/курсоры; staged-чтение по `transaction_id` владельца.
  - **Preview/Render:** `get_document_preview`/`render_preview` (ADR-0015), `get_render_tiles` (UI).
  - **Subscription/Event:** `subscribe(filter, cursor?)`/`unsubscribe`; `EventBatch {seq, events[]}`; `resync_required`.
  - **Task/Workspace:** `list_tasks`, `cancel_task`, `create_context`/`get_context`/`update_context`, `list_roots`, `revoke_write_lease` (привилегированная), `get_transaction_status`, `renew_transaction`, артефакты.
  - **Interactive (UI):** `begin_tool_session`/`tool_pointer`/`tool_end`/`tool_cancel`, `playback_*`, `get_playback_state`, `apply_view_intent`.
- **Конвенции:** JSON-совместимые DTO (строки/целые/bool/массивы/объекты/base64 для бинарных preview); ID — непрозрачные префиксные строки; `frame_index` 0-based; цвет — `ColorValue` (`hex` + `rgba` + `palette_index?`); `opacity` 0..255; `duration_ms` 1..65535; `Rect {x,y,width,height}`; `ResultEnvelope {ok, data, meta}` / `ErrorEnvelope {ok:false, error{code,message,details?,retryable,...}, meta}`; `api_version: "1.0"`; `request_id`; `expected_revision`; `idempotency_key`.
- **Ошибки:** единый словарь кодов (`12` §4.3): валидация/сущности/права/транзакции/доменные конфликты/цвет/форматы/ресурсы; `details` структурирован; `retryable` вычисляется API; MCP-адаптер сохраняет коды (ADRs 0010).
- **Коды не зависят от транспорта:** UI, MCP, тесты получают одинаковые `code`/`details`/`retryable` (с точностью до обёртки).

### 4.2. `Pixora.AppHost`

- Владеет: открытыми документами (`DocumentStore`), историей (`HistoryEngine`), транзакциями/lease (`TransactionManager`), кэшами композитора/preview, задачами (`TaskManager`/`TaskJournal`), Workspace (roots, active document, contexts), Artifact Store, Policy/Principal, аудитом, журналом восстановления; предоставляет `PixoraApp`.
- **Режимы:**
  1. **Desktop in-process:** UI-процесс содержит AppHost; UI вызывает `PixoraApp` напрямую; события/тайлы — через подписки/Interactive-фасад.
  2. **Attached `pixora-mcp`:** отдельный процесс адаптера подключается к уже работающему AppHost (Desktop) по локальному аутентифицированному RPC (per-user токен экземпляра + ACL канала; `13` §3.3, `16` §9.4); RPC — 1:1 DTO Application API (без MCP-специфичных методов), с мультиплексированием запросов, отменой, потоком событий. Adapter видит тот же Workspace и lease, UI видит изменения агента.
  3. **Headless:** AppHost встраивается в процесс `pixora-mcp --headless` (или работает как отдельный локальный сервис); UI отсутствует; документы создаются/открываются агентом; персистентность — через `.pixora`/артефакты; roots — из конфигурации/CLI.
  4. **Встроенный loopback HTTP endpoint (опция Desktop):** AppHost поднимает `POST /mcp` (modern Streamable HTTP) для локальных клиентов; тот же адаптерный слой, аутентификация bearer; по умолчанию выключен.
  5. **Embedded test host:** тесты создают `PixoraApp`/`AppHost` in-process (с тестовыми политиками/портами) и/или in-memory MCP-транспорт.
- **Почему отдельный AppHost/адаптер, а не монолитный процесс:** stdio MCP-сервер запускается MCP-хостом и владеет `stdin/stdout` (несовместимо с Desktop-процессом); агенту нужен headless-режим; Desktop UI и attached-адаптер должны видеть один Workspace/историю/lease; единый API сохраняется во всех режимах.

### 4.3. Изоляция Core и правила зависимостей

- `Adapters (UI, pixora-mcp, CLI) → Application (PixoraApp) → Core → базовые типы`; обратные/циклические зависимости запрещены (архитектурные тесты).
- Ядро не знает о UI, MCP, JSON-RPC, HTTP, файловой системе (пути), ОС-окнах; работает с `ByteSource`/`ByteSink`, `Clock`, `IdGenerator`, `CancelToken`, `ProgressSink`.
- FileService/Workspace/Policy/Artifact Store/аудит живут на уровне Application/AppHost; Core получает ограниченные контексты и не имеет сети/исполнения кода.
- В DTO API нет указателей, `PixelBuffer`, `Document`, `TransactionScope`, дескрипторов файлов — только ID, значения, статусы, base64 для preview/артефактов (с лимитами).
- Principal передаётся в `CallOptions` адаптером/AppHost (аутентификация транспорта), а не клиентскими аргументами; `origin` формируется из principal’а/метаданных транспорта.

### 4.4. События, подписки, отмена, версионирование

- **События** (`12` §7): `DocumentCreated/Opened/Closed/Saved`, `DocumentCommitted {dirty}`, `UndoRedoApplied`, `TransactionStarted/Staged/Committed/RolledBack/Expired/LeaseRevoked`, `DocumentLeaseChanged`, `TaskProgress/Completed/Failed/Cancelled`, `WorkspaceChanged`, `RootsChanged`; `seq` монотонен; `schema_version`; forward-compatible (подписчики игнорируют неизвестные поля).
- **Подписки:** `subscribe(filter, cursor?)`; при отставании/недоступности истории событий — `resync_required:true`; батчи/коалесцирование; медленные подписчики не блокируют писателей.
- **Отмена:** `CancelToken` для in-flight вызовов (MCP `notifications/cancelled`, закрытие SSE); для явных транзакций отмена запроса не коммитит и откатывает незавершённое (авто-транзакции); явная транзакция живёт до TTL, если клиент не сделал rollback.
- **Версионирование:** `api_version` в `meta`; аддитивные изменения в пределах major; capabilities (`get_capabilities`); документация (JSON Schema операций/инструментов) — источник тестов (docs-as-code); миграции только для major.

### 4.5. Синхронизация с UI/MCP

- UI и MCP — равноправные клиенты Application API с разными principal’ами/адаптерами; один писатель на документ (lease), читатели параллельны; takeover только пользователь (ADR-0011).
- UI использует дополнительные фасады (Interactive: tool sessions/playback/render tiles); MCP — только Command/Query/Preview/Subscription/Tasks через тонкий адаптер (ADR-0010).
- Staged-транзакции: read-your-writes/owner-only staged preview; UI получает сводку/staged-preview для индикации, но не может коммитить чужие транзакции.

---

## 5. Последствия

### Положительные

- Единая семантика/валидация/права/история для UI, MCP, тестов и будущих CLI/плагинов; UI и MCP не могут разойтись (parity-тесты).
- Ядро остаётся независимым, headless и тестируемым; адаптеры тонкие; MCP не имеет доступа к внутренним структурам.
- Desktop UI работает in-process с низкой задержкой, потоковыми событиями/тайлами; MCP-агент видит и разделяет тот же Workspace/lease/history; возможен headless-режим.
- Контракт версионируется и документируется; DTO язык-нейтральны (будущие языки/клиенты/плагины).
- Задачи/артефакты/подписки/отмена/идемпотентность — часть контракта, а не хаки.

### Отрицательные / издержки

- Сложность инфраструктуры: AppHost, локальный RPC (токен/ACL/обнаружение/версия), два режима жизни состояния (attached vs headless), EventBus/подписки, TaskManager, policy/аудит.
- DTO-контракт требует дисциплины и покрытия тестами (схемы, forward-compat); изменения требуют версионирования.
- Дублирование обёрток: RPC-слой 1:1 DTO нужно поддерживать синхронно с API (смягчается генерацией/контрактными тестами).
- In-process UI имеет доступ к AppHost (доверенный principal) — должен уважать те же API/lease, а не обходить их (архитектурные правила/тесты).
- Headless-режим теряет состояние при рестарте процесса (документы без файлов) — ожидаемое ограничение, документируется.

### Меры снижения

- Единый источник DTO/схем (кодогенерация или общий модуль контрактов); контрактные тесты API/RPC/MCP/parity.
- Архитектурные тесты зависимостей (Core не импортирует Application/MCP/UI; адаптеры не импортируют Core).
- Локальный RPC — минимальный, только DTO API, с токеном экземпляра/ACL и версией API; тесты обнаружения/аутентификации/перезапуска адаптера.
- Чёткие правила владения состоянием (AppHost) и TTL/идемпотентность (ADR-0005); headless-ограничения задокументированы в `01`/`13`.
- Политики/лимиты как конфигурация; аудит/логирование с redaction.

---

## 6. Возможность пересмотра

- **Триггеры:** необходимость сетевого/удалённого API/клиентов (REST/GraphQL/WebSocket поверх AppHost); многопользовательский AppHost; перенос AppHost в отдельный постоянный сервис для Desktop; потребность в плагинах, работающих через API (ADR-0016); профилирование покажет накладные расходы локального RPC/сериализации; изменение требований к версионированию.
- **Что можно изменить без ломки контракта:** внутренние транспорт/сериализацию локального RPC (при сохранении DTO и семантики), набор адаптеров (CLI/REST над AppHost), механизм обнаружения экземпляра, кэши/подписки/транспорт событий, добавление аддитивных операций/полей (minor).
- **Что потребует нового ADR/major-версии API:** изменение семантики существующих операций/DTO/кодов ошибок, отказ от единого `PixoraApp`/AppHost в пользу другого контракта, изменение модели lease/транзакций (ADR-0005), смена модели principal/прав.
