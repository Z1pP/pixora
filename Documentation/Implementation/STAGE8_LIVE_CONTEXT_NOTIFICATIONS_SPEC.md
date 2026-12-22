# Stage 8 — Live-уведомления AI Context и lease-события: техническая спецификация

> **Статус:** реализовано (ветка `feature/stage8-context-events`).
> **База:** Stage 7 (`main`, `9c2d7a6`). **Связанные:** `12_APPLICATION_API.md` §6.10/§7, `13_MCP_ARCHITECTURE.md` §5.6/§17/§19, `15_MCP_RESOURCES_PROMPTS.md` §5, `16_MCP_SECURITY.md` §15–§16, `STAGE6_MCP_CONTEXT_RESOURCES_SPEC.md`, `STAGE7_AI_CONTEXT_HARDENING_SPEC.md`.

## 1. Цель и границы

Закрыть основное ограничение Stages 6–7: `context`-подписки обновлялись только по commit/undo/redo/tx commit, а изменения `editing_context`, tool-сессий, lease и saved-state подхватывались лишь по TTL 5s или после следующего MCP-запроса.

Задачи:

- добавить аддитивное событие AppHost **`EditingContextChanged`** для явных изменений editing context и tool-сессий (без цветов/ID контекста/principal/tool id в payload);
- использовать уже существующие события жизненного цикла lease/save/open (`TransactionStarted`, `TransactionRolledBack`, `TransactionLeaseRevoked`, `TransactionExpired`, `DocumentLeaseChanged`, `DocumentSaved`, `DocumentOpened`) и добавить `DocumentLeaseChanged(renewed)` при `renew_transaction`;
- в MCP `poll_subscriptions` заменить «все документные события → все ресурсы» на **адресный матчинг по типу ресурса**: context получает live-события, остальные ресурсы — только релевантные им (без лишнего шума);
- исправить `DocumentOpened` → `resources/list_changed` (новый документ появляется в списке) и alias-обновления;
- подтвердить коалесцирование уведомлений по URI за один poll и отсутствие уведомлений от staged-изменений.

**Нецели:** новые инструменты/ресурсы/промпты (68 инструментов, 126 операций, 9 шаблонов, 8 промптов), новые MCP-методы/подписки/протокольные поля, изменения `AiContextPolicy`/формата контекста, live-события на каждый `tool_pointer`/playback/view (они по-прежнему меняют только `context_seq`; TTL 5s как fallback), персональная фильтрация уведомлений по principal’у (уведомление — только URI, без данных).

## 2. События AppHost (аддитивно)

### 2.1. `EditingContextChanged`

- **Категория:** `Document`; поля события: `seq`, `type:"EditingContextChanged"`, `document_id`, `revision`, `ts`, `data: {reason}`.
- **Безопасный payload:** только `reason`; **не содержит** цветов FG/BG, `context_id`, `principal_id`, `session_id`, `tool_id`, staged-пикселей/структуры. Строка события не должна содержать `#`/hex-цвета.
- **Источники (`reason`):**

| Операция | `reason` |
|---|---|
| `create_context` | `context_created` |
| `update_context` | `context_updated` |
| `set_foreground_color` | `foreground_changed` |
| `set_background_color` | `background_changed` |
| `begin_tool_session` | `tool_session_started` |
| `tool_end` (read-only/мутирующий успешный) | `tool_session_ended` |
| `tool_cancel` | `tool_session_cancelled` |

- **Не эмитится:** `tool_pointer` (высокочастотный поток; меняет `context_seq`), playback/view-операции (`playback_*`, `apply_view_intent`; `context_seq` меняется, facts `editing_context` не содержат playback/view), `repair_contexts` (изменения после commit уже покрыты commit-событием), ошибки/отказы (`PERMISSION_DENIED` и т.п.).
- **Совместимость:** событие аддитивно; неизвестные типы событий существующие подписчики игнорируют (forward-compatible контракт EventBus).

### 2.2. `DocumentLeaseChanged` при renewal

- `renew_transaction` после успешного продления эмитит `DocumentLeaseChanged` с `data: {holder_kind, renewed:true, expires_at}` (документ/ревизия/transaction_id — как в других lease-событиях), не меняя committed-ревизию.

### 2.3. Существующие события (без изменения формата)

`TransactionStarted`, `TransactionStaged`, `TransactionCommitted`, `TransactionRolledBack`, `TransactionLeaseRevoked`, `TransactionExpired`, `DocumentLeaseChanged`, `DocumentSaved`, `DocumentOpened`, `DocumentCreated`, `DocumentClosed`, `DocumentCommitted`, `UndoRedoApplied`, `ArtifactCreated`. `TransactionStaged` остаётся staged-событием и не должен уведомлять committed-ресурсы.

## 3. Матрица матчинга MCP-подписок (`poll_subscriptions`)

| Событие | Summary | Layers/Timeline/Palette/Preview | Metadata/History | Context | Workspace | Artifact | `list_changed` |
|---|---|---|---|---|---|---|---|
| `DocumentCreated` / `DocumentOpened` | ✅ | ✅ | ✅ | ✅ | ✅ | — | ✅ (`list_changed`) |
| `DocumentClosed` | ✅ | ✅ | ✅ | ✅ | ✅ | — | ✅ |
| `DocumentCommitted` / `UndoRedoApplied` / `TransactionCommitted` | ✅ | ✅ | ✅ | ✅ | ✅ | — | — |
| `DocumentSaved` | ✅ | — | ✅ | ✅ | ✅ | — | — |
| `EditingContextChanged` | — | — | — | ✅ | — | — | — |
| `TransactionStarted` / `TransactionRolledBack` / `TransactionLeaseRevoked` / `TransactionExpired` / `DocumentLeaseChanged` | ✅ | — | — | ✅ | ✅ | — | — |
| `ArtifactCreated` | — | — | — | — | ✅ | ✅ (свой id) | ✅ |
| `TransactionStaged` | — | — | — | — | — | — | — |
| `resync_required` (подписка) | все подписанные URI | все | все | все | ✅ (если подписан) | все | ✅ (если запрошен) |

Детали:

- Alias-URI (`pixora://document/current…`) матчится по типу ресурса независимо от `document_id` события (существующее поведение); explicit URI — только если `event.document_id` совпадает с `{document_id}` из URI.
- Query-варианты `context?...` матчятся по `ResourceKind::Context` (классификация через общий `parse_resource_uri`, невалидные/неподдерживаемые URI не матчатся).
- В пределах одного poll уведомления **коалесцируются** в `BTreeSet` URI: несколько событий (например, `TransactionStarted` + `DocumentLeaseChanged`, или 10 изменений FG) дают одно `notifications/resources/updated` на URI.
- Уведомление содержит только `uri` и `_meta.subscriptionId`; никаких payload-полей события/документа.

## 4. Тесты и критерии приёмки

- **App (`p17_context_events`, 2 теста):**
  1. `create_context`/`update_context`/`set_foreground_color`/`set_background_color`/`begin_tool_session`/`tool_end`/`tool_cancel` эмитят `EditingContextChanged` с ожидаемыми `reason` и безопасным payload (нет цветов/`#`/context_id/principal); `tool_pointer` и foreign `update_context` событий не эмитят (при этом `context_seq` растёт); `editing_context.active_tool` отражает сессию.
  2. `begin_transaction` → `TransactionStarted` + `DocumentLeaseChanged(acquired)`; `renew_transaction` → `DocumentLeaseChanged(renewed, expires_at)`; rollback/revoke/expiry → соответствующие события + lease release; `save_document` → `DocumentSaved` с path/saved_revision/bytes.
- **MCP (`p18_context_notifications`, 3 теста):**
  1. Подписка на 8 URI (context alias/explicit/query, summary alias/explicit, layers, history, workspace): FG/BG/create/update контекста уведомляют только 3 context URI (включая коалесцирование 10 изменений FG в один poll); begin/ renew/ rollback/ UI takeover уведомляют summary+context+workspace (6 URI, коалесцирование); staged draw — 0 уведомлений; foreign principal takeover тоже уведомляет.
  2. `save_document`: уведомляются context(2), summary(2), metadata(2), history, но **не** layers/preview/timeline (вторая подписка); `workspace` проверяется в сценарии open.
  3. `open_document` (после save+close): `notifications/resources/list_changed`, alias context/layers и workspace обновлены; explicit URI старого документа не уведомлён.
- **Регрессия:** `p4_resources` (существующие счётчики/уведомления), `p16_context_resources` (commit/undo context-уведомления, staged-тишина), `p17_ai_context_e2e`, `p3_api` events, Desktop tests; `scripts/check.ps1` — All checks passed; archtests 12/12.
- **Контракт:** 68 инструментов, 126 операций, 9 шаблонов, 8 промптов; новых зависимостей/`unsafe` нет.

## 5. Открытые вопросы

Нет. Принятые решения: `EditingContextChanged` — только безопасный `reason`; lease renewal — через `DocumentLeaseChanged(renewed)`; pointer/playback/view не эмитят live-событий (TTL 5s/`context_seq`); матчинг уведомлений адресный по типу ресурса; уведомления не содержат данных и не фильтруются по principal’у (контент ресурса по-прежнему персонализирован).
