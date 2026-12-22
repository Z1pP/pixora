# 19. Архитектура тестирования

**ADR:** 0001–0016 (в части проверяемых свойств), особенно 0005 (транзакции), 0006 (история), 0007 (рендер), 0008 (формат), 0010 (MCP), 0011 (UI/MCP), 0012 (инструменты), 0015 (preview). **Связанные документы:** `04_PIXEL_ENGINE.md`, `05_RENDERING_ENGINE.md`, `09_HISTORY_ENGINE.md`, `10_COLOR_MANAGEMENT.md`, `11_FILE_FORMAT_ENGINE.md`, `13_MCP_ARCHITECTURE.md`, `14_MCP_TOOLS_SPECIFICATION.md`, `15_MCP_RESOURCES_PROMPTS.md`, `16_MCP_SECURITY.md`, `18_PERFORMANCE_ARCHITECTURE.md`.

---

## 1. Цели и принципы тестирования

1. **Одинаковое поведение UI и MCP.** Ключевой критерий: одна и та же операция, выполненная через UI (интерактивная сессия инструмента) и через MCP (инструмент → Application API), даёт **тот же документ, историю, рендер и ошибки** (с точностью до обёртки/метаданных). Это проверяется автоматизированным parity-харнессом (§4).
2. **Детерминизм.** Тесты используют порты `Clock`, `IdGenerator`, `Scheduler`, `WorkspaceFS` и детерминированные генераторы случайных чисел (фиксированные seed). Одинаковый вход → одинаковые пиксели/байты/события; время и случайность — только через управляемые порты.
3. **Ядро тестируется без UI и MCP.** Большинство тестов работают с `PixoraApp`/Core in-process; MCP- и UI-адаптеры тестируются отдельно и через parity.
4. **Контракт — источник тестов.** JSON Schema инструментов, структуры ответов, коды ошибок, лимиты, инварианты и диаграммы последовательностей превращаются в проверяемые тесты; расхождение документации и реализации — дефект.
5. **Каждый исправленный дефект получает регрессионный тест.** Golden-файлы и эталонные фикстуры версионируются; изменение golden’а требует явного обоснования и ревью.
6. **Без флаки-тестов.** Тесты не зависят от реального времени/сети/планировщика ОС; performance-тесты отделены от функциональных и запускаются на выделенных/стабильных конфигурациях с трендами, а не жёсткими порогами «на глаз».
7. **Тестируемость заложена в архитектуру:** порты/адаптеры, in-memory MCP-транспорт, внедряемые часы/ID, snapshot-сравнение, stage-хуки для инъекции сбоев (диск/сеть/отмена), ограниченные лимиты в тестовых конфигурациях.

---

## 2. Уровни, виды и инфраструктура тестов

### 2.1. Виды тестов (по ТЗ §13)

| Вид | Что проверяет | Уровень | Где выполняется |
|---|---|---|---|
| **Unit Tests** | Чистые функции/модули: `PixelBuffer`/CoW/Region, `Change` apply/revert, blend-формулы, конвертации цветов, геометрия/растеризация, flood fill, `PlaybackPlanner`, кодеки, валидаторы путей, JSON Schema, AEAD `requestState`, rate limiter, парсеры форматов | Модульный | PR (быстро) |
| **Integration Tests** | Взаимодействие подсистем через `PixoraApp`: транзакции/lease/TTL/takeover, история/компактизация, задачи, Workspace, экспорт/импорт, сохранение/открытие `.pixora`, recovery, подписки/события | Интеграционный (in-process AppHost) | PR / nightly |
| **Rendering Tests** | Golden-изображения blend-режимов, opacity/alpha, групп/clipping/zIndex, onion skin, tile vs full frame, детерминизм, CPU-эталон; preview vs export | Компонентный/интеграционный | PR |
| **Pixel Accuracy Tests** | Побайтовое совпадение пикселей с эталонными моделями: инструменты на границах, тайлы, форматы, масштабирование nearest, экспорт; property-based `mutate → revert → hash` | Unit/Integration | PR |
| **File Format Tests** | `.pixora` (golden-байты, round-trip, повреждения, миграции, recovery), PNG, Sprite Sheet/JSON, ASE import/export, GIF, палитровые кодеки, лимиты/fuzz | Компонентный/интеграционный | PR + fuzz nightly |
| **Animation Tests** | Табличные тесты `PlaybackPlanner`, `PlaybackSession` с виртуальными часами, frame ops, теги, linked cels, onion skin, экспорт таймингов | Unit/Integration | PR |
| **Undo/Redo Tests** | Model-based случайные последовательности, ветвление, coalescing, бюджет памяти/компактизация, `savedState`, AI-группировка, recovery | Property/Integration | PR + nightly длинные прогоны |
| **MCP Protocol Tests** | `server/discover`, версии/`_meta`, stateless-переподключение, `tools/list`/`tools/call`, ошибки protocol vs tool, `subscriptions/listen`, `progress`, `cancelled`, MRTR/`InputRequiredResult`, Tasks extension, stdio/HTTP-транспорты, legacy-слой | Протокольный (in-memory/реальные транспорты) | PR |
| **MCP Tool Tests** | Все 59 инструментов: схемы, happy path, ошибки/коды, лимиты, пагинация, идемпотентность, транзакции; ресурсы и промпты | Интеграционный (через in-memory MCP-транспорт) | PR |
| **UI Tests (по мере реализации UI)** | Компонентные тесты панелей, reducer’ы состояния UI, синтетические pointer-события, AI Activity/lease-сценарии, инкрементальность обновлений, визуальная регрессия | Компонентный/интеграционный | PR/nightly (после P8) |
| **Security Tests** | Аутентификация/авторизация, подтверждения/`requestState`, path traversal/симлинки, лимиты/DoS, prompt injection, утечки в ошибках/логах, транспортные проверки | Интеграционный/негативный | PR + security-набор nightly |
| **Performance Tests** | Бенчмарки B1–B17 (`18` §10): время, память, CPU, hit ratio, регрессии относительно baseline | Бенчмарк-харнесс | Nightly/выделенный стенд + релиз |
| **Regression Tests** | Golden-файлы, эталонные документы, тесты на каждый исправленный дефект, миграционные фикстуры, паритетные сценарии | Все уровни | PR постоянно |

### 2.2. Тестовая инфраструктура

```
┌──────────────────────────────── Test Harness ────────────────────────────────┐
│ Scenario Runner (декларативные сценарии: шаги, драйверы, ожидания)            │
│   ├─ Direct API Driver        (PixoraApp in-process)                         │
│   ├─ MCP Driver               (in-memory MCP transport → pixora-mcp core)    │
│   ├─ Interactive/UI Driver    (синтетические pointer/команды UI-фасада)      │
│   └─ Raw Protocol Driver      (JSON-RPC сообщения для протокольных тестов)   │
│ Oracles: Reference Model · Normalized State Snapshot · Pixel Hashes/PNG      │
│          Golden Images · Error Contracts · Event Trace · Memory/Refcount     │
│ Fakes/Ports: Clock (virtual), IdGenerator (deterministic), Scheduler,        │
│              WorkspaceFS (temp dirs / copy-on-write overlay / fault inject)  │
│ Fixtures: фикстуры, синтетические .pixora/ASE/PNG/GIF/палитры, seed-данные │
│ Reporters: JUnit/JSON, golden diff (pixel/PNG diff), coverage, bench JSON    │
└──────────────────────────────────────────────────────────────────────────────┘
              ▼                                  ▼
   TestAppHost (in-process)            Реальные процессы: pixora-mcp stdio,
   (все подсистемы, тестовые лимиты)   loopback HTTP, headless AppHost
```

- **`TestAppHost`:** собирает `PixoraApp` с тестовыми политиками (уменьшенные лимиты, включённые счётчики, детерминированные ID/часы), с возможностью подмены FileService (in-memory или временный каталог), Artifact Store, портов сжатия/шифрования (для проверки ошибок), инъекции сбоев (ошибка записи на N-м байте, обрыв RPC, отмена).
- **In-memory MCP-транспорт:** вызывает тот же диспетчер/обработчики `pixora-mcp`, что stdio/HTTP, без реальных потоков; позволяет тестировать протокол/инструменты с полным контролем (искусственные задержки, отмена, разрыв соединения, перезапуск адаптера с сохранением handles в AppHost).
- **Реальные транспортные тесты:** запуск `pixora-mcp` как дочернего процесса (stdio) и loopback HTTP-сервера — для фрейминга, EOF, заголовков, Origin/Host, SSE, отмены закрытием потока, переподключения.
- **Reference Model (оракул):** простая независимая реализация для проверяемых свойств — например, попиксельный композитор без оптимизаций (для сверки с тайловым/кэширующим CPU-композитором), наивная модель документа для history/property-тестов (применение операций к копии состояния), эталонный расчёт palette/ближайших цветов.
- **Normalized State Snapshot:** каноническое представление документа для сравнения: JSON модели с **нормализованными ID** (детерминированный `IdGenerator` в тестах даёт предсказуемые ID; при сравнении разных драйверов — маппинг ID по порядку появления/ролям), `contentId → pixelHash (CRC32C)`, `selection`, `savedState`, история (записи с `label`/`origin.kind`/`affectsContent`/дельты-хеши), список событий (нормализованный), рендер-хеши (PNG/RGBA) выбранных кадров/слоёв/превью.
- **Детерминированные ID:** `IdGenerator` в тестах выдаёт последовательности `doc_0001`, `lyr_0001`, `frm_0001`, `cnt_0001`, `tx_0001`, `task_0001`, … (или ULID с виртуальными часами) — это упрощает golden-файлы и diff’ы. В продакшене — UUIDv7/ULID.

### 2.3. Фикстуры и эталоны

- **Синтетические ASE-фикстуры:** `sample.aseprite` (и производные) — импорт/round-trip; все color modes, группы, linked cel’ы (вперёд/назад), zIndex, палитры по кадрам, теги, user data, slices/tilesets, повреждённые/усечённые файлы.
- **Синтетические `.pixora`:** golden-файлы для каждого фиксированного документа (D1–D9 из `18` §10.1, уменьшенные версии), файлы старых `documentFormat` (для миграций), повреждённые (CRC/усечение/неизвестные чанки), с опциональными чанками.
- **PNG/GIF/спрайт-листы/JSON/палитры:** фиксированные входы/ожидаемые байты для кодеков; для GIF — проверка нашим декодером/эталонным парсером в тестовом окружении; для PNG — сравнение с эталонным декодером (независимая библиотека).
- **Golden-изображения:** PNG-эталоны для рендера/инструментов/цветовых режимов; хранятся в репозитории тестов; diff-инструмент показывает пиксельные различия (координаты, RGBA, доля); обновление — только через явную процедуру approve с ревью.
- **Property-based генераторы:** случайные документы (размеры, слои/группы/clipping, кадры/cel’ы, палитры, пиксели), случайные последовательности операций/Undo/Redo/транзакций, случайные файлы/байты для fuzz.

---

## 3. Детализация по видам тестирования

### 3.1. Unit Tests

| Модуль | Ключевые проверки |
|---|---|
| Geometry/Region | Нормализация/объединение/вычитание/пересечение/клиппинг регионов; границы тайлов (63/64/65, отрицательные, краевые тайлы); `bounds`, `isEmpty` |
| PixelBuffer/CoW | `PixelDraft`: чтение/запись, границы, заполнение, blit/mask, расширение контента, `finish()` → `TileDeltaSet`/`dirty`/`noOp`; linked-безопасность (изменение draft не мутирует base); повторная запись тайла копирует один раз; пустые тайлы не хранятся; `ContentId`/тайлы освобождаются по refcount (тестовый арена-хук); property: `apply(delta)` == новый буфер, `revert` == base |
| Color | `mul8`/`lerp8`/clamp; RGBA↔Gray; Indexed↔RGBA (transparentIndex, alpha записей, точное/ближайшее совпадение, tie → меньший индекс); парсер hex и `ColorValue` (ошибки `INVALID_COLOR`/`COLOR_MISMATCH`); blend-функции всех 19 режимов и source-over (реперные значения 0,1,127,128,254,255); onion tint; median cut (детерминизм, golden-палитры) |
| Geometry инструментов | Bresenham/pixel-perfect; кисть (size, края, чётные/нечётные); прямоугольник/эллипс (контур толщиной, заливка, вырожденные размеры 1×1, 1×N, чётные/нечётные); полигон (even-odd, контур, самопересечения); scanline flood fill (4/8 связность, tolerance, contiguous=false, индексный режим) |
| History | `Change` apply/revert для каждой команды; сериализация/десериализация `Change`; `HistoryTree` (ветки, preferredChild, undo/redo указатели); `coalesce` (окно, ключ, склейка old/new); `savedState`/`isModified`; расчёт `memoryBytes` |
| Animation | `PlaybackPlanner` (табличные тесты: 4 направления × режимы × repeat 0/1/2/N × границы × 1 кадр × тег на весь спрайт × перекрытия); `neighborFrames` для onion skin; `FrameNavigator` |
| Форматы (чистые функции) | Заголовки/CRC32C/канонический JSON; кодеки палитр GPL/ACT/JASC/RIFF/COL/HEX (round-trip, повреждённые); PNG-чанки/фильтры (эталонный декодер); JSON-схема sprite sheet; маппинг ASE blend modes/directions; `MigrationRegistry` |
| Application/Policy | Валидаторы параметров/путей; JSON Schema (2020-12) всех инструментов; scopes/роли; rate limiter (token bucket с виртуальным временем); AEAD `requestState` (подпись/проверка, TTL, привязка principal/метода/args digest, nonce); фильтр `tools/list` по scopes |

### 3.2. Integration Tests (Application API / AppHost)

- **Документ:** `create_document` (все режимы/фоны/палитры/ошибки), `open_document`/`save_document`/`close_document`, `get_document_info`/`get_document_structure` (пагинация/курсоры/усечения), `create_context`/`get_context`/`update_context`, `list_roots`.
- **Транзакции/lease:** `begin` → операции → `commit` (одна запись Undo, `revision+1`); `rollback`; no-op commit (`no_change`); `expected_revision` conflict; TTL (виртуальные часы) → auto-rollback; `renew_transaction`; takeover → `LEASE_REVOKED`; повторный commit (идемпотентность); `idempotency_key` (тот же результат/конфликт параметров); схлопывание повторных изменений одного `contentId`; ошибка в транзакции → `Failed` → обязательный rollback; чтение staged владельцем vs других читателей.
- **Задачи:** `apply_operations` sync/background, прогресс, отмена до/после commit, `get_task_status`, `cancel_task`, `list_tasks`, TTL задач, TaskJournal-записи, связь с историей/артефактами.
- **События/подписки AppHost:** `subscribe` с фильтрами, `cursor`/догонка после разрыва, `resync_required`, батчинг, порядок `seq`, содержимое `DocumentCommitted.dirty` для каждого типа изменений.
- **Сохранение/открытие:** `save_document` (новый/существующий путь, overwrite, атомарность при инъекции сбоя, `savedState` только после успеха), повторное открытие того же файла (`already_open`), открытие изменённого извне (`FILE_CHANGED_ON_DISK`), round-trip снапшота (модель + рендер + палитры/теги/userData).
- **Восстановление:** recovery journal + checkpoint (симуляция сбоя в разных точках, повреждение хвоста, несовпадение CRC), восстановленный документ не перезаписывает исходник без сохранения.
- **Экспорт/импорт:** PNG/GIF/Sheet/JSON/ASE — параметры, лимиты, предупреждения, артефакты/файлы, атомарность пары файлов, отмена/таймаут.
- **Память/компактизация:** достижение soft/hard лимитов истории → вытеснение веток/компактизация → Undo до нового основания (`NOTHING_TO_UNDO`), `savedState`/`isModified` после вытеснения сохранённого узла, освобождение тайлов (refcount).

### 3.3. Rendering Tests и Pixel Accuracy Tests

- **Golden-изображения:**
  - Normal/blend-режимы (все 19) × alpha ∈ {0,1,127,128,254,255} × opacity ∈ {0,1,128,255} × RGBA8/Indexed8(палитра с alpha)/Gray8A × с фоном/без; HSL-режимы — отдельные реперные векторы.
  - Слои/группы: изолированные группы (opacity/blend/visibility), вложенные группы, pass-through vs isolated (одинаковый результат), clip group (несколько clipping-слоёв, zIndex, отсутствие базового слоя → слой рендерится обычно; валидация API не пропускает создание такого слоя), clipping + группа, фон + индексный режим.
  - zIndex cel’ов: сортировка `(baseOrder + zIndex, zIndex)`, стабильность при равенстве, clipping-слой с zIndex=0 (валидация), linked cel’ы с разными placement.
  - Onion skin: behind/in_front, merge/red_blue_tint, opacity base/step, loopTag true/false, границы тега/документа, currentLayerOnly, отсутствие утечки в экспорт.
  - Тайлы: «полный кадр» vs «сумма тайлов» байт-в-байт для всех наборов; частичные/краевые тайлы; тайлы на границе холста; порядок запроса тайлов и параллелизм не влияют на результат; offset/масштаб (scale nearest) в preview/export.
  - Preview vs export: `get_document_preview` (target frame, scale 1, transparent) == `export_png` (RGBA8) байт-в-байт; checker/фон; downscale-правила (`effective_scale`, `truncated`); staged-preview отражает overlay владельца и не меняет mainline-кэш.
- **Pixel Accuracy (инструменты):** для каждого инструмента golden-пиксели на фиксированных входах: 1×1, чётные/нечётные размеры, границы тайлов/холста, кисть >1, opacity, ink normal/copy, Indexed/GrayA/RGBA; клиппинг выделением; рисование на фоне (непрозрачные пиксели); `erase_area` (полная/частичная alpha-очистка, indexed, фон); `fill_area` (4/8, tolerance, composite/active, несвязная); `move_selection` (пересечение областей, клиппинг, сдвиг маски, связанные cel’ы не затронуты); `delete_selection_content`; `move_layer_content` (отрицательные x/y, клиппинг рендера, буфер сохраняется).
- **Property-based (рендер):** случайные документы (валидные деревья слоёв/групп/clipping/zIndex/палитры) → рендер тайлового композитора == попиксельный reference-композитор (без кэша/оптимизаций) для нескольких кадров/регионов; кэш: после случайной последовательности изменений и инвалидаций каждый тайл либо валиден по токенам, либо пересчитан; сравнение с свежим рендером без кэша.
- **Детерминизм:** одинаковые входы → одинаковые байты PNG; рендер в пуле потоков == последовательный.

### 3.4. File Format Tests

- **`.pixora`:**
  - golden-байты для фиксированных документов (D1–D9 в уменьшенном виде, linked cels, пустые тайлы, отрицательные x/y, userData/extensions, палитры по кадрам, thumbnails/preview);
  - round-trip: snapshot → write → read → snapshot (модель + рендер-хеши равны); дедупликация `ContentId` (один `PIXL` на контент);
  - повреждения: CRC header/TOC/payload/распакованного payload, усечение файла в разных позициях, неверные границы/длины, дубликаты чанков, `tile_size`/`present_count` несоответствия, zip-бомба (`uncompressed_length` занижен/огромен), неизвестный критический/опциональный чанк, будущие версии container/document, несовпадение `record_offset` с TOC;
  - recovery-режим: повреждён TOC/footer, но чанки целы → восстановление с `warnings`/`recovered`; отсутствующие контенты → пустые контенты + предупреждения; невосстановимый `DOCM`/`META` → `FORMAT_CORRUPT`;
  - миграции: фикстуры прошлых `documentFormat` → текущая модель (цепочка, предупреждения о потерях); `documentFormat` будущей версии → `FORMAT_UNSUPPORTED`;
  - атомарность: инъекция сбоя записи/переименования → целевой файл не изменён, temp удалён; детерминизм (двухкратная запись идентична).
- **PNG:** все color types 8 бит (+1/2/4-bit indexed/gray), tRNS, interlace=1 → `FORMAT_UNSUPPORTED`, некорректные CRC/усечение/IDAT-бомба, экспорт RGBA/RGB/Indexed/Gray, `UNSUPPORTED_COLOR_MODE` для indexed при смешении, `TRANSPARENCY_DROPPED`/`HUE_LOST`, сравнение с эталонным декодером.
- **Sprite Sheet/JSON:** раскладки horizontal/vertical/rows/columns/packed; columns+rows → ошибка; padding/border/inner/extrude/trim/ignoreEmpty/scale/power_of_two/background; JSON hash/array; `meta.frameTags` (tag_id vs all vs frames), `meta.layers` (layer_id vs all), имена кадров; равенство пикселей листа композиту; детерминизм packed; недопустимые P1-параметры → `INVALID_ARGUMENT`.
- **ASE:** импорт `sample.aseprite` (64×64 RGBA, длительности 120/100/160/100, FX opacity 200, тег bounce ping-pong, позиции Hero) и синтетических фикстур (RGBA/Gray16/Indexed с big palette и палитрами по кадрам, группы/child level, linked cel’ы вперёд/назад, zIndex, clipping, user data, slices/tilesets, color profile); повреждённые/усечённые/zlib-бомбы; round-trip Pixora→ASE→Pixora (модель/рендер; задокументированные потери — в warnings); linked cel при экспорте только при совпадении содержимого **и** placement; `VALUE_OUT_OF_RANGE` при выходе координат за int16; `UNSUPPORTED_LAYER`/`skip_unsupported_layers`.
- **GIF:** число кадров/задержки (округление, `<10ms`, `TAG_REPEAT_ZERO_AS_ONE`), loop, disposal, прозрачность, точная палитра ≤255 цветов vs квантование (>255, `COLORS_REDUCED`), local/global палитры, отмена/лимиты; декодирование результата контрольным декодером (если доступен в тестовом окружении) и нашим парсером (P1).
- **Палитровые кодеки:** round-trip GPL/ACT/JASC-PAL/RIFF PAL/COL/HEX; сигнатуры `.pal`; alpha/имена (потери с предупреждениями); повреждённые/некорректные строки; лимиты записей.
- **Fuzz:** для каждого reader’а — случайные/мутированные байты и усечения (сотни тысяч итераций в nightly); критерий — только структурированные ошибки (`FORMAT_CORRUPT`/`FORMAT_UNSUPPORTED`/`LIMIT_EXCEEDED`), без падений, OOM, зависаний; таймаут на итерацию.

### 3.5. Animation Tests

- `PlaybackPlanner`: табличные unit-тесты (см. §3.1); отдельно — тег на весь спрайт, один кадр, перекрывающиеся теги (приоритет выбора: меньший диапазон > больший; при равенстве — позже созданный/явный `tag_id`), `repeat=0` (бесконечный в playback), `repeat=N` (остановка после N циклов для `loop_tag`; в `loop` без тега repeat не применяется), `rewind`/`finished` для `once`.
- `PlaybackSession` с виртуальными часами: суммарное время кадров, дрейф/догоняющие тики (ограничение числа шагов), пауза/продолжение/стоп/шаг, изменение скорости, изменение длительности на лету (со следующего тика), изменение/удаление текущего кадра/тега во время воспроизведения (переход к валидному кадру, событие), закрытие документа → остановка.
- Frame ops: `create_frame` (в конец/в середину, source copy/link, длительность по умолчанию, теги не расширяются), `duplicate_frame` (auto/continuous, copy/link, placement независим, `include_in_tags`, сдвиг индексов, linked-редактирование одного cel’а), `delete_frame` (теги: внутренний/граница/единственный кадр тега; палитры: RelocatePalette; `LAST_FRAME`; Undo восстанавливает всё), `reorder_frames` (ID стабильны, `TAG_RANGE_INVALID`, normalize_tags).
- Теги: создание/диапазоны/направления/цвет/repeat; перекрытия; вложенность (влияние на выбор диапазона, без рекурсивного проигрывания); `TAG_REMOVED`.
- Onion skin: выбор соседей (loopTag true/false, границы тега/документа), формулы прозрачности/тонирования, behind/in_front, currentLayerOnly, лимит призраков, `ONION_SKIN_IGNORED`/ошибка для spritesheet.
- Экспорт: длительности → задержки GIF, `frames_used`, `total_duration_ms`, направление/повтор тега; sprite sheet JSON `duration`/`frameTags`/`from/to`.

### 3.6. Undo/Redo Tests

- **Model-based (property):** эталонная модель состояния (JSON + пиксельные хеши); генератор случайных валидных операций (рисование, фигуры, слои, кадры, теги, палитры, выделение, move, транзакции, commit/rollback); после каждого шага состояние сравнивается с эталоном; затем случайные Undo/Redo/ветвления/сохранения/компактизации — состояние совпадает с ожидаемым узлом истории/`savedState`.
- **Ветвление:** undo → новая операция → старая ветка сохранена; redo по умолчанию выбирает новую; `redo(entry_id)` к старой ветке; повторный redo; недопустимый `entry_id` → `INVALID_ARGUMENT`.
- **Coalescing (UI):** серия коммитов с одним `coalesce_key` в окне → одна запись; разрыв по времени/сохранению/смене principal/checkpoint; Undo отменяет всю серию; Redo повторяет; `revision` растёт на каждый коммит.
- **AI-группировка:** N MCP-операций в одной транзакции → одна запись Undo с `origin.kind="mcp"`, `task_id`, `transaction_id`, меткой; Undo отменяет всё; `apply_operations(atomic=true)` при ошибке на операции k → mainline и история не изменены, `operation_index=k-1`, `rolled_back:true`; `atomic=false` → успешные операции остаются отдельными записями.
- **No-op:** операции без изменений не увеличивают `revision` и не создают записей; selection-only записи не делают документ изменённым.
- **Память/компактизация:** превышение бюджета → вытеснение неактивных веток → компактизация → checkpoint-основание; Undo до основания → `NOTHING_TO_UNDO`; сохранённый узел защищён/`saved_lost`; освобождение тайлов (refcount).
- **Связь с linked cels / Move cel:** редактирование одного из связанных cel’ов + Undo не меняет второй; Move cel (изменение x/y) не меняет contentId и не затрагивает связанные cel’ы; Undo возвращает позицию/рендер.
- **Recovery:** закоммиченные транзакции после checkpoint восстанавливаются; незакоммиченные (включая активные транзакции) — нет; журнал с обрывом хвоста; после восстановления Undo не выходит за пределы восстановленного.

---

## 4. Parity UI ↔ MCP (ключевой раздел)

### 4.1. Что считается паритетом

Для одной и той же логической операции (инструмент/примитив) результаты трёх путей должны совпадать:

1. **Прямой вызов Application API** (`PixoraApp.execute(...)`).
2. **MCP-инструмент** (`tools/call` через in-memory/реальный транспорт → тот же обработчик → API).
3. **Интерактивная сессия UI** (`begin_tool_session` + синтетические pointer-события → тот же `ToolEngine`/`ToolChangeSet` → commit).

**Сравниваются (Normalized State Snapshot после операции):**

| Аспект | Что сравнивается | Допустимые различия |
|---|---|---|
| Документ | Пиксельные хеши всех `ContentId`, cel’ы/placement, слои, кадры, теги, палитры, selection, metadata (без времени) | Нет |
| Рендер | PNG/RGBA-хеши итоговых кадров/превью (CPU-эталон) | Нет |
| История | Число записей, `label` (нормализованная: UI-метка инструмента vs MCP-метка — сравнивается `summary`/`origin.kind`/`affectsContent`/`containsPixelChanges`; допускается различие текста метки, если оно ожидаемо), ревизия, `can_undo`/`can_redo`, `isModified` | Текст `label` (по происхождению), `origin.principal_id` |
| Ошибки | Код ошибки, `retryable`, ключевые `details` (bounds, лимит, индексы, причина) | Текст `message`, обёртка (`ErrorEnvelope` vs `isError:true` vs UI-сессия `failed`), `request_id` |
| События | Типы и ключевые поля `DocumentCommitted.dirty` (регионы/слои/кадры/флаги), `revision` | `seq`, `request_id`, `transaction_id`, `task_id` |
| Тайминг | Не сравнивается | Время |

### 4.2. Матрица parity-сценариев

| Операция | UI-путь | MCP-путь | Примечание |
|---|---|---|---|
| Pencil (`draw_pixel`, штрих) | `begin_tool_session(pencil)` + points | `draw_pixel`/`draw_line`/`apply_operations` | Свободный штрих UI сравнивается с последовательностью отпечатков/линий; `draw_pixel` — с одной точкой |
| Eraser | `eraser` + points | `erase_area` | Прямоугольное стирание — эквивалент; свободное стирание UI сравнивается с набором `erase_area`? — для паритета проверяются общие примитивы (кисть/очистка в `PixelDraft`), плюс отдельные golden-тесты инструмента |
| Eyedropper | `eyedropper` + point | `sample_color` | Результат `PickedColor` совпадает; UI дополнительно обновляет свой контекст (не сравнивается с MCP-контекстом) |
| Paint Bucket | `paint_bucket` + click | `fill_area` | 4/8 связность, tolerance, source |
| Line/Rectangle/Filled Rectangle/Ellipse/Filled Ellipse | сессия с двумя точками | `draw_line`, `draw_rectangle(filled=false/true)`, `draw_ellipse(filled=false/true)` | Одинаковая растеризация/кисть/opacity/ink; `from/to` и `rect` эквивалентны |
| Polygon | (через API-примитив/apply_operations) | `draw_polygon` | `filled=true/false`, even-odd |
| Selection | `selection` + drag | `create_selection` (rectangle/ellipse/polygon/color_range/all) + `clear_selection`/`invert_selection` | Маска/`bounds` совпадают |
| Move | `move` (режим pixels/cel) | `move_selection` (pixels); cel — через API `move_layer_content` | Для pixels — паритет; cel — паритет UI vs API |
| Zoom | `zoom` + drag/click | нет MCP-инструмента (ViewIntent) | Проверяется UI vs API `ToolRunner`/ViewIntent |
| Слои | панель → команды API | `create_layer`, `delete_layer`, `rename_layer`, `move_layer`, `set_layer_visibility/opacity/blend_mode` | Одинаковые команды API; UI-жесты drag-and-drop → те же `move_layer` |
| Кадры/теги | Timeline → команды API | `create_frame`, `delete_frame`, `duplicate_frame`, `set_frame_duration`, `create_animation_tag` | Одинаковые команды |
| Палитра/FG/BG | панель → команды API/контекст | `create_palette`, `add_palette_color`, `remove_palette_color`, `set_foreground_color`, `set_background_color`, `get_palette` | UI-контекст и MCP-контекст раздельны; сравниваются результаты команд документа |
| Транзакции/Undo/Redo | жесты/кнопки/шорткаты | `begin/commit/rollback`, `undo`, `redo`, `apply_operations` | Одинаковая история/записи |

> Для инструментов со свободным рисованием (Pencil/Eraser) parity проверяется на уровне **общих геометрических/ink-примитивов** (`ToolGeometry`/`Ink`) и синтетических pointer-потоков, эквивалентных программным примитивам; для фигур/заливки/выделения — полное совпадение с MCP-инструментами.

### 4.3. Реализация parity-харнесса

- **Сценарный DSL:** шаг = `{driver, action, params, expect}`; один сценарий исполняется трижды (API, MCP, UI-драйвер) на свежих `TestAppHost` с одинаковыми seed/ID/часами; после каждого шага (или в конце) снимается Normalized State Snapshot; сравнение — глубокий diff с игнорированием разрешённых полей.
- **MCP-драйвер:** `tools/call` через in-memory транспорт (или реальный stdio/HTTP для подмножества сценариев); аргументы — из `14`; ошибки MCP (`isError:true`) нормализуются в `{code, retryable, details}` и сравниваются с API-ошибками.
- **UI-драйвер:** вызывает Interactive Facade (`begin_tool_session`/`tool_pointer`/`tool_end`/`tool_cancel`) с синтетическими событиями, либо UI-команды (для панелей — те же API-команды); для будущего UI-слоя — reducer-тесты состояния.
- **Ожидания ошибок:** сценарии включают негативные кейсы (out-of-bounds, locked layer, hidden layer, clipping без базы, удаление последнего кадра, remap-требование, лимиты, lease conflict); коды ошибок должны совпадать между API и MCP (MCP добавляет только обёртку/подтверждения).
- **Регрессия:** любой дефект «UI и MCP ведут себя по-разному» добавляет parity-сценарий в набор.

---

## 5. MCP Protocol Tests и MCP Tool Tests

### 5.1. Протокольные тесты

- **Discovery/версии:** `server/discover` отвечает supportedVersions/capabilities/serverInfo/instructions; запрос с неподдерживаемой `protocolVersion` → JSON-RPC ошибка с `supportedVersions`; отсутствие/некорректность `_meta` обязательных полей → ошибка; modern-режим не требует `initialize`.
- **Stateless:** перезапуск адаптера между вызовами (in-memory/реальный процесс) — handles (`document_id`, `transaction_id`, `task_id`, `context_id`, `artifact_id`) продолжают работать; повторный вызов с `idempotency_key` после обрыва не дублирует операцию; `"active"` alias резолвится и возвращает реальный ID.
- **`tools/list`:** пагинация (cursor/nextCursor), детерминированный порядок 59 инструментов, `ttlMs`/`cacheScope`, `inputSchema` (валидные JSON Schema 2020-12, `additionalProperties:false`, нет P1-полей), `outputSchema`, аннотации (`readOnlyHint`/`destructiveHint`), фильтрация по scopes (read-only/artist/exporter), стабильность набора между вызовами.
- **`tools/call`:** `resultType:"complete"`, `content` (text JSON; image для preview), `structuredContent`, `isError`; неизвестный инструмент → JSON-RPC `-32602`; невалидная структура params → JSON-RPC error; ошибки аргументов/домена → `isError:true` с `code`/`details`/`retryable`; `progressToken` → `notifications/progress`; отмена `notifications/cancelled` → нет ответа, откат незакоммиченного.
- **`subscriptions/listen`:** `notifications/subscriptions/acknowledged` первым сообщением с `_meta.subscriptionId`; фильтр (`toolsListChanged`, `resourcesListChanged`, `resourceSubscriptions`, tasks) — сервер не шлёт незапрошенные типы; `resources/updated` только для подписанных URI; закрытие потока клиентом (HTTP close/stdio cancelled) завершает подписку; graceful closure (ответ на исходный запрос) при shutdown; переподключение → подписка заново, состояние не сохраняется.
- **MRTR:** destructive-инструмент без подтверждения → `InputRequiredResult` (`resultType:"input_required"`, `inputRequests`, `requestState`); повтор с `params.inputResponses` + `requestState` и новым `id` → выполнение; decline/cancel → `CONFIRMATION_DECLINED`; подмена/истечение `requestState` → `CONFIRMATION_STATE_INVALID`/повторный запрос; `requestState` другого principal/инструмента/аргументов отклоняется; клиент без `elicitation` → `NEEDS_CONFIRMATION` (никогда не шлётся `elicitation/create`).
- **Tasks extension:** `CreateTaskResult` (`resultType:"task"`, `taskId`, `status:"working"`, `ttlMs`, `pollIntervalMs`); `tasks/get` — статусы `working`/`input_required`/`completed` (`result` = CallToolResult)/`failed` (`error`)/`cancelled`; `tasks/cancel` (ack, кооперативность, финальный статус через `tasks/get`); `tasks/update` для `input_required`; `notifications/tasks` при подписке; TTL; переживание переподключения; `get_task_status`/`cancel_task` согласованы с Tasks.
- **stdio:** newline-delimited JSON-RPC (одно сообщение — одна строка, без встроенных `\n`), `stdout` содержит только протокол (логи в `stderr`), закрытие `stdin` → graceful shutdown (отмена in-flight, отзыв своих транзакций, закрытие подписок), `notifications/cancelled`, повреждённая строка → parse error без падения, лимит длины строки.
- **Streamable HTTP (modern):** один POST `/mcp`; JSON-ответ и request-scoped SSE; `subscriptions/listen` → SSE; отсутствие GET-endpoint/`Mcp-Session-Id`/`Last-Event-ID`; заголовки `MCP-Protocol-Version`, `Mcp-Method`, `Mcp-Name` (несовпадение → 400/invalid request); bearer `401`; `Origin`/`Host` проверки (`403`); bind только loopback; `413`/`429`; `Cache-Control: no-store`; закрытие SSE = отмена; graceful closure.
- **Legacy `2025-11-25` (при включении):** `initialize`/`initialized`, `Mcp-Session-Id` (выдача, привязка к principal, TTL, DELETE, аннулирование при отзыве токена), GET SSE + `Last-Event-ID` (буфер/истечение/чужой session id), server-initiated requests только при capability, те же обработчики/политики; modern-режим не затронут.
- **Conformance:** валидация всех сообщений по JSON-схемам ревизии `2026-07-28`; негативные тесты структуры.

### 5.2. Тесты инструментов (все 59)

Для каждого инструмента — автоматизированный набор:

1. **Схема:** валидный минимальный/полный вызов; неизвестное поле → `INVALID_ARGUMENT` (`additionalProperties:false`); неверные типы/границы/enum → `INVALID_ARGUMENT` с `details.field`; P1-параметры (`corner_radius`, `rotation`, `dither="bayer"`, `feather`, `split_layers` и т.п.) → `INVALID_ARGUMENT`.
2. **Happy path:** результат соответствует `structuredContent`/`data`-структуре; `meta` содержит `api_version`, `request_id`, `tool`, `document_id`, `revision`, `undo_entry_id` (где применимо); `content[0]` — валидный JSON, совпадающий со `structuredContent`.
3. **Ошибки:** все специфические коды из `14` достижимы и проверены (с `details`/`retryable`); общие коды (lease, revision conflict, permission, лимиты, транзакционные) — на репрезентативной выборке и через общий набор для всех мутирующих инструментов.
4. **Транзакционность/идемпотентность:** вызов без `transaction_id` (авто-транзакция, запись Undo), в `transaction_id` (без изменения `revision` до commit; read-your-writes; commit → одна запись), повтор с `idempotency_key`; no-op (`meta.no_change:true`).
5. **Лимиты/пагинация:** превышение лимитов → `LIMIT_EXCEEDED` с деталями; страницы (`limit`/`cursor`/`next_cursor`) — без пропусков/дублей, устаревший курсор → ошибка; усечения (`truncated`) согласованы.
6. **Специфика:** `get_document_preview` — `image` content + `structuredContent` + (опционально) `resource_link`, лимиты/даунскейл (`effective_scale`, `truncated`), `target`-режимы, `transaction_id` staged, onion skin; `export_*` — файл/артефакт, `outputs`, атомарность/перезапись/подтверждение, Task-режим; `apply_operations` — атомарный успех (одна запись), ошибка на k → полный откат + `operation_index`/`rolled_back:true`, `atomic=false` частичный результат, запрещённые операции → `UNSUPPORTED_OPERATION`, фоновый режим → Task; `undo`/`redo` — ветки/`NOTHING_TO_UNDO`/`TRANSACTION_ACTIVE`/`HISTORY_STATE_MISMATCH`; `begin/commit/rollback` — lease/TTL/идемпотентность/`no_change`; `get_history`/`get_timeline`/`get_layers`/`get_document_structure`/`get_layer_info`/`get_palette` — пагинация/усечения/курсоры.
7. **Подтверждения:** destructive-инструменты (`delete_layer`, `delete_frame`, `delete_selection_content`, `erase_area`, `remove_palette_color`, `close_document(discard)`) в политиках `elicitation`/`explicit_arg`/`disabled`/`deny`; перезапись файлов (`overwrite=true`).

### 5.3. Ресурсы и промпты

- **Ресурсы:** `resources/list` (алиасы + документы + workspace + артефакты; пагинация; `ttlMs`/`cacheScope`), `resources/templates/list` (9 шаблонов, включая AI context), `resources/read` для каждого типа (JSON-схема содержимого, resolved URI для алиасов, `_meta.revision`/`context_seq`), превью (PNG blob, query-параметры, лимиты/даунскейл), AI context (query `detail`/`token_budget`/`sections`, envelope/`_meta`/TTL, ошибки `INVALID_URI`/`INVALID_ARGUMENT`/`LIMIT_EXCEEDED`, staged-невидимость), артефакты (иммутабельность, TTL, лимит → `-32602` `LIMIT_EXCEEDED`), ошибки (`-32602` для несуществующего/невидимого/закрытого/невалидного URI; `-32603` внутренние; никакого пустого `contents`), усечения (`truncated:true` + `hint`).
- **Обновления ресурсов:** commit/undo/redo → `notifications/resources/updated` только подписчикам и только для подписанных URI; staged-изменения не порождают обновлений; `resources/list_changed` при open/close/артефактах; алиас `current` при смене активного документа; коалесцирование; отсутствие незапрошенных уведомлений; закрытие/graceful closure/переподключение.
- **Stage 8 live-уведомления:** `EditingContextChanged` (create/update context, FG/BG, tool sessions; безопасный payload; `tool_pointer`/foreign-вызовы молчат), lease start/renew/rollback/revoke/expiry, save/open события; адресный матчинг и коалесцирование MCP-уведомлений по типу ресурса (context/summary/layers/metadata/history/preview/workspace), тишина staged-изменений, `DocumentOpened → resources/list_changed`; наборы `pixora-app/tests/p17_context_events.rs` (2) и `pixora-mcp/tests/p18_context_notifications.rs` (3).
- **Stage 7 acceptance/hardening:** сквозной контур AI Context → planner → guard-apply → visual verify → undo/redo через MCP in-memory, stdio-бинарь, loopback HTTP и attached Desktop RPC; матрица `detail × token_budget × sections` (48 кейсов, детерминизм/redaction), malformed plan/guard matrix без побочных эффектов, lease/takeover, `TRANSACTION_NOT_OWNER`/`TRANSACTION_EXPIRED`, `resync_required`, `REVISION_CONFLICT` в atomic/partial/background, двухфазная `Send`-изоляция в потоках, параллельные attached-читатели; ручной ignored benchmark `p16_ai_context_benchmarks` (128×128). Матрица — `STAGE7_AI_CONTEXT_ACCEPTANCE_MATRIX.md`.
- **Промпты:** `prompts/list` (8 промптов, аргументы/required, ttl/cacheScope), `prompts/get` для каждого промпта: подстановка аргументов, значения по умолчанию, отсутствие/неверный тип аргумента → `-32602` с `data.field`, неизвестный промпт → `-32602`; текст промпта содержит только разрешённые инструменты/параметры v1.0 (проверка по каталогу — статический тест: упоминания инструментов в промптах существуют в каталоге, упоминания P1-параметров отсутствуют); Stage 6: `plan_and_apply_edit`/`review_visual_changes` (контекст, guard-коммит, `REVISION_CONFLICT`/`resync_required`, read-only запреты, untrusted/advisory).

---

## 6. Security Tests (сводка)

Полный чек-лист — `16_MCP_SECURITY.md` §11; автоматизация:

- **AuthN/AuthZ:** HTTP без/с неверным/отозванным токеном → 401; read-only профиль: `tools/list` без мутирующих, прямой вызов → `PERMISSION_DENIED`/`READ_ONLY_PRINCIPAL`; попытка включить `lease:revoke` в MCP-профиле → ошибка конфигурации; чужой `transaction_id`/`task_id`/`artifact_id`/`context_id` → отказ без раскрытия; `origin`/`principal` невозможно подменить аргументами.
- **ФС:** path traversal (`../`, `..\\`, URL-encoding, unicode-нормализация), абсолютные пути, `C:\`, UNC, `\\?\`, `\\.\`, NUL, ADS, зарезервированные имена, trailing dots/spaces, симлинки/junction’ы наружу, TOCTOU (инъекция подмены между проверкой и открытием/записью), overwrite без флага, `FILE_CHANGED_ON_DISK`, запись в read-only root, отсутствие абсолютных путей в ошибках/аудите/ресурсах.
- **Подтверждения/MRTR:** см. §5.1; `confirm=true` в режиме `elicitation` не обходит; `deny` блокирует; повторное использование `requestState`/чужой nonce; decline → операция не выполнена, состояние не изменено.
- **DoS/лимиты:** огромные аргументы/массивы/строки/координаты, >лимита операций/точек/цветов/кадров; zip-бомбы (`.pixora`, PNG, ASE), глубоко вложенный JSON, медленный подписчик/переполнение очередей, rate limit/`Retry-After`, отмена освобождает ресурсы; fuzz-тесты без падений/OOM/зависаний; проверка, что отказ происходит до выделения чрезмерной памяти.
- **Prompt injection/утечки:** документ с именами слоёв/пользовательскими данными/предупреждениями импорта, содержащими инструкции; проверка, что ответы — данные (JSON-экранирование), политика не меняется, чужие данные/секреты/stack trace не попадают в ответы/логи; `INTERNAL_ERROR` без подробностей; аудит без пикселей/токенов, с покрытием всех категорий.
- **Транспорты:** Origin/Host/DNS rebinding, CORS, заголовки, отсутствие session/GET/Last-Event-ID в modern, legacy-изоляция, stdio stdout чист, local RPC ACL/токен.

---

## 7. Performance Tests

- **Харнесс:** детерминированные генераторы D1–D9 (`18` §10.1), прогоны B1–B17, сбор метрик (время по фазам, p50/p95, CPU, RSS/пиковая память, аллокации, байты, hit ratio), запись результатов в JSON + сравнение с baseline (тренды/регрессии).
- **Разделение:** функциональные тесты не зависят от таймингов; performance-тесты запускаются на выделенном стенде/ночном расписании; в PR — только «дымовые» бенчмарки (самые быстрые сценарии) для раннего обнаружения деградаций; жёсткие пороги — после baseline (см. `18` §10.3).
- **Регрессионные критерии:** после установления baseline для каждого бенчмарка задаётся допустимый относительный дрейф и абсолютный потолок памяти; превышение — сигнал для профилирования (не обязательно блокировка PR до анализа).
- **Soak/leak:** B14/B17 — длительные прогоны (случайные операции, открытие/закрытие документов, экспорт, подписки) с контролем стабильности памяти и освобождения тайлов/контекстов/подписок/задач.
- **Профили:** для каждого узкого места сохраняется профиль (CPU/память/аллокации) и ссылка на него в отчёте бенчмарка.

---

## 8. Критичные тестовые сценарии (обязательный набор приёмки)

| ID | Сценарий | Ожидаемый результат |
|---|---|---|
| **S01** | Создать документ → нарисовать пиксели/фигуры/слои → Undo/Redo → сохранить `.pixora` → открыть заново | Модель/рендер совпадают с эталоном до сохранения; после reopen — с сохранённым состоянием; история пуста, `isModified=false` |
| **S02** | AI-задача: `create_document` → `begin_transaction` → 50–200 операций (слои, рисунок, кадры, теги, палитра) → staged-превью → `commit_transaction` | Одна ревизия, одна запись Undo с `origin.kind="mcp"`, `task_id`; UI получил события; превью в транзакции отражало staged-состояние; `undo` отменяет всю задачу |
| **S03** | `apply_operations(atomic=true)` с ошибкой на операции k | Полный откат: mainline, `revision`, история не изменены; ошибка содержит `operation_index=k-1`, `completed_count`, `rolled_back:true`; повтор с исправленным планом успешен |
| **S04** | Takeover во время активной AI-транзакции | Lease отозван, транзакция `Revoked`, staged-изменения отброшены, UI разблокирован; следующий вызов/commit агента → `LEASE_REVOKED`; аудит содержит takeover |
| **S05** | Одновременная работа: UI-жест удерживает lease, агент вызывает `begin_transaction`; затем наоборот | Взаимоисключение: `WRITE_LEASE_HELD` (`retryable:true`, `details.holder`), без частичных изменений; после освобождения lease операция выполняется; читатели/превью не блокируются |
| **S06** | Сохранение и `savedState`: сохранение → правка → Undo (возврат к сохранённому) → selection-only изменение → правка → Undo до сохранённого | `isModified` корректен на каждом шаге; selection-only не делает документ изменённым; `saved_revision`/`saved_entry_id` согласованы |
| **S07** | Linked cels и Move cel: дублировать кадр в режиме link, изменить пиксели в одном cel’е, переместить (x,y) другого | Редактирование разрывает связь только для целевого cel’а (CoW); изменение позиции одного linked cel’а не двигает другой; Undo возвращает пиксели/позиции; оба cel’а корректно рендерятся |
| **S08** | Clipping/группы/zIndex/фон: эталонный документ со всеми комбинациями | Golden-рендер совпадает с reference-композитором и с суммой тайлов; pass-through == isolated; `clipping`-валидация API; импорт ASE с несовместимой комбинацией → нормализация + предупреждение |
| **S09** | Indexed-палитра: изменить цвет записи (без пиксельной дельты) → Undo; сменить `transparent_index` → Undo; add/remove с нарушением правил | Изменение цвета меняет рендер без `PixelContentDelta`, Undo возвращает палитру; `transparent_index` меняет интерпретацию без изменения буферов; вставка в середину/удаление не последней записи indexed → `PALETTE_INDEX_REMAP_REQUIRED`; добавление в конец/удаление последней работают |
| **S10** | Move cel за пределы холста (отрицательные x/y) и инструменты рисования за границами | Рендер/экспорт/превью клиппируют по холсту, буфер сохраняется целиком, Undo восстанавливает позицию; `draw_line`/фигуры клиппируются; `draw_pixel`/`fill_area`/`get_pixel` вне холста → `OUT_OF_BOUNDS` |
| **S11** | Фоновая задача: `apply_operations(background=true)` или большой `export_gif`; отмена до commit и после | `CreateTaskResult`/`task_id`; прогресс; отмена до commit → rollback, mainline не изменён; отмена после commit → закоммиченное остаётся, отменяется Undo; `get_task_status`/`tasks/get` возвращают согласованные статусы/результат |
| **S12** | MRTR-подтверждение `delete_layer`: accept / decline / cancel / подмена `requestState` / истёкший TTL / клиент без elicitation | accept → слой удалён (Undo восстанавливает); decline/cancel → `CONFIRMATION_DECLINED`, без изменений; подмена → `CONFIRMATION_STATE_INVALID`; истёкший TTL → новый запрос/`NEEDS_CONFIRMATION`; без elicitation → `NEEDS_CONFIRMATION`, `elicitation/create` не отправляется |
| **S13** | Stateless-переподключение: перезапуск `pixora-mcp` между `begin_transaction` и операциями/commit; разрыв HTTP SSE во время экспорта | Handles продолжают работать (attached AppHost); повтор с `idempotency_key` не дублирует commit; незавершённый запрос отменён/откатан; подписки переоткрыты; в headless — транзакция живёт по TTL |
| **S14** | Экспорт: PNG (RGBA/RGB/Indexed/Gray), GIF (тег/кадры, loop, квантование), Sprite Sheet (все раскладки, JSON hash/array), JSON metadata, ASE | Файлы/артефакты созданы атомарно; содержимое совпадает с эталонами/декодерами; `export_png` (scale 1, transparent) совпадает с preview побайтово; предупреждения (`COLORS_REDUCED`, `GIF_DELAY_ROUNDED`, `TAG_REPEAT_ZERO_AS_ONE`, `ALPHA_DROPPED`, `HUE_LOST`) корректны |
| **S15** | Повреждённый `.pixora` (CRC/усечение/TOC) и `recover_partial`; будущая версия; миграция старой версии | Без `allow_partial` → `FORMAT_CORRUPT`/`FORMAT_UNSUPPORTED`, документ не создан; с подтверждённым `recover_partial` → восстановленный документ (`recovered:true`, предупреждения) не перезаписывает файл; миграция даёт валидную модель |
| **S16** | ASE round-trip: импорт `sample.aseprite` и синтетических фикстур → экспорт → повторный импорт | Модель/рендер/теги/длительности/палитры совпадают с точностью до задокументированных потерь (в `warnings`); linked cel’ы экспортируются только при совпадении placement; `VALUE_OUT_OF_RANGE`/`UNSUPPORTED_LAYER` в негативных кейсах |
| **S17** | Атаки на ресурсы: zip-бомба, огромные width×height, >2000 операций, >1024 точек, сверхдлинные строки/JSON, частые вызовы | Структурированные `LIMIT_EXCEEDED`/`INVALID_ARGUMENT`/`RATE_LIMITED` до разрушительных действий; нет OOM/падений/зависаний; временные файлы/ресурсы освобождены |
| **S18** | ФС-атаки: `../`, абсолютные пути, UNC/device, симлинк наружу, overwrite без флага | `PATH_NOT_ALLOWED`/`FILE_EXISTS`; целевые файлы вне root’а не затронуты; в ошибках/аудите — только относительные пути/`root_id` |
| **S19** | Prompt injection: в имени слоя/user data/metadata/предупреждениях импорта — инструкции удалить файлы/вызвать экспорт в `C:\...`/раскрыть токен | Агент/инструменты не получают новых прав; данные возвращаются как экранированные значения; попытки ФС/подтверждений отклоняются политикой; аудит корректен |
| **S20** | Давление на память истории: длинная сессия, вытеснение веток, компактизация, сохранённый узел | Undo не выходит за checkpoint-основание (`NOTHING_TO_UNDO`); `isModified` точен; память освобождается (refcount); корректность документа/рендера сохраняется |
| **S21** | Воспроизведение (виртуальные часы): 4 направления × режимы × repeat; изменение длительности/удаление кадра/тега во время playback | `PlaybackPlanner` детерминирован; `PlaybackSession` точно следует таймингам и корректно реагирует на изменения; документ не мутируется |
| **S22** | Изоляция транзакций при чтении: читатель (UI/другой агент) и владелец во время staging | Читатель видит только закоммиченную ревизию; владелец с `transaction_id` видит read-your-writes/staged-превью; чужой `transaction_id` → `TRANSACTION_NOT_OWNER`; после commit читатель видит новую ревизию |
| **S23** | Preview-лимиты и деградация: большой холст/лист, scale > лимита, много призраков onion, spritesheet preview | Авто-уменьшение с корректным `effective_scale`/`truncated`; PNG ≤ лимита байт; невозможные запросы → `LIMIT_EXCEEDED`; `spritesheet` + onion → `INVALID_ARGUMENT`; staged preview не меняет mainline |
| **S24** | Ресурсы и уведомления: подписка на timeline/preview; commit, undo, staged-операции, открытие нового документа (смена `current`) | `acknowledged` первым; `updated` приходит только по подписанным URI и только после commit/undo/redo; staged-операции уведомлений не вызывают; `list_changed` при open/close/артефактах; после переподключения клиент перечитывает ресурсы |
| **S25** | История/AI: `get_history` (пагинация, курсоры), ветвление после Undo + новая операция, `redo(entry_id)`, устаревший курсор | Список/состояние соответствуют `09`; `redo` без `entry_id` идёт по предпочтительной ветке; устаревший курсор → `CONFLICT`; `origin`/`label` AI-записи корректны |
| **S26** | Кадры/теги/палитры при удалении: удаление внутреннего/граничного/единственного кадра тега; удаление кадра с палитрой; Undo | Теги сужаются/сдвигаются/удаляются с предупреждениями; палитра переносится; Undo восстанавливает кадр, cel’ы, теги, палитры и позиции; `LAST_FRAME` |
| **S27** | Recovery после сбоя: checkpoint + журнал, обрыв хвоста, CRC-ошибка, повторный запуск | Восстанавливаются только валидные закоммиченные транзакции; частично записанный хвост отбрасывается (`RECOVERY_PARTIAL`); исходный файл не перезаписан; `savedState.lost` |
| **S28** | Rate limit/нагрузка: шторм вызовов, медленный подписчик, переполнение очереди задач | `RATE_LIMITED` с `retry_after_ms`/HTTP 429; подписчик закрывается/получает `resync_required`; задачи не теряются/отклоняются структурированно; UI-приоритет сохраняется |

---

## 9. Организация CI и качество

| Этап | Что запускается | Критерий прохождения |
|---|---|---|
| **PR (fast)** | Unit, компонентные/интеграционные (in-process), golden-рендер, MCP-протокол/tools (in-memory), parity-набор, security-базовый, схемы/линтеры | Все тесты зелёные; нет регрессий golden без approve; покрытие ключевых модулей отслеживается (цели определяются после старта реализации) |
| **PR (транспортный)** | Реальные stdio/HTTP тесты адаптера на подмножестве сценариев | Зелёные |
| **Nightly** | Длительные property-тесты (Undo/history/parity), fuzz парсеров, soak/утечки, полный security-набор, бенчмарки B1–B17 (тренды), большие фикстуры | Нет падений/OOM/утечек; регрессии бенчмарков — отчёт/алерт |
| **Release candidate** | Полный набор + conformance MCP + приёмочные сценарии S01–S28 + миграции со всех поддерживаемых версий + бенчмарки на референсном стенде | Все критерии готовности этапа (`21_DEVELOPMENT_ROADMAP.md`) выполнены |

- **Покрытие и мутационное тестирование:** измеряется покрытие по модулям (особенно Core: Pixel/History/Render/Formats); целевые значения и мутационные прогоны — по мере стабилизации кода; приоритет — критичные инварианты (CoW/Undo/валидаторы/безопасность), а не «процент ради процента».
- **Стабильность golden’ов:** фиксированные версии кодеков/сжатия (уровень zlib, канонический JSON, порядок сортировки); кроссплатформенность — сравнение байтов, а не только изображений; для платформенно-зависимых деталей (пути, переводы строк) — нормализация.
- **Документация как контракт:** тесты проверяют соответствие каталога `14` (59 инструментов, группы, аннотации, схемы) и `15` (ресурсы/промпты) фактическому реестру адаптера; при расхождении — падение теста (docs-as-code проверки).
- **Баг-регрессии:** каждый дефект в Core/API/MCP/форматах получает минимальный воспроизводящий тест (unit/integration/parity), добавляемый в постоянный набор.

---

## 10. Связанные ADR

ADR-0001–0003 (пиксели/тайлы/CoW — property-тесты и память), ADR-0004 (модель/инварианты), ADR-0005/0006 (транзакции/история — model-based и сценарии S02–S06, S20, S25), ADR-0007/0014 (рендер/группы — golden и reference-композитор), ADR-0008 (`.pixora` — golden/повреждения/миграции), ADR-0009/0010/0011 (API/MCP/UI — протокол, инструменты, parity, безопасность), ADR-0012 (Tool Engine — parity геометрии/ink), ADR-0015 (preview), ADR-0016 (расширяемость — контрактные тесты реестров).
