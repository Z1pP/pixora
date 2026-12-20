# 07. Tool Engine: расширяемая система инструментов

**Связанные документы:** `04_PIXEL_ENGINE.md`, `05_RENDERING_ENGINE.md`, `09_HISTORY_ENGINE.md`, `12_APPLICATION_API.md`, `14_MCP_TOOLS_SPECIFICATION.md`. **ADR:** 0012.

---

## 1. Принципы

1. **Инструменты не зависят от UI.** Никаких виджетов, экранных координат, клавиатурных событий ОС. Вход — нормализованные события указателя/клавиш в координатах холста и параметры; выход — `ToolPreview`/`ViewIntent`/`ToolChangeSet`.
2. **Два режима использования одного ядра:**
   - **Интерактивный (`ToolSession`)** — UI/MCP-агент ведёт жест потоком событий `begin → update* → end/cancel`; поддерживает свободное рисование, предпросмотр, модификаторы, давление.
   - **Программный (`ToolRunner.execute`)** — вызов примитива с готовыми параметрами (`draw_line(from,to,...)`, `fill_area(x,y,...)`), используемый API/MCP/скриптами. Оба режима вызывают одни и те же геометрические/ink-функции и создают одинаковые `ChangeSet`. `[Р]`
3. **Никаких прямых мутаций документа.** Инструмент пишет в `PixelDraft`/`ToolChangeSet` внутри `ToolContext`; фиксацию делает транзакция.
4. **Расширяемость через реестр.** `ToolRegistry` хранит `ToolDescriptor` (id, имя, параметры JSON Schema, capabilities, фабрика сессии); встроенные инструменты регистрируются при старте, будущие плагины — через тот же контракт.

---

## 2. Компоненты

| Компонент | Ответственность |
|---|---|
| `ToolDescriptor` | Метаданные: `id`, `title`, `description`, `parameterSchema` (JSON Schema 2020-12), `mutatesDocument`, `readsColor`, `supportsPointerStream`, `supportedColorModes`, `limits` |
| `ToolRegistry` | Регистрация/поиск инструментов; версия каталога |
| `ToolSession` | Состояние одного жеста/операции: `Idle → Active → Committed | Cancelled | Failed`; хранит черновики, preview, накопленные `ChangeSet` |
| `ToolContext` | Ограниченный интерфейс к документу/транзакции (см. §3) |
| `ToolRunner` | Программный запуск примитива: валидирует параметры, создаёт сессию, выполняет, возвращает `ToolChangeSet` или `ViewIntent` |
| `ToolPreview` | Эфемерные данные для рендера предпросмотра (пиксельные оверлеи, регионы) |
| `ToolGeometry` | Общие алгоритмы: линия (Bresenham + pixel-perfect), прямоугольник/эллипс (растеризация, скругление/поворот — P1), polygon fill (scanline), flood fill (scanline, tolerance, 4/8) |
| `Ink` | Способ наложения: `paint_normal`, `paint_copy`, `paint_alpha`, `paint_lock_alpha`, `shading` (P1), `erase_clear`, `erase_replace` (P2), `pick`, `selection`, `move` |
| `Brush` | Параметры кисти: размер, форма (square/circle/pixel/image — image P2), угол; отпечаток/маска |

---

## 3. `ToolContext` (единый интерфейс инструмента)

```
ToolContext {
  // Идентичность и координация
  documentId, taskId?, transactionId?
  layerId, frameId                      // активный слой/кадр (для reading); для операций с явным target — параметры инструмента
  colorMode, canvas: {width,height}

  // Чтение (staged overlay + mainline)
  readSprite(): SpriteReadView          // слои, кадры, палитра, cel'ы
  readCel(layerId, frameId): CelView?   // contentId, x,y, opacity, PixelView
  readSelection(): SelectionView        // маска/bounds или пустая
  readPalette(frameId): PaletteView
  colorMapper(): ColorMapper            // hex/цвет ↔ индекс палитры для Indexed
  pickColor(x,y, source): PickedColor   // composite|active_layer (для Eyedropper)

  // Запись (только через черновики/команды)
  beginPixelDraft(target: CelRef): PixelDraft
  emitPreview(preview: ToolPreview)
  addChange(change: Change)             // структурные/свойственные изменения (Selection, CelPlacement...)
  setViewIntent(intent: ViewIntent)     // только для view-инструментов (Zoom)
  updateStatus(text)                    // для UI статусной строки (эфемерно)

  // Политики и лимиты
  params                               // типизированные параметры инструмента
  options: {
    clipToSelection: bool = true
    symmetry?: SymmetrySpec            // P2
    tiledMode?: "none"|"x"|"y"|"xy"    // P1
    pixelPerfect?: bool                // Pencil/Line
    pressureEnabled?: bool             // для UI-перьев
  }
  brush: Brush
  foreground: ColorValue               // либо индекс, если Indexed
  background: ColorValue
  opacity: int (0..255)
  limits: {maxAffectedPixels?, maxCells?, deadline?}
  cancellation: CancelToken
  progress?: ProgressSink
}
```

**Ограничения `ToolContext`:**
- Не даёт доступа к `Document`/`Sprite` mutable-методам, к `ContentStore`, к UI, к файловой системе.
- Не позволяет менять другой слой/кадр, кроме явно разрешённых операцией (например, Move selection, multi-frame batch — через `targets[]` в контексте).
- Все записи пикселей идут через `PixelDraft`; структурные — через `addChange` с валидируемыми командами.
- `ToolContext` создаётся Application-слоем (или тестовым harness) поверх `TransactionScope`.

---

## 4. Жизненный цикл и предпросмотр

```
UI pointer stream:            Программный вызов:
begin(pointer, params)        ToolRunner.execute(toolId, params, points)
  → Active                      → создаёт ToolSession, применяет точки, end
update(pointer)*               → возвращает { changeSet, preview?, viewIntent? }
end(pointer) / cancel()
```

- **Изменения накапливаются в сессии** (обычно один `PixelDraft` на целевой cel; для составных операций — несколько). Во время жеста `emitPreview` передаёт данные для предпросмотра (не в документ).
- **Завершение:** сессия формирует `ToolChangeSet` (см. §5) и передаёт его вызывающему (Application API), который коммитит транзакцию.
- **Отмена:** `cancel()` освобождает черновики/тайлы; в историю ничего не попадает; если сессия уже что-то добавила в `ChangeSet`, транзакция откатывается целиком (rollback).
- **Один жест = одна транзакция** (для UI). Для MCP `draw_*` без `transaction_id` — авто-транзакция; с `transaction_id` — часть общей транзакции.
- **Ошибка:** `ToolError` (код/сообщение/детали); транзакция помечается failed и откатывается.
- **Zoom** не создаёт `ToolChangeSet`, а возвращает `ViewIntent` (`{type:"zoom", factor|delta, anchor:{x,y}, fit?}`), который UI/клиент применяет к своему ViewState.

---

## 5. `ToolChangeSet`

```
ToolChangeSet {
  changes: Change[]                      // PixelDelta/Commands
  dirty: { layerIds: [], frameIds: [], region?: Rect, fullFrame?: bool }
  primaryTarget?: { layerId, frameId }
  summary: { toolId, pixelsChanged?, bounds?, color? }
  noOp: bool
}
```

- Пиксельные изменения: один `PixelDelta` на целевой cel (содержит `baseContentId`, `newContentId`/`TileDeltaSet`, `dirtyRegion`).
- Структурные: `SetCelPlacement`, `SetSelection`, `RemoveCel` (если контент стал пуст), `SetCelContent` и т.п.
- `noOp=true` → API не создаёт ревизию/запись истории (например, рисование прозрачным по прозрачному).

---

## 6. Общие правила обработки пикселей

1. **Координаты:** целые; точка — центр пикселя `(x,y)`. Кисть с размером >1 центрируется по правилам `Brush` (например, `left = x - floor((size-1)/2)`); форма и границы определяются `Brush`.
2. **Клиппинг:** всегда по холсту; при `clipToSelection` и непустом выделении — пересечение с маской выделения (для пиксельных инструментов); для Selection-инструментов — наоборот, маска формируется.
3. **Цвет:**
   - RGBA8/Gray8A: цвет преобразуется в целевой формат (`ColorValue → RGBA8/Gray8A`), при необходимости с alpha; `Indexed8`: `palette_index` (если задан) либо ближайший индекс через `ColorMapper` (точное совпадение → иначе ближайший по заданной метрике; при отсутствии палитры — ошибка).
   - `opacity` применяется ink-функцией; для `normal` при opacity=255 и alpha=255 — замена пикселя; при alpha<255 — альфа-композиция.
4. **Ink-режимы v1.0:** `normal` (source-over с эффективной opacity), `copy` (замена пикселя без смешения), `lock_alpha` (менять RGB, сохраняя альфу; P1), `shading` (P2). Eraser: `clear` (RGBA→0,0,0,0; Gray→0,0; Indexed→transparentIndex); на background-слое — заливка background-цветом (непрозрачным) по политике `eraseOnBackground: "background_color"`; в API для простоты `erase_area` на background заполняет `background_color` (по умолчанию белый/непрозрачный), на обычном слое — очищает.
5. **Поверхность/границы контента:** `PixelDraft` расширяет `CelContent` при необходимости (см. `04` §3.2), затем `finish()`; пустой результат → cel удаляется/не создаётся (`noOp`, если не было контента).
6. **Производительность:** все пиксельные записи в рамках одного вызова/жеста буферизуются в одном `PixelDraft`; массовые операции разбиваются на регионы только для параллелизма, но с одним `ChangeSet`.

---

## 7. Обязательные инструменты v1.0

Для каждого инструмента: назначение, вход, состояния, параметры, работа с PixelBuffer, ChangeSet, Undo.

### 7.1. Pencil

- **Назначение:** свободное рисование кистью по траектории указателя (ЛКМ — foreground, ПКМ — background, если не переопределено).
- **Вход:** поток точек `(x,y,pressure?,timestamp,modifiers)`; параметры цвета/кисти/opacity/ink; `pixelPerfect`, `stabilizer` (P1).
- **Состояния:** `Idle → Active` (накопление траектории: между соседними точками — отрезок; при `pixelPerfect` — фильтрация «уголков» по 2×2; опционально стабилизация) `→ Committed/Cancelled`.
- **Параметры:** `color`/`palette_index`, `brush {size, shape}`, `opacity`, `ink`, `pixel_perfect: bool=false`, `pressure_size?: bool`, `target_layer_id?`, `frame?`.
- **PixelBuffer:** `PixelDraft(targetCel)`; для каждой точки/отрезка — отпечаток кисти (с clipping по маске/холсту), `setPixel`/`writeSpan`.
- **ChangeSet:** один `PixelDelta` (или `noOp`); dirty = объединение изменённых пикселей/тайлов.
- **Undo:** один жест = одна транзакция = одна запись; при `draw_line`/`draw_polyline` через ToolRunner — одна запись на вызов.

### 7.2. Eraser

- **Назначение:** удаление пикселей (прозрачность; на background — заполнение фоном).
- **Вход:** поток точек/отрезков, `brush`, `opacity`, цель.
- **Состояния:** как Pencil (freehand).
- **Параметры:** `brush`, `opacity` (255 — полная очистка; <255 — полупрозрачное стирание через alpha-композицию к прозрачному), `mode: "clear" | "replace"` (replace — P2), `target_layer_id?`, `frame?`; для программы: `erase_area(rect)`.
- **PixelBuffer:** `PixelDraft`; значение очистки: RGBA `(0,0,0,0)`, Gray `(0,0)`, Indexed `transparentIndex`; для background — `background_color` (непрозрачный).
- **ChangeSet:** `PixelDelta`; если весь контент стал пуст — `RemoveCel`/`noOp`.
- **Undo:** как Pencil.

### 7.3. Eyedropper

- **Назначение:** пипетка — получить цвет из точки (композиции или конкретного слоя), обновить FG/BG контекст (UI) или вернуть результат (API/MCP).
- **Вход:** `(x,y)`, `source: "composite" | "active_layer"`, `layer_id?`, `frame?`, `target: "foreground" | "background"` (только для редактирования контекста), `channel`: `rgba|rgb|alpha|index|hsv|hsl|gray` (P1 для не-RGBA).
- **Состояния:** `Idle → Active` (freehand: обновление по движению) `→ Committed/Cancelled`; документ не меняется.
- **Параметры:** источник, канал, целевой слот.
- **PixelBuffer:** только чтение; для `composite` — через Compositor/`pickColor` (с учётом видимости/blend/opacity), для `active_layer` — `PixelView` активного cel’а; для Indexed возвращает индекс и его цвет; для прозрачного пикселя — alpha=0/соответствие.
- **ChangeSet:** отсутствует; результат — `ColorPickResult {color, index?, alpha, layerId, frameId, pixel}`; обновление FG/BG — отдельное действие API/UI (`set_foreground_color`/`set_background_color`).
- **Undo:** не участвует (не мутирует документ).

### 7.4. Paint Bucket

- **Назначение:** заливка связной или несвязной области по цвету с допуском.
- **Вход:** точка `(x,y)`, параметры; альтернативно `fill_area` API.
- **Состояния:** `Idle → Active` (один клик: получение исходного изображения, flood fill, применение) `→ Committed/Cancelled`.
- **Параметры:** `color`/`palette_index`, `tolerance: 0..255` (default 0), `contiguous: bool=true`, `connectivity: 4|8` (default 4), `source: "active_layer" | "visible_composite"` (default active_layer; composite — заливка по видимым пикселям, запись в активный слой), `sample_merged` (синоним source), `opacity`, `ink`, `target_layer_id?`, `frame?`, `stop_at_grid` (P2).
- **PixelBuffer/алгоритм:** `FloodFill` (scanline) по `PixelView` источника в пределах холста/выделения/границ cel’а; сравнение цветов: RGBA8 — `|ΔR|,|ΔG|,|ΔB|,|ΔA| ≤ tolerance`; Gray8A — `|ΔV|,|ΔA|`; Indexed — `|Δindex| ≤ tolerance`; результат пишется в `PixelDraft` через строки (`writeSpan`).
- **ChangeSet:** `PixelDelta` (один); `noOp`, если нечего менять.
- **Undo:** один клик/вызов = одна запись.

### 7.5. Line

- **Назначение:** прямая линия кистью между двумя точками.
- **Вход:** `from{x,y}`, `to{x,y}`, параметры (или жест: down → move → up).
- **Состояния:** `Idle → Active` (две опорные точки; обновление предпросмотра) `→ Committed/Cancelled`; при интерактивном использовании — предпросмотр только последней линии.
- **Параметры:** `color`/`palette_index`, `brush {size,shape}`, `opacity`, `ink`, `pixel_perfect?`, `from`, `to`; `Shift` — angle snap (UI-модификатор передаётся как `angle_snap: bool`), `Ctrl` — from-center? (для Line не применяется; см. `05`/UI).
- **PixelBuffer:** `PixelDraft`; `ToolGeometry.rasterLine` (Bresenham; при `pixel_perfect` — фильтрация углов); отпечаток кисти в каждой точке.
- **ChangeSet:** `PixelDelta`; `dirty` = регион линии + кисть.
- **Undo:** один вызов/жест = одна запись.

### 7.6. Rectangle

- **Назначение:** прямоугольник контуром (толщина = кисть/`stroke_width`).
- **Вход:** `from/to` или `rect{x,y,width,height}` (нормализуется из двух углов), параметры.
- **Состояния:** two-point preview → commit/cancel.
- **Параметры:** `color`/`palette_index`, `brush`/`stroke_width` (>=1; для v1.0 — кисть/фиксированная толщина 1..N), `opacity`, `ink`, `rect`/`from,to`; `corner_radius` и `rotation` — P1: **не входят в схемы API/MCP v1.0** (поля отсутствуют; передача → `INVALID_ARGUMENT`/`UNSUPPORTED_PARAMETER`), в v1.0 всегда 0.
- **PixelBuffer:** `PixelDraft`; 4 отрезка (с учётом толщины/углов), clip по маске/холсту.
- **ChangeSet:** `PixelDelta`.
- **Undo:** одна запись.

### 7.7. Filled Rectangle

- **Назначение:** залитый прямоугольник.
- **Вход/состояния:** как Rectangle.
- **Параметры:** как Rectangle; `filled=true` всегда; заливка включает границы (полный прямоугольник).
- **PixelBuffer:** `PixelDraft`; для каждой строки `y0..y1` — `writeSpan(x0,x1,color)` (быстро); clip маска/холст.
- **ChangeSet:** `PixelDelta`.
- **Undo:** одна запись.

### 7.8. Ellipse

- **Назначение:** эллипс/окружность контуром.
- **Вход:** ограничивающий `rect`/`from,to`; параметры.
- **Состояния:** two-point preview → commit/cancel.
- **Параметры:** `color`/`palette_index`, `stroke_width`/`brush`, `opacity`, `ink`; `rotation` — P1 (в схемы API/MCP v1.0 не входит; передача → `INVALID_ARGUMENT`/`UNSUPPORTED_PARAMETER`).
- **PixelBuffer:** `PixelDraft`; растеризация эллипса по ограничивающему прямоугольнику (алгоритм срединной точки/параметрический, с зафиксированными правилами для чётных/нечётных размеров), отпечаток кисти/толщина; clip.
- **ChangeSet:** `PixelDelta`.
- **Undo:** одна запись.

### 7.9. Filled Ellipse

- **Назначение:** залитый эллипс.
- **Вход/состояния:** как Ellipse.
- **Параметры:** цвет, opacity, ink, `rect`; `filled=true`.
- **PixelBuffer:** `PixelDraft`; для каждой строки вычисляются `xLeft..xRight` и пишутся `writeSpan` (scanline fill); clip.
- **ChangeSet:** `PixelDelta`.
- **Undo:** одна запись.

### 7.10. Selection

- **Назначение:** создание/изменение выделения (маски) документа.
- **Вход:** `operation: "replace" | "add" | "subtract" | "intersect"` (по умолчанию replace), `shape`: `{type:"rectangle",x,y,width,height}` | `{type:"ellipse",...}` | `{type:"polygon",points[],closed:true}` | `{type:"color_range",x,y,tolerance,contiguous,connectivity,source}` | `{type:"all"}`; точка/жест для интерактивного режима.
- **Состояния:** `Idle → Active` (накопление формы/предпросмотр маски) `→ Committed/Cancelled`.
- **Параметры:** `operation`, `shape`, `feather?` (P2), `anti_alias=false` (пиксель-арт; всегда false в v1.0).
- **PixelBuffer:** не мутирует пиксели; строит новую `BitMask` (в пределах холста) и `SetSelection` change; результат вычисляется из текущей маски и формы (add/subtract/intersect). `color_range` использует flood fill/tolerance по выбранному источнику (composite/active layer), но результат — только маска.
- **ChangeSet:** `SetSelection` (структурное изменение); `dirty` = область изменения маски (для UI/оверлея; рендер сцены не зависит).
- **Undo:** одна запись (маска); не меняет `savedState` документа (см. `09`).

### 7.11. Move

- **Назначение:** перемещение содержимого активного cel’а или выделенных пикселей / изменение позиции cel’а. В Pixora v1.0 семантика явная (без «магии»):
  - **`move_layer_content` (Move tool по умолчанию без выделения):** перемещает **весь cel** (меняет `x,y`), НЕ пиксели (O(1)); параметры `dx,dy`, `target_layer_id?`, `frame?`.
  - **`move_selection`:** перемещает выделенные пиксели активного cel’а на `(dx,dy)` (пиксельная операция): вырезает область маски и вставляет со сдвигом, очищая исходную (с учётом clip/холста). При отсутствии выделения — ошибка `NO_SELECTION` (или переключение на move cel по флагу `fallback_to_layer_move=false` по умолчанию). Это устраняет неоднозначность «Move двигает cel или пиксели».
- **Вход:** `dx,dy` (целые), `target_layer_id?`, `frame?`, `mode: "cel" | "pixels"` (по умолчанию `"cel"` для Move-инструмента; для Selection-перемещения — `"pixels"`).
- **Состояния:** `Idle → Active` (накопление смещения; предпросмотр смещённого контента/пикселей) `→ Committed/Cancelled`.
- **Параметры:** `dx`, `dy`, `mode`, `snap_to_grid` (P1), `target_layer_id?`, `frame?`.
- **PixelBuffer:** `mode="cel"`: `SetCelPlacement` (x+=dx, y+=dy) — пиксели не читаются и не копируются; **допустимы отрицательные x/y и выход за холст** (буфер контента сохраняется целиком; рендер/экспорт/превью клиппируют его по холсту, поэтому часть или весь cel могут быть временно не видны, но возвращаются обратным смещением/Undo). Инструменты рисования по-прежнему клиппируются холстом. `mode="pixels"`: `PixelDraft` с копированием выделенной области и очисткой исходной; при пересечении области — корректный порядок (snapshot-копия выделения во временный буфер); `dirty` = union исходной и новой областей; если исходная область полностью очищена и контент пуст — cel удаляется.
- **ChangeSet:** `SetCelPlacement` (cel) или `PixelDelta` (pixels; иногда + `SetCelPlacement`/`RemoveCel`).
- **Undo:** одна запись (изменение ссылки/пикселей).

### 7.12. Zoom

- **Назначение:** view-инструмент: изменение масштаба/области просмотра, не меняющая документ.
- **Вход:** клик/жест/`ViewIntent`-параметры: `anchor {x,y}` (координаты холста), `zoom` (абсолютный коэффициент или шаг), `fit` (вписать), `pan` (сдвиг).
- **Состояния:** `Idle → Active` (drag-zoom: накопление смещения) `→ Committed` (отправляет `ViewIntent`).
- **Параметры:** `direction: "in" | "out" | "set"`, `factor?`, `anchor?`, `fit?`, `pan?`.
- **PixelBuffer:** не используется; только чтение `CanvasSpec` и, для `fit`, размеров viewport (передаются в контексте view-сервиса, не в Tool Engine Core).
- **ChangeSet:** отсутствует; результат — `ViewIntent {zoom, pan, anchor}`.
- **Undo:** не участвует; ViewState хранится клиентом (UI/агент), не сериализуется в документ.

---

## 8. Программные примитивы (`ToolRunner`) для API/MCP

| MCP/API операция | Инструмент/режим | Примечание |
|---|---|---|
| `draw_pixel` | Pencil, одна точка, brush size 1, `pixel_perfect=false` | Возвращает `PixelDelta` |
| `draw_line` | Line / ToolGeometry line | `from,to,width?`; brush size = width; `pixel_perfect?` |
| `draw_rectangle` | Rectangle/Filled Rectangle | `filled` флаг; `corner_radius`/`rotation` — P1, в схемы API/MCP v1.0 не входят (передача → `INVALID_ARGUMENT`/`UNSUPPORTED_PARAMETER`) |
| `draw_ellipse` | Ellipse/Filled Ellipse | `filled` флаг; `rotation` — P1, в схемы v1.0 не входит |
| `draw_polygon` | Polygon primitive | `points`, `closed=true`, `filled` (default true), `stroke_width?` |
| `fill_area` | Paint Bucket | tolerance/contiguous/connectivity/source |
| `erase_area` | Eraser, прямоугольная область | `x,y,width,height`; семантика `clear`/background |
| `sample_color` | Eyedropper | Только чтение |
| `create_selection` и др. | Selection | — |
| `move_selection` | Move (pixels) | Выделение должно существовать |

Все примитивы проходят одинаковую валидацию (координаты/цвет/слой/кадр/лимиты) в `PixoraApp`/ToolRunner и возвращают `OperationResult` с `revision`/`undo_entry_id`/dirty region.

---

## 9. Расширяемость

- **Сейчас:** реестр `ToolRegistry`, JSON Schema параметров, версия каталога; добавление встроенных инструментов без изменения API.
- **Позже (P2/P3):** пользовательские инструменты/плагины через `ToolDescriptor` + фабрика; кастомные кисти (image brush), динамика (pressure/velocity), симметрия, tiled mode, shading ink, пиксель-перфект для кривых; расширенные фигуры (rounded/rotated), градиент, текст, blur.
- **Ограничение:** кастомные инструменты не получают прямой доступ к `PixelDraft`/Core; только к ограниченному `ToolContext`/API (см. `20_EXTENSIBILITY.md`).

---

## 10. Тесты (кратко)

- Для каждого инструмента: golden-пиксели на фиксированных входах (размеры 1×1, чётные/нечётные, границы тайлов/холста, кисть >1, opacity, Indexed/GrayA).
- Эквивалентность: интерактивная сессия (синтетические pointer-события) vs программный `ToolRunner`/MCP — одинаковый `PixelBuffer` и `ChangeSet`.
- Clipping по выделению, пустой/полный холст, no-op, отмена на середине жеста (rollback, нет изменений).
- Flood fill: 4/8 связность, tolerance, source composite/active, большие области.
- Selection: add/subtract/intersect/invert, color_range, маска за пределами холста.
- Move: cel (включая отрицательные x/y) vs pixels (пересечение, clip, удаление пустого cel).
- Undo/Redo каждого инструмента (включая multi-step и отмену внутри транзакции).

См. `19_TESTING_ARCHITECTURE.md`.
