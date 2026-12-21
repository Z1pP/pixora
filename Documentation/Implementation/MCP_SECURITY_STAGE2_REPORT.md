# Pixora MCP Hardening — Stage 2 (Unified Permission Registry & Audit)

**Дата:** 22.12.2026  
**База:** Stage 1 (`dc3fd21`, ветка `feature/p0-attached-rpc-security`)  
**Область:** Stage 2 нового ТЗ — единый реестр разрешений инструментов/операций и расширенный аудит безопасности.

---

## 1. Цели этапа и критерии приёмки

| # | Критерий приёмки | Реализация | Проверка |
|---|---|---|---|
| 1 | Один источник истины для разрешений и свойств всех операций Application API | Новый модуль `pixora-app/src/operations.rs`: 121 операция с `name`, `required_scopes`, `read_only`, `destructive`, `confirmation` (`None`/`Static`/`Conditional`). `PixoraApp::execute_inner` выполняет fail-closed проверку всех required scopes из реестра до dispatch; неизвестная операция → `UNSUPPORTED_OPERATION`. `get_capabilities.operations` и `scopes` строятся из реестра/`scope::ALL` (исправлена устаревшая капсула без post-1.0 операций вроде `draw_pixels`/`transform_region`) | `pixora-app` unit `operations::tests` (полнота, уникальность, допустимые scopes, классификация подтверждений); `p12_permissions_audit::registry_gate_and_audit_access_are_fail_closed` |
| 2 | MCP-каталог не дублирует разрешения и не расходится с API | `ToolDef` больше не хранит собственный `required_scope`: `required_scopes()`/`allowed_for()` берутся из `pixora_app::operation_spec` (fail-closed при отсутствии в реестре). `tools/list` и `tools/call` используют реестр; parity-тест проверяет все 63 инструмента (scopes/read_only/destructive) и сохранение профильных срезов: viewer 14, editor 63, exporter 19, admin 63, read-only 14 | `pixora-mcp` unit `catalog::tests`; `p12_permissions_audit::catalog_permission_metadata_comes_from_registry`; существующие `p4_protocol`/`p7_catalog` |
| 3 | Единая классификация подтверждений | `requires_confirmation(operation, args)` и `is_statically_destructive(operation)` в `operations.rs`; MCP-адаптер больше не содержит дублирующих списков destructive-инструментов и условных подтверждений, поведение legacy/modern MRTR сохранено | `operations::tests::confirmation_classification_is_shared`; `p4_security`/`p7_security`/`p12_permissions_audit` |
| 4 | Аудит содержит достаточные поля безопасности и не хранит сырые аргументы/секреты | `AuditRecord` расширен: `category` (`api_call`/`authorization`/`confirmation`/`policy`), `principal_kind`, `principal_display_name`, `origin` (`agent`/`correlation_id`/`task_id`), `args_digest` (SHA-256 канонического JSON), `outcome`, `error_code`, `decision`, `duration_ms`, `document_id`/`transaction_id`/`task_id`, `revision`, `warnings_count`. `args_digest` вычисляется dependency-free SHA-256 (`support.rs`, проверен на NIST-векторах); сырые параметры в аудит не пишутся. Ёмкость журнала ограничена `AUDIT_LOG_CAPACITY = 10_000`, старейшие записи вытесняются | `pixora-app` unit `sha256_matches_known_vectors`; `p12_permissions_audit::api_audit_records_digest_origin_revision_and_do_not_leak_args`, `adapter_audit_events_are_recorded_and_capacity_is_bounded` |
| 5 | Журнал аудита недоступен MCP-агентам | Добавлен scope `audit:read` (входит в `all_scopes`, но не в `Principal::mcp`/`read_only_mcp` и не в capability-профили attached RPC). `get_audit_log` требует `audit:read`; попытки read-only/MCP/editor/exporter/admin через API или attached RPC → `PERMISSION_DENIED`, причём сама попытка фиксируется в аудите | `p12_permissions_audit::registry_gate_and_audit_access_are_fail_closed`; `pixora-desktop` `p9_attached_rpc::attached_audit_action_is_validated_and_capabilities_cannot_read_audit` |
| 6 | События безопасности адаптера попадают в аудит AppHost | Адаптер фиксирует: отказ по scope/неизвестный инструмент/невалидные аргументы/лишнее подтверждение, решения подтверждений (`needs_confirmation`, `accept`, `decline`, `cancel`, `replayed_state`, `invalid_state`, `expired`, policy/rate limit), rate limit. Локально — через `PixoraApp::record_audit_event`; attached — через новый RPC `action:"audit"` с белым списком полей, проверкой типов/длин/hex-digest и principal, выводимым сервером из capability-токена (клиент не может подменить principal) | `pixora-mcp` `p12_permissions_audit::adapter_audit_records_scope_denial_confirmation_and_rate_limit`; `p9_attached` (audit-запрос вместо dispatch запрещённой операции); `pixora-desktop` `p9_attached_rpc::attached_audit_action_is_validated_and_capabilities_cannot_read_audit` |
| 7 | Архитектурные ограничения сохранены | `pixora-app` по-прежнему зависит только от `pixora-core`, без внешних зависимостей и `unsafe`; MCP-адаптер остаётся без `std::fs` вне `attached.rs`; Desktop не использует `pixora-core`/`pixora-mcp`; новых зависимостей нет | `pixora-archtests` 12/12; `scripts/check.ps1` |

---

## 2. Изменения по файлам

- `crates/pixora-app/src/operations.rs` (новый): `OperationSpec`, `ConfirmationKind`, `OPERATIONS` (121 операция в детерминированном порядке), `all_operations`, `operation_spec`, `is_statically_destructive`, `requires_confirmation`, unit-тесты.
- `crates/pixora-app/src/types.rs`: `scope::AUDIT_READ`, `scope::ALL`, расширенный `AuditRecord`/`to_json`, новый `AuditEvent` для adapter-событий.
- `crates/pixora-app/src/support.rs`: dependency-free `sha256_hex` + NIST-векторы.
- `crates/pixora-app/src/app.rs`: fail-closed gate в `execute_inner`; `execute` пишет SHA-256 digest/длительность/origin/revision/warnings; `push_audit_record` с ограничением `AUDIT_LOG_CAPACITY`; публичный `record_audit_event(principal, &AuditEvent)` с нормализацией/ограничением строк.
- `crates/pixora-app/src/ops_document.rs`: `get_capabilities` берёт операции/scopes из реестра; `get_audit_log` требует `audit:read`; удалён устаревший локальный список `OPERATIONS`.
- `crates/pixora-mcp/src/catalog.rs`: `ToolDef` без собственного `required_scope`; `required_scopes()`/`allowed_for()` из реестра; parity-тест.
- `crates/pixora-mcp/src/server.rs`: `tools/list`/`tools/call` через реестр; `prepare_api_args`/подтверждения через `is_statically_destructive`/`requires_confirmation`; `record_adapter_audit` для локального/attached backend; события scope denial, unknown/unregistered tool, invalid args, confirmation decisions, rate limit.
- `crates/pixora-mcp/src/attached.rs`: `Connection::send_request`/`request_audit`, `AttachedClient::record_audit_event` (best-effort, без разрыва вызова при недоступном аудите).
- `crates/pixora-desktop/src/attached_rpc.rs`: RPC `action:"audit"`, строгий `decode_audit_event`, `capability_principal`, запись события в `PixoraApp` Desktop.
- `crates/pixora-platform/src/lib.rs`: исправлен разбор `icacls /save` dump — строка пути/имени файла на диске `D:` (`D:\...`) больше не принимается за SDDL DACL; добавлен regression-тест. Проверка владельца Windows теперь принимает owner-аккаунт без domain-префикса и (для elevated-процессов вроде CI runner, создающих объекты с владельцем `BUILTIN\Administrators`) подтверждает owner SID через PowerShell/.NET fallback: допускаются только SID текущего пользователя или `S-1-5-32-544`; DACL остаётся защищённым (protected) и выдаёт FullControl только SID пользователя и стандартным системным ACE Windows (`SYSTEM`/`BUILTIN\Administrators`), если ОС добавляет их при создании объекта, а любые другие принципалы и inherited ACE отклоняются.
- `crates/pixora-desktop/tests/p8_dialogs_web.rs`: CLI smoke теперь захватывает stderr и показывает его в panic при отсутствии URL (диагностика сбоев запуска).
- Тесты: `crates/pixora-app/tests/p12_permissions_audit.rs` (3), `crates/pixora-mcp/tests/p12_permissions_audit.rs` (2), `crates/pixora-desktop/tests/p9_attached_rpc.rs` (+1), `crates/pixora-mcp/tests/p9_attached.rs` (расширен проверкой audit-запроса), обновлён `crates/pixora-app/tests/p3_api.rs` (audit:read).
- Документация: `README.md`, `Documentation/Architecture/16_MCP_SECURITY.md`, `Documentation/Implementation/P9_RELEASE_GUIDE.md`, `Documentation/Implementation/README.md`, этот отчёт.

---

## 3. Проверки

```powershell
cargo test --workspace --all-targets --offline
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\check.ps1
```

Результат:

- `scripts/check.ps1` — **All checks passed** (`fmt`, `clippy -D warnings`, все тесты, `cargo doc`);
- `cargo test --workspace --all-targets --offline` — **480 passed, 0 failed, 9 ignored**;
- новые проверки: `pixora-app` `p12_permissions_audit` — 3, `pixora-mcp` `p12_permissions_audit` — 2, `pixora-desktop` `p9_attached_rpc` — 3;
- `pixora-platform` unit — 6 (regression-тесты парсера `icacls /save` dump для путей на диске `D:` и сравнения owner-аккаунта без domain-префикса);
- `pixora-archtests` — 12/12.

---

## 4. Совместимость и миграция

- Профильные срезы MCP сохранены: `viewer`/`--read-only` — 14 инструментов, `editor`/`artist`/`admin` — 63, `exporter` — 19.
- `get_audit_log` теперь требует `audit:read`; UI/Deskop (`Principal::ui`) и system имеют scope, MCP-профили и attached capability-токены — нет. Внутренние вызовы Desktop UI продолжили работать без изменений.
- Формат `AuditRecord::to_json` расширен обратно совместимыми полями (`seq`, `timestamp_ms`, `principal_id`, `operation`, `request_id`, `outcome`, `document_id`, `transaction_id`, `task_id`, `error_code` сохранены); добавлены `principal_kind`, `category`, `origin`, `args_digest`, `duration_ms`, `decision`, `principal_display_name`, `revision`, `warnings_count`.
- Attached RPC протокол `pixora-attach/1` расширен действием `audit`; старые клиенты его не используют. При подключении к Desktop без поддержки `audit` адаптер не ломает вызов инструмента (ошибка аудита только логируется `audit_forward_failed`).
- `get_capabilities.operations` теперь включает все 121 операцию (включая post-1.0 `draw_pixels`, `import_image`, `outline_region`, `transform_region`, `flip_*`, `rotate_*`, `replace_color`, `copy_region`, `duplicate_layer`).

---

## 5. Остаточные ограничения Stage 2

- Набор scopes остаётся компактным (`documents:read/create/write`, `export`, `lease:revoke`, `audit:read`); детализация из архитектурной таблицы (`documents:close`, `files:read/write`, `artifacts:read`, `tasks:read/cancel`, `workspace:read`) пока не введена. Реестр `OperationSpec::required_scopes` уже поддерживает несколько scopes на операцию и готов к такому расширению.
- Аудит хранится in-memory (Vec, лимит 10 000 записей); append-only файл/JSONL/ротация на диск и криптографическая цепочка записей не реализованы.
- Attached-аудит — best-effort: если Desktop недоступен/соединение ещё не установлено, событие адаптера не попадёт в журнал Desktop (локальные события работают всегда).
- `admin` capability-профиль в attached RPC пока не получает `audit:read` (по принципу «MCP-агентам audit не выдаётся»).
- В `record_audit_event` строки ограничиваются/очищаются от control-символов; валидация event на RPC выполняется белым списком, но журнал не подписывается.

---

## 6. Следующие этапы (вне этого отчёта)

- Stage 3: конкурентность и надёжность attached RPC (параллельные запросы, таймауты/отмена, лимиты соединений/очередей, backpressure, стресс/fault-injection тесты).
- Stage 4+: AI Context API.
