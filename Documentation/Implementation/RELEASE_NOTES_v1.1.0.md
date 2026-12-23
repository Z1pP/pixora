# Pixora 1.1.0 — Creative Studio

**Дата:** 24 декабря 2026  
**Тег:** `v1.1.0`  
**Статус:** готово к публикации (release notes для GitHub Release)

## Кратко

Pixora 1.1.0 — крупное обновление Desktop UI: новый интерфейс **Creative Studio** (тёмная графитовая тема, фиолетовый акцент, единая дизайн-система), полностью переработанная эргономика и этап UX Polish & Product Validation. Ядро, Application API, MCP-адаптер (68 инструментов), формат `.pixora`, attached RPC и crash-recovery journal не изменялись — обновление сфокусировано на пользовательском опыте и совместимо с проектами 1.0.x.

## Главное в релизе

### Creative Studio UI

- **Application Bar:** меню File / Edit / View / Image / Layer / Animation / Help, название и статус активного документа, Undo/Redo, Command Palette, AI Assistant, Settings, Help.
- **Документы:** вкладки с индикатором несохранённых изменений, AI-меткой, контекстным меню, прокруткой и закреплённой кнопкой `+`; корректная работа с 13+ открытыми документами.
- **Левая панель:** 12 инструментов с контекстными группами, динамические Tool Properties, Layers (add/group/duplicate/rename/move/delete, группировка, контекстное меню), Palette (FG/BG, swap, HEX/RGB, add/remove/edit, сетка свотчей).
- **Canvas Workspace:** плавающий toolbar (zoom, Fit, 100%, Grid, Onion Skin), меню масштаба, контекстное меню, авто-Fit при первой активации документа, пиксельный nearest-neighbor рендер без изменений.
- **Inspector:** контекстные вкладки Документ / Слой / Кадр / Выделение / Инструмент с немедленной обратной связью через Application API.
- **AI Activity:** отдельная панель справа от Inspector — статус подключения, активный lease, задачи с прогрессом, история действий и ошибок, Review changes / Take over / Undo, Empty State с реальной командой подключения MCP.
- **Timeline:** playback (play/pause/stop/step/speed/loop/onion), кадры с реальными миниатюрами, теги, cel-сетка по слоям, контекстные меню, режимы Compact / Expanded / Collapsed и изменение высоты; авто-прокрутка к активному кадру и слою.
- **Workspace Presets:** Drawing / Animation / AI Studio; раскладка и пресет сохраняются локально в браузере и не изменяют документ.
- **Command Palette (`Ctrl+K`):** поиск команд, инструментов, workspace, панелей и настроек; категории, горячие клавиши, подсветка совпадений, клавиатурная навигация, disabled-команды с причиной.
- **Welcome Screen:** реальные недавние документы из workspace с миниатюрами, метаданными и датой изменения; Empty State без фиктивных данных.
- **Диалоги и уведомления:** обновлённые New / Open / Save As / Export / Settings / Recovery / Shortcuts / About, контекстные меню, тосты success/info/warning/error, адаптивность до 1024×720 (ru/en).

### UX Polish & Product Validation

- Полный сценарий **создание → рисование → слои → анимация → сохранение → экспорт**: 27/27 проверок, 21 клик, реальные mouse gesture и экспорт PNG с предпросмотром.
- Исправлено 18 UX-недостатков, в том числе:
  - debounce/коалесценция preview-миниатюр: 10 быстрых правок в документе с 24 кадрами порождают 25 preview-запросов после паузы вместо 250+;
  - новый кадр и его дубликат сразу становятся активными;
  - `Ctrl+S` без пути открывает Save As без ложного error-toast;
  - скролл Layers/Palette сохраняется, активный слой/кадр автоматически показывается;
  - длинные имена и теги не обрезают важные элементы (диапазон тега отображается 1-based, как номера кадров);
  - папка `exports/` не засоряет список недавних документов;
  - toolbar Timeline корректно переносится на 1024 px, кнопка `+ Tag` остаётся доступной.
- Обновлены подсказки и размеры метаданных для лучшей читаемости; контраст основного и вторичного текста — AA/AAA.

## Технические изменения

- `pixora-desktop`:
  - новый SPA `src/app.html` (токены, компоненты, локализация новых строк ru/en, `localStorage` для раскладки и кэша превью);
  - web-endpoint `layer/duplicate` — тонкая обёртка над существующей операцией `duplicate_layer`;
  - web-endpoint `recent/list` — read-only список файлов workspace для Welcome Screen (игнорирует `exports/`, `.hidden`, `target`, `dist`, `node_modules`);
  - `modified_ms` в `roots/files`.
- `scripts/package.ps1` / `scripts/package.sh`: в бандл добавлены отчёты UI Redesign и UX Validation, release notes и скриншоты; checksums теперь считаются рекурсивно.
- `scripts/check.ps1`: исправлена обработка native stderr `cargo`/`clippy` в Windows PowerShell 5.
- Версия workspace: **1.1.0** (`Cargo.toml`, `Cargo.lock`).

## Совместимость и обновление

- **Формат `.pixora` и метаданные экспорта** не менялись; проекты, созданные в 1.0.x, открываются без миграций.
- **Application API и MCP** не менялись: 68 MCP-инструментов, 126 операций, те же контракты и профили.
- **Пользовательские настройки:** раскладка и пресет рабочей среды хранятся в `localStorage` (`pixora.ui.v2`); кэш миниатюр — `pixora.thumbs.v2`.
- Для обновления замените бинарники из бандла `pixora-1.1.0-<os>-<arch>`; файлы проектов и workspace roots сохраняются.

## Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, tests, doc).
- `cargo test --workspace --all-targets --offline --locked` — **552 passed, 0 failed, 10 ignored**.
- `p22_browser_smoke` (реальный Edge: New → рисование → сохранение → экспорт PNG) — passed.
- `p23_ui_redesign` (`layer/duplicate`, `recent/list`, игнорирование `exports/`) — 2 passed.
- Ручные ignored performance smoke/micro-benchmarks — 9/9 passed (debug-профиль, без CI-порогов).
- CDP-валидация: пользовательский сценарий 27/27, сложные состояния 31 слой / 24 кадра / 13 вкладок / 1024×720, 0 ошибок в консоли.
- Локальный релизный бандл Windows `dist/pixora-1.1.0-windows-amd64/` + zip: 3 бинарника `1.1.0`, 25 файлов в корне (включая `SHA256SUMS.txt`) и 7 скриншотов в `Documentation/Implementation/screenshots/`; checksums проверены.

## Состав релизного бандла

- `pixora-desktop.exe`, `pixora-desktop-native.exe`, `pixora-mcp.exe` (Windows x64) — версия `1.1.0`;
- `README.md` (с реальными скриншотами), лицензии MIT/Apache-2.0;
- руководства и отчёты P8/P9/P10, Stage 12–15, UI Redesign и UX Validation, `RELEASE_NOTES_v1.1.0.md`;
- `Documentation/Implementation/screenshots/*.png` — 7 реальных скриншотов;
- `SHA256SUMS.txt` — SHA-256 всех файлов бандла (рекурсивно).

Для Linux/macOS бандлы собираются release workflow `.github/workflows/release.yml` при публикации тега `v*` (или вручную через `workflow_dispatch`) — `.tar.gz` с тем же составом.

## Известные ограничения

- AI Approve/Reject и drag-and-drop вкладок/слоёв не реализованы из-за отсутствия публичных операций API: используются Review changes / Take over / Undo AI и перемещение слоёв через контекстное меню/Inspector.
- Миниатюры недавних документов для никогда не открывавшихся файлов показывают иконку типа; после открытия превью кэшируется локально.
- `--text-muted` (3.32:1) и белый текст на `--accent` (3.39:1) ниже WCAG AA для мелкого текста — значения сохранены как утверждённые токены концепции; основной и вторичный текст проходят AA/AAA.
- Компактные icon-button 23–26 px рассчитаны на desktop-плотность.
- Подпись кода и ОС-инсталляторы остаются внешним пайплайном; бандл переносимый, unsigned — проверяйте `SHA256SUMS.txt`.
- Остаточные ограничения P6–P10 сохраняются (см. [`README.md`](../../README.md#остаточные-ограничения-pixora-110--p10) и [`UX_POLISH_VALIDATION_REPORT.md`](UX_POLISH_VALIDATION_REPORT.md)).
