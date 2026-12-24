# Реализация Pixora: индекс документов

В этой директории ведутся документы этапа реализации: отчёты о завершённых этапах, инженерные ADR (IADR), планы следующих этапов и отклонения от архитектурной документации.

Архитектурная документация остаётся в [`../Architecture/`](../Architecture/README.md) и не переписывается задним числом; если реализация требует отступить от архитектуры, это фиксируется отдельным IADR или разделом «Отклонения» в отчёте этапа.

---

## Статус этапов

| Этап | Название | Статус | Документы |
|---|---|---|---|
| P0 | Project Foundation | **Завершён** | [P0_FOUNDATION_REPORT.md](P0_FOUNDATION_REPORT.md), [IADR-0001](adr/IADR-0001-rust-workspace-and-toolchain.md) |
| P1 | Core Data Model · Pixel Engine · Color | **Завершён** | [P1_CORE_REPORT.md](P1_CORE_REPORT.md), [P1_PLAN.md](P1_PLAN.md), [IADR-0002](adr/IADR-0002-p1-core-model-decisions.md) |
| P2 | History/Transactions · Rendering core | **Завершён** | [P2_CORE_REPORT.md](P2_CORE_REPORT.md), [P2_PLAN.md](P2_PLAN.md), [IADR-0003](adr/IADR-0003-p2-history-and-render-decisions.md) |
| P3 | Application API · headless tools | **Завершён** | [P3_CORE_REPORT.md](P3_CORE_REPORT.md), [P3_PLAN.md](P3_PLAN.md), [IADR-0004](adr/IADR-0004-p3-application-api-decisions.md) |
| P4 | MCP Vertical Slice 0 | **Завершён** | [P4_CORE_REPORT.md](P4_CORE_REPORT.md), [P4_PLAN.md](P4_PLAN.md), [IADR-0005](adr/IADR-0005-p4-mcp-vertical-slice-decisions.md) |
| P5 | Full Tool Engine · Animation · Rendering cache | **Завершён** | [P5_CORE_REPORT.md](P5_CORE_REPORT.md), [P5_PLAN.md](P5_PLAN.md), [IADR-0006](adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md) |
| P6 | File Format Engine | **Завершён** | [P6_CORE_REPORT.md](P6_CORE_REPORT.md), [P6_PLAN.md](P6_PLAN.md), [IADR-0007](adr/IADR-0007-p6-file-format-engine-decisions.md) |
| P7 | Full MCP | **Завершён** | [P7_CORE_REPORT.md](P7_CORE_REPORT.md), [P7_PLAN.md](P7_PLAN.md), [IADR-0008](adr/IADR-0008-p7-full-mcp-decisions.md) |
| P8 | Desktop UI | **Завершён** | [P8_CORE_REPORT.md](P8_CORE_REPORT.md), [P8_PLAN.md](P8_PLAN.md), [P8_USER_GUIDE.md](P8_USER_GUIDE.md), [IADR-0009](adr/IADR-0009-p8-desktop-ui-decisions.md) |
| P9 | Integration · Hardening · Release | **Завершён** | [P9_CORE_REPORT.md](P9_CORE_REPORT.md), [P9_PLAN.md](P9_PLAN.md), [P9_ACCEPTANCE_MATRIX.md](P9_ACCEPTANCE_MATRIX.md), [P9_RELEASE_GUIDE.md](P9_RELEASE_GUIDE.md), [IADR-0010](adr/IADR-0010-p9-integration-hardening-release.md) |
| P10 | Desktop App Window (post-1.0) | **Завершён** (P10-01 app-mode окно `--app-window`; P10-02 нативное окно `pixora-desktop-native`; P10-03 проверки и поставка) | [P10_PLAN.md](P10_PLAN.md), [IADR-0011](adr/IADR-0011-p10-desktop-app-window.md), [IADR-0012](adr/IADR-0012-p10-native-window-adapter.md) |
| MCP Hardening Stage 1 | Attached RPC Security (post-1.0) | **Завершён** | [MCP_SECURITY_STAGE1_REPORT.md](MCP_SECURITY_STAGE1_REPORT.md) |
| MCP Hardening Stage 2 | Unified Permission Registry & Audit (post-1.0) | **Завершён** | [MCP_SECURITY_STAGE2_REPORT.md](MCP_SECURITY_STAGE2_REPORT.md) |
| MCP Hardening Stage 3 | Attached RPC Concurrency & Reliability (post-1.0) | **Завершён** | [MCP_SECURITY_STAGE3_REPORT.md](MCP_SECURITY_STAGE3_REPORT.md) |
| MCP Hardening Stage 4 | AI Context API (facts/delta/visual context, revision ledger/epoch, two-phase) | **Завершён** | [AI_CONTEXT_API_STAGE4_REPORT.md](AI_CONTEXT_API_STAGE4_REPORT.md), [STAGE4_AI_CONTEXT_API_SPEC.md](STAGE4_AI_CONTEXT_API_SPEC.md) |
| MCP Hardening Stage 5 | Operation Plan / commit planner (dry-run, impact/preview, guarded apply) | **Завершён** | [STAGE5_OPERATION_PLAN_REPORT.md](STAGE5_OPERATION_PLAN_REPORT.md), [STAGE5_OPERATION_PLAN_SPEC.md](STAGE5_OPERATION_PLAN_SPEC.md) |
| MCP Hardening Stage 6 | MCP resources/prompts для AI Context (context resource, query, 8 промптов) | **Завершён** | [STAGE6_MCP_CONTEXT_RESOURCES_REPORT.md](STAGE6_MCP_CONTEXT_RESOURCES_REPORT.md), [STAGE6_MCP_CONTEXT_RESOURCES_SPEC.md](STAGE6_MCP_CONTEXT_RESOURCES_SPEC.md) |
| MCP Hardening Stage 7 | AI Context E2E hardening & acceptance (MCP/stdio/HTTP, attached, fault matrix, two-phase concurrency, manual benchmarks) | **Завершён** | [STAGE7_AI_CONTEXT_HARDENING_REPORT.md](STAGE7_AI_CONTEXT_HARDENING_REPORT.md), [STAGE7_AI_CONTEXT_HARDENING_SPEC.md](STAGE7_AI_CONTEXT_HARDENING_SPEC.md), [STAGE7_AI_CONTEXT_ACCEPTANCE_MATRIX.md](STAGE7_AI_CONTEXT_ACCEPTANCE_MATRIX.md) |
| MCP Hardening Stage 8 | Live-уведомления AI Context и lease-события (`EditingContextChanged`, адресные MCP-подписки) | **Завершён** | [STAGE8_LIVE_CONTEXT_NOTIFICATIONS_REPORT.md](STAGE8_LIVE_CONTEXT_NOTIFICATIONS_REPORT.md), [STAGE8_LIVE_CONTEXT_NOTIFICATIONS_SPEC.md](STAGE8_LIVE_CONTEXT_NOTIFICATIONS_SPEC.md) |
| Stage 9 | Реальный DEFLATE-энкодер (LZ77 + fixed/dynamic Huffman для `.pixora`/PNG/ASE/preview) | **Завершён** | [STAGE9_DEFLATE_ENCODER_REPORT.md](STAGE9_DEFLATE_ENCODER_REPORT.md), [STAGE9_DEFLATE_ENCODER_SPEC.md](STAGE9_DEFLATE_ENCODER_SPEC.md) |
| Stage 10 | Desktop UI preview через two-phase Phase B (фоновый рендер preview без `Mutex<DesktopApp>`, latest-wins/stale guard) | **Завершён** | [STAGE10_UI_PHASE_B_PREVIEW_REPORT.md](STAGE10_UI_PHASE_B_PREVIEW_REPORT.md), [STAGE10_UI_PHASE_B_PREVIEW_SPEC.md](STAGE10_UI_PHASE_B_PREVIEW_SPEC.md) |
| Stage 11 | Desktop Canvas View Phase B (`canvas_raw`/`canvas` вне `Mutex<DesktopApp>` на время композиции/PNG, latest-wins) | **Завершён** | [STAGE11_CANVAS_PHASE_B_REPORT.md](STAGE11_CANVAS_PHASE_B_REPORT.md), [STAGE11_CANVAS_PHASE_B_SPEC.md](STAGE11_CANVAS_PHASE_B_SPEC.md) |
| Stage 12 | Release readiness polish: single-instance native окно, упаковка и оценка готовности продукта | **Завершён** | [STAGE12_RELEASE_READINESS_REPORT.md](STAGE12_RELEASE_READINESS_REPORT.md), [STAGE12_RELEASE_READINESS_SPEC.md](STAGE12_RELEASE_READINESS_SPEC.md), [PRODUCT_READINESS_ASSESSMENT.md](PRODUCT_READINESS_ASSESSMENT.md) |
| Stage 13 | Форматы: PNG 16-bit/Adam7 reader, GIF dither (`floyd_steinberg`/`bayer`) и diff-кадры (`optimize_frames`) | **Завершён** | [STAGE13_FORMATS_REPORT.md](STAGE13_FORMATS_REPORT.md), [STAGE13_FORMATS_SPEC.md](STAGE13_FORMATS_SPEC.md) |
| Stage 14 | Release readiness: версия 1.0.0, автоматизированный browser smoke E2E (CDP), пересборка и верификация бандла | **Завершён** | [STAGE14_RELEASE_E2E_REPORT.md](STAGE14_RELEASE_E2E_REPORT.md), [STAGE14_RELEASE_E2E_SPEC.md](STAGE14_RELEASE_E2E_SPEC.md) |
| Stage 15 | Release pipeline: CI-упаковка (release workflow), архивы zip/tar.gz, native window `--smoke` в CI (Windows/Linux/macOS) | **Завершён** | [STAGE15_RELEASE_PIPELINE_REPORT.md](STAGE15_RELEASE_PIPELINE_REPORT.md), [STAGE15_RELEASE_PIPELINE_SPEC.md](STAGE15_RELEASE_PIPELINE_SPEC.md) |
| UI Redesign | Pixora Creative Studio: дизайн-система, Application Shell, Tools/Layers/Palette, Canvas & Inspector, Timeline, AI Activity, Command Palette, Welcome Screen, Workspace Presets, визуальная приёмка | **Завершён** | [UI_REDESIGN_AUDIT.md](UI_REDESIGN_AUDIT.md), [UI_REDESIGN_REPORT.md](UI_REDESIGN_REPORT.md), [ui-redesign/](ui-redesign/) |
| UX Polish & Product Validation | Повторная визуальная приёмка, сценарий create→draw→layers→animation→export, эргономика, сложные состояния (31 слой / 24 кадра / 13 вкладок / 1024×720), финальная UX-полировка | **Завершён** | [UX_POLISH_VALIDATION_REPORT.md](UX_POLISH_VALIDATION_REPORT.md), [ux-validation/](ux-validation/) |
| Release 1.1.0 | Creative Studio UI, UX Polish, версия 1.1.0, README с реальными скриншотами, обновлённая упаковка бандла | **Опубликован** (GitHub Release `v1.1.0`, Windows-архив) | [RELEASE_NOTES_v1.1.0.md](RELEASE_NOTES_v1.1.0.md), [screenshots/](screenshots/) |
| Post-1.1.0 readiness | Accessibility-режим, разделение SPA на ассеты, интерактивный native E2E, пороги производительности в CI, publish-job в release workflow | **Завершён** (внешние блокеры: подпись/автообновление, ротация токена/email) | [POST_1_1_0_READINESS_REPORT.md](POST_1_1_0_READINESS_REPORT.md) |
| Readiness Round 2 | CSP/security headers, общий rate limit attached RPC, recovery history (5 ревизий) + autosave, импорт GIF, WCAG AA контраст по умолчанию, 8 SPA-модулей + JS-линтер, release-пороги B10/B12 | **Завершён** (внешние блокеры: подпись/нотаризация, silent auto-update, токен/email) | [READINESS_ROUND_2_REPORT.md](READINESS_ROUND_2_REPORT.md) |
| Release 1.1.1 | Исправление консольных окон при запуске (`CREATE_NO_WINDOW` для helper-процессов `pixora-platform`) + Readiness Round 2, установщики и checksums | **Опубликован** (GitHub Release `v1.1.1`, unsigned) | [RELEASE_NOTES_v1.1.1.md](RELEASE_NOTES_v1.1.1.md) |

---

## Инженерные ADR (IADR)

| ID | Название | Статус |
|---|---|---|
| [IADR-0001](adr/IADR-0001-rust-workspace-and-toolchain.md) | Rust workspace, нулевые зависимости P0, golden/benchmark-инфраструктура | Accepted (19.12.2026) |
| [IADR-0002](adr/IADR-0002-p1-core-model-decisions.md) | Решения P1: модель, Pixel Engine, цвет и `ModelIr` | Accepted (19.12.2026) |
| [IADR-0003](adr/IADR-0003-p2-history-and-render-decisions.md) | Решения P2: история/транзакции, CPU-рендер, onion skin и кэш тайлов | Accepted (19.12.2026) |
| [IADR-0004](adr/IADR-0004-p3-application-api-decisions.md) | Решения P3: Application API (`pixora-app`), lease/TTL/idempotency, preview PNG, headless tools и транзакционная семантика | Accepted (19.12.2026) |
| [IADR-0005](adr/IADR-0005-p4-mcp-vertical-slice-decisions.md) | Решения P4: `pixora-mcp` — тонкий адаптер, протокол `2026-07-28`, MRTR/`requestState`, Tasks, resources/subscriptions/prompts, parity и границы среза | Accepted (19.12.2026) |
| [IADR-0006](adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md) | Решения P5: `ToolSession`→примитивы, `erase_stroke`, `PlaybackPlanner`/`PlaybackSession`, playback API/ViewIntent, `PreviewTileCache`/токены, linked cels и ограничения | Accepted (19.12.2026) |
| [IADR-0007](adr/IADR-0007-p6-file-format-engine-decisions.md) | Решения P6: dependency-free compression/PNG/GIF/ASE/palette codecs, `.pixora` (`ModelIr`-DOCM + PLTE + EXTN, recovery, миграции), FileService/root-jail/атомарность, экспорт и ограничения | Accepted (19.12.2026) |
| [IADR-0008](adr/IADR-0008-p7-full-mcp-decisions.md) | Решения P7: полный каталог 59 инструментов/docs-as-code, условные подтверждения, rate limit, loopback Streamable HTTP/SSE, CLI/workspace root, archtest-исключение `http.rs` и ограничения (attached/legacy/file-tasks) | Accepted (19.12.2026) |
| [IADR-0009](adr/IADR-0009-p8-desktop-ui-decisions.md) | Решения P8: `pixora-desktop` (границы зависимостей), in-process `DesktopApp` + loopback web-shell, CPU Canvas View с клиентским LRU/оверлеями, инкрементальный reducer, AI Activity/lease/takeover/staged preview (`include_staged` для UI principal), golden и ограничения (нативный GPU-окно, встроенный MCP endpoint, recovery) | Accepted (19.12.2026) |
| [IADR-0010](adr/IADR-0010-p9-integration-hardening-release.md) | Решения P9: attached AppHost RPC (loopback TCP JSON-lines + discovery-файл с per-run токеном), `pixora-mcp --attach`, crash-recovery journal (`mark_unsaved`, один снимок на документ), B10/B16, приёмка S01–S28, переносимый unsigned-бандл и остаточные ограничения (stored DEFLATE, один снимок recovery, без инсталлятора/браузерного E2E) | Accepted (20.12.2026) |
| [IADR-0011](adr/IADR-0011-p10-desktop-app-window.md) | Решения P10-01: app-mode окно Desktop (`--app-window`, Chromium `--app` с выделенным профилем, `PIXORA_DESKTOP_BROWSER`/`PIXORA_DESKTOP_APP_PROFILE_DIR`, archtest-исключение только для `app_window.rs`) и оценка вариантов нативного окна (WebView2/`wry` рекомендуется при пересмотре ограничений) | Accepted (20.12.2026) |
| [IADR-0012](adr/IADR-0012-p10-native-window-adapter.md) | Решения P10-02: нативное окно `pixora-desktop-native` — отдельный адаптерный крейт `pixora-adapter-native` (`wry` + `tao`, WebView2/WKWebView/WebKitGTK) поверх `pixora-desktop`; внешние зависимости изолированы, archtest и `#![forbid(unsafe_code)]` сохранены, пересматривает §2.2 IADR-0011 | Accepted (20.12.2026) |

> IADR нумеруются отдельно от архитектурных ADR (`../Architecture/adr/ADR-0001…0016`), чтобы не смешивать решения уровня архитектуры и решения уровня реализации/стека.

---

## Правила ведения

- Отчёт этапа фиксирует: что сделано, какие WP закрыты, результаты проверок (fmt/clippy/tests), отклонения от плана/архитектуры, открытые вопросы и следующий шаг.
- Изменение уже принятого инженерного решения оформляется новым IADR со ссылкой `Supersedes`.
- Все команды и переменные окружения из отчётов должны быть воспроизводимы из корня репозитория.
