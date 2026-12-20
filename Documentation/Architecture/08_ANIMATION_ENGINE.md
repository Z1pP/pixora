# 08. Animation Engine: кадры, теги, playback и Onion Skin

**Диаграмма:** `diagrams/animation_pipeline.mmd`. **Связанные документы:** `03_DOCUMENT_MODEL.md`, `05_RENDERING_ENGINE.md`, `09_HISTORY_ENGINE.md`.

---

## 1. Разделение ответственности

| Часть | Где живёт | Что делает |
|---|---|---|
| **Данные анимации** | Document System (`03_DOCUMENT_MODEL.md`) | Упорядоченные `Frame` (ID + `durationMs`), cel’ы `(LayerId, FrameId)`, `FrameTag` (границы, направление, repeat, цвет) |
| **Frame operations** | DocumentMutator + Animation Engine (команды) | create/duplicate/delete/reorder frames, изменение длительностей, теги; всё в транзакциях/истории |
| **Playback (планирование)** | `Animation Engine` (`PlaybackPlanner`) | Чистая логика переходов: режим, тег, направление, repeat, вложенность, границы |
| **Playback (драйвер)** | `PlaybackSession` + `Clock` (порт) | Учёт реального времени, скорость, пауза/стоп, события смены кадра; не зависит от UI-таймеров |
| **Onion Skin policy** | `OnionSkinOptions` + `RenderRequest` | Настройки призраков; фактический рендер — Rendering Engine |
| **Отображение кадра** | UI/ViewState (у UI) или Preview API (у MCP) | Какой кадр показывать; playback-сессия эфемерна и не меняет документ |

**Ключевой принцип:** воспроизведение никогда не мутирует документ и не создаёт записей истории; `current frame` — это view/playback-состояние, а не свойство `Document`. `[Р]`

---

## 2. Модель кадров

### 2.1. Frame

- `Frame { id: FrameId, durationMs: int (1..65535) }`; `Sprite.frames[]` — упорядоченный список, минимум 1 кадр.
- Длительность — в миллисекундах, целая, 1…65535 (совместимость с ASE); `totalDurationMs = Σ durationMs`.
- **Идентичность:** `FrameId` стабилен при перестановке; при удалении кадра он исчезает, cel’ы и ссылки на его ID в тегах корректируются.
- **Индексация:** API/MCP используют `frame_index` (0-based) в текущем порядке; `frame_id` — стабильная альтернатива. UI может отображать 1-based номера.

### 2.2. Cel’ы и linked cels (напоминание)

- Cel’ы разрежены по `(LayerId, FrameId)`. Контент (`ContentId`) неизменяем; linked cels разделяют `contentId`, но **не** placement (`x,y,opacity,zIndex`) — см. ADR-0004 и `06_LAYER_SYSTEM.md`.
- `duplicate_frame`:
  - `mode="copy"` → новые `contentId` (копия пиксельных буферов через CoW-копирование; для больших буферов — копирование тайлов);
  - `mode="link"` → cel’ы нового кадра ссылаются на те же `contentId`;
  - `mode="auto"` → `link` для слоёв с `flags.continuous=true`, иначе `copy`.
  - Выбор слоёв: по умолчанию все слои; можно передать `layer_ids[]` (P1; в v1.0 MCP `duplicate_frame` — все слои).
- **Редактирование linked cel’а:** по умолчанию изменение пикселей затрагивает только целевой cel (создаётся новый `contentId`, связь разрывается для этого cel’а). Явное изменение всех связанных cel’ов — отдельная операция/флаг `edit_linked=true` (P1).
- **Удаление кадра:** удаляются все cel’ы этого кадра; контент, на который больше нет ссылок, освобождается (с учётом истории/кэшей). Undo восстанавливает кадр и cel’ы.

### 2.3. FrameTag

```
FrameTag {
  id, name,
  startFrameId, endFrameId,       // включительно; start <= end в текущем порядке
  direction: "forward" | "reverse" | "ping_pong" | "ping_pong_reverse",
  repeat: int,                    // 0 = бесконечно (playback); 1..65535 = число циклов
  color: "#RRGGBB",
  userData?: object
}
```

- **Позиции тега** вычисляются по `frames[]`: `startIndex = indexOf(startFrameId)`, `endIndex = indexOf(endFrameId)`. При перестановке кадров границы «переезжают» вместе с кадром; если после перестановки `startIndex > endIndex`, тег нормализуется (swap) или операция перестановки отклоняется с `TAG_RANGE_INVALID` (выбор: **отклонять** перестановку, ломающую порядок границ тега, с предложением сначала поправить тег; для массовых операций — явный флаг `normalize_tags=true`). `[Р]`
- **Вставка кадра:** по умолчанию не расширяет теги; `duplicate_frame(..., include_in_tags=false)` — новый кадр не входит в тег, даже если вставлен внутрь диапазона (границы остаются на прежних `FrameId`; кадр оказывается «внутри» диапазона по позиции). Если `include_in_tags=true` и кадр вставлен на границе/внутри — соответствующий тег расширяется. Это явное правило вместо неявного наследования.
- **Удаление кадра:** если удалён внутренний кадр — диапазон сужается; если удалена граница — граница сдвигается к ближайшему кадру внутри диапазона; если внутри не осталось кадров — тег удаляется (с предупреждением `TAG_REMOVED`). Undo восстанавливает теги.
- **Перекрывающиеся/вложенные теги** допустимы (нужны для subtags/секций). Поиск активного тега для playback: выбирается наиболее специфичный/последний по приоритету (см. §4.3).
- **Несколько тегов с одинаковым именем** технически допустимы, но API/MCP-поиск по имени выбирает первый; рекомендуется уникальность (UI предупреждает).

---

## 3. Операции над кадрами

| Операция API | Параметры | Результат/поведение | Undo |
|---|---|---|---|
| `create_frame` | `document_id`, `at_index?` (по умолчанию после текущего/в конец), `source?: {frame_index|frame_id, mode:"copy"|"link"}` или `empty`, `duration_ms?`, `layer_ids?` (P1) | Новый `FrameId`; при `source` — cel’ы копируются/связываются; иначе пустой кадр; длительность по умолчанию = длительность соседнего/политика (100 мс) | `AddFrame`/`AddCel` |
| `duplicate_frame` | `document_id`, `source_frame`, `insert_at?`, `mode: "auto"|"copy"|"link"`, `include_in_tags?=false`, `duration_ms?` (по умолчанию как у источника) | Новый кадр после `source_frame` (или в `insert_at`), cel’ы по режиму; теги — по правилам §2.3 | `AddFrame`/`AddCel`/`UpdateTag` |
| `delete_frame` | `document_id`, `frame` (index/id), `confirm?` | Удаление кадра, его cel’ов, корректировка тегов; нельзя удалить последний кадр (`LAST_FRAME`); destructive → подтверждение | `RemoveFrame` (сохраняет всё для восстановления) |
| `reorder_frames` (P1/API внутренняя) | `document_id`, `from_index`/`frame_id`, `to_index` | Меняет порядок `frames[]`; проверка границ тегов; cel’ы не двигаются | `ReorderFrames` |
| `set_frame_duration` | `document_id`, `frame` (index/id), `duration_ms` 1..65535 | Меняет длительность кадра; влияет на playback/onion skin/экспорт | `SetFrameDuration` |
| `set_frame_durations` (batch) | `document_id`, `all?: duration_ms` или `range:{from,to,duration_ms}` | Массовое изменение длительностей в одной транзакции | `SetFrameDuration[]` |
| `create_animation_tag` | `document_id`, `name`, `start_frame`, `end_frame` (index/id), `direction?="forward"`, `repeat?=0`, `color?="#RRGGBB"` | Новый `TagId`; валидация диапазона/имени | `AddTag` |
| `update_animation_tag` / `delete_animation_tag` | `tag_id`, patch/— | Изменение/удаление тега | `UpdateTag`/`RemoveTag` |
| `get_timeline` | `document_id`, `frame_from?`, `frame_limit?` (default 50, max 200), `include_cels?: bool=true`, `layer_from?`, `layer_limit?` | Страница таймлайна: кадры (id,index,duration), теги, cel-сводка/ячейки | — |
| `get_animation_info` | `document_id`, `tag_id?` | Сводка: frames count, total duration, fps estimate, tags, active playback info (если есть) | — |
| `get_frame_info` | `document_id`, `frame` | Длительность, индекс, ID, теги, cel-присутствие по слоям (кратко) | — |

**Дополнительно (UI/внутренние):** `Playback`-управление — часть Interactive/View API: `playback_play`, `playback_pause`, `playback_stop`, `playback_step`, `playback_set_speed`, `playback_set_loop_mode`, `get_playback_state`. Это эфемерное состояние контекста (UI/агента), не документ.

---

## 4. Playback

### 4.1. Модели и состояния

```
PlaybackMode = "once" | "loop" | "loop_tag" | "all_frames"

PlaybackState {
  mode, speed: float (>0, default 1.0),
  currentFrameId, currentIndex, direction: +1 | -1,
  tagStack: PlayTag[] | null,    // активные теги (для вложенных/перекрывающихся)
  status: "stopped" | "playing" | "paused" | "finished"
}

PlaybackEvent = FrameChanged(frameId, index, reason) | StateChanged(status) | Finished
```

- `speed` — множитель скорости (1.0 = реальные мс); фактическое время кадра = `durationMs / speed` (округление до микросекунд/наносекунд, не до целых мс — чтобы избежать накопления ошибки).
- Драйвер (`PlaybackSession`) использует порт `Clock` (монотонные часы) и `Scheduler` (таймер/очередь); в тестах — виртуальные часы. UI-адаптер вызывает `tick()` по своему таймеру или подписывается на события сессии (в зависимости от платформы); MCP/экспорт используют `PlaybackPlanner` напрямую.
- **Догоняющая логика:** при задержке UI/планировщика сессия накапливает прошедшее время и продвигает кадры, пока не «догонит»; число догоняющих шагов за один tick ограничивается политикой (защита от «спирали» при длительной блокировке); события могут коалесцироваться до последнего актуального кадра, но `Finished`/границы тегов обрабатываются точно.

### 4.2. `PlaybackPlanner` (чистая логика)

`PlaybackPlanner.next(state: PlaybackState) -> PlaybackStep`:

```
PlaybackStep { nextFrameId, nextDirection, statePatch, events[] }
```

Алгоритм (упрощённо):

1. **Определить активный диапазон:**
   - `all_frames`: `[0, lastIndex]`, без тегов;
   - `once`/`loop` без тега: весь спрайт;
   - `loop_tag`/тег выбран: диапазон `[startIndex, endIndex]` активного тега; при вложенных тегах — приоритетный стек (наиболее специфичный тег, содержащий текущий кадр; перекрытия разрешаются правилом: меньший диапазон > больший; при равенстве — позже созданный/явно выбранный).
2. **Направление:** `forward` (+1), `reverse` (−1), `ping_pong` (начинается с +1, на границе меняет знак), `ping_pong_reverse` (начинается с −1).
3. **Следующий кадр в диапазоне:**
   - `idx' = idx + direction`; если вышел за границу:
     - `loop`/`loop_tag`: перейти на противоположную границу (для ping-pong — инвертировать direction и остаться в границе); для тега с `repeat=N`: уменьшить счётчик циклов; при исчерпании — либо остановиться (`finished`), либо (если `loop_forever` для repeat=0) продолжать;
     - `once`: `finished`; вернуть исходный/последний кадр по политике (`rewindOnFinish` — view-опция).
4. **События:** `FrameChanged` при смене кадра; `Finished` в конце `once`/исчерпанного repeat.
5. Планировщик не читает часы и не зависит от рендера/UI; покрывается табличными unit-тестами (все направления × режимы × repeat=0/1/2/N × границы × один кадр × тег на весь спрайт × перекрытия).

### 4.3. Вложенные/перекрывающиеся теги

- `loop_tag` принимает `tag_id` (явно) или выбирает тег, содержащий стартовый кадр (наиболее специфичный; при равенстве — с меньшим `startIndex`, затем более поздний по списку).
- Полноценные «подтеги» (проигрывание вложенных тегов с собственными повторами) — P2; в v1.0 вложенность влияет только на выбор диапазона, без рекурсивного стека. Это явно фиксируется в API (`subtags` не поддерживается в v1.0; поле зарезервировано).
- При изменении кадров/тегов во время воспроизведения сессия пересчитывает состояние: если текущий кадр/тег исчез — переход к ближайшему валидному кадру и событие `StateChanged(reason="timeline_changed")`; если документ закрыт — сессия останавливается.

### 4.4. Взаимодействие с рендером и UI

- Сессия выдаёт `FrameChanged`; UI/ViewState обновляет `currentFrameId` и запрашивает у Rendering API рендер нового кадра (или получает push через подписку).
- Onion skin при воспроизведении обычно отключается (UI-политика); рендер не накладывает ограничений.
- Экспорт (GIF/лист) не использует таймер: `iterateFrames(tags/mode)` возвращает детерминированную последовательность `(frameId, durationMs, repeat)`.

---

## 5. Onion Skin

- Настройки (view/preview): `enabled`, `type: "merge" | "red_blue_tint"`, `position: "behind" | "in_front"`, `prevFrames` (0..N), `nextFrames` (0..N), `opacityBase` (0..255, default 68), `opacityStep` (default 28), `loopTag` (bool, default true), `currentLayerOnly` (bool, default false), `scopeTagId?`, `scopeLayerId?`.
- Выбор кадров-призраков: `PlaybackPlanner`/утилита `neighborFrames(frame, prev, next, loopTag, tag)`; при `loopTag=true` и активном теге переходы за границы тега зацикливаются в пределах тега; иначе кадры вне `[0,last]` пропускаются.
- Прозрачность призрака на расстоянии `k` (1..): `opacity_k = clamp(opacityBase - opacityStep*(k-1), 0, 255)`. Для `merge` — normal-композит; для `red_blue_tint` — previous окрашиваются в красноватый, next — в синеватый (формулы — `10_COLOR_MANAGEMENT.md`).
- Onion skin рендерится Rendering Engine (см. `05` §5) как отдельные проходы; настройки не входят в `.pixora` по умолчанию (могут храниться как UI-предпочтения/дефолты документа, но не как часть пиксельных данных).
- **Ограничения:** число призраков ограничивается политикой (например, `prevFrames+nextFrames <= 8` по умолчанию, настраивается); при больших холстах/слоях preview-рендер ограничивается размером/тайлами; отмена/таймаут действуют и на onion-рендер.

---

## 6. Навигация и изменение длительности

- `FrameNavigator`: `first`, `last`, `next`, `prev`, `goto(index|id)`, `nextTagBoundary(direction)`, `firstInTag(tagId)`, `lastInTag(tagId)`; работает по текущему снимку `SpriteSnapshot`.
- **Изменение длительности** (`set_frame_duration`) сразу влияет на:
  - `totalDurationMs` и `fpsEstimate = frameCount / (totalDurationMs/1000)`;
  - следующие тики активной playback-сессии (пересчёт оставшегося времени текущего кадра — по политике: новая длительность применяется со следующего tick; уже прошедшее время не «отматывается»);
  - экспорт GIF/листа (при следующем вызове);
  - onion skin не зависит от длительности (только порядок кадров).
- **Массовое изменение** `set_frame_durations(all/range)` — одна транзакция/одна запись Undo (если несколько кадров меняются одновременно), но в UI-слайдере допускается coalescing (см. `09`).

---

## 7. Производительность и память

- Кадры не хранят пиксели напрямую; стоимость кадра = cel’ы + ссылки на контент. Linked cels дают O(1) по памяти на повторяющийся контент.
- `get_timeline` пагинируется по кадрам/слоям; для больших документов (сотни кадров/слоёв) MCP/UI не запрашивают всю матрицу целиком.
- Playback-сессия не кэширует изображения; рендер кадра идёт через scene cache; предзагрузка соседних кадров (P2) — фоновая, с низким приоритетом и ограничением памяти.
- Onion skin — эфемерный рендер; ограничения на число кадров/размер preview защищают от чрезмерной нагрузки.

---

## 8. Инварианты

1. `frames.length >= 1`; `durationMs` каждого кадра 1..65535.
2. `FrameId` уникальны; порядок `frames[]` не содержит дублей.
3. Cel’ы ссылаются на существующие `layerId` (не группа) и `frameId`.
4. Теги ссылаются на существующие `FrameId`; в текущем порядке `startIndex <= endIndex`; `repeat` 0..65535; имя непустое.
5. Воспроизведение и onion skin не меняют `DocumentSnapshot`/`revision`.
6. `PlaybackPlanner` детерминирован: одинаковый вход → одинаковый шаг.

---

## 9. Тесты (кратко)

- Табличные тесты `PlaybackPlanner`: 4 направления × режимы × repeat × границы × один кадр × пустой/полный тег × перекрытия.
- Виртуальные часы `PlaybackSession`: точность суммарного времени, догоняющие тики, изменение длительности на лету, пауза/стоп, отмена.
- `duplicate_frame`: copy/link/auto, continuous-слои, linked-редактирование, удаление/Undo.
- Frame ops: insert/delete/reorder + корректность тегов/cel’ов; запрет последнего кадра; Undo-инварианты.
- Onion skin: выбор соседей (loopTag true/false, границы), прозрачность, tint, behind/infront, отсутствие утечки в экспорт.
- MCP/API parity: `get_timeline`, `get_animation_info`, `set_frame_duration`, `duplicate_frame`, `create_animation_tag`.

См. `19_TESTING_ARCHITECTURE.md`.
