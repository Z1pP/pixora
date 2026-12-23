# Pixora Creative Studio — UI/UX Redesign: отчёт о реализации

> **Статус:** реализовано, визуальная приёмка и проверки выполнены.
> **Спецификация:** UI/UX Redesign v2.0 (Creative Studio, Dark, Balanced).
> **Аудит и план:** [`UI_REDESIGN_AUDIT.md`](UI_REDESIGN_AUDIT.md).
> **Скриншоты:** [`ui-redesign/`](ui-redesign/).

## 1. Итог

Интерфейс Pixora переработан в единую тёмную творческую среду Creative Studio:

- графитовая палитра `#111318 / #171A22 / #1C202A / #242936`, фиолетовый акцент `#9875F5`, семантические цвета и токены геометрии/отступов вынесены в CSS custom properties;
- Application Bar с меню File / Edit / View / Image / Layer / Animation / Help, названием и статусом документа по центру, Undo/Redo, Command Palette, AI Assistant, Settings и Help справа;
- многострочные Document Tabs с индикатором изменений, AI-меткой, закрытием, контекстным меню и переключателем рабочей среды;
- левая панель на всю высоту: Tools (12 инструментов, единый SVG-набор, контекстные группы), динамические Tool Properties, Layers и Palette;
- Canvas Workspace с плавающим toolbar, zoom-меню, Fit с учётом toolbar, контекстным меню и пиксельным рендерингом без изменений;
- Inspector с контекстными вкладками Документ / Слой / Кадр / Выделение / Инструмент и авто-переключением по выбранному объекту;
- самостоятельная панель AI Activity справа от Inspector: статус подключения, активный lease, задачи с прогрессом, история, Review changes / Take over / Undo, Empty State с реальной командой подключения MCP;
- Timeline под Canvas / Inspector / AI Activity (как в концепт-арте): playback, скорость, режим, Onion Skin, теги, кадры с настоящими миниатюрами, cel-таблица по слоям, контекстные меню, режимы Compact / Expanded / Collapsed и изменение высоты;
- Workspace Presets (Drawing / Animation / AI Studio), Command Palette (Ctrl+K), Welcome Screen с реальными недавними документами, обновлённые диалоги, контекстные меню и уведомления;
- адаптивная раскладка от 1024 px, изменяемые размеры панелей, сворачивание второстепенных панелей, сохранение раскладки в `localStorage`.

## 2. Изменённые файлы и модули

| Файл | Изменение |
|---|---|
| `crates/pixora-desktop/src/app.html` | Полный редизайн встроенного SPA: дизайн-токены, layout, компоненты, рендер панелей, меню, Command Palette, Welcome, диалоги, локализация новых строк (ru/en), контекстные меню, уведомления, адаптивность и сохранение UI-раскладки. Внешний стек и сборщик не добавлялись. |
| `crates/pixora-desktop/src/controller.rs` | Тонкие web-endpoint’ы: `layer/duplicate` (обёртка над существующей Application API операцией `duplicate_layer` с выбором копии), `recent/list` (read-only сканирование workspace roots для Welcome Screen), `modified_ms` в `roots/files`. Core и `pixora-app` не изменялись. |
| `crates/pixora-desktop/tests/p23_ui_redesign.rs` | Новые интеграционные тесты: дублирование слоя через web-команду и `recent/list` (сортировка/метаданные/открытые документы/игнорирование лишних файлов). |
| `scripts/check.ps1` | Исправлена обработка native stderr (`cargo`/`clippy`) в Windows PowerShell 5: шаг больше не прерывается на прогресс-выводе, решение принимается по `$LASTEXITCODE`; локальный CI-скрипт снова доходит до конца. |
| `Documentation/Implementation/UI_REDESIGN_AUDIT.md` | Stage 1: аудит, пробелы, дизайн-система, обоснованное отклонение layout от ASCII-схемы в пользу концепт-арта, план миграции. |
| `Documentation/Implementation/UI_REDESIGN_REPORT.md` | Этот отчёт. |
| `Documentation/Implementation/ui-redesign/*.png` | Скриншоты визуальной приёмки. |
| `Documentation/Implementation/README.md` | Строка статуса в индексе документов реализации. |

## 3. Что реализовано по Stage’ам

### Stage 1 — UI Audit & Design Foundation
См. [`UI_REDESIGN_AUDIT.md`](UI_REDESIGN_AUDIT.md): инвентаризация панелей и API, список пробелов, токены, layout, план.

### Stage 2 — Application Shell
- **Application Bar:** меню с реальными действиями и disabled-состояниями; центр — имя активного документа, иконка и статус «Сохранено» / «Есть изменения»; справа — Undo/Redo, кнопка Command Palette (`Ctrl K`), фиолетовая кнопка AI Assistant, Settings, Help.
- **Document Tabs:** активная вкладка с фиолетовой линией, modified-точка, сохранённая галочка, AI-чип, закрытие, `+`, контекстное меню (Save, Save As, Close, Close others, Close saved).
- **Layout:** левая панель на всю высоту + Canvas / Inspector / AI Activity + Timeline справа от неё, статус-бар. Пропорции 1600×900: 18% / 47% / 18% / 16%.
- **Resizable / collapsible:** сплиттеры слева/Inspector/AI и горизонтальный сплиттер Timeline (double-click сбрасывает/переключает), сворачивание секций левой панели, скрытие Inspector/AI, режимы Timeline, авто-сворачивание AI при нехватке ширины.
- **Workspace Presets:** Drawing, Animation, AI Studio; переключение меняет только раскладку, не документ; сохраняется в `localStorage` (`pixora.ui.v2`) вместе с пользовательскими размерами.
- **Status Bar:** размер и формат, масштаб, координаты курсора, активный слой и кадр, ревизия, задачи, lease, сохранённость, путь/ID.

### Stage 3 — Tools, Layers & Palette
- **Tools:** все 12 инструментов (`pencil`, `eraser`, `eyedropper`, `paint_bucket`, `line`, `rectangle`, `filled_rectangle`, `ellipse`, `filled_ellipse`, `selection`, `move`, `zoom`), компактная сетка 4×3, активное состояние, tooltip с горячей клавишей и категорией, контекстное меню группы (Drawing / Shapes / Selection / Navigation).
- **Tool Properties:** динамические для активного инструмента: Size, Opacity, Ink (`normal`/`copy`), Brush shape (`square`/`circle`/`pixel`), Tolerance, Contiguous, Sample merged, Selection operation, Move mode. Слайдеры синхронизированы с числовыми полями; значения применяются через `tool/options`; для Eyedropper/Zoom — честное сообщение об отсутствии доп. параметров. Вместо несуществующего «Blend Mode» у кисти показан реальный `ink`.
- **Layers:** имя, тип, opacity-чип, visibility, lock, активный слой; add layer, add group, duplicate (новый endpoint → `duplicate_layer`), delete, rename (кнопка/двойной клик/Inspector/контекст), move up/down, move into group / move out of group; выбор слоя переключает Inspector на «Слой»; список прокручивается.
- **Palette:** FG/BG color pickers, swap, HEX и RGB, имя/счётчик палитры, сетка свотчей с прокруткой и активным кольцом, добавление цвета (создаёт палитру, если её нет), удаление, контекстное меню (FG/BG/Edit/Remove), редактирование цвета записи через `palette/set_color`.

### Stage 4 — Canvas & Inspector
- **Canvas Toolbar:** Zoom Out, кликабельный Zoom Level с presets 25–800% и Fit, Zoom In, Fit, 100%, Grid, Onion Skin; панель не перекрывает холст после Fit (учитывается верхний отступ).
- **Canvas:** сохраняет серверный CPU-рендер (nearest-neighbor, checkerboard, grid, selection, AI staged), zoom к курсору, pan СКМ/Alt, контекстное меню (Undo/Redo, zoom, grid/onion, selection, кадры, Save/Export).
- **Inspector:** вкладки «Док. / Слой / Кадр / Выд. / Инстр.» с полными названиями в tooltip; документ (миниатюра, путь, размер, формат, слои, кадры, ревизия, палитра, состояние, Save/Save As/Export); слой (имя, opacity, blend, visible, lock, clipping, тип/порядок/ID, duplicate/move/delete); кадр (длительность, cel’ы, теги, duplicate/delete/set duration); выделение (bounds, nudge 1 px, invert/clear/delete); инструмент (описание, горячая клавиша, те же реальные Tool Properties).

### Stage 5 — Timeline
- **Playback:** step back, Play (фиолетовая), Pause, Stop, step forward, Speed, Loop mode (`once`/`loop`/`loop_tag`/`all_frames`), Onion Skin, статус.
- **Frames:** номера, настоящие миниатюры через `document/export_preview` (последовательная очередь, повтор при superseded, кэш по ревизии), длительность, активный кадр, add/duplicate/delete, ввод длительности.
- **Теги:** чипы с цветом, диапазоном и удалением; создание тега с выбранного кадра.
- **Cel-таблица:** все кадры и слои (без прежнего лимита 32×20), sticky-заголовки, активные строка/колонка, клик по cel выбирает слой и кадр, контекстные меню кадра/cel.
- **Layout:** Compact / Expanded / Collapsed, изменение высоты перетаскиванием, горизонтальная и вертикальная прокрутка, синхронизация с Canvas и Inspector.

### Stage 6 — AI Activity
- Отдельная панель с заголовком, статусом подключения (Connected / Local / Running) и пульсирующим индикатором активности.
- **Lease:** карточка активной задачи (Pixora Assistant, агент, задача, статус Running, число отложенных операций, transaction id) с кнопками «Проверить изменения» (staged preview) и «Забрать управление» (takeover).
- **Задачи:** активные/завершённые/отменённые/ошибочные, прогресс при наличии числовых данных, indeterminate-бар для running, cancel для cancellable, результат в `<details>`.
- **История:** недавние AI-действия (Completed) с rev/агентом и Undo для актуальной записи, задачи в статусах Completed/Failed/Cancelled/Awaiting, ошибки.
- **Empty State:** спокойный блок «AI готов к работе»; при включённом attached RPC показывает реальную команду `pixora-mcp --attach …` с копированием.
- «Approve/Reject» не добавлены как фиктивные кнопки: UI коммита AI-транзакции в API отсутствует; используются реальные Review / Take over / Undo.

### Stage 7 — UX Components
- **Command Palette (Ctrl+K):** поиск по командам сервера, инструментам, workspace-пресетам, панелям, виду и настройкам; категории, иконки, горячие клавиши, подсветка совпадений `<mark>`, `↑/↓/Enter/Esc`, disabled-команды с локализованной причиной.
- **Welcome Screen:** бренд, приветствие, New / Open, Settings / Recovery / Shortcuts, подсказки; справа — реальные недавние документы из `recent/list` с миниатюрами (если документ открыт или превью сохранено локально), названием, размером/форматом/весом, папкой и датой изменения; Empty State при отсутствии файлов или workspace root.
- **Диалоги:** New (быстрые размеры 16–256, имя, color mode), Open (workspace roots, добавление папки, навигация, размер/дата), Save As, Export (секции по форматам, live-preview), Settings (Appearance / Canvas & Animation / Workspace & MCP, сброс раскладки), Recovery, Shortcuts, About, подтверждения, rename layer, frame duration, palette color, tag.
- **Уведомления:** success/info/warning/error с иконками и авто-скрытием, стек не перекрывает критичные зоны (над статус-баром).
- **Клавиатура:** Ctrl+K, Ctrl+Alt+1/2/3, Ctrl+N/O/S/Shift+S/E, Ctrl+Z/Y, инструменты, Space, `,`/`.`, Delete, Esc, `?`, zoom-комбинации; исправлено открытие UI-диалогов по серверным shortcut-командам и Ctrl+S без пути (открывает Save As).

### Stage 8 — Visual Polish & QA
См. раздел 4.

## 4. Визуальная приёмка

Скриншоты (1600×900, device scale 1, Windows Edge headless, реальный `WebServer` + `DesktopApp`, тестовый документ `hero_idle.pixora` 64×64, 3 слоя, 6 кадров, палитра Night):

| Файл | Что показано |
|---|---|
| [`ui-redesign/welcome.png`](ui-redesign/welcome.png) | Welcome Screen с двумя реальными недавними документами и миниатюрами |
| [`ui-redesign/drawing-workspace.png`](ui-redesign/drawing-workspace.png) | Drawing Workspace: Tools/Properties, Layers, Palette, Canvas, Inspector, AI Activity, Timeline |
| [`ui-redesign/animation-workspace.png`](ui-redesign/animation-workspace.png) | Animation Workspace: расширенный Timeline, AI свёрнут, увеличенные миниатюры и длительности |
| [`ui-redesign/responsive-1024x720.png`](ui-redesign/responsive-1024x720.png) | Минимальная целевая ширина 1024×720: AI Activity свёрнут, подписи меню/панелей адаптированы, переполнений нет |

### Сравнение с концепт-артом

| Критерий | Результат |
|---|---|
| Общая компоновка | Совпадает: app bar → tabs → left sidebar / canvas / inspector / AI Activity → timeline → status; левая панель на всю высоту, timeline от её края (как в концепте) |
| Пропорции 1600×900 | Left 288 px (18%), Canvas 744 px (47%), Inspector 292 px (18%), AI 248 px (16%) — в целевых диапазонах ТЗ |
| Цвета | Тёмный графит + фиолетовый акцент только для активных инструментов/вкладок/действий/AI/фокуса; семантика success/warning/error |
| Плотность | Компактная сетка 4×3, 28–36 px контролы, 13 px основной текст, 11–12 px метаданные |
| Иерархия | Панели с читаемыми заголовками и акцентными иконками, активные элементы подсвечены, вторичное приглушено |
| Иконки | Единый SVG-спрайт, без эмодзи и внешних шрифтов |
| Timeline | Миниатюры кадров, номера, длительности, col-сетка, активный кадр/слой, play/loop/onion, тег `idle 0–5` |
| AI Activity | Отдельная панель, Empty State, статус подключения, карточки задач/истории (проверено также инъекцией реалистичного snapshot-состояния в браузерном тесте) |
| Welcome | Реальные файлы, миниатюры, метаданные, дата; без фиктивных данных |

### Найденные и исправленные в ходе приёмки расхождения

1. **Высота левой панели:** изначально Palette обрезалась на 900 px → layout перенесён к концепт-арту (левая панель на всю высоту), Tools Properties сделаны компактными (inline-label + range/number), уменьшены thumbnails/отступы.
2. **Tooltip-подсказки и активный инструмент:** убраны видимые `kbd`-бейджи с кнопок инструментов (перегружали сетку, `Shift+U` переносился) — горячие клавиши остались в tooltip и контекстном меню.
3. **Inspector tabs:** полные подписи обрезались в 292 px → короткие подписи с полными названиями в tooltip/`aria-label`.
4. **Canvas toolbar перекрывал верх холста после Fit:** добавлен верхний inset 54 px в `zoomFit`.
5. **AI Assistant button:** правило `button.active` добавляло фиолетовую рамку → переопределено для `.ab-ai.active`.
6. **Теги Timeline:** поля API `start_frame_index/end_frame_index` вместо предполагавшихся `start_index/end_index` → отображается `idle 0–5`.
7. **Контекстные меню не закрывались кликом вне меню:** `showPopoverMenu` теперь заполняет `S.ctxMenu`, закрытие проверено браузерным тестом.
8. **Гонка миниатюр и экспортного preview:** очередь миниатюр ставится на паузу, пока открыт модальный диалог, чтобы не supersede’ить пользовательский Preview.
9. **Canvas после анимации высоты Timeline:** добавлен повторный запрос кадра после завершения перехода (240 ms).
10. **1024×720:** добавлены короткие breakpoint-правила (`@media (max-height: 760px)`), чтобы Tools + Layers + Palette помещались без прокрутки левой панели; AI Activity автоматически сворачивается, canvas сохраняет ≥ 440 px ширины.
11. **Чекбоксы в тёмной теме:** добавлен `color-scheme: dark/light`, неотмеченные чекбоксы перестали выглядеть «залитыми».
12. **Даты в Recent:** формат сокращён до «23 дек., 23:12» (год добавляется для другого года), чтобы метаданные не обрезались.

## 5. Тестирование

### Автоматические проверки

| Проверка | Результат |
|---|---|
| `scripts/check.ps1` (fmt → clippy → test → doc) | **All checks passed**, exit 0 |
| `cargo fmt --all -- --check` | OK |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | OK |
| `cargo test --workspace --all-targets --offline --locked` | **552 passed, 0 failed, 10 ignored** |
| `cargo doc --workspace --no-deps --offline --locked` | OK |
| `p22_browser_smoke` (реальный Edge, SPA-диалог New → рисование → сохранение → экспорт PNG) | passed |
| `p23_ui_redesign` (2 теста: `layer/duplicate`, `recent/list` + `modified_ms`) | 2 passed |

> Примечание: в ходе проверки выяснилось, что `scripts/check.ps1` в Windows PowerShell 5 прерывался на первом же stderr-выводе `cargo` из-за `$ErrorActionPreference = "Stop"`. Обёртка исправлена (см. таблицу файлов); после этого `scripts/check.ps1` полностью проходит с кодом 0.

### Ручные браузерные сценарии (CDP, реальный `WebServer` + Chromium/Edge headless, 1600×900 и 1024×720)

Проверено 40+ утверждений без console errors и локальных ошибок:

- Welcome → открытие recent-документа → появление вкладки, Inspector, Timeline с 6 миниатюрами;
- Command Palette: открытие, фильтрация, выбор workspace Animation, закрытие; disabled-команды с причиной;
- переключение Drawing/Animation/AI, Ctrl+Alt+1/2/3;
- выбор инструмента, изменение Size, контекстное меню группы Shapes → Filled Ellipse;
- рисование реальным mouse gesture (mousedown → mousemove → mouseup) с ростом ревизии;
- дублирование слоя, move up/down, создание группы, move into/out of group;
- выбор цвета палитры, создание палитры из пустого состояния, добавление цвета, контекстное редактирование;
- выбор кадра в Timeline, изменение длительности, Play/Pause/Stop, Space;
- все 5 вкладок Inspector, контекстные меню слоя/кадра/палитры/холста, закрытие по клику вне;
- File-меню, Save As (файл реально создан в workspace), Export dialog с live-preview, New через Ctrl+N, закрытие вкладки, Shortcuts по `?`, Esc;
- AI Activity: Empty State, toggle панели, рендер lease/task/history/progress состояний;
- 1024×720: `document.scrollWidth == 1024`, отсутствие переполнения app bar / tabs / status / panel headers / canvas toolbar, AI Activity auto-collapsed, левая панель без прокрутки.

## 6. Архитектурные ограничения и совместимость

- **Core не изменялся.** `pixora-core` и `pixora-app` не затронуты; все операции редактирования, истории, рендера, экспорта, AI и настроек идут через существующие endpoint’ы `DesktopApp` → Application API.
- **Новые endpoint’ы тонкие:** `layer/duplicate` вызывает `duplicate_layer` и `select_layer`; `recent/list` — read-only листинг файлов в controller для UI; `roots/files` дополнен полем `modified_ms`. Публичные контракты Application API/MCP не менялись.
- **Нет параллельной системы транзакций/истории.** Undo/Redo, AI takeover/undo, слои/кадры/палитра используют существующие команды.
- **Нет фиктивных действий.** Каждая кнопка/пункт меню выполняет реальную операцию; недоступные действия disabled с причиной. «Approve/Reject» AI и «Blend Mode» кисти заменены на реальные возможности API (см. аудит).
- **MCP-совместимость сохранена:** `mcp_attach`, attached RPC и инструменты не менялись; AI Activity отображает те же lease/task/transaction данные.
- **ViewState/раскладка** не попадают в документ и Undo; хранятся локально (`localStorage`), как и предусмотрено архитектурой.

## 7. Известные ограничения

- **AI Approve/Reject:** коммит AI-транзакции выполняет агент; UI предлагает Review (staged preview), Take over (отклонение/отзыв lease) и Undo для уже применённой записи. Для полноценного Approve/Reject потребуется отдельный публичный контракт в Application API/MCP-протоколе.
- **Drag & Drop:** reorder вкладок и drag-слоёв/кадров не реализованы, так как API не предоставляет соответствующих операций; перемещение слоёв доступно через контекстное меню и Inspector.
- **Миниатюры недавних документов:** для никогда не открывавшихся в этом браузере файлов показывается иконка типа файла; после открытия реальное превью (`document/export_preview`) кэшируется и сохраняется в `localStorage` (до 18 превью). Фиктивные превью не используются.
- **CSS/JS в одном файле:** сохранена существующая архитектура встроенного SPA (`include_str!("app.html")`), без сборщика и внешних зависимостей; файл вырос до ~4.5 тыс. строк. Дальнейшее выделение модулей потребует изменения `web.rs` (отдельные embedded-ассеты) и выходит за рамки минимально инвазивного редизайна.
- **Тёмная тема — основная;** светлая тема и high-contrast сохранены и получают токены, но визуальная приёмка проводилась для тёмной концепции.
- **Палитра:** изменение цвета записи в indexed-документе применяется API к пикселям с этим индексом (существующее поведение); UI показывает предупреждение в диалоге.
- **Шрифты:** используется системный стек (Inter/Segoe UI); внешние шрифты не подключаются из-за loopback/offline-ограничений и CSP-гигиены.

## 8. Соответствие критериям приёмки

- [x] Реализована концепция Creative Studio, Dark Theme, Balanced Density.
- [x] Единая дизайн-система, цвета и геометрия вынесены в токены.
- [x] Обновлены Application Bar, Document Tabs, Left Sidebar (Tools, Layers, Palette), Canvas, Inspector, Timeline.
- [x] AI Activity — отдельная панель справа от Inspector.
- [x] Canvas получил приоритетную площадь и адаптивные пропорции.
- [x] Реализованы Workspace Presets, Command Palette, Welcome Screen.
- [x] Обновлены диалоги, контекстные меню, уведомления, состояния компонентов и анимации (с reduce-motion).
- [x] Интерфейс адаптируется к 1024 px; панели изменяемы и сворачиваемы.
- [x] Существующая функциональность и архитектурные границы сохранены.
- [x] Существующие тесты проходят; добавлены новые тесты (`p23_ui_redesign`).
- [x] Выполнена визуальная приёмка по концепт-арту со скриншотами и фиксацией расхождений.
- [x] Критических визуальных и функциональных регрессий не выявлено.
