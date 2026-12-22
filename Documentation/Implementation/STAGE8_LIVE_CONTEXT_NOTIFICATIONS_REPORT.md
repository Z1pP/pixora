# Stage 8 — Live-уведомления AI Context и lease-события: отчёт о реализации

> **Статус:** реализовано, проверено локально; PR `feature/stage8-context-events`.
> **Спецификация:** [`STAGE8_LIVE_CONTEXT_NOTIFICATIONS_SPEC.md`](STAGE8_LIVE_CONTEXT_NOTIFICATIONS_SPEC.md).

## 1. Итог

- **AppHost:** добавлено аддитивное событие **`EditingContextChanged`** (категория Document) для явных изменений editing context и tool-сессий: `create_context` (`context_created`), `update_context` (`context_updated`), `set_foreground_color`/`set_background_color` (`foreground_changed`/`background_changed`), `begin_tool_session`/`tool_end`/`tool_cancel` (`tool_session_started`/`ended`/`cancelled`). Payload содержит только `reason`; цвета, `context_id`, `session_id`, `tool_id` и principal не попадают в событие. `tool_pointer` и отклонённые foreign-вызовы событий не эмитят (при этом `context_seq` растёт).
- **Lease/save:** существующие события `TransactionStarted`, `TransactionRolledBack`, `TransactionLeaseRevoked`, `TransactionExpired`, `DocumentLeaseChanged`, `DocumentSaved`, `DocumentOpened` теперь используются MCP-подписками; `renew_transaction` дополнительно эмитит `DocumentLeaseChanged` с `data.renewed=true` и `data.expires_at`.
- **MCP `poll_subscriptions`:** адресный матчинг «событие × тип ресурса» через общий `parse_resource_uri`/`ResourceKind`:
  - context (alias/explicit/query) получает `DocumentCommitted`/`UndoRedoApplied`/`TransactionCommitted`/`DocumentSaved`/lease-события/`EditingContextChanged`;
  - summary — commit/undo/redo/tx commit, save, lease-события; metadata/history — commit/save; layers/timeline/palette/preview — только commit/undo/redo/tx commit/жизненный цикл/open/close; workspace — жизненный цикл/save/commit/lease/artifact;
  - `EditingContextChanged` уведомляет только context-URI; `TransactionStaged` не уведомляет никого; `DocumentOpened` теперь даёт `resources/list_changed` и обновляет alias-ресурсы/workspace;
  - уведомления коалесцируются по URI за poll (10 изменений FG → 3 уведомления context-URI, а не 30), payload события/документа в уведомление не попадает.
- **Контракт не расширялся:** 68 инструментов, 126 операций, 9 шаблонов ресурсов, 8 промптов; новых MCP-методов/протокольных полей/зависимостей/`unsafe` нет.

## 2. Файлы

- `crates/pixora-app/src/app.rs`: `PixoraApp::emit_context_changed` (безопасный `EditingContextChanged`).
- `crates/pixora-app/src/ops_document.rs`: события `context_created`/`context_updated`/`foreground_changed`/`background_changed`.
- `crates/pixora-app/src/ops_tools.rs`: события `tool_session_started`/`tool_session_ended`/`tool_session_cancelled` (включая read-only zoom/eyedropper ветки `tool_end`).
- `crates/pixora-app/src/ops_transactions.rs`: `DocumentLeaseChanged(renewed)` в `renew_transaction`.
- `crates/pixora-mcp/src/resources.rs`: `ResourceKind`/`ResourceTarget`/`parse_resource_uri` доступны внутри крейта для классификации подписок.
- `crates/pixora-mcp/src/server.rs`: адресный матчинг `event_changes_resource_list`/`subscription_event_matches` в `poll_subscriptions`.
- `crates/pixora-app/tests/p17_context_events.rs` (новый, 2 теста).
- `crates/pixora-mcp/tests/p18_context_notifications.rs` (новый, 3 теста).
- Документация: `12_APPLICATION_API.md` §7, `13_MCP_ARCHITECTURE.md` §5.6/§17/§19, `15_MCP_RESOURCES_PROMPTS.md` §5, `16_MCP_SECURITY.md` §15–§16, `19_TESTING_ARCHITECTURE.md`, README, P9 guide, Implementation README, спецификация и отчёт Stage 8.

## 3. Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc`).
- `cargo test`: **529 passed, 0 failed, 10 ignored** (82 сьюта; было 524 passed / 10 ignored / 80 сьютов: +5 passed-тестов, +2 сьюта); archtests **12/12**.
- Покрыто: все `EditingContextChanged` источники и безопасность payload; отсутствие событий у `tool_pointer`/foreign-вызовов; lease start/renew/rollback/revoke/expiry + save; адресные и коалесцированные MCP-уведомления; save (metadata/summary/history/context, без layers/preview/timeline); open (`list_changed`, alias/workspace, без explicit старого документа); регрессия существующих ресурсных/подписочных тестов.

## 4. Ограничения

- `tool_pointer`, playback-операции и `apply_view_intent` не эмитят live-событий: они меняют `context_seq`, но не факты `editing_context`/ресурсов (кроме активного tool-сеанса, который покрыт start/end/cancel); клиенты по-прежнему обновляются по TTL 5s или явному перечитыванию.
- Уведомления — ресурсного уровня (по документу/URI), не персональные: изменение editing context любым principal’ом уведомляет подписчиков context-URI этого документа; payload уведомления содержит только URI, а содержимое `context` остаётся персонализированным и редактированным. Это осознанный компромисс ради простоты и отсутствия утечки данных.
- `DocumentLeaseChanged` при renewal получил дополнительные поля `renewed`/`expires_at`; подписчики, ожидающие старую форму, должны игнорировать неизвестные поля (forward-compatible контракт).
- Коалесцирование — в пределах одного poll (без таймера/окна): несколько событий между двумя запросами клиента дают одно уведомление на URI.
