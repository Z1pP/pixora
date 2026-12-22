# Stage 7 — AI Context E2E hardening & acceptance: отчёт о реализации

> **Статус:** реализовано, проверено локально; PR `feature/stage7-ai-context-hardening`.
> **Спецификация:** [`STAGE7_AI_CONTEXT_HARDENING_SPEC.md`](STAGE7_AI_CONTEXT_HARDENING_SPEC.md). **Матрица:** [`STAGE7_AI_CONTEXT_ACCEPTANCE_MATRIX.md`](STAGE7_AI_CONTEXT_ACCEPTANCE_MATRIX.md).

## 1. Итог

Stage 7 добавил сквозные acceptance/hardening-тесты для контура Stages 4–6 и **не потребовал изменений production-кода**: контракт AI Context API, планировщика, guard-коммита, MCP resources/prompts и attached RPC подтверждён под сбоями и конкурентной нагрузкой.

- **Приложение:** 3 новых теста (`p16_ai_context_acceptance`):
  - 48-кейсовая детерминированная матрица `detail × token_budget × sections` с проверкой оценки токенов, границ бюджета, канонического порядка секций, `truncated`/`omitted`/`reductions`, redaction и побайтовой повторяемости JSON;
  - matrix malformed-планов (включая все 7 запрещённых вложенных ключей, 65 операций при лимите 64, unknown/read-only ops), malformed guards, guard-конфликты в atomic/partial/background без побочных эффектов, точные undo/redo state hash, истёкшие транзакции;
  - двухфазная изоляция: 5 `PreparedOperation` (context/delta/plan/inspect/diff) готовятся до мутации, `run()` в отдельных потоках, результаты соответствуют Phase A, Phase C создаёт артефакты без загрязнения кэшей и без отката живого документа.
- **MCP:** 3 новых теста (`p17_ai_context_e2e`) + 1 stdio-тест в `p4_stdio`:
  - полный workflow `prompts/get → context resource → delta → plan_operations(preview) → guard-apply → image_diff/inspect_region → undo/redo`;
  - fault injection: 9 malformed query context-ресурса, schema/domain ошибки, UI lease (`WRITE_LEASE_HELD`/`TRANSACTION_NOT_OWNER`/read-only planner/takeover), отсутствие изменений при ошибках;
  - loopback HTTP (`handle_http_request`) и реальный stdio-бинарь `pixora-mcp` с чтением context resource и guard-коммитом.
- **Attached Desktop:** 2 новых теста (`p15_attached_ai_workflow`):
  - полный workflow через shared `DesktopApp` + два параллельных reader-клиента во время plan/apply, audit `mcp_editor`;
  - admin/editor lease-конфликт, чужой `transaction_id`, guard-конфликты (guard проверяется раньше lease), UI takeover и успешный коммит редактором с исходными guards; старый admin tx больше не авторизует операции.
- **Ручные бенчмарки:** `p16_ai_context_benchmarks` (ignored) на 128×128 (4 слоя, 4 кадра, тег) — 8 сценариев, без CI-порогов.

## 2. Файлы

- `crates/pixora-app/tests/p16_ai_context_acceptance.rs` (новый, 3 теста).
- `crates/pixora-app/tests/p16_ai_context_benchmarks.rs` (новый, 1 ignored manual benchmark).
- `crates/pixora-mcp/tests/p17_ai_context_e2e.rs` (новый, 3 теста).
- `crates/pixora-mcp/tests/p4_stdio.rs`: +1 тест (`stdio_ai_context_plan_apply_verify_and_undo_roundtrip`).
- `crates/pixora-desktop/tests/p15_attached_ai_workflow.rs` (новый, 2 теста).
- Документация: `STAGE7_AI_CONTEXT_HARDENING_SPEC.md`, `STAGE7_AI_CONTEXT_HARDENING_REPORT.md`, `STAGE7_AI_CONTEXT_ACCEPTANCE_MATRIX.md`, `13_MCP_ARCHITECTURE.md` §18, `19_TESTING_ARCHITECTURE.md`, `15_MCP_RESOURCES_PROMPTS.md` (уточнение канонического порядка `sections`), README, P9 guide, Implementation README.

## 3. Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc`).
- `cargo test`: **524 passed, 0 failed, 10 ignored** (80 сьютов; было 515 passed / 9 ignored / 76 сьютов: +9 passed-тестов, +1 ignored benchmark, +4 сьюта); archtests **12/12**.
- Каталог/контракт не менялись: 68 инструментов, 126 операций, 9 шаблонов ресурсов, 8 промптов; новых зависимостей/`unsafe` нет.

### 3.1. Ручной smoke-бенчмарк (debug-профиль, 128×128, 4 слоя/4 кадра)

Запуск: `cargo test -p pixora-app --test p16_ai_context_benchmarks -- --ignored --nocapture`.

| Сценарий | Итерации | Median (debug) |
|---|---:|---:|
| `get_document_context` standard | 15 | ~0.89 ms |
| `get_document_context` full (`token_budget=4000`) | 10 | ~0.74 ms |
| `get_document_changes` no-change | 30 | ~0.13 ms |
| `plan_operations` 2 ops, без preview | 15 | ~0.37 ms |
| `plan_operations` 2 ops, с preview | 5 | ~8.9 ms |
| `inspect_region` 64×64 (без PNG) | 10 | ~1.3 ms |
| `get_image_diff` historical → current | 10 | ~7.0 ms |

Числа ориентировочные (debug-сборка, конкретная машина) и не являются CI-порогами; HTML/PNG-кодирование preview и рендер historical diff ожидаемо доминируют.

## 4. Находки и ограничения

- **Найденных дефектов production-кода нет.** Подтверждены инварианты: guard-поля проверяются до мутации и до создания background-задачи во всех режимах apply; guard-проверка выполняется раньше проверки lease; `PreparedOperation` `Send` и изолирует Phase B от последующих мутаций; конкурентные attached-читатели видят только согласованные revision; takeover корректно инвалидирует чужой `transaction_id`.
- **Уточнение документации:** `budget.sections_requested` и секции контекста возвращаются в каноническом порядке `ContextSection` (`document → animation → layers → frames → tags → palette → selection → history → lease → editing_context → cels → analysis`), а не в алфавитном; уточнено в `15_MCP_RESOURCES_PROMPTS.md` §3.10.
- **Ограничения:** бенчмарки ручные и только debug-профиль; live-уведомления `context_seq` без commit, фоновый UI-preview (Stage 4 §10.3) и post-1.0 кодеки остаются вне Stage 7; сквозной GUI-процесс Desktop+браузер не автоматизирован (покрыты MCP stdio-бинарь, HTTP handler, attached RPC host, app two-phase; GUI E2E остаётся ручным из P9).
- Тесты используют `Policy::for_tests()` (уменьшенные лимиты/бюджеты); production-значения проверяются существующими unit/policy-тестами и ручным бенчмарком.
