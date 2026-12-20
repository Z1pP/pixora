# 01. Общесистемное проектирование (System Design)

**Связанные документы:** `00_ARCHITECTURE_OVERVIEW.md`, `12_APPLICATION_API.md`, `13_MCP_ARCHITECTURE.md`, `diagrams/system_architecture.mmd`, ADR-0009/0010/0011.

---

## 1. Контекст системы

Pixora 1.0 — настольное приложение для пиксельной графики и покадровой анимации с headless-режимом и MCP-сервером. Внешние участники:

| Участник | Взаимодействие | Приоритет v1.0 |
|---|---|---|
| Пользователь (Desktop UI) | Прямая работа с документом, инструментами, таймлайном, палитрой, AI Activity | Обязательно |
| AI-агент / MCP Host (Claude Desktop, IDE-агент, собственный агент) | MCP-клиент подключается к `pixora-mcp` по `stdio` или Streamable HTTP | Обязательно |
| Локальные инструменты/скрипты | CLI/headless-вызовы Application API | Позже (P2/P3), архитектурно готово |
| Внешние MCP-клиенты | Удалённое подключение к Pixora | Только loopback в v1.0; удалённый доступ — вне области (P3) |
| Файловая система | Чтение/запись через workspace roots и FileFormatEngine | Обязательно |

**Внешние системы v1.0:** файловая система, MCP-хосты, буфер обмена ОС (только UI). Сеть не требуется: MCP работает локально (stdio или loopback HTTP).

---

## 2. Контейнеры и процессы

### 2.1. Компоненты развёртывания

| Компонент | Что это | Кто запускает | Состояние |
|---|---|---|---|
| **Pixora Desktop** | GUI-приложение; внутрипроцессно использует `Pixora.AppHost` и `PixoraApp` | Пользователь | Документы, Workspace, Tasks, кэши, UI-состояние |
| **Pixora.AppHost** | Runtime-библиотека/процесс: Core + Application API + Workspace + TaskManager + EventBus + опциональный MCP HTTP endpoint | Desktop (in-process) или `pixora-mcp --headless` | Владеет документами и историей |
| **pixora-mcp** | Тонкий MCP-адаптер: протокол, схемы, policy/rate limit, маппинг MCP ↔ Application API | MCP-хост (stdio) или пользователь (Streamable HTTP/headless) | Только подключение/транспорт; бизнес-состояние — в handles/AppHost |
| **Local RPC Bridge** | Внутренний аутентифицированный IPC (named pipe/UDS/loopback) между `pixora-mcp` (attached) и `Pixora.AppHost` | Автоматически | 1:1 отображение DTO Application API; не является MCP |
| **Artifact Store** | Временное/постоянное хранилище результатов экспорта и preview, доступное через `artifact_id`/`pixora://artifacts/...` | AppHost | Ограниченный объём, TTL/LRU |

### 2.2. Режимы работы

1. **Desktop + Attached MCP (основной сценарий):** запущен `Pixora Desktop`; MCP-хост запускает `pixora-mcp --transport stdio`; адаптер находит локальный AppHost, проходит локальную аутентификацию и вызывает Application API по RPC. UI видит все изменения агента в реальном времени (через write-lease, staged preview, события коммита).
2. **Desktop + Loopback Streamable HTTP:** в настройках Desktop включён локальный MCP endpoint (`http://127.0.0.1:<port>/mcp`), доступный только с bearer-токеном; клиенты, поддерживающие Streamable HTTP, подключаются напрямую; UI и AppHost — те же.
3. **Headless MCP:** `pixora-mcp --transport stdio|http --headless [--workspace <dir>]` поднимает `AppHost` внутри процесса адаптера. UI отсутствует; документы создаются/открываются агентом; workspace roots задаются конфигурацией. Используется для автоматизации, CI, серверных агентов, тестов.
4. **Embedded test host:** тесты и вертикальные прототипы вызывают `PixoraApp` in-process (без UI и без MCP-транспорта) либо через in-memory MCP transport.

> **Почему не один монолитный процесс:** GUI-приложение не может одновременно быть MCP stdio-сервером, запускаемым хостом агента (stdin/stdout принадлежат Desktop-процессу), а агенту нужен headless-режим без GUI. Выделение `pixora-mcp` + `AppHost` решает оба случая и сохраняет единый API. `[Р]` (ADR-0009)

### 2.3. Диаграмма развёртывания

См. `diagrams/system_architecture.mmd`. Текстовая версия:

```
┌─────────────────────┐        MCP (stdio / loopback HTTP)       ┌──────────────────────┐
│ MCP Host / AI Agent │◄───────────────────────────────────────►│  pixora-mcp          │
└─────────────────────┘                                         │  (adapter only)      │
                                                                └──────────┬───────────┘
                                                                           │ App API (RPC) / embedded
┌─────────────────────┐      in-process App API                             ▼
│ Pixora Desktop UI   │──────────────────────────────►┌──────────────────────────────────┐
│ (views, panels, AI  │◄──── events / previews ───────│ Pixora.AppHost                   │
│  activity, canvas)  │                               │  Application API (single facade) │
└─────────────────────┘                               │  Workspace · Transactions · Tasks│
                                                      │  Policy · Audit · EventBus       │
                                                      │               │                  │
                                                      │               ▼                  │
                                                      │          Pixora Core             │
                                                      │ Document · Pixel · Render ·      │
                                                      │ Layers · Frames · Tools ·        │
                                                      │ History · Color · Formats        │
                                                      └──────────────────────────────────┘
```

---

## 3. Функциональная декомпозиция

### 3.1. Ядро (Pixora Core)

| Подсистема | Ответственность | Документ |
|---|---|---|
| Document System | Агрегат `Document`, `Sprite`, canvas, слои, кадры, cel’ы, теги, палитры, метаданные, настройки; жизненный цикл, ревизии, сериализация модели | `03_DOCUMENT_MODEL.md` |
| Pixel Engine | Тайловые `PixelBuffer`, форматы RGBA8/Indexed8/Gray8A, CoW, dirty regions, память, pixel access API | `04_PIXEL_ENGINE.md` |
| Rendering Engine | Композитор, blend, opacity, visibility, clipping, группы, onion skin, кэш, инвалидация, CPU/GPU backend | `05_RENDERING_ENGINE.md` |
| Layer System | Типы слоёв, иерархия, свойства, порядок, cel-размещения, операции | `06_LAYER_SYSTEM.md` |
| Animation Engine | Воспроизведение, планирование кадров, теги, onion skin policy, frame navigation/operations | `08_ANIMATION_ENGINE.md` |
| Tool Engine | Инструменты, `ToolContext`, сессии, примитивы, параметры, предпросмотр, ChangeSet | `07_TOOL_ENGINE.md` |
| History Engine | Транзакции/команды, undo/redo, дельты, checkpoints, лимит памяти, ветвление | `09_HISTORY_ENGINE.md` |
| Color Management | `ColorValue`, пространства, палитры, индексация, пипетка, FG/BG, палитровые кодеки | `10_COLOR_MANAGEMENT.md` |
| File Format Engine | Реестр адаптеров, `.pixora`, PNG, Sprite Sheet/JSON, ASE, GIF, валидация, миграции | `11_FILE_FORMAT_ENGINE.md` |

### 3.2. Приложение (`PixoraApp`)

| Сервис | Ответственность |
|---|---|
| **Command/Write API** | Все мутации документа/workspace: валидация, policy, транзакция, история, события |
| **Query/Read API** | Структурированные чтения: документ, слои, кадры, пиксели, палитра, история, задачи; пагинация, снимки ревизий |
| **Preview/Render API** | PNG-превью документа/кадра/слоя/региона/листа; render-view tiles для UI; лимиты размеров; staged preview по transaction_id |
| **Subscription/Event API** | Подписки UI/адаптеров на события документа, транзакций, задач, workspace; фильтрация по документу/типу; батчинг |
| **Workspace Service** | Открытые документы, активный документ, корни файловой системы (grants), недавние файлы, контексты редактирования |
| **TransactionManager** | `begin/commit/rollback`, write-lease, TTL, base_revision, идемпотентность, takeover |
| **TaskManager** | Долгие операции (массовые планы, экспорт, восстановление) с прогрессом, отменой, статусами, журналом |
| **Policy/Access Control** | Principal, scopes, root allowlist, подтверждения destructive-операций, лимиты, аудит |
| **File/Artifact Service** | Открытие/сохранение через workspace roots, экспорт в artifacts/roots, TTL артефактов |
| **Interactive Facade (UI)** | Сессии инструментов с потоком pointer-событий, view-state (zoom/pan/playback), подписка на render tiles |

`PixoraApp` не зависит от MCP, HTTP, JSON-RPC и UI-фреймворка. DTO — язык-нейтральные структуры (JSON-совместимые). Транспортные привязки (in-process, local RPC, MCP tool handlers) используют один и тот же контракт. `[Р]`

### 3.3. Адаптеры

- **Desktop UI:** вызывает Application API напрямую; подписывается на события; получает render tiles; имеет собственный `ViewState` (zoom, pan, активный инструмент, текущий кадр, playback, layout).
- **`pixora-mcp`:** превращает JSON-схемы MCP-инструментов в вызовы Application API; выполняет только протокольно-специфичные функции: JSON Schema validation, MCP capabilities, pagination/cursors, progress, subscriptions/listen, MRTR/elicitation, Tasks extension, transport security. Не содержит геометрии, рендера, undo и т.п. `[Р]`
- **CLI (позже):** headless-вызовы Application API / запуск workflow-файлов.

---

## 4. Потоки данных и управление

### 4.1. Мутация (общий путь UI и MCP)

```
Adapter (UI gesture / MCP tool)
  → Application API: validate request shape + authz + preconditions
  → resolve document_id / layer_id / frame / context
  → obtain or join Transaction (auto-tx or explicit transaction_id)
  → Core service (ToolEngine / LayerService / FrameService / ColorService / ...)
       → reads: mainline snapshot at tx base + staged overlay
       → writes: staged Change(s) only (no mainline mutation)
  → TransactionManager.commit:
       validate revision/lease → apply changes atomically → revision+1
       → HistoryEngine.append(entry) → invalidate caches
       → EventBus emit DocumentCommitted / dirty regions / entities
  → Adapter response {document_id, revision, undo_entry_id?, changes, warnings}
```

### 4.2. Чтение

- **Query API:** возвращает DTO с `revision` (снимок на момент запроса), пагинация для списков; для больших структур — summary + отдельные запросы.
- **Preview:** рендерит указанный target (документ/кадр/слой/регион/лист) в PNG; для `transaction_id` — с наложением staging-изменений (только владельцу). Обычные чтения всегда видят только закоммиченную ревизию.
- **UI RenderView:** запрашивает тайлы сцены (Compositor cache) + эфемерные оверлеи; zoom/pan — локальное view-state.

### 4.3. События

`DocumentCommitted`, `DocumentCreated/Closed/Saved`, `SelectionChanged`, `UndoRedoApplied`, `TransactionStarted/StagedChanged/Committed/RolledBack/LeaseRevoked`, `TaskProgress/Completed/Failed/Cancelled`, `WorkspaceChanged`, `FileRootsChanged`. События содержат `doc_id`, `revision`, `transaction_id?`, `task_id?`, `origin`, затронутые сущности и `region` (для пиксельных изменений), `seq` (монотонный номер). `[Р]`

---

## 5. Синхронизация UI и MCP

| Аспект | Решение |
|---|---|
| Писатели | Не более одного активного писателя на документ (write-lease). Владелец — UI-сессия или MCP-транзакция |
| Читатели | Не блокируются: query/preview/рендер работают с закоммиченной ревизией |
| Изменения агента | Видны в staging через `transaction_id` (preview, чтение с overlay); в mainline попадают только после `commit_transaction` |
| UI при активной AI-транзакции | Баннер «AI редактирует…», подсветка слоёв/кадров из staged preview, кнопки «Остановить задачу» / «Забрать управление»; редактирование документа блокируется на API |
| Takeover | UI вызывает `revoke_write_lease` (privileged user action); lease отзывается; агент получает `LEASE_REVOKED` на следующем вызове/commit; его staging отбрасывается |
| Ошибка/таймаут агента | TTL транзакции и auto-rollback; lease освобождается; UI получает `TransactionRolledBack` |
| Undo пользователя | Отменяет последнюю запись истории (включая закоммиченную AI-транзакцию как одну запись); UI показывает label и origin («AI · task …») |
| Параллельные MCP-запросы | Один документ — один писатель; разные документы могут изменяться параллельно; задачи чтения — свободно |

Детали и диаграмма — `diagrams/mcp_transaction_flow.mmd`, ADR-0011.

---

## 6. Безопасность и доверенные границы

| Граница | Модель доверия | Контроль |
|---|---|---|
| MCP Host ↔ `pixora-mcp` (stdio) | Хост и локальный адаптер — в одной пользовательской среде, но адаптер обязан enforce-ить политику Pixora | `pixora-mcp` не доверяет аргументам; Principal из локальной конфигурации/токена; scopes; root allowlist; лимиты |
| MCP Host ↔ Streamable HTTP | Сетевой клиент на loopback | Bearer token, `Origin` whitelist, bind 127.0.0.1/[::1], `MCP-Protocol-Version`/`Mcp-Method`/`Mcp-Name` валидация, TLS при не-loopback (не поддерживается в v1.0) |
| `pixora-mcp` ↔ AppHost RPC | Локальный IPC | per-user token/pipe ACL, версия протокола, только зарегистрированные методы API |
| Application API ↔ Core | Доверенная граница | Валидация DTO, инварианты, запрет произвольных путей/указателей, immutability |
| Core ↔ ФС/сеть | Core не имеет сети; ФС — только через FileFormatEngine + WorkspaceRoot | Канонизация путей, symlink-проверки, лимиты размеров, атомарная запись |
| Агент ↔ пользователь | Не доверенный инициатор действий | Подтверждения destructive-операций, AI Activity, аудит, отмена задач |

Подробно — `16_MCP_SECURITY.md`.

---

## 7. Отказы и деградация

| Отказ | Поведение |
|---|---|
| Падение `pixora-mcp` | AppHost и UI продолжают работу; незакоммиченные AI-транзакции откатываются по TTL или при разрыве RPC; закоммиченное сохранено в истории/документе |
| Падение UI | AppHost может продолжать headless-работу (если отдельный процесс) или завершиться вместе с ним; AI-транзакции откатываются по TTL; headless-режим не зависит от UI |
| Падение AppHost/Desktop | Восстановление из autosave/журнала (checkpoint + committed transactions), либо из последнего сохранённого `.pixora`; повреждённые/незавершённые данные не публикуются |
| Ошибка операции внутри транзакции | Rollback всей staging-транзакции (атомарный режим); mainline не изменён; ошибка структурирована (`operation_index`, `code`, `retryable`) |
| Разрыв SSE/stdio при вызове | Отмена запроса (stdio `notifications/cancelled`, HTTP close SSE); staging-транзакция не коммитится, если commit не был подтверждён; идемпотентность по `idempotency_key` |
| Повреждённый файл | Форматный адаптер возвращает `FORMAT_CORRUPT`/`PARTIAL_IMPORT` с предупреждениями; документ не подменяется частично без явного согласия |
| Переполнение памяти/лимитов | Срабатывают quotas/бюджеты: `LIMIT_EXCEEDED`, отказ до начала разрушительных действий; исторические/кэш-данные вытесняются по политике |

---

## 8. Технологическая нейтральность и развёртывание

- Язык, UI-фреймворк, IPC-механизм и конкретные библиотеки **не выбираются** в этом документе; контракты описаны в терминах DTO/интерфейсов.
- Требования к транспортам: in-process вызовы API; local RPC с аутентификацией; stdio newline-delimited JSON; HTTP/1.1 + SSE для Streamable HTTP; JSON Schema 2020-12 для валидации MCP-аргументов.
- Все долгоживущие фоновые операции должны быть асинхронными с токеном отмены и прогрессом; UI-поток не блокируется.

---

## 9. Связанные решения

ADR-0001…0016 (см. `22_ARCHITECTURAL_DECISIONS.md`). Ключевые для системного дизайна: ADR-0005 (транзакции), ADR-0009 (API/Host), ADR-0010 (MCP), ADR-0011 (синхронизация).
