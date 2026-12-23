# UI Audit & Design Foundation — Pixora Creative Studio

> **Статус:** выполнено (Stage 1 спецификации UI/UX Redesign v2.0).
> **Связанные документы:** [`UI_REDESIGN_REPORT.md`](UI_REDESIGN_REPORT.md), [`17_UI_ARCHITECTURE.md`](../Architecture/17_UI_ARCHITECTURE.md), [`IADR-0009`](adr/IADR-0009-p8-desktop-ui-decisions.md), [`IADR-0012`](adr/IADR-0012-p10-native-window-adapter.md).

## 1. Что было до редизайна

Desktop UI — встроенное SPA в `crates/pixora-desktop/src/app.html` (HTML + CSS + JS, без внешних зависимостей и сборщика), обслуживаемое loopback-сервером `web.rs` и работающее поверх `DesktopApp` (`controller.rs`) → Application API `PixoraApp` (`pixora-app`) → Core. Все операции с документом уже проходили через Application API; UI-состояние (вкладки, ViewState, кэш запросов, тосты, настройки) живёт в `state.rs`.

### Инвентаризация существующего UI

| Область | Что уже было | Ограничения |
|---|---|---|
| Application bar | Логотип, кнопки New/Open/Save/Save As/Export, Undo/Redo, Shortcuts, Settings, Help | Нет меню File/Edit/View/Image/Layer/Animation/Help, нет Command Palette и AI Assistant, синий акцент вместо фиолетового |
| Document tabs | Много документов, активная вкладка, индикатор `*`, закрытие, добавление | Нет контекстного меню, нет группировки вкладок по рабочей среде |
| Left sidebar | Tools (12 инструментов), Tool options, Layers, Palette | Палитра без RGB/полноценного picker, слои без duplicate/move/контекстного меню, панели не сворачивались, фиксированная высота не вмещала все секции |
| Canvas | CPU Canvas View (nearest-neighbor, zoom/pan, grid, onion skin, staged preview), плавающий toolbar | Toolbar справа сверху, canvas не центрировался при Fit относительно toolbar, нет контекстного меню, нет zoom-меню |
| Inspector | Одна панель Properties: документ, слой, кадр, выделение | Нет контекстных вкладок, Document Inspector без счётчиков и миниатюры, Selection без nudge, Tool Inspector отсутствовал |
| AI Activity | Панель над Properties: lease, задачи, недавние действия, ошибки | Не самостоятельная панель, нет статуса подключения, истории со статусами, явного Empty State и Review/Takeover сценария |
| Timeline | Playback, frames-чипы, теги, cel-таблица | Не на всю рабочую область, без миниатюр кадров, без изменения высоты и режимов compact/expanded/collapsed, таблица ограничена 32 кадрами/20 слоями |
| Workspace presets | Отсутствовали | — |
| Command Palette | Отсутствовала | — |
| Welcome Screen | Стартовый экран в центре с 3 карточками и подсказками | Нет реальных недавних документов, миниатюр, метаданных, Empty State без root’ов |
| Диалоги | New/Open/Save As/Export/Settings/Recovery/Shortcuts/Confirm | Разрозненная плотность, inline-стили, часть подписей только на английском, нет секций и быстрых размеров |
| Уведомления | Тосты сервера и локальные | Локальные тосты экспорта не авто-скрывались, нет иконок по тону |
| Адаптивность | 3 колонки, скрытие правой панели < 980 px | Не было управляемого сворачивания панелей и сохранения раскладки, на 1024 px панели теснились |

### Существующие API, переиспользованные без изменений

`tool/select`, `tool/options`, `pointer/down|move|up|cancel`, `document/new|open|save|close|activate|export|export_preview`, `view/update`, `layer/create|delete|rename|move|visibility|opacity|blend|properties|select`, `frame/create|duplicate|delete|duration|select`, `tag/create|delete`, `palette/create|add|remove|set_color|select|swap|color`, `selection/clear|invert|delete_content|move`, `playback/play|pause|stop|step|speed|mode`, `settings/update`, `roots/add|remove|files`, `ai/takeover|cancel_task|undo|staged_preview`, `history/undo|redo`, `command`, `key`.

## 2. Выявленные пробелы и решения

| Пробел | Решение | Граница архитектуры |
|---|---|---|
| Нет способа дублировать слой из UI | Новый тонкий web-endpoint `layer/duplicate` в `controller.rs`, вызывающий существующую Application API операцию `duplicate_layer` и выбирающий копию | Core не менялся; логика дублирования остаётся в `pixora-app` |
| Нет реальных недавних документов для Welcome Screen | Новый read-only endpoint `recent/list`: сканирует workspace roots (глубина ≤ 3, ≤ 200 файлов), сортирует по `modified_ms`, помечает открытые документы; в `roots/files` добавлен `modified_ms` | Только `pixora-desktop` controller; файлы не изменяются |
| Нет миниатюр кадров/документов | Клиент использует существующий `document/export_preview` (`target: "frame"|"document"`, ≤ 160 px), последовательная очередь с повтором при `superseded`; кэш по ревизии; превью по пути документа сохраняются в `localStorage` | Только публичный preview endpoint; рендер выполняет AppHost |
| Нет сохранения раскладки на сервере | Раскладка, пресет и свёрнутость секций хранятся в `localStorage` (UI-предпочтение, не документ) | Соответствует §3.1 `17_UI_ARCHITECTURE.md` (App settings/ViewState — локально) |
| «Blend Mode» для Pencil в ТЗ | В Tool Engine у кисти есть `ink: normal|copy`, а не blend mode; UI показывает реальную настройку «Режим чернил» | Без фиктивных контролов и без дублирования логики |
| «Approve/Reject» для AI | В Application API нет UI-коммита AI-транзакции; коммит делает агент. UI показывает реальные действия: «Проверить изменения» (staged preview), «Забрать управление» (отзыв lease / отклонение незакоммиченных изменений), «Отменить» для последней AI-записи в истории | Без параллельной системы транзакций |
| Drag & Drop вкладок/слоёв | Серверные контракты не поддерживают reorder вкладок и drag-слоёв; перемещение слоёв доступно через контекстное меню/Inspector (выше/ниже, в группу/из группы) | Не добавлены фиктивные drag-действия |

## 3. Дизайн-система (реализованные токены)

CSS-токены в `app.html` (`:root`, `[data-theme="light"]`, `.high-contrast`):

- **Поверхности:** `--bg-app #111318`, `--bg-secondary #171A22`, `--bg-panel #1C202A`, `--bg-elevated #242936`, `--bg-hover #2B3140`, `--bg-input #141720`.
- **Текст:** `--text-primary #F1F2F6`, `--text-secondary #969EAF`, `--text-muted #687184`.
- **Акцент:** `--accent #9875F5`, `--accent-hover #AA8BFF`, `--accent-soft`, `--accent-border`, `--accent-fg #FFFFFF`.
- **Семантика:** `--success #43C995`, `--warning #E9B65D`, `--error #EF6877`, `--info #6FB6FF`.
- **Границы:** `--border #303644`, `--border-soft #262B37`, `--border-strong #3B4253`.
- **Геометрия:** 5 / 7 / 9 / 12 / 16 px (малые элементы, кнопки/поля, вкладки/чипы, панели, модальные окна).
- **Отступы:** базовая сетка 4 px (`--space-1..6`).
- **Типографика:** единый UI-стек (`Inter`/`Segoe UI`/system), 13 px основной текст, 11–12 px вторичный/метаданные, 18–22 px заголовки диалогов; mono для координат, ID, HEX/RGB.
- **Анимации:** 120–180 ms; отключаются настройкой `reduce_motion` и `prefers-reduced-motion`-классом `html.reduce-motion`.
- **Иконки:** единый встроенный SVG-спрайт (24×24 viewBox, stroke 1.75, round caps) — без внешних наборов и шрифтов.

## 4. Архитектура layout и отклонение от ASCII-схемы ТЗ

Концепт-арт (визуальный эталон, §2 ТЗ) показывает **левую панель на всю высоту рабочей области**, а Timeline начинается от её правой границы и занимает пространство под Canvas, Inspector и AI Activity. ASCII-схема §4 ТЗ рисует Timeline на всю ширину под левой панелью. Принято решение следовать концепт-арту как основному визуальному ориентиру (§2: «Концепт определяет общую компоновку… взаимное расположение функциональных областей»):

```text
┌──────────────────────────────────────────────────────────────────────┐
│ Application Bar                                                      │
├──────────────────────────────────────────────────────────────────────┤
│ Document Tabs                                  [Drawing|Anim|AI]     │
├──────────────┬───────────────────────────────────┬──────────┬────────┤
│ Tools        │ Canvas                            │Inspector │AI Act. │
│ Properties   │                                   │          │        │
│ Layers       │                                   │          │        │
│ Palette      ├───────────────────────────────────┴──────────┴────────┤
│              │ Timeline (compact / expanded / collapsed, resizable) │
├──────────────┴───────────────────────────────────────────────────────┤
│ Status Bar                                                           │
└──────────────────────────────────────────────────────────────────────┘
```

Это даёт левой панели достаточно высоты для Tools + Properties + Layers + Palette без обрезки на 1600×900, а Timeline — ширину под Canvas/Inspector/AI (как в концепте). При сворачивании левой панели Timeline естественно расширяется на всю ширину.

Начальные пропорции (1600×900): Left 288 px (18%), Canvas 744 px (47%), Inspector 292 px (18%), AI Activity 248 px (16%). Все панели изменимы мышью (вертикальные сплиттеры) и сворачиваются; Timeline меняет высоту (compact/expanded/collapsed + drag).

## 5. План миграции (выполнен)

| Stage ТЗ | Содержание | Реализация |
|---|---|---|
| 1 | UI Audit & Design Foundation | этот документ + токены в `app.html` |
| 2 | Application Shell | app bar с меню, вкладки, рабочие области, панели, сплиттеры, статус-бар, presets, `localStorage` |
| 3 | Tools, Layers & Palette | компактная сетка 12 инструментов, контекстные группы, динамические Tool Properties, слои (контекст, duplicate/move/group), палитра (FG/BG, RGB/HEX, edit/remove) |
| 4 | Canvas & Inspector | плавающий toolbar, zoom-меню, Fit с учётом toolbar, контекстное меню, 5 контекстных вкладок Inspector |
| 5 | Timeline | playback, теги, миниатюры кадров, cel-таблица без лимита 32×20, 3 режима высоты, drag-высота, синхронизация |
| 6 | AI Activity | отдельная панель, статус подключения, lease/task карточки, прогресс, история, review/takeover/undo, Empty State |
| 7 | UX Components | Command Palette (Ctrl+K), Welcome Screen, Workspace Presets, тосты, контекстные меню, диалоги, клавиатурная навигация |
| 8 | Visual Polish & QA | визуальная приёмка 1600×900 и 1024×720, скриншоты, регрессионные тесты, проверка переполнений |
