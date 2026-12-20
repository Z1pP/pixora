# ADR-0015. Preview API и MCP-превью

- **Статус:** Accepted
- **Дата:** 19.12.2026
- **Область:** Application API, MCP, Rendering, Security
- **Связанные документы:** `12_APPLICATION_API.md`, `13_MCP_ARCHITECTURE.md`, `14_MCP_TOOLS_SPECIFICATION.md`, `15_MCP_RESOURCES_PROMPTS.md`, `05_RENDERING_ENGINE.md`, `16_MCP_SECURITY.md`, `18_PERFORMANCE_ARCHITECTURE.md`
- **Связанные ADR:** ADR-0007 (CPU-эталон/кэш), ADR-0010 (MCP), ADR-0011 (UI↔MCP, staged), ADR-0014 (clipping/группы/onion skin)

---

## 1. Контекст

AI-агент должен **видеть** результат своей работы, чтобы итеративно исправлять пиксель-арт и анимацию: получить превью документа, посмотреть конкретный слой, получить изображение выбранного кадра, Sprite Sheet Preview, проверить результат после внесения изменений (включая промежуточный результат внутри транзакции до commit). Требования ТЗ (§10.8):

- механизм получения визуального результата через MCP;
- определить формат передачи изображений и ограничения на размер;
- превью не должно менять документ/историю;
- работать в лимитах памяти/трафика и быть полезным для мультимодальных моделей (MCP `image` content);
- staged-preview (в транзакции) и обычное превью закоммиченной ревизии;
- согласованность с экспортом (одинаковые пиксели) и с UI (тот же рендер).

---

## 2. Проблема

Как спроектировать Preview API/MCP-инструмент и ресурсы так, чтобы:

1. поддержать цели `document`, `frame`, `layer`, `region`, `spritesheet`;
2. вернуть изображение в формате, удобном для MCP-клиента/модели (PNG в `image` content) и одновременно структурированные метаданные;
3. гарантировать детерминизм, совпадение с экспортом и корректную работу с лимитами размеров/байт (авто-уменьшение без неожиданных искажений);
4. поддержать onion skin/фон и staged-превью владельца транзакции без утечек чужих данных;
5. ограничить ресурсы (память/CPU/трафик) и защитить от злоупотреблений (гигантские запросы, частые вызовы);
6. дать агенту переиспользуемый ресурс (артефакт/`pixora://artifacts/...`) для повторного чтения?

---

## 3. Рассмотренные варианты

### Вариант A. Возвращать превью только как JSON с base64 PNG в `structuredContent`/тексте

- **Преимущества:** один формат ответа; просто парсить.
- **Недостатки:** MCP-клиенты/модели хуже распознают изображение в тексте/base64; дублирование больших base64-строк в текстовом `content` (модель тратит токены на base64, а не на изображение); не соответствует идиоме MCP `image` content. Может использоваться как дополнение, но не основной путь.

### Вариант B. Отдельный «упрощённый» рендер для превью (не тот же, что экспорт)

- **Преимущества:** можно игнорировать сложные слои/группы/clipping ради скорости.
- **Недостатки:** превью не соответствует итоговому результату/экспорту — агент принимает неверные решения; дублирование логики рендера; нарушение принципа единого ядра. Отвергнуто.

### Вариант C. Возвращать только `artifact_id`/`resource_link` без встроенного изображения

- **Преимущества:** лёгкий ответ.
- **Недостатки:** агент не видит изображение сразу (нужен дополнительный `resources/read`/`get_artifact`), что усложняет/удорожает цикл «нарисовал → посмотрел → исправил»; не все клиенты автоматически читают ресурсы. Может быть опцией, но не основным путём.

### Вариант D. Единый `get_document_preview`/`render_preview`: PNG (CPU-эталон) как MCP `image` content + JSON-сводка в `structuredContent` + опциональный `resource_link` на артефакт; target `document|frame|layer|region|spritesheet`; лимиты/авто-уменьшение; staged-preview по `transaction_id` (принято)

- **Суть:** рендер тем же CPU-композитором, что UI/экспорт, в пределах региона/лимитов; PNG с alpha; в MCP — `content[0]` image (base64, `image/png`), `content[1]` текстовая JSON-сводка, опционально `content[2]` resource_link на артефакт; `structuredContent` — метаданные без дублирования base64; лимиты `max_width`/`max_height` (по умолчанию политика 1024×1024) и `maxPreviewBytes` (~2 МиБ), авто-уменьшение с `effective_scale`/`truncated`, иначе `LIMIT_EXCEEDED`; `scale` nearest 1..16; фон transparent/checker/цвет; onion skin — опция для document/frame/layer/region (не spritesheet); `transaction_id` — staged-превью только владельца.
- **Преимущества:** агент сразу видит изображение (мультимодальность); те же пиксели, что экспорт/UI (детерминизм/паритет); structured metadata для точных решений (размеры, масштаб, регион, ревизия); staged-preview — безопасная итеративная работа в транзакции; ресурс/артефакт — при необходимости повторного чтения; единая реализация для API/MCP/ресурса preview; лимиты защищают от перегрузки.
- **Недостатки:** base64 PNG в ответе увеличивает размер сообщения (лимит байт смягчает); рендер/кодирование стоит CPU (кэш сцены/небольшие лимиты помогают; throttling); авто-уменьшение может снизить детализацию (агент видит `effective_scale`/`truncated` и может запросить регион/меньший scale); для `spritesheet` target нужны отдельные параметры/лимиты; onion skin на регионе имеет ограничения.

---

## 4. Принятое решение

### 4.1. Операция API и инструмент MCP

- **API:** `get_document_preview` (синоним `render_preview`) — часть Preview/Render фасада `PixoraApp`; **MCP-инструмент:** `get_document_preview` (группа Inspection; обязателен по ТЗ). Также ресурс `pixora://documents/{id}/preview` и алиас `pixora://document/current/preview` (ADR-0010/`15`) — упрощённое превью первого/указанного в query кадра без onion skin/слоя/региона/листа.
- **Входные параметры (`14` §10.4):**
  - `document_id` (`"active"` → resolved ID; по умолчанию `"active"`), `context_id?`;
  - `target` = `document` (по умолчанию) | `frame` | `layer` | `region` | `spritesheet`;
  - `frame_id?`/`frame_index?` (взаимоисключающе; по умолчанию активный кадр контекста/первый);
  - `layer_id?` (обязателен для `target=layer`);
  - `region? {x,y,width,height}` (обязателен для `target=region`; клиппируется холстом; отрицательные x/y допустимы);
  - `scale?` = 1 (целое 1..16, nearest; для `target=spritesheet` — масштаб листа);
  - `max_width?`, `max_height?` (64..4096; по умолчанию политика, например 1024×1024);
  - `background?` = `transparent` | `checker` | `#RRGGBB`/`#RRGGBBAA`;
  - `onion_skin? {enabled, type: merge|red_blue_tint, position: behind|in_front, prev_frames 0..8, next_frames 0..8, opacity_base 68, opacity_step 28, loop_tag true, current_layer_only false, tag_id?}` (только `document|frame|layer|region`; для `spritesheet` при `enabled=true` → `INVALID_ARGUMENT`);
  - `include_reference_layers?` = false;
  - `transaction_id?` (staged-preview владельца транзакции);
  - `sheet?` — параметры для `target=spritesheet`: `type` (horizontal|vertical|rows|columns|packed), `columns?`/`rows?` (не оба), `border_padding`, `shape_padding`, `inner_padding`, `trim`, `extrude`, `ignore_empty`, `power_of_two`, `frame_ids?`/`frame_indices?`, `tag_id?`, `use_tag_repeat?`, `layer_id?` (JSON не создаётся; масштаб — `scale` верхнего уровня).
- **Ответ MCP (`result`):**
  - `resultType:"complete"`, `isError:false`;
  - `content[0]`: `{type:"image", data:"<base64 PNG>", mimeType:"image/png"}`;
  - `content[1]`: `{type:"text", text:"<JSON-сводка>"}`;
  - `content[2]` (опционально): `{type:"resource_link", uri:"pixora://artifacts/art_...", name:"preview.png", mimeType:"image/png"}`;
  - `structuredContent`: `{ok:true, data:{document_id, revision, target, width, height, effective_scale, source_size:{width,height}, rendered_region:{x,y,width,height}, staged:boolean, artifact_id?, resource_uri?, truncated:boolean, warnings:[]}, meta:{api_version, request_id, tool:"get_document_preview", document_id, revision, staged?, warnings:[]}}`.
  - **API-ответ:** `ResultEnvelope` с `data.preview {media_type:"image/png", bytes_base64, width, height, png_bytes}` + те же метаданные; адаптер MCP переносит base64 в `image` content и убирает дублирование из `structuredContent.data` (или оставляет только метаданные — политика адаптера: `structuredContent.data.preview` не дублирует base64, чтобы не удваивать размер сообщения; в `15`/`14` зафиксировано: `structuredContent.data` содержит метаданные, `content[0]` — изображение).

### 4.2. Семантика target’ов

| target | Содержимое | Обязательные параметры |
|---|---|---|
| `document` | Композит кадра по умолчанию (активный кадр контекста/первый): видимые слои, clip groups, изолированные группы; reference-слои только при `include_reference_layers=true`; onion skin по `onion_skin`; фон по `background` | — |
| `frame` | То же для указанного кадра (`frame_id`/`frame_index`) | — |
| `layer` | Только указанный слой: `image`/`reference`/`tilemap` — его cel в кадре (без других слоёв); `group` — изолированный композит её поддерева (opacity/blend/clipping-взаимодействия внутри); onion skin — покадрово для того же слоя/группы; `current_layer_only` — только этот слой и для призраков | `layer_id` |
| `region` | Композит кадра, обрезанный до `region` (клиппируется холстом); onion skin — для того же региона покадрово | `region` |
| `spritesheet` | Sprite Sheet Preview по `sheet` (без JSON): композит кадров/тега/слоя, раскладка/padding/trim/extrude/ignore_empty/power_of_two/scale; onion skin запрещён | — (по умолчанию все кадры, horizontal) |

- **Onion skin:** семантика — ADR-0014 (`04.6`): выбор соседей с `loop_tag`/`tag_id`, `opacity_k = clamp(opacity_base - opacity_step*(k-1), 0, 255)`, `merge`/`red_blue_tint`, `behind`/`in_front`, `current_layer_only`; призраки рендерятся в пределах запрошенного региона; не попадают в scene-кэш; лимит `prev+next ≤ 8` (политика; превышение → `INVALID_ARGUMENT`/`LIMIT_EXCEEDED`). Для `target=document` без onion skin — обычный композит; с onion skin — композит + призраки (behind/in_front).
- **Скрытые/видимые:** скрытые слои/группы исключаются; `layer`-target для скрытого слоя всё равно рендерит его содержимое (preview конкретного слоя не зависит от visibility? — **правило:** для `target=layer` видимость самого слоя игнорируется (агент может посмотреть содержимое скрытого слоя), но если слой `group` — скрытые потомки внутри группы остаются скрытыми согласно их флагам; `visible=false` на самом запрошенном image-слое не скрывает его в `target=layer`). `[Р]`
- **Масштаб и лимиты:** `source_size` — размер содержимого после обрезки регионом/сборки листа (без масштаба). Базовый размер = `ceil(source_size * scale)` (для листа — раскладка выполняется с учётом `scale`? — **порядок:** сначала раскладка кадров в исходном масштабе 1, затем масштабирование каждого кадра/ячейки на `scale` nearest и итогового листа? — для `spritesheet` проще и детерминированнее: кадры компонуются 1:1 по раскладке, затем весь лист масштабируется nearest на `scale`; `source_size` — размер листа до масштаба). Если ширина/высота > `max_width`/`max_height`: `effective_scale = min(scale, max(1, floor(max_width/W)), max(1, floor(max_height/H)))`; если и при `effective_scale=1` сторона больше лимита — целочисленное уменьшение `down = max(ceil(W/max_width), ceil(H/max_height))` (выборка каждого `down`-го пикселя), итоговый `effective_scale = scale_reduced / down` (число, например 0.5/0.25), `truncated:true`. Дополнительно: если PNG-байты > `maxPreviewBytes` — уменьшение (`down ×2`) до соблюдения лимита; если невозможно (минимальный размер/несжимаемое) → `LIMIT_EXCEEDED`. `effective_scale` и `truncated` всегда возвращаются; клиент может запросить меньшие `max_width`/`max_height` для компактного превью.
- **Фон:** `transparent` — RGBA8 PNG с альфой (прозрачные пиксели сохраняются); `checker` — детерминированный шахматный узор (фиксированные цвета/размер клетки, например 8×8 пикселей экрана после масштаба или до? — **правило:** узор рисуется в координатах итогового изображения с клеткой 8×8, запекается в RGB, альфа 255); `#RRGGBB`/`#RRGGBBAA` — композит поверх цвета (итоговая альфа по формуле).
- **Staged-preview:** при `transaction_id` владельца — рендер staged-состояния (overlay транзакции: изменённые/новые пиксели, слои, кадры, палитра, теги — в объёме текущего overlay) с `staged:true`, `revision = base_revision`; onion skin/фон/лимиты применяются как обычно; `target=layer/region/spritesheet` работают с overlay; чужой `transaction_id` → `TRANSACTION_NOT_OWNER`; staged-preview не меняет mainline-кэш и не публикует события/ресурсы.
- **Детерминизм/паритет:** одинаковые вход и ревизия → одинаковые PNG-байты (детерминированный энкодер); `get_document_preview(target="frame", scale=1, background="transparent")` побайтово совпадает с `export_png(color_mode="rgba", background="transparent", scale=1)` для того же кадра/холста; `target=spritesheet` (scale=1, transparent) совпадает с PNG-частью `export_spritesheet` при тех же параметрах раскладки (если `export_spritesheet` пишет RGBA8). Используется в parity-тестах.

### 4.3. Ограничения, безопасность, ресурсы

- **Лимиты (политики):** `max_width`/`max_height` по умолчанию (например, 1024), допустимый диапазон 64..4096; `maxPreviewBytes` (например, 2 МиБ на PNG); для `spritesheet` — `maxSheetPixels`/`maxSheetSide`, `maxSheetFrames` (например, 64 кадра для preview-листа; при большем числе кадров — авто-выбор подмножества? — **правило:** `INVALID_ARGUMENT`/`LIMIT_EXCEEDED` с рекомендацией уменьшить выбор/scale; без тихого усечения списка кадров); onion skin `prev+next ≤ 8`; rate limit на preview (например, 60/мин на principal — политика); таймаут/отмена.
- **Производительность:** рендер из `SceneTileCache`/тайлов в пределах запрошенного региона/масштаба; staged — из overlay + mainline; PNG-кодирование детерминированным энкодером; результат при необходимости сохраняется в Artifact Store (TTL) для `resource_link`; повторные запросы с теми же параметрами/ревизией могут обслуживаться из короткого preview-кэша (политика).
- **Безопасность:** превью только для документов, видимых principal’у (проверка `documents:read`/видимости); staged — только владелец; артефакты — TTL/владелец; в ответ не попадают данные других документов/слоёв (кроме запрошенного); `layer_id`/`frame_id` проверяются на принадлежность документу; ошибки без абсолютных путей/секретов; ресурсы/артефакты не раскрывают чужие данные.
- **Ресурс `preview`:** `pixora://documents/{id}/preview` (query `frame_index`, `scale`, `max_width`, `max_height`) — PNG blob (mime `image/png`) с `_meta {document_id, revision, frame_index, width, height, effective_scale, background:"transparent"}`; только композит кадра (без слоя/региона/листа/onion skin); ошибки — `-32602`; уведомления `resources/updated` — при изменении зависимостей/композита кадра (ADR-0010/`15` §5).
- **Ошибки `get_document_preview`:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `TAG_NOT_FOUND`, `TRANSACTION_NOT_OWNER`, `INVALID_ARGUMENT` (нет `layer_id`/`region` для соответствующего target; оба селектора кадра; `columns`+`rows`; пустой выбор кадров; onion skin для spritesheet; параметры), `LIMIT_EXCEEDED` (невозможно уложиться в лимиты/байты; слишком много кадров/призраков), `UNSUPPORTED_PARAMETER` (неизвестные поля), `PERMISSION_DENIED`, `CANCELLED`, `RATE_LIMITED`, `INTERNAL_ERROR`.

---

## 5. Последствия

### Положительные

- Агент получает визуальный результат в нативном для MCP виде (`image` content) + структурированные метаданные; может итеративно проверять и исправлять работу через `get_document_preview` (в т.ч. staged внутри транзакции, до commit).
- Единый CPU-эталон/кэш: превью совпадает с UI/экспортом побайтово (при одинаковых параметрах) — нет «сюрпризов» после экспорта.
- Гибкие цели (`document|frame|layer|region|spritesheet`) покрывают все сценарии ТЗ (документ, слой, кадр, Sprite Sheet Preview, проверка результата).
- Лимиты + авто-уменьшение (`effective_scale`/`truncated`) делают ответы предсказуемыми по размеру и защищают память/трафик; ошибки явные, когда лимит недостижим.
- Артефакт/`resource_link` даёт повторно читаемый ресурс без повторного рендера; staged-preview безопасно изолирован.
- Ресурс `preview` позволяет хостам/UI получать превью первого кадра без вызова инструмента.

### Отрицательные / издержки

- Base64 PNG увеличивает размер MCP-ответа (до `maxPreviewBytes` + ~33%); для очень детализированных изображений `maxPreviewBytes` может привести к уменьшению (агент видит `effective_scale`/`truncated`, но мелкие детали теряются — можно запросить регион).
- Рендер+PNG-кодирование+base64 на каждый вызов тратят CPU/память; частые вызовы агентом могут нагружать AppHost (rate limit, кэш сцены, throttling).
- Сложность: несколько target’ов, авто-уменьшение, onion skin, staged overlay, лимиты по кадрам/листу/байтам — много граничных случаев и тестов.
- `spritesheet` preview ограничен числом кадров/площадью; для больших листов агенту придётся использовать `export_spritesheet`/уменьшать выбор.
- `region`+onion skin и `currentLayerOnly` требуют аккуратной семантики; часть комбинаций ограничена (spritesheet+onion — ошибка).

### Меры снижения

- Детерминированный PNG-энкодер; тесты «preview == export_png» и «байты стабильны между запусками».
- Кэш сцены (ADR-0007) + короткий preview-кэш для повторных запросов; лимиты/throttling/rate limit; авто-уменьшение до `max_width/height/bytes` с явными `effective_scale`/`truncated`; рекомендации агенту в `instructions`/промптах: сначала preview с небольшим scale/регионом, затем уточнение.
- Отдельные лимиты для листа; явные ошибки (`INVALID_ARGUMENT`/`LIMIT_EXCEEDED`) вместо тихого усечения кадров.
- Тесты `19` §3.3/§5.2 (target’ы, лимиты/даунскейл, staged, onion skin, ошибки, безопасность/видимость) и сценарии S02/S11/S23.
- Чёткая документация семантики target’ов/фона/масштаба (`14` §10.4, ADR-0014).

---

## 6. Возможность пересмотра

- **Триггеры:** необходимость дополнительных форматов превью (WebP/JPEG/анимация/WebP preview — P2/P3), новых target’ов (несколько кадров/сравнение ревизий/diff «до/после», тепловая карта изменений), потоковой отдачи/WebSocket; изменение лимитов по результатам эксплуатации; профилирование покажет, что рендер/кодирование превью — узкое место (кэш/асинхронный preview); изменение onion skin (ADR-0014); появление MCP-возможностей для изображений.
- **Что можно изменить без ломки контракта:** значения лимитов/дефолтов (политики), внутренний энкодер/кэш, добавление новых необязательных параметров/target’ов (аддитивно, с версией каталога), эвристики авто-уменьшения, формат/содержимое `structuredContent` (аддитивно), TTL артефактов превью, дополнительные ресурсы.
- **Что потребует нового ADR/обновления контракта:** изменение основной формы ответа (убрать `image` content/сделать только JSON), отказ от лимитов/авто-уменьшения, изменение семантики `effective_scale`/`truncated` или target’ов, включение onion skin в экспорт (ADR-0014), изменение правил staged-preview/доступа.
