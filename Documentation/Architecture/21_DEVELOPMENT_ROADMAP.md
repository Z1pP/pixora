# 21. Дорожная карта разработки Pixora 1.0

**Диаграмма:** `diagrams/development_roadmap.mmd`. **ADR:** 0009 (API/Host), 0010 (MCP), 0011 (UI/MCP), 0012 (Tool Engine), 0016 (расширяемость). **Связанные документы:** `18_PERFORMANCE_ARCHITECTURE.md`, `19_TESTING_ARCHITECTURE.md`, `22_ARCHITECTURAL_DECISIONS.md`.

---

## 1. Принципы планирования

1. **Сначала фундамент и headless-ядро, затем ранний MCP-прототип, затем полный редактор и UI.** MCP проверяется на **раннем вертикальном срезе (этап 4)**, а не оставляется «на потом»: это рано выявляет проблемы Application API, транзакций, preview и протокола, пока их исправление дешёво.
2. **Каждый этап даёт работающий, тестируемый инкремент.** Критерии готовности (DoD) этапа — конкретные артефакты, тесты и сценарии, а не «код написан».
3. **Контракты и тесты — вместе с кодом.** JSON Schema, DTO, коды ошибок, golden-тесты, parity-тесты и обновление документации входят в Definition of Done каждого этапа.
4. **Порядок отражает зависимости и риск.** Вначале стабилизируются модель данных/пиксели/история/рендер (высокая стоимость ошибок), затем API, затем MCP-срез, затем полные инструменты/анимация/форматы, полный MCP, UI и hardening.
5. **Технологический стек** (язык, UI-фреймворк, библиотеки) выбирается в начале этапа 0 отдельным решением команды; архитектура и этот план от него не зависят (контракты/DTO/порты язык-нейтральны). Ниже этапы описаны в терминах компонентов и результатов.
6. **Оценки длительности не фиксируются** до оценки команды и выбора стека; план задаёт порядок, зависимости, объём и критерии. Возможные параллельные потоки отмечены явно.
7. **Область v1.0** — функции, описанные в `00`–`20`; всё из `20_EXTENSIBILITY.md` §3 (плагины, шейдеры, tilemap, скрипты, удалённый MCP и т.д.) — после v1.0 по триггерам.

```
P0 Foundation
   │
   ▼
P1 Core model · Pixel Engine · Color
   │
   ▼
P2 History/Transactions · Rendering core
   │
   ▼
P3 Application API · headless tools
   │
   ▼
P4 MCP Vertical Slice 0  ◄── ранняя проверка MCP, API, preview, транзакций
   │
   ├──────────────► (параллельно: независимые кодеки форматов)
   ▼
P5 Full Tool Engine · Animation · Rendering cache
   │
   ▼
P6 File Format Engine (.pixora, PNG, Sheet, ASE, GIF, палитры, recovery)
   │
   ▼
P7 Full MCP (59 tools, resources, prompts, HTTP, Tasks, MRTR, security)
   │
   ▼
P8 Desktop UI (Canvas, панели, Interactive, AI Activity)
   │
   ▼
P9 Integration · Hardening · Release
```

---

## 2. Этапы

### P0. Project Foundation

**Цель:** создать инженерный фундамент: структуру модулей, порты/базовые типы, тестовую инфраструктуру, CI, политику зависимостей и процессы (ADR, ревью, DoD) — до написания доменной логики.

**Зависимости:** нет.

**Работы и результаты:**

- Выбор технологического стека (язык, UI-фреймворк, сборочная система, тест-раннер, библиотеки сжатия/изображений — с учётом лицензий и кроссплатформенности) и фиксация в ADR команды (вне архитектурных ADR или как дополнение).
- Структура репозитория/модулей, соответствующая `02_CORE_ARCHITECTURE.md`: `core/geometry`, `core/util`, `core/pixel`, `core/color`, `core/model`, `core/document`, `core/history`, `core/render`, `core/tools`, `core/anim`, `core/formats`, `app/` (`PixoraApp`), `adapters/mcp`, `adapters/desktop` (позже), `tests/`.
- Базовые типы и порты: `Result`/`ResultEnvelope`, `ErrorCode`/`CoreError`, `ErrorEnvelope`, `Clock`, `IdGenerator` (UUIDv7/ULID + детерминированный тестовый), `Scheduler`, `CancelToken`, `ProgressSink`, `ByteSource`/`ByteSink`, `Policy`/конфигурация лимитов (значения по умолчанию + переопределение в тестах), `Region`/`Rect`/геометрия.
- Инфраструктура тестирования: `TestAppHost`-каркас, детерминированные часы/ID, in-memory/временный `WorkspaceFS`, генераторы случайных данных (seed), заготовка golden-инфраструктуры (хранение/сравнение PNG), заготовка benchmark-харнесса (JSON-результаты, baseline).
- CI: сборка, линтеры/форматтеры, unit-тесты, архитектурные тесты зависимостей (запрет обратных зависимостей Core → адаптеры, циклов), проверка документации/ссылок (опционально).
- Каркас логирования/наблюдаемости (структурированные логи, счётчики) с правилами redaction; каркас политики безопасности (отсутствие сети/исполнения кода, пути только через FileService-порт).
- Процессы: шаблон ADR, definition of ready/done, правила ревью, версионирование API/схем.

**Критерии готовности (DoD):**

- Проект собирается и проходит CI на целевых ОС (минимум Windows + одна POSIX-ОС; матрица уточняется командой).
- Архитектурные тесты подтверждают правила зависимостей; базовые типы/порты покрыты unit-тестами (включая детерминизм тестовых портов).
- Настроены тест-раннер, golden/benchmark-заготовки, логирование с redaction; ADR-процесс работает (первый ADR принят).
- Определены и задокументированы значения политик по умолчанию (лимиты, TTL, таймауты) с пометкой «политика, уточняется бенчмарками».

**Риски и меры:** выбор стека затягивается → таймбокс на решение, критерии (кроссплатформенность, производительность CPU-рендера/сжатия, зрелость UI/тестов, лицензии); преждевременная оптимизация → минимальный каркас без доменной логики; расползание структуры → следовать `02`/ADR.

**Тесты:** unit (util/geometry/ports/policy), архитектурные тесты зависимостей, smoke CI, проверка redaction логов.

---

### P1. Core Data Model · Pixel Engine · Color

**Цель:** реализовать каноническую модель документа, тайловый CoW-`PixelBuffer` и цветовую систему с формулами — основу всех последующих подсистем.

**Зависимости:** P0.

**Работы и результаты:**

- `core/model`: `Document`, `Sprite`, `CanvasSpec`, `Layer` (kind image/group/reference/tilemap — последний зарезервирован), `Frame` (`FrameId`, `durationMs`), `Cel`, `CelContent`, `FrameTag`, `PaletteSet`/`Palette`/`PaletteEntry`, `Selection`, `DocumentSettings`, `DocumentMetadata`, ID-типы; инварианты и валидаторы (`02` §7, `03`).
- `core/pixel`: `PixelBuffer` (разреженные тайлы 64×64), `Tile`, `TileRef`, `TileArena`/`ContentStore` (refcount, пул), `PixelView`, `PixelDraft` (CoW, `writableTile`, `setPixel`, `writeSpan`, `fillRect`, `blit`, `finish` → `TileDeltaSet`/`dirty`/`noOp`), `Region` (union/subtract/intersect/clip/translate/bounds), расширение/trim контента, хеши/CRC32C.
- `core/color`: `ColorValue` (hex/rgba/palette_index, парсер/канонизация), `RGBA8`/`Indexed8`/`Gray8A` операции, `ColorMapper` (точное/ближайшее совпадение weighted_rgba, кэш), палитровые утилиты (`transparentIndex`, alpha записей), формулы `mul8`/`lerp8`/luma, **все 19 blend-функций и source-over** (эталонные целочисленные функции), onion tint, median cut (детерминированный) — как чистые функции с golden-векторами.
- Сериализация модели в промежуточное представление (для будущего `.pixora`/истории) — без формата контейнера (P6).
- Micro-benchmark-заготовки для тайлов/цвета (baseline позже).

**Критерии готовности:**

- Инварианты модели представлены проверяемыми функциями/типами; конструкторы не допускают невалидных состояний.
- CoW-тесты: изменение draft не мутирует base; linked-безопасность; повторная запись тайла копирует один раз; пустые тайлы не выделяются; освобождение по refcount (тестовый хук); `mutate → revert` property-тесты.
- Golden-векторы цветовых конверсий/blend-функций/median cut/парсера `ColorValue` проходят; покрыты граничные значения (0,1,127,128,254,255).
- Unit/property-тесты зелёные; архитектурные тесты соблюдены.

**Риски и меры:** неоднозначность Indexed (alpha записей/transparentIndex) → зафиксировано в `10`/ADR-0013, golden-тесты; ошибки округления формул → целочисленные спецификации и реперные векторы; размер тайла → скрыт за `TileGeometry`, пересмотр по бенчмаркам (ADR-0002); разреженные карты больших холстов → замеры позже, задел на персистентные структуры.

**Тесты:** unit (geometry, pixel, color, model invariants), property (`PixelDraft`/CoW/revert, регионы), refcount/утечки, golden цветовых таблиц/median cut.

---

### P2. History/Transactions · Rendering core

**Цель:** реализовать обратимые изменения (Change/транзакции/история) и CPU-эталонный композитор с кэшем и инвалидацией.

**Зависимости:** P1.

**Работы и результаты:**

- `core/history`: `Change` (PixelContentDelta, структурные команды), `ChangeSet`, `TransactionScope` (overlay, read-your-writes, схлопывание повторных изменений), `DocumentMutator` (apply/revert, commit → snapshot/revision), `HistoryTree` (ветки, preferredChild, undo/redo), `HistoryEntry`, `CheckpointStore`, `HistoryMemoryPolicy` (бюджеты, компактизация, вытеснение веток), `savedState`/`isModified`, coalescing-механика (по ключу/окну).
- `core/document`: `DocumentStore`/`DocumentSnapshot` (иммутабельные снимки, версии/штампы: treeVersion/layerVersion/celVersion/frameOrderVersion/paletteVersion), сервисы мутаций для слоёв/кадров/cel’ов/палитр/selection (внутренние команды).
- `core/render`: `RenderPlan`, CPU `Compositor` (порядок слоёв, zIndex, clip groups, isolated groups, pass-through, opacity/blend/visibility, background/reference, палитровые режимы), `Surface`/тайловый рендер, `SceneTileCache` (ключи, `deps`-токены, LRU по байтам), `CompositorCache.invalidate(event)` (регионная инвалидация), `RenderBackend`-порт + `CpuRenderBackend`; onion skin — базовая поддержка (опции/проходы) или в P5 (см. ниже: каркас в P2, полные тесты/интеграция в P5).
- Reference-композитор (попиксельный, без кэша/оптимизаций) для property-тестов.

**Критерии готовности:**

- Golden-изображения: 19 blend-режимов × alpha/opacity × форматы × фон; группы/clip groups/zIndex/фон; «полный кадр == сумма тайлов»; pass-through == isolated; детерминизм при параллельном рендере.
- Property-тесты: случайные документы → тайловый композитор == reference; кэш после случайных изменений всегда валиден (сравнение со свежим рендером).
- Model-based тесты истории: случайные последовательности валидных Change/команд → apply/revert/undo/redo/ветвление/компактизация совпадают с эталонной моделью; память освобождается.
- Инварианты документа проверяются при commit; ошибки не оставляют полуприменённых изменений.

**Риски и меры:** сложность семантики clipping/групп → ADR-0014, golden + reference; ошибки инвалидации → fail-safe токены + property-тесты; память истории → бюджеты/компактизация + тесты; высокая стоимость CPU-рендера → профилирование на P5, оптимизации (skip empty/pass-through/параллелизм), GPU позже.

**Тесты:** golden-рендер, reference-композитор property, cache-инвалидация, model-based history, unit Change/apply/revert, smoke-бенчмарки (B8/B9 baseline-заготовка).

---

### P3. Application API · headless tools

**Цель:** собрать `PixoraApp` — единый публичный API (Command/Query/Preview/Subscription/Task/Workspace) и headless-инструменты (программные примитивы 12 инструментов) без UI, MCP и полноценных файловых форматов.

**Зависимости:** P2.

**Работы и результаты:**

- `PixoraApp` и фасады (`12`): Command/Write (`execute`, операции документа/слоёв/рисования/выделения/кадров/тегов/палитры/истории), Query/Read, Preview (рендер PNG-превью документ/кадр/слой/регион/лист с лимитами — базовый PNG-энкодер для превью), Subscription (`subscribe`/события с `seq`/`dirty`), TaskManager (`TaskJournal`, задачи для долгих операций), Workspace (`get_workspace_state`, contexts), `TransactionManager` (lease, TTL, idempotency, `begin/commit/rollback`, `revoke_write_lease` API, конфликты), Policy/scopes (базовая модель principal/scopes; roots — заготовка), Artifact Store (в памяти/временный каталог), аудит-каркас.
- `core/tools`: `ToolRegistry`, `ToolDescriptor` (JSON Schema), `ToolSession`, `ToolContext`, `ToolPreview`, `ToolChangeSet`, `ToolGeometry`/`Ink`/`Brush`; программные примитивы: `draw_pixel`, `draw_line`, `draw_rectangle` (filled), `draw_ellipse` (filled), `draw_polygon`, `fill_area`, `erase_area`, `sample_color`, выделения (`create/clear/invert/move/delete_selection_content`), `move_layer_content`, `move_selection`; `get_pixel`; `apply_operations` (атомарный план, ошибки с `operation_index`); Interactive-сессия инструментов (API-уровень) — для будущего UI и parity.
- Операции слоёв/кадров/тегов/палитры (`12` §6.3, 6.6, 6.7) — полный набор API (без file format export, кроме preview; экспорт — P6).
- Коды ошибок (`12` §4.3), `ResultEnvelope`/`ErrorEnvelope`, idempotency store, optimistic `expected_revision`.
- Headless-драйвер для интеграционных тестов (in-process вызовы API); заготовка внутренней CLI-команды/тест-раннера (не публичный CLI).

**Критерии готовности:**

- Headless-сценарий «создать документ → нарисовать фигуры/слои → создать/дублировать кадры → теги/длительности → preview → undo/redo → commit/rollback транзакций» проходит через API.
- Golden-тесты инструментов; property/parity прямого API и `ToolRunner`/Interactive-сессии; тесты lease/TTL/идемпотентности; `apply_operations` (атомарный откат, `atomic=false`); события/`dirty` согласованы с `12`.
- Preview: PNG-байты детерминированы, лимиты/даунскейл (`effective_scale`, `truncated`) работают; staged-preview в транзакции.
- Все операции покрыты интеграционными тестами; каталог ошибок соответствует документации.

**Риски и меры:** нестабильность DTO до MCP → как можно раньше P4; расползание объёма API → строго по `12`, всё лишнее — в P5/P6/P7; преждевременное усложнение Policy → базовая модель с заделом под P7/безопасность; preview PNG → минимальный детерминированный энкодер, полный PNG-адаптер в P6.

**Тесты:** интеграционные API-сценарии, golden инструментов, property/parity, транзакции/lease, preview, smoke B4/B6.

---

### P4. MCP Vertical Slice 0 (ранняя проверка MCP)

**Цель:** как можно раньше проверить MCP-архитектуру (`2026-07-28`, stateless, тонкий адаптер, Application API, preview, транзакции, ошибки) на минимальном вертикальном срезе — до полной реализации инструментов, форматов, MCP и UI.

**Зависимости:** P3.

**Объём вертикального среза (рекомендуемый минимум):**

- `pixora-mcp` как отдельный модуль/процесс с **stdio**-транспортом (newline-delimited JSON-RPC; логи в stderr; EOF shutdown; `notifications/cancelled`), режим `--headless` со встроенным AppHost (attached-режим может быть заглушен/реализован через локальный in-process мост на этом этапе или отложен до P7; допустимо начать с headless, чтобы проверить протокол).
- Протокол `2026-07-28`: `_meta` (protocolVersion/clientInfo/clientCapabilities), `server/discover`, `tools/list`, `tools/call` (`resultType:"complete"`, `content`, `structuredContent`, `isError`), ошибки protocol vs tool, `notifications/progress`, отмена; заготовка `subscriptions/listen` (опционально: `resourcesListChanged`/`resourceSubscriptions` для минимального ресурса) — по возможности включить, чтобы проверить SSE/подписки раньше.
- Минимальный каталог (например, 12–16 инструментов): `create_document`, `get_document_info`, `get_document_structure`, `get_canvas_info`, `create_layer`, `draw_pixel`, `draw_line`, `draw_rectangle` (filled), `fill_area`, `begin_transaction`, `commit_transaction`, `rollback_transaction`, `get_document_preview`, `undo`, `redo`, `get_task_status`/`cancel_task` (если `apply_operations` уже в P3 — включить `apply_operations`). При наличии в P3 — `create_frame`/`duplicate_frame` для проверки анимационного сценария.
- Stateless handles: `document_id`, `transaction_id`; `"active"` alias с resolved ID; stateless-перезапуск адаптера (повторный вызов работает).
- Preview: `get_document_preview` → `image` content (PNG) + `structuredContent` + `resource_link` (artifact); staged-preview по `transaction_id`.
- Policy-минимум: профиль запуска (scopes `documents:read/create/write`, `export` для preview/artifact), read-only профиль; ошибки `WRITE_LEASE_HELD`/`REVISION_CONFLICT`/`LEASE_REVOKED` (takeover тестируется на уровне API); минимальная заготовка MRTR для одного destructive-инструмента (например, `delete_layer` не входит в срез — можно проверить на `rollback`? нет; лучше включить `delete_layer` или отложить MRTR до P7, зафиксировав в выводах; **рекомендация:** включить `erase_area` или `delete_layer` в срез для проверки MRTR на реальном клиенте).
- In-memory MCP-транспорт для тестов + реальный stdio-процесс для интеграционного теста с MCP-хостом/конформанс-клиентом.
- Минимальный аудит вызовов (stdout/stderr/лог AppHost).

**Критерии готовности:**

- Реальный MCP-хост (или конформанс-клиент) подключается по stdio, получает `server/discover`/`tools/list` и выполняет вертикальный сценарий: `create_document` → `begin_transaction` → серия рисующих вызовов → `get_document_preview(transaction_id)` (виден промежуточный результат) → `commit_transaction` (одна запись Undo) → `get_document_info` → `undo` → preview. Ошибка на середине → `rollback`/откат; тест отмены/прогресса.
- Stateless-тест: перезапуск процесса адаптера между вызовами (headless: документ должен быть сохранён/переоткрыт? — в headless без файлов перезапуск теряет документы; поэтому stateless-перезапуск проверяется в attached/in-memory варианте с живым AppHost; в headless фиксируем это ограничение и проверяем повтор с `idempotency_key` в пределах жизни процесса). `[Р]`
- Адаптер не содержит графической логики: код-ревью + тесты, что каждый handler — тонкая обёртка (маппинг аргументов/ответов).
- Зафиксированы выводы/проблемы (ADR-0010 обновляется при необходимости): чего не хватало в API (например, `meta.task_id`, preview-структура, коды ошибок), что упростить/исправить до P5–P7.
- Smoke-бенчмарк B16 (оверхед stdio/JSON-RPC vs прямой API).

**Риски и меры:** несоответствие спецификации/клиенту → conformance-тесты по JSON-схемам `2026-07-28`, тест с реальным хостом; расползание среза → жёсткий список инструментов; headless-ограничения (нет файлов до P6) → срез строится на create_document в памяти; время → таймбокс, главное — проверить протокол, транзакции, preview, ошибки; отсутствие MRTR в раннем клиенте → подтверждения тестируются in-memory.

**Тесты:** протокольные (discover/list/call/errors/cancel/progress), инструментные (срез), stdio-интеграция, in-memory транспорт, parity MCP ↔ API для среза, stateless/идемпотентность, аудит.

---

### P5. Full Tool Engine · Animation · Rendering cache

**Цель:** довести до полного объёма инструменты, анимацию и кэш рендера; завершить все API-операции, не зависящие от файловых форматов.

**Зависимости:** P4 (обратная связь по API/MCP), P2.

**Работы и результаты:**

- **Инструменты:** все 12 интерактивных инструментов через `ToolSession` (Pencil, Eraser, Eyedropper, Paint Bucket, Line, Rectangle, Filled Rectangle, Ellipse, Filled Ellipse, Selection, Move [режимы cel/pixels], Zoom → `ViewIntent`), pointer-поток, preview, отмена, модификаторы; parity с программными примитивами; полный набор `Ink` (`normal`, `copy`), brush (size/shape).
- **Анимация:** `PlaybackPlanner` (все режимы/направления/repeat), `PlaybackSession` + порт `Clock`/`Scheduler`, onion skin (полная интеграция в рендер: merge/red_blue_tint, behind/in_front, loopTag, currentLayerOnly, лимиты), frame ops (`create/duplicate/delete/reorder`, `set_frame_duration(s)`, теги `create/update/delete`), linked cels/continuous, `get_timeline`/`get_animation_info`/`get_frame_info`, Interactive playback-операции API.
- **Рендеринг/кэш:** завершение `SceneTileCache` (все виды инвалидации: pixel/props/structure/palette/frame; параллельный рендер тайлов; приоритеты), `PreviewTileCache`, token-валидация, оптимизации (skip empty, pass-through, ранний выход, bounding box пересечения), базовый `GroupTileCache` (P1 — по результатам профилирования), `get_render_tiles` для UI, `Preview` для всех target (включая `spritesheet` preview без JSON), staged-preview с overlay.
- **Палитра/цвет:** полные палитровые операции API (create/add/remove/set color/transparentIndex/import-export — кроме форматов файлов, которые в P6; `map_to_palette` — P1), FG/BG контекст, Eyedropper.
- **API-полнота (без файлов):** все операции `12` §6, не относящиеся к `open/save/export` и форматам (включая `get_history`/`get_undo_redo_state`, `get_selection`, `list_tasks`, контексты, `get_workspace_state`).
- Обновление MCP-среза (P4) при изменении API (поддержка контракта; полный MCP — P7).

**Критерии готовности:**

- Golden-тесты всех инструментов (RGBA/Indexed/GrayA, границы, кисть, opacity, ink, выделение, фон); parity Interactive ↔ ToolRunner ↔ MCP (для инструментов, входящих в срез/каталог).
- Анимационные тесты: табличные `PlaybackPlanner`, `PlaybackSession` с виртуальными часами, frame ops/теги/linked cels, onion skin golden, экспорт таймингов (подготовка данных для GIF/листа).
- Кэш: hit/miss метрики, инвалидация по всем типам изменений, сравнение с свежим рендером; профилирование и базовые метрики B5/B7/B9/B11; отсутствие регрессий против reference.
- Все API-операции (без файлов) покрыты интеграционными тестами; ошибки/лимиты соответствуют `12`/`14`.

**Риски и меры:** сложность анимационных краевых случаев → табличные тесты; onion skin/группы → golden/reference; производительность рендера при многих слоях → профилирование, оптимизации, `GroupTileCache` при необходимости; расхождение Interactive/программных путей → единые примитивы + parity-харнесс; расползание палитровых P1-функций → строго по объёму.

**Тесты:** golden инструментов/onion, табличные playback, виртуальные часы, frame/tag/linked-cel, render-cache property, parity, B5/B7/B9/B11 (baseline/tuning).

---

### P6. File Format Engine

**Цель:** реализовать сохранение/открытие/экспорт/импорт: `.pixora` (полный формат, миграции, recovery), PNG, Sprite Sheet+JSON, JSON metadata, ASE import/export, GIF export, палитровые кодеки; интегрировать FileService/WorkspaceRoot и задачи.

**Зависимости:** P5 (полная модель/рендер/анимация для сериализации и экспорта); отдельные кодеки (палитровые, PNG-энкодер/декодер) могут разрабатываться параллельно с P5.

**Работы и результаты:**

- **`.pixora`:** контейнер (Header, chunk records, TOC, Footer, CRC32C, кодеки raw/zlib), чанки `META`, `DOCM`, `PLTE`, `PIXL` (тайловый layout с `empty_value`), `THMB`, `PREV`, `EXTN`; канонический детерминированный JSON; writer (потоковый, параллельное сжатие с детерминированной сборкой, temp+rename через FileService); reader (границы/CRC/лимиты распаковки, `recover_partial`, будущие версии → `FORMAT_UNSUPPORTED`); `MigrationRegistry` + первые миграции/фикстуры; сохранение/открытие в `PixoraApp`/`FileService` (`save_document`, `open_document`, `already_open`, `FILE_CHANGED_ON_DISK`, `savedState`).
- **PNG:** полноценный адаптер чтения (color types 0/2/3/4/6, 8 бит + 1/2/4-bit indexed/gray, tRNS, лимиты, CRC/inflate-защита) и записи (RGBA/RGB/Indexed/Gray, опции, потоковость); `export_png`.
- **Sprite Sheet + JSON и JSON metadata:** раскладки (horizontal/vertical/rows/columns/packed), padding/extrude/trim/ignoreEmpty/scale/powerOfTwo, JSON hash/array, `export_spritesheet`, `export_json_metadata`; атомарная парная запись; артефакт-бандлы.
- **ASE:** импорт (все режимы, слои/группы, linked cel’ы, палитры по кадрам, теги, user data, slices/tilesets, color profile; ошибки/предупреждения) и экспорт (маппинг модели, linked cel’ы, порядок чанков, zlib, user data/расширения); `export_ase`; round-trip.
- **GIF:** экспорт (кадры/тег, loop, длительности/округление, палитра/квантование, прозрачность, disposal), `export_gif`.
- **Палитровые кодеки:** GPL, ACT, JASC-PAL, RIFF PAL, COL, HEX; `import_palette`/`export_palette` (API).
- **FileService/WorkspaceRoot:** канонизация/root-jail/симлинки/overwrite/атомарная запись; Artifact Store на диске/TTL; задачи импорта/экспорта (прогресс/отмена/таймауты); лимиты; аудит файловых операций; recovery journal + autosave (checkpoint + журнал закоммиченных транзакций, восстановление).
- `export_*`/`open_document`/`save_document` в API (для MCP — в P7).

**Критерии готовности:**

- `.pixora`: golden-байты, round-trip (модель+рендер), повреждения/CRC/усечение/неизвестные чанки/будущие версии, recovery-режим, миграции, атомарность при инъекции сбоя, детерминизм.
- PNG/Sheet/JSON/ASE/GIF/палитры: тесты из `19` §3.4 зелёные; импорт `sample.aseprite` и синтетических фикстур; round-trip ASE; предупреждения/ошибки соответствуют `11`.
- FileService: path traversal/симлинки/overwrite/read-only root отклоняются; ошибки не раскрывают абсолютные пути; задачи отменяются/прогрессируют.
- Recovery: симуляция сбоя → восстановление только закоммиченного; исходный файл не перезаписан.
- Бенчмарки B1/B2/B3/B13 — первые baseline-значения; fuzz-набор парсеров запущен в nightly.

**Риски и меры:** ASE-совместимость (linked cel placement, tilemap/tileset, user data, палитры по кадрам) → синтетические фикстуры, round-trip, консервативные предупреждения; миграции/будущие версии → явные версии + тесты; zip-бомбы/повреждения → потоковый inflate с лимитами, fuzz; GIF-квантование → golden/декодер, лимиты; парная запись листа+JSON → temp+rename/откат; кроссплатформенные пути/rename → тесты на Windows/POSIX.

**Тесты:** file-format suite, fuzz (nightly), round-trip, recovery, FS-security, отмена/прогресс, B1/B2/B3/B13.

---

### P7. Full MCP

**Цель:** довести MCP-адаптер до полной спецификации: все 59 инструментов, ресурсы/шаблоны/промпты, оба современных транспорта (stdio + loopback Streamable HTTP), Tasks extension, MRTR-подтверждения, подписки, безопасность/аудит/лимиты, attached-режим через локальный RPC и встроенный HTTP-endpoint.

**Зависимости:** P6 (экспорт/импорт), P5, P4 (архитектура/выводы).

**Работы и результаты:**

- **Каталог:** 55 уникальных инструментов ТЗ + 4 вспомогательных (`apply_operations`, `get_history`, `get_task_status`, `cancel_task`); все схемы/ответы/ошибки по `14`; `outputSchema`; аннотации; фильтрация по scopes; детерминированный порядок; пагинация `tools/list` (50/100); `ttlMs`/`cacheScope`.
- **Протокол `2026-07-28`:** полный `server/discover`; `_meta`/версии; `tools/call` (текст + `structuredContent` + `image`/`resource_link` для preview); `resources/list|templates/list|read`; `prompts/list|get`; `subscriptions/listen` (фильтры, acknowledged, subscriptionId, коалесцирование, graceful closure, отмена); `notifications/progress`; `notifications/cancelled`; MRTR для всех destructive-операций (+ `confirm`-политики); Tasks extension (`CreateTaskResult`, `tasks/get`, `tasks/update`, `tasks/cancel`, `notifications/tasks`, TTL, pollInterval).
- **Транспорты:** stdio (полный); Streamable HTTP modern (POST `/mcp`, JSON/request-scoped SSE, bearer, `Origin`/`Host`, `MCP-Protocol-Version`/`Mcp-Method`/`Mcp-Name`, без GET/session/Last-Event-ID, лимиты/таймауты); локальный RPC между `pixora-mcp` (attached) и AppHost (per-user токен/ACL, обнаружение экземпляра); встроенный loopback HTTP-endpoint в AppHost (опция Desktop); headless HTTP-режим; legacy-слой `2025-11-25` (флаг, `initialize`/сессии/GET SSE/server-initiated requests/старые подписки) — отдельно, выключен по умолчанию.
- **Ресурсы/промпты:** все URI/шаблоны, JSON-схемы содержимого, обновления/уведомления, лимиты/кэширование (`15`); 6 промптов с аргументами и текстами (`15` §6).
- **Policy/безопасность:** Principal/scopes/профили (`viewer`, `artist`, `exporter`), WorkspaceRoot grants, подтверждения (режимы `elicitation`/`explicit_arg`/`disabled`/`deny`), rate limits/квоты, `requestState` AEAD, аудит всех категорий, redaction логов, protection from prompt injection/утечек; `lease:revoke` только UI/API.
- **Интеграция с задачами/историей:** TaskBridge, idempotency, ProgressRelay, EventBridge, PreviewBridge; обновление MCP-среза P4 до полного каталога; синхронизация с UI-события (для будущего UI).
- **Документация/контракт:** тесты соответствия `14`/`15` фактическому каталогу (docs-as-code); обновление ADR-0010 по итогам.

**Критерии готовности:**

- Все MCP-протокольные/инструментные/ресурсные/промпт-тесты (`19` §5) зелёные; parity MCP ↔ API для всех 59 инструментов; conformance по JSON-схемам `2026-07-28`.
- Реальные транспорты: stdio и HTTP-тесты (включая 401/403/400/413/429, заголовки, SSE-отмену, graceful closure, переподключение); attached-режим с живым AppHost (stateless-перезапуск адаптера); headless-режим.
- Security-набор (`16` §11 / `19` §6) зелёный: подтверждения/MRTR, path traversal/симлинки, лимиты/zip-бомбы, prompt injection, утечки.
- Tasks/MRTR/подписки: полные жизненные циклы, включая `input_required`/`tasks/update`, decline/cancel/tamper, отмену запросов, отсутствие незапрошенных уведомлений.
- Smoke-бенчмарк B16 (stdio/HTTP overhead).

**Риски и меры:** объём каталога/рассинхрон со схемами → генерация схем из одного источника + docs-as-code тесты; транспортная безопасность → чек-лист, автотесты, ревью; MRTR/Tasks state machines → сценарные тесты; attached RPC/обнаружение экземпляра → интеграционные тесты с реальным процессом; legacy-слой → изоляция, отдельный набор тестов, не блокирует modern.

**Тесты:** протокольные (modern + legacy), инструментные (59), ресурсы/промпты, транспорты (in-memory/stdio/HTTP), безопасность, parity, Tasks/MRTR/подписки, B16.

---

### P8. Desktop UI

**Цель:** реализовать Desktop-приложение по `17_UI_ARCHITECTURE.md` поверх `PixoraApp` in-process: полноценный холст, панели, инструменты, таймлайн, палитру, свойства, AI Activity, файловые диалоги, настройки.

**Зависимости:** P5 (инструменты/анимация/рендер), P6 (форматы/файлы/задачи), P7 (AI Activity/события/подтверждения/HTTP-endpoint для настроек).

**Работы и результаты:**

- Application Shell: главное окно, вкладки документов, меню, палитра команд, горячие клавиши, обработка ошибок/уведомлений, стартовый экран/File Browser.
- Canvas View: тайловый рендер (`get_render_tiles`), клиентский LRU, zoom/pan (ViewState), оверлеи (сетка, выделение, ToolPreview, AI staged-подсветка, курсор), GPU-презентация/CPU-блит, DPI.
- Input System: нормализация pointer/keyboard/wheel, фокус, модификаторы, IME, drag-and-drop; Interactive Facade (tool sessions, playback, render tiles subscription).
- Toolbar + Tool Options, Layers Panel, Timeline Panel (кадры, теги, cel-сетка, playback, onion skin), Color Palette Panel (свотчи, FG/BG, редактор цвета, палитровые операции), Properties Panel, Status Bar.
- AI Activity Panel + баннер транзакции: lease-состояния, staged-превью, прогресс задач, ошибки, «Остановить задачу», «Забрать управление», Undo AI-записи; синхронизация с MCP-событиями.
- Диалоги: создание документа, сохранение/закрытие с подтверждением, экспорт (PNG/GIF/Sheet/ASE/JSON) с превью параметров, восстановление после сбоя, настройки (UI, клавиши, roots, MCP endpoint/токены/профили/подтверждения, производительность).
- UI-стор/reducer’ы, батчинг событий, инкрементальные обновления, виртуализация; локализация (минимум один язык + инфраструктура), темы, базовая доступность.

**Критерии готовности:**

- Все сценарии UI из `17` работают: рисование всеми инструментами, слои/группы, кадры/теги/playback/onion, палитра/FG-BG, Undo/Redo, сохранение/открытие/экспорт, настройки, восстановление.
- AI Activity/lease/takeover: сценарии S02/S04/S05/S12/S24 (UI-часть) проходят; редактирование блокируется во время AI-транзакции и разблокируется после commit/rollback/takeover; staged-превью отображается и снимается; Undo AI-задачи работает.
- Parity UI ↔ MCP (`19` §4): все паритетные сценарии проходят; инкрементальность (счётчики запросов) подтверждена тестами.
- UI-тесты (компонентные/интеграционные) и golden screenshots Canvas View; smoke-бенчмарк B10 (панорама/зум), B12; отсутствие блокировки UI-потока на длительных операциях.
- Smoke-проверка доступности/локализации; UI-руководство пользователя (краткое).

**Риски и меры:** объём UI и синхронизация состояния → reducer-тесты, parity-харнесс, инкрементальные обновления, виртуализация; задержки ввода/рендера → приоритеты, батчинг, кэш тайлов, профилирование B10; UX-конфликты с lease → заранее определённые состояния/баннеры, тесты S04/S05; кроссплатформенные UI-различия → CI-матрица, ручной smoke.

**Тесты:** UI-компонентные/интеграционные (с фейковым/встроенным AppHost), синтетические pointer-события, parity, AI-сценарии, golden screenshots Canvas, B10/B12 smoke, accessibility/l10n smoke.

---

### P9. Integration · Hardening · Release

**Цель:** стабилизировать и подготовить релиз Pixora 1.0: полный регресс, безопасность, производительность, восстановление, упаковка/документация.

**Зависимости:** P8 + все предыдущие.

**Работы и результаты:**

- Полный прогон приёмочных сценариев S01–S28 (`19` §8) на всех транспортах/режимах (Desktop attached, headless, HTTP, legacy-off/on).
- Fuzz/soak/длительные property-тесты; устранение найденных дефектов; утечки памяти/ресурсов.
- Производительность: профилирование и оптимизация узких мест по бенчмаркам B1–B17; фиксация бюджетов/порогов регрессии; проверка деградации под нагрузкой (rate limit/очереди/подписчики).
- Безопасность: финальный security review (угрозы `16` §1.3), пентест-чек-лист (path traversal, MRTR, токены, prompt injection, DoS), проверка redaction логов/аудита, отзыв токенов/сессий.
- Восстановление/надёжность: сбои на разных этапах записи/commit, восстановление, миграции со всех поддерживаемых версий, резервное копирование/атомарность.
- Документация: руководство пользователя, руководство по MCP-подключению (stdio/HTTP, профили, безопасность), migration notes, известные ограничения; синхронизация `Documentation/Architecture/` с фактической реализацией (ADR-статусы, отклонения).
- Упаковка/поставка: сборки Desktop и `pixora-mcp` для целевых ОС, подпись/установщик (политика), проверка первого запуска, настройки по умолчанию (HTTP endpoint выключен, подтверждения включены, roots минимальны).
- Release candidate → бета-период (по возможности) → релиз 1.0; план исправлений и обратной связи.

**Критерии готовности:**

- S01–S28 и полный автонабор зелёные на релизном кандидате; нет открытых дефектов уровня блокеров/критических.
- Все security-пункты `16` §11 подтверждены тестами/ревью; лимиты/подтверждения/аудит работают по умолчанию.
- Бенчмарки: baseline/бюджеты зафиксированы, регрессий нет; soak-тесты без утечек.
- Документация полна и согласована; упаковка устанавливается и работает на целевых ОС; сценарий «пользователь + агент через MCP» пройден end-to-end (Desktop + attached stdio и/или HTTP).
- ADR/архитектурные документы отражают принятые в ходе реализации решения (обновления или новые ADR).

**Риски и меры:** поздние интеграционные дефекты → ранние вертикальные срезы (P4) и постоянные parity/интеграционные тесты; платформенные различия (пути/rename/симлинки/DPI/ввод) → CI-матрица, ручной smoke; производительность на больших данных → бенчмарки с P5–P6, оптимизация до релиза; объём security-ревью → чек-листы и автоматизация с P4/P7.

**Тесты:** полный регресс, приёмочные S01–S28, fuzz/soak, security, benchmarks, кросс-платформенный smoke, ручной E2E-сценарий с MCP-хостом.

---

## 3. Когда и почему реализуется MCP

| Вопрос | Решение |
|---|---|
| Когда появляется первый MCP? | **P4 — сразу после P3 (Application API + headless tools), до полного Tool Engine, Animation, File Formats и UI.** |
| Почему не в конце (после UI)? | MCP — ключевая особенность Pixora; рано проверяет пригодность Application API (DTO, транзакции, preview, ошибки, идемпотентность, handles), протокол `2026-07-28` (stateless, `_meta`, `server/discover`, `content`/`structuredContent`, ошибки), стабильность headless-режима и удобство для агента. Дефекты API, найденные на P4, дешево исправить до P5–P7. |
| Что входит в P4? | Тонкий адаптер, stdio, modern-протокол, минимальный каталог (create/open-less/read/draw/layer/tx/preview/undo/redo), `get_document_preview` (PNG + staged), ошибки/прогресс/отмена, минимальный policy/аудит, in-memory тесты + реальный хост. |
| Когда полный MCP? | **P7** — после P6 (форматы/экспорт) и P5 (полные инструменты/анимация): все 59 инструментов, ресурсы/промпты, HTTP, Tasks, MRTR, подписки, legacy-слой, полная безопасность. |
| Как MCP влияет на UI? | UI (P8) строится после полного MCP, но использует те же API/события и модели lease/AI Activity; сценарии синхронизации UI/MCP проверяются parity- и приёмочными тестами. |
| Что если P4 выявит проблемы протокола/API? | Выводы фиксируются, ADR-0010/0009/0012 обновляются, исправления вносятся в API (P3/P5) до P7; срез P4 поддерживается актуальным. |

---

## 4. Возможные параллельные потоки и контрольные точки

| Поток | Когда | Примечание |
|---|---|---|
| Кодеки форматов (PNG/палитры/парсеры) | Параллельно с P2–P3 (чистые функции) и P5 (интеграция в P6) | Требуют только базовых типов P1; снижают риск P6 |
| Бенчмарк-харнесс и генераторы D1–D9 | P1–P2 (заготовка), наполнение с P3 | Ранние baseline для B4/B6/B9/B8 |
| Тестовая инфраструктура (in-memory MCP-транспорт, parity DSL) | P3 (начало), активно в P4 | Ускоряет P4/P7 |
| UI-каркас (окно, панели-заглушки, reducer-каркас) | После P6/P7, не раньше стабилизации API/событий; ранний прототип Canvas View допустим параллельно P7 на тестовом AppHost | Не отвлекает от P7, но сокращает риск P8 |
| Документация (руководство пользователя/MCP) | P7–P9 | Синхронно с реализацией |

**Контрольные точки (gates):**

- **G0 (конец P0):** инженерный фундамент и CI готовы.
- **G1 (конец P2):** модель/пиксели/история/рендер доказаны golden/property-тестами.
- **G2 (конец P3):** headless-редактор работает через Application API.
- **G3 (конец P4):** MCP Vertical Slice 0 принят реальным MCP-хостом/конформанс-клиентом; выводы по API/протоколу зафиксированы. ← **ключевая ранняя проверка MCP**
- **G4 (конец P5):** полные инструменты/анимация/кэш; все не-файловые API-операции.
- **G5 (конец P6):** форматы/сохранение/экспорт/recovery доказаны round-trip/fuzz/golden.
- **G6 (конец P7):** полный MCP соответствует `13`–`16` и проходит security/conformance/parity.
- **G7 (конец P8):** Desktop UI полон, parity UI↔MCP и AI Activity/takeover подтверждены.
- **G8 (конец P9):** релиз-кандидат проходит S01–S28, security, бенчмарки, soak.

---

## 5. Первый технический этап (P0): предложение к запуску

**Цель этапа:** получить минимальный, но полноценный инженерный фундамент, на котором команда может параллельно начать P1 (модель/пиксели/цвет) и подготовить тестовую/бенчмарк-инфраструктуру.

**Состав работ (пакеты):**

| WP | Содержание | Результат |
|---|---|---|
| WP0.1 | Выбор стека и репозиторная структура; сборочная система; линтеры/форматтеры; матрица целевых ОС | Коммит-скелет проекта, сборка на целевых ОС |
| WP0.2 | Базовые типы/порты (`Result`, `ErrorCode`, `Rect/Region`, `Clock`, `IdGenerator`, `CancelToken`, `ProgressSink`, `ByteSource/ByteSink`, конфигурация политик) | Модуль `core/util` (+ `core/geometry`) с unit-тестами |
| WP0.3 | Тестовая инфраструктура: детерминированные часы/ID, временный FS-порт, генераторы seed, заготовки golden/benchmark, каркас `TestAppHost` | Пакет test-kit, примеры тестов/бенчмарков |
| WP0.4 | CI (сборка/тесты/линтеры/архитектурные тесты зависимостей), отчётность | Зелёный CI, правила зависимостей проверяются автоматически |
| WP0.5 | Логирование/наблюдаемость (структурированные логи, redaction, счётчики) | Модуль логирования + тесты redaction |
| WP0.6 | Процессы: шаблон ADR, DoD, ревью-чек-лист; реестр рисков; политики по умолчанию | Документы процессов, первый ADR (выбор стека/структуры) |
| WP0.7 | Каркас безопасности: отсутствие сети/исполнения кода, пути только через FileService-порт (интерфейс), правила работы с секретами | Интерфейсы/правила, зафиксированные в коде/доке |
| WP0.8 | План P1: разбиение на задачи (модель, `PixelBuffer`, CoW, цвет, golden-векторы), критерии приёмки | Уточнённый план P1 и оценки |

**Определение готовности P0 (DoD):**

1. Проект собирается и проходит CI (unit + архитектурные тесты) на целевых ОС; тестовый раннер и отчёты работают.
2. Модули `core/util`, `core/geometry` и порты реализованы, покрыты тестами; архитектурные правила зависимостей зафиксированы и проверяются.
3. Инфраструктура детерминированных тестов (часы/ID/FS/seed) и заготовки golden/benchmark готовы; пример golden-теста и пример бенчмарка запускаются.
4. Логирование с redaction и каркас политик (лимиты/TTL/таймауты по умолчанию) готовы; security-правила зафиксированы.
5. Принят ADR о стеке/структуре; план P1 с задачами и критериями приёмки готов; риски P0/P1 внесены в реестр.

**Что НЕ входит в P0:** доменная логика документа/пикселей/истории/рендера, Application API, MCP, форматы, UI. P0 не должен превращаться в «прототип редактора».

**Риски P0 и их снятие:** выбор стека (таймбокс, критерии, ADR); избыточная инфраструктура (минимализм, только то, что нужно P1–P4); кроссплатформенные различия (ранняя матрица CI); неопределённость политик (значения по умолчанию с пометкой «политика», пересмотр по бенчмаркам).

---

## 6. Связанные ADR и диаграммы

- `diagrams/development_roadmap.mmd` — граф этапов и контрольных точек.
- ADR-0009 (Application API/AppHost — P3/P4), ADR-0010 (MCP — P4/P7), ADR-0011 (UI/MCP — P8/P9), ADR-0012 (Tool Engine — P3/P5), ADR-0015 (preview — P3/P4/P7), ADR-0016 (расширяемость — после v1.0).
- Тесты/критерии — `19_TESTING_ARCHITECTURE.md`; бенчмарки — `18_PERFORMANCE_ARCHITECTURE.md` §10.
