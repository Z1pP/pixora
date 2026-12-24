# Pixora

**Pixora — Pixel Art & Animation Studio** с изолированным headless-ядром, единым Application API и MCP-адаптером для AI-агентов.

> Текущий статус: **Pixora 1.1.1 — Creative Studio** (24.12.2026; исправлено мигание консольных окон при запуске + Readiness Round 2, см. [release notes v1.1.1](Documentation/Implementation/RELEASE_NOTES_v1.1.1.md)). Завершены этапы P0–P10, Stage 1–15, редизайн Desktop UI в концепции Creative Studio и этап UX Polish & Product Validation. Ядро, Application API, MCP-адаптер, форматы, attached RPC и recovery journal функционально стабильны и не менялись в 1.1.0; Desktop UI переработан в единую тёмную творческую среду: Application Bar с меню, вкладки документов, Tools / Properties / Layers / Palette, Canvas Workspace, Inspector, отдельная AI Activity, Timeline с миниатюрами, Workspace Presets (Drawing / Animation / AI Studio), Command Palette (`Ctrl+K`), Welcome Screen и обновлённые диалоги. Подробности — в [release notes v1.1.0](Documentation/Implementation/RELEASE_NOTES_v1.1.0.md), [UI_REDESIGN_REPORT.md](Documentation/Implementation/UI_REDESIGN_REPORT.md) и [UX_POLISH_VALIDATION_REPORT.md](Documentation/Implementation/UX_POLISH_VALIDATION_REPORT.md). GitHub Release [`v1.1.0`](https://github.com/Z1pP/pixora/releases/tag/v1.1.0) содержит бандлы для Windows, Linux и macOS, unsigned-установщики (NSIS `.exe`, `.deb`, `.dmg`) и `release-archives.sha256` (6 файлов); post-1.1.0 улучшения (`main`) описаны в [`POST_1_1_0_READINESS_REPORT.md`](Documentation/Implementation/POST_1_1_0_READINESS_REPORT.md).

---

## Интерфейс

Реальные скриншоты Pixora 1.1.0 (Windows, Chromium/WebView, 1600×900; сложные состояния — 1600×900 и 1024×720). Все изображения получены из работающего приложения через loopback web-shell и DesktopApp, без макетов и фиктивных данных.

| Drawing Workspace | Animation Workspace |
|---|---|
| ![Drawing Workspace](Documentation/Implementation/screenshots/drawing-workspace.png) | ![Animation Workspace](Documentation/Implementation/screenshots/animation-workspace.png) |

| Command Palette (Ctrl+K) | Сложное состояние: 31 слой, 24 кадра, длинные имена |
|---|---|
| ![Command Palette](Documentation/Implementation/screenshots/command-palette.png) | ![Complex state](Documentation/Implementation/screenshots/complex-state-1600x900.png) |

| Welcome Screen | 1024×720, English UI, сложный документ |
|---|---|
| ![Welcome Screen](Documentation/Implementation/screenshots/welcome.png) | ![Responsive 1024x720](Documentation/Implementation/screenshots/responsive-1024x720.png) |

Полный сценарий «создание → рисование → слои → анимация → сохранение → экспорт» — [`user-flow.png`](Documentation/Implementation/screenshots/user-flow.png), остальные материалы приёмки — в [`Documentation/Implementation/ui-redesign/`](Documentation/Implementation/ui-redesign/) и [`Documentation/Implementation/ux-validation/`](Documentation/Implementation/ux-validation/).

---

## Документация

| Раздел | Где |
|---|---|
| Архитектура Pixora 1.0 (24 документа, 16 ADR, 10 диаграмм) | [`Documentation/Architecture/README.md`](Documentation/Architecture/README.md) |
| Реализация: статус, отчёты этапов, инженерные ADR | [`Documentation/Implementation/README.md`](Documentation/Implementation/README.md) |
| Отчёт этапа P0 | [`Documentation/Implementation/P0_FOUNDATION_REPORT.md`](Documentation/Implementation/P0_FOUNDATION_REPORT.md) |
| План и отчёт этапа P1 | [`P1_PLAN.md`](Documentation/Implementation/P1_PLAN.md), [`P1_CORE_REPORT.md`](Documentation/Implementation/P1_CORE_REPORT.md) |
| План и отчёт этапа P2 | [`P2_PLAN.md`](Documentation/Implementation/P2_PLAN.md), [`P2_CORE_REPORT.md`](Documentation/Implementation/P2_CORE_REPORT.md) |
| План и отчёт этапа P3 | [`P3_PLAN.md`](Documentation/Implementation/P3_PLAN.md), [`P3_CORE_REPORT.md`](Documentation/Implementation/P3_CORE_REPORT.md) |
| План и отчёт этапа P4 | [`P4_PLAN.md`](Documentation/Implementation/P4_PLAN.md), [`P4_CORE_REPORT.md`](Documentation/Implementation/P4_CORE_REPORT.md) |
| План и отчёт этапа P5 | [`P5_PLAN.md`](Documentation/Implementation/P5_PLAN.md), [`P5_CORE_REPORT.md`](Documentation/Implementation/P5_CORE_REPORT.md) |
| План и отчёт этапа P6 | [`P6_PLAN.md`](Documentation/Implementation/P6_PLAN.md), [`P6_CORE_REPORT.md`](Documentation/Implementation/P6_CORE_REPORT.md) |
| План и отчёт этапа P7 | [`P7_PLAN.md`](Documentation/Implementation/P7_PLAN.md), [`P7_CORE_REPORT.md`](Documentation/Implementation/P7_CORE_REPORT.md) |
| План, отчёт и руководство P8 | [`P8_PLAN.md`](Documentation/Implementation/P8_PLAN.md), [`P8_CORE_REPORT.md`](Documentation/Implementation/P8_CORE_REPORT.md), [`P8_USER_GUIDE.md`](Documentation/Implementation/P8_USER_GUIDE.md) |
| План, отчёт, матрица приёмки и руководство P9 | [`P9_PLAN.md`](Documentation/Implementation/P9_PLAN.md), [`P9_CORE_REPORT.md`](Documentation/Implementation/P9_CORE_REPORT.md), [`P9_ACCEPTANCE_MATRIX.md`](Documentation/Implementation/P9_ACCEPTANCE_MATRIX.md), [`P9_RELEASE_GUIDE.md`](Documentation/Implementation/P9_RELEASE_GUIDE.md) |
| План и решения P10 (post-1.0, Desktop App Window, нативное окно) | [`P10_PLAN.md`](Documentation/Implementation/P10_PLAN.md), [`IADR-0011`](Documentation/Implementation/adr/IADR-0011-p10-desktop-app-window.md), [`IADR-0012`](Documentation/Implementation/adr/IADR-0012-p10-native-window-adapter.md) |
| Отчёт Stage 1 усиления MCP (attached RPC security, capability-профили, одноразовые подтверждения) | [`MCP_SECURITY_STAGE1_REPORT.md`](Documentation/Implementation/MCP_SECURITY_STAGE1_REPORT.md) |
| Отчёт Stage 2 усиления MCP (единый реестр разрешений, аудит: SHA-256 digest, `audit:read`, adapter-события) | [`MCP_SECURITY_STAGE2_REPORT.md`](Documentation/Implementation/MCP_SECURITY_STAGE2_REPORT.md) |
| Отчёт Stage 3 усиления MCP (конкурентность и надёжность attached RPC: пул воркеров, лимиты, backpressure, таймауты, graceful shutdown) | [`MCP_SECURITY_STAGE3_REPORT.md`](Documentation/Implementation/MCP_SECURITY_STAGE3_REPORT.md) |
| Отчёт Stage 4 AI Context API (facts/delta/visual context, revision ledger/epoch, two-phase выполнение, MCP 67 tools) | [`AI_CONTEXT_API_STAGE4_REPORT.md`](Documentation/Implementation/AI_CONTEXT_API_STAGE4_REPORT.md) |
| Отчёт Stage 5 Operation Plan (dry-run планировщик, impact/preview, guard-коммит `apply_operations`, MCP 68 tools) | [`STAGE5_OPERATION_PLAN_REPORT.md`](Documentation/Implementation/STAGE5_OPERATION_PLAN_REPORT.md) |
| Отчёт Stage 6 MCP resources/prompts AI Context (`context` resource + query, 9 шаблонов, 8 промптов) | [`STAGE6_MCP_CONTEXT_RESOURCES_REPORT.md`](Documentation/Implementation/STAGE6_MCP_CONTEXT_RESOURCES_REPORT.md) |
| Отчёт Stage 7 AI Context E2E hardening & acceptance (матрица, MCP/stdio/HTTP/attached E2E, fault matrix, two-phase concurrency, ручные бенчмарки) | [`STAGE7_AI_CONTEXT_HARDENING_REPORT.md`](Documentation/Implementation/STAGE7_AI_CONTEXT_HARDENING_REPORT.md), [`STAGE7_AI_CONTEXT_ACCEPTANCE_MATRIX.md`](Documentation/Implementation/STAGE7_AI_CONTEXT_ACCEPTANCE_MATRIX.md) |
| Отчёт Stage 8 live-уведомления AI Context (`EditingContextChanged`, lease/save/open, адресные MCP-уведомления) | [`STAGE8_LIVE_CONTEXT_NOTIFICATIONS_REPORT.md`](Documentation/Implementation/STAGE8_LIVE_CONTEXT_NOTIFICATIONS_REPORT.md) |
| Отчёт Stage 9 реальный DEFLATE-энкодер (LZ77 + fixed/dynamic Huffman для `.pixora`/PNG/ASE/preview) | [`STAGE9_DEFLATE_ENCODER_REPORT.md`](Documentation/Implementation/STAGE9_DEFLATE_ENCODER_REPORT.md) |
| Отчёт Stage 10 Desktop UI preview через two-phase Phase B (фоновый рендер preview, superseding/stale guard) | [`STAGE10_UI_PHASE_B_PREVIEW_REPORT.md`](Documentation/Implementation/STAGE10_UI_PHASE_B_PREVIEW_REPORT.md) |
| Отчёт Stage 11 Desktop Canvas View Phase B (canvas_raw/canvas без `Mutex<DesktopApp>` на время композиции, latest-wins) | [`STAGE11_CANVAS_PHASE_B_REPORT.md`](Documentation/Implementation/STAGE11_CANVAS_PHASE_B_REPORT.md) |
| Отчёт Stage 12 Release readiness (single-instance native, обновление упаковки) и оценка готовности продукта | [`STAGE12_RELEASE_READINESS_REPORT.md`](Documentation/Implementation/STAGE12_RELEASE_READINESS_REPORT.md), [`PRODUCT_READINESS_ASSESSMENT.md`](Documentation/Implementation/PRODUCT_READINESS_ASSESSMENT.md) |
| Отчёт Stage 13 Форматы: PNG 16-bit/Adam7 reader и GIF dither/diff-кадры | [`STAGE13_FORMATS_REPORT.md`](Documentation/Implementation/STAGE13_FORMATS_REPORT.md) |
| Отчёт Stage 14 Release readiness: версия 1.0.0, browser smoke E2E, верификация бандла | [`STAGE14_RELEASE_E2E_REPORT.md`](Documentation/Implementation/STAGE14_RELEASE_E2E_REPORT.md) |
| Отчёт Stage 15 Release pipeline: CI-упаковка, архивы бандла, native window smoke | [`STAGE15_RELEASE_PIPELINE_REPORT.md`](Documentation/Implementation/STAGE15_RELEASE_PIPELINE_REPORT.md) |
| Post-1.1.0 readiness: accessibility-режим, разделение SPA, интерактивный native E2E, пороги производительности в CI | [`POST_1_1_0_READINESS_REPORT.md`](Documentation/Implementation/POST_1_1_0_READINESS_REPORT.md) |
| Readiness Round 2: CSP/security headers, общий rate limit attached RPC, многоснимковая recovery history + autosave, импорт GIF, WCAG AA контраст по умолчанию, split SPA + JS-линтер, release-пороги B10/B12 | [`READINESS_ROUND_2_REPORT.md`](Documentation/Implementation/READINESS_ROUND_2_REPORT.md) |
| UI/UX Redesign Creative Studio: аудит, дизайн-система, отчёт и скриншоты | [`UI_REDESIGN_AUDIT.md`](Documentation/Implementation/UI_REDESIGN_AUDIT.md), [`UI_REDESIGN_REPORT.md`](Documentation/Implementation/UI_REDESIGN_REPORT.md), [`ui-redesign/`](Documentation/Implementation/ui-redesign/) |
| UX Polish & Product Validation: визуальная приёмка, пользовательский сценарий, эргономика, сложные состояния | [`UX_POLISH_VALIDATION_REPORT.md`](Documentation/Implementation/UX_POLISH_VALIDATION_REPORT.md), [`ux-validation/`](Documentation/Implementation/ux-validation/) |
| Release notes Pixora 1.1.0 | [`RELEASE_NOTES_v1.1.0.md`](Documentation/Implementation/RELEASE_NOTES_v1.1.0.md) |
| Release notes Pixora 1.1.1 | [`RELEASE_NOTES_v1.1.1.md`](Documentation/Implementation/RELEASE_NOTES_v1.1.1.md) |
| ADR выбора стека | [`IADR-0001`](Documentation/Implementation/adr/IADR-0001-rust-workspace-and-toolchain.md) |
| Решения P1 (модель, Pixel Engine, цвет, `ModelIr`) | [`IADR-0002`](Documentation/Implementation/adr/IADR-0002-p1-core-model-decisions.md) |
| Решения P2 (история/транзакции, рендер, onion, кэш) | [`IADR-0003`](Documentation/Implementation/adr/IADR-0003-p2-history-and-render-decisions.md) |
| Решения P3 (Application API, lease/TTL, preview, tools) | [`IADR-0004`](Documentation/Implementation/adr/IADR-0004-p3-application-api-decisions.md) |
| Решения P4 (`pixora-mcp`: протокол, MRTR, Tasks, resources, подписки) | [`IADR-0005`](Documentation/Implementation/adr/IADR-0005-p4-mcp-vertical-slice-decisions.md) |
| Решения P5 (инструменты, playback/onion, preview-кэш и токены) | [`IADR-0006`](Documentation/Implementation/adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md) |
| Решения P6 (форматы файлов, `.pixora`, FileService, GIF/ASE/PNG и ограничения) | [`IADR-0007`](Documentation/Implementation/adr/IADR-0007-p6-file-format-engine-decisions.md) |
| Решения P7 (61 инструмент/docs-as-code, условные подтверждения, rate limit, Streamable HTTP/SSE, CLI/workspace root и ограничения) | [`IADR-0008`](Documentation/Implementation/adr/IADR-0008-p7-full-mcp-decisions.md) |
| Решения P8 (Desktop UI: `pixora-desktop`, in-process контроллер + loopback web-shell, CPU Canvas View, AI Activity/staged preview и ограничения) | [`IADR-0009`](Documentation/Implementation/adr/IADR-0009-p8-desktop-ui-decisions.md) |
| Решения P9 (attached AppHost RPC, `pixora-mcp --attach`, crash-recovery journal, B10/B16, приёмка S01–S28, поставка и остаточные ограничения) | [`IADR-0010`](Documentation/Implementation/adr/IADR-0010-p9-integration-hardening-release.md) |
| Решения P10 (app-mode окно Desktop `--app-window`, оценка вариантов нативного окна) | [`IADR-0011`](Documentation/Implementation/adr/IADR-0011-p10-desktop-app-window.md) |
| Решения P10 (нативное окно `pixora-desktop-native` через `pixora-adapter-native`: `wry` + `tao`, изоляция внешних зависимостей, archtest) | [`IADR-0012`](Documentation/Implementation/adr/IADR-0012-p10-native-window-adapter.md) |

---

## Структура репозитория (P0 + P1 + P2 + P3 + P4 + P5 + P6 + P7 + P8 + P9 + P10)

```
Cargo.toml                     # Rust workspace (edition 2021)
Cargo.lock
rust-toolchain.toml            # stable + rustfmt + clippy
rustfmt.toml
crates/
  pixora-core/                 # ядро без внешних зависимостей
    src/util/                  # ErrorCode/CoreError, ResultEnvelope/ErrorEnvelope, ID, JSON
    src/geometry/              # Point, Rect, IntRect, Region (set algebra), BitMask
    src/ports/                 # Clock, IdGenerator, Scheduler, CancelToken, ProgressSink, ByteSource/Sink
    src/policy/                # Policy: лимиты, TTL, квоты, дефолты
    src/color/                 # Rgba8, ColorValue, палитры, ColorMapper, 19 blend-режимов, median cut
    src/pixel/                 # TileArena/Tile, PixelBuffer, PixelView, PixelDraft (CoW), TileDeltaSet, ContentStore
    src/model/                 # Document/Sprite/Layer/Frame/Cel/..., валидаторы, ModelIr (JSON)
    src/document/              # DocumentSnapshot, DocumentStore, DocumentVersions, state_hash, prune
    src/history/               # Change/ChangeSet, DocumentMutator, TransactionScope, HistoryTree/Engine, checkpoints
    src/animation/             # PlaybackPlanner/PlaybackPlan, PlaybackSession, Timeline, FrameNavigator, neighbor_frames, export_sequence
    src/render/                # Surface, Compositor, ReferenceCompositor, SceneTileCache, PreviewTileCache, токены, RenderService
    src/tools/                 # geometry (line/ellipse/polygon/flood-fill/snap_to_angle), Ink/Brush, ToolRegistry, ToolSession
    src/formats/               # compression (CRC32C/IEEE/Adler32, zlib DEFLATE writer LZ77 + fixed/dynamic Huffman + inflate), png, pixora, palette_codecs, spritesheet, gif, ase
    tests/                     # P1/P2/P5/P6-интеграционные тесты; tests/goldens/ (JSON P1 + .pixora P6)
  pixora-app/                  # Application API (PixoraApp), headless tools, preview PNG, транзакции/события/задачи
    src/app.rs                 # PixoraApp: execute/envelopes, lease/TTL, idempotency, аудит (10k записей), housekeeping
    src/types.rs               # Principal/scopes (+audit:read), CallOptions, EditingContext, Artifact, TaskRecord, TxState, AuditRecord/AuditEvent
    src/operations.rs          # Stage 2: единый реестр разрешений/подтверждений (126 операций: scopes, read_only, destructive, confirmation)
    src/events.rs              # EventBus, подписки/фильтры, resync
    src/support.rs             # детерминированный PNG RGBA8 (DEFLATE через pixora-core) + base64 + SHA-256 digest для аудита
    src/files.rs               # WorkspaceRoot, path-jail/симлинки, read_file_limited, write_files_atomic (temp+rename/rollback), roots_json
    src/recovery.rs            # P9: crash-recovery journal (атомарные .pixora-снимок + JSON sidecar, list/restore/discard, очистка .tmp)
    src/ops_*.rs               # document/query/transactions/preview/render/playback/tools + ops_files/ops_export (P6), recovery_* dispatch
    src/mutations/             # слои, рисование/fill/erase_stroke/выделение/move, кадры/теги (copy ContentId fix), палитры
    tests/goldens/             # golden PNG P3 + P5 (p3_*.png, p5_*.png)
    tests/p3_api.rs            # headless API-сценарии, транзакции/lease/idempotency, preview, события
    tests/p3_tools.rs          # примитивы, цветовые режимы, fill/erase/selection, parity tool sessions
    tests/p3_tool_goldens.rs   # golden-тесты инструментов P3 (5 PNG)
    tests/p3_benchmarks.rs     # ручные B4/B6 smoke-бенчмарки (ignored)
    tests/p5_render_api.rs     # get_render_tiles, scene/preview/staged кэш, onion, apply_view_intent
    tests/p5_tools.rs          # все 12 интерактивных инструментов, кисти/чернила/opacity, parity RGBA/Indexed/Gray
    tests/p5_animation_api.rs  # frame ops/теги/linked cels/continuous, playback API с VirtualClock, ViewState
    tests/p5_goldens.rs        # golden-тесты P5 (3 теста, 5 PNG: tools + onion)
    tests/p5_benchmarks.rs     # ручные B5/B7/B9/B11 smoke-бенчмарки (ignored)
    tests/p6_files.rs          # roots/open/save/path security/PNG/ASE импорт/палитры/audit (9)
    tests/p6_export.rs         # export_png/gif/spritesheet/json_metadata/ase, scopes, snapshot isolation (11)
    tests/p6_benchmarks.rs     # ручные B1/B2/B3/B13 smoke-бенчмарки (ignored, 15 замеров)
    tests/p9_acceptance.rs     # P9: e2e S01, S02, S06, S22, S25, S26 (6)
    tests/p9_recovery.rs       # P9: recovery journal lifecycle/restart/restore/discard/validation (2)
    tests/p9_soak.rs           # P9: детерминированный soak 350 шагов draw/undo/redo vs эталонная модель (1)
    tests/p12_permissions_audit.rs # Stage 2: fail-closed registry, audit:read, SHA-256 digest/no raw args, adapter events, capacity (3)
  pixora-mcp/                  # MCP-адаптер (bin `pixora-mcp`): pixora-app + pixora-observability + pixora-platform (infra)
    src/server.rs              # dispatch, tools/call, MRTR/подтверждения, rate limit, Tasks, progress, subscriptions/listen; реестр разрешений, adapter-события аудита, ApiBackend + кэш tools/list (B16)
    src/catalog.rs             # 68 инструментов в порядке `14`, строгие JSON Schema 2020-12 ($defs, outputSchema); scopes/read_only/destructive из реестра операций
    src/http.rs                # Streamable HTTP 2026-07-28: POST /mcp, JSON/request-scoped SSE, bearer, Host/Origin, loopback TCP
    src/attached.rs            # P9 + Stage 3: attached-клиент к Desktop AppHost (приватный discovery, capability-токен, handshake now, CallOptions, audit action, per-request timeout по options.timeout_ms, проверка id, retryable SERVER_BUSY/REQUEST_TIMEOUT, ATTACHED_UNAVAILABLE; unit 5)
    src/{config,main}.rs       # CLI: --transport stdio|http, --attach/--instance, --bind/--port, PIXORA_MCP_TOKEN, --workspace, профили viewer|editor|exporter|admin (artist — алиас editor)
    src/{jsonrpc,schema,confirm,crypto,transport,util}.rs  # JSON-RPC, subset-схемы, stateless MRTR + одноразовый nonce, stdio/memory
    src/{resources,prompts}.rs # resources/list|templates/list|read, 9 шаблонов (включая AI context), подписки, 8 промптов-шаблонов
    tests/p4_*.rs              # базовые protocol/security/tasks/resources/parity/stdio/benchmarks (parity 22 среза)
    tests/p7_*.rs              # catalog/docs-as-code (14/15), parity всех 59, security, http, benchmarks B16 (ignored)
    tests/p9_attached.rs       # P9: реальный процесс pixora-mcp --attach против mock AppHost (3: mock-процесс, ленивый connect/reconnect, выбор capability-токена/отказ небезопасному discovery/audit action)
    tests/p9_hardening.rs      # P9: кэш tools/list и валидация курсоров (1)
    tests/p12_permissions_audit.rs # Stage 2: parity каталога с реестром, adapter-аудит scope denial/подтверждений/rate limit (2)
  pixora-desktop/              # Desktop UI (bin `pixora-desktop`): in-process DesktopApp + loopback web-shell + attached RPC
    src/state.rs               # UI store/settings/ViewState/ToolOptions/DocumentTab/AiState/QueryCounters
    src/i18n.rs                # строки ru/en и локализация ошибок по кодам
    src/canvas.rs              # клиентский TileCache LRU, CPU-композитор (B10), оверлеи, PNG
    src/controller.rs          # DesktopApp: reducer событий, команды/шорткаты, tools, canvas, AI Activity, dialogs, recovery, mcp_attach
    src/attached_rpc.rs        # P9 + Stage 3: loopback JSON-lines AppHost RPC, приватный discovery с capability-токенами viewer/editor/exporter/admin, серверные scopes/principal mcp_<profile>, bounded worker pool + connection registry, pre-auth токена, in-flight/queue лимиты, SERVER_BUSY/REQUEST_TIMEOUT/RESPONSE_TOO_LARGE, idle/write таймауты, graceful shutdown; unit 2
    src/app_window.rs          # P10: app-mode окно через установленный Chromium (Edge/Chrome `--app`, выделенный профиль, override env)
    src/single_instance.rs     # Stage 12: per-user OS advisory lock (File::try_lock) для single-instance native окна; unit 2
    src/web.rs                 # loopback HTTP handler/TCP-сервер (Host/Origin/token/лимиты), встроенная SPA, attached host
    src/app.html               # HTML-оболочка SPA Pixora Creative Studio 1.1 (ссылки на встроенные same-origin ассеты)
    src/app.css                # дизайн-токены, тёмная/светлая темы, high-contrast/large-targets/reduced-motion
    src/app-*.js               # 8 модулей SPA по порядку: i18n, core, canvas, actions, menus, panels, dialogs, main
    src/main.rs                # CLI: --workspace/--bind/--port/--token/--log-level/--no-mcp-attach/--recovery-dir/--app-window/--version/--help
    tests/p8_*.rs              # shell, canvas, tools parity, AI Activity, dialogs/web/CLI, golden, benchmarks B10/B12
    tests/p9_attached_rpc.rs   # P9: приватный discovery/токены/principal/shared state/cleanup + capability-профили без эскалации scopes + audit action/запрет чтения аудита (3)
    tests/p9_recovery_ui.rs    # P9: Desktop recovery UI restore/discard/render (1)
    tests/p10_app_window.rs    # P10: CLI --app-window — help/валидация, fallback без браузера, запуск с явным браузером (3)
    tests/p22_browser_smoke.rs # Stage 14+: dependency-free CDP/WebSocket browser smoke E2E (SPA, рисование, save, export PNG, accessibility-настройки)
    tests/p23_ui_redesign.rs   # UI 1.1: layer/duplicate и recent/list (recent-документы, exports/ игнорируется)
    tests/p13_rpc_reliability.rs # Stage 3: pipelining/параллельные запросы, лимиты соединений и in-flight, queue deadline, idle/slow/malformed/oversized, stress/fault injection, graceful shutdown (6)
    tests/goldens/             # p8_canvas_scene.png, p8_canvas_overlays.png, p8_canvas_ai_staged.png
  pixora-adapter-native/       # P10: нативное окно ОС (bin `pixora-desktop-native`): wry + tao поверх pixora-desktop, #![forbid(unsafe_code)]
    src/main.rs                # CLI (--workspace/--bind/--port/--token/--no-mcp-attach/--recovery-dir/--allow-multiple/--smoke), single-instance lock, tao event loop, wry WebView2/WKWebView/WebKitGTK, navigation-фильтр, интерактивный native smoke (New → рисование → проверка canvas), unit-тесты (6)
  pixora-testkit/              # тестовая инфраструктура (только для тестов/инструментов)
    src/                       # VirtualClock, ManualScheduler, DeterministicIdGenerator, SplitMix64,
                               # TempWorkspace, RecordingProgressSink, GoldenStore/RgbaImage,
                               # BenchHarness, TestHost, PixelGen/DocGen
    tests/goldens/             # проверенные golden PNG (checker_8x8.png, p2_*.png)
    tests/p1_benchmarks.rs     # ручные P1-микробенчмарки (ignored, без CI-порогов)
    tests/p2_benchmarks.rs     # ручные P2-микробенчмарки истории/рендера/кэша (ignored)
  pixora-platform/             # инфраструктура: приватные файлы/каталоги ОС (0700/0600, Windows owner/DACL, symlink/reparse, атомарная запись), без зависимостей и unsafe
    src/lib.rs                 # ensure/verify/read/write/remove_private_* + unit-тесты (4: round-trip, небезопасные права, oversize, symlink)
  pixora-observability/        # структурированные логи с redaction, метрики-счётчики
  pixora-archtests/            # архитектурные тесты зависимостей и циклов (12 тестов)
Documentation/
  Architecture/                # архитектурная документация (этап Architecture Design)
  Implementation/              # отчёты этапов, инженерные ADR (IADR-0001…0012), планы (включая P10), руководство P8, матрица приёмки и release guide P9
    screenshots/               # реальные скриншоты UI 1.1.0 для README и релиза (7 PNG)
    ui-redesign/               # скриншоты визуальной приёмки Creative Studio
    ux-validation/             # скриншоты UX Polish & Product Validation
scripts/
  check.ps1 / check.sh         # локальный эквивалент CI (fmt, UI lint, clippy, tests, docs)
  check-ui.mjs                 # dependency-free линтер SPA-ассетов (Node vm.Script, manifest/order, offline-safety)
  package.ps1 / package.sh     # release-сборка и бандл dist/pixora-<version>-<os>-<arch>/ с SHA256SUMS.txt + опциональные установщики (NSIS .exe, .dmg, .deb)
  update.ps1 / update.sh       # переносимый updater: проверка GitHub Releases, SHA-256 архивов/бандла, резервная копия и замена файлов
packaging/windows/pixora.nsi   # NSIS-скрипт установщика Windows (per-user, ярлыки, uninstall)
.github/workflows/ci.yml       # CI: fmt, clippy -D warnings, tests, docs (Linux/macOS/Windows)
.github/workflows/release.yml  # Release bundle: упаковка на 3 ОС, установщики, публикация ассетов для тегов v*
```

**Правило зависимостей:** `Adapters → Application → Core → базовые типы`; `pixora-core` не имеет зависимостей (ни внешних, ни от testkit/observability); `pixora-app` зависит только от `pixora-core` (dev — только `pixora-testkit`); `pixora-platform` — инфраструктурный крейт без зависимостей и `unsafe` (приватные файлы/каталоги ОС: `0700`/`0600`, Windows owner/DACL, symlink/reparse, атомарная запись); `pixora-mcp` зависит только от `pixora-app` + `pixora-observability` + `pixora-platform` (dev — только `pixora-testkit`, без прямого `pixora-core` и без файлового I/O в `src`; `std::net` разрешён только в `src/http.rs` (loopback Streamable HTTP) и `src/attached.rs` (loopback attached-клиент), `std::fs` — только в `src/attached.rs` для чтения приватного discovery-файла); `pixora-desktop` зависит только от `pixora-app` + `pixora-observability` + `pixora-platform` (dev — только `pixora-testkit`, без `pixora-core`/`pixora-mcp`, без внешних крейтов; `std::process::Command` разрешён только в `src/app_window.rs` для запуска локального Chromium в app-mode); `pixora-adapter-native` — единственный крейт с внешними зависимостями (`tao`, `wry`), зависит только от `pixora-app` + `pixora-desktop`, без `pixora-core`/`pixora-mcp`/`pixora-testkit` и с `#![forbid(unsafe_code)]`. Правило проверяется автоматически в `pixora-archtests` (12 тестов).

---

## Быстрый старт

Требуется стабильный Rust toolchain с `rustfmt` и `clippy` (см. `rust-toolchain.toml`). В P0–P9 внешние крейты не используются — эти крейты собираются без доступа к crates.io. В post-1.0 крейте `pixora-adapter-native` (нативное окно) добавлены внешние зависимости `tao`/`wry`, поэтому для его сборки нужен доступ к crates.io (или кэш/вендоринг); на Linux также требуются `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libsoup-3.0-dev`, `libjavascriptcoregtk-4.1-dev`, `pkg-config`.

```bash
cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```

Запуск MCP-адаптера (stdio, встроенный headless AppHost, профиль `artist` по умолчанию):

```bash
cargo run -p pixora-mcp -- --transport stdio --headless --profile artist
```

Каждый запрос/ответ — одна строка JSON-RPC 2.0; `server/discover` можно отправлять без `_meta`, остальные запросы — с `params._meta["io.modelcontextprotocol/protocolVersion"] = "2026-07-28"`. Доступны все 68 инструментов (`viewer` — 19 read-only, `artist` — 68, `exporter` — 24).

Запуск headless Streamable HTTP (loopback `POST /mcp`, bearer-токен только из env `PIXORA_MCP_TOKEN` ≥32 символов, токен не логируется; `--port 0` — ephemeral, фактический порт пишется в `server_started`):

```powershell
# Windows PowerShell
$env:PIXORA_MCP_TOKEN = "0123456789abcdef0123456789abcdef0123456789"
cargo run -p pixora-mcp -- --transport http --bind 127.0.0.1 --port 8765 --headless --profile artist
```

```bash
# POSIX shell
PIXORA_MCP_TOKEN=0123456789abcdef0123456789abcdef0123456789 \
  cargo run -p pixora-mcp -- --transport http --bind 127.0.0.1 --port 8765 --headless --profile artist
```

HTTP-клиент должен отправлять `Host`/`Origin` loopback, `Content-Type: application/json` (опционально `Authorization: Bearer <token>`, `MCP-Protocol-Version`/`Mcp-Method`/`Mcp-Name`, `Accept: application/json, text/event-stream`); `server/discover` доступен без токена. Подробности — [`P7_CORE_REPORT.md`](Documentation/Implementation/P7_CORE_REPORT.md).

Запуск Desktop UI. **Нативное окно ОС** (post-1.0, P10-02; WebView2 на Windows, WKWebView на macOS, WebKitGTK на Linux; без браузерных вкладок и адресной строки):

```powershell
cargo run -p pixora-adapter-native -- --workspace .\workspace --port 0
# или готовый бинарь из бандла:
.\dist\pixora-1.1.0-windows-amd64\pixora-desktop-native.exe --workspace .\workspace --port 0
```

Окно открывает ту же встроенную SPA; в фоновом потоке работает loopback-сервер (`127.0.0.1`/`[::1]`), attached AppHost RPC и crash-recovery journal; в stdout печатаются URL с `#token=...`, строка `Pixora Desktop MCP attach: pixora-mcp --attach <instance_id>` и `Pixora Desktop native window: Pixora Desktop`. Закрытие окна останавливает сервер и удаляет discovery-файл attached RPC; если есть несохранённые документы, перед закрытием показывается подтверждение со списком таких вкладок («Отмена» / «Закрыть без сохранения»). Release-бинарь на Windows собран как GUI-subsystem (без консольного окна). Флаги: `--workspace <dir>`, `--bind`, `--port`, `--token`, `--no-mcp-attach`, `--recovery-dir <dir>`; см. [`IADR-0012`](Documentation/Implementation/adr/IADR-0012-p10-native-window-adapter.md).

Веб-вариант (in-process `PixoraApp` + локальный loopback web-shell; сервер печатает URL и строку attach):

```bash
cargo run -p pixora-desktop -- --workspace ./workspace --port 0
```

Сервер слушает только `127.0.0.1`/`[::1]`; все действия UI идут через Rust-контроллер, SPA получает доступ к `/api/*` только с токеном из fragment. По умолчанию включены attached AppHost RPC (отключается `--no-mcp-attach`) и crash-recovery journal (каталог `--recovery-dir <dir>` / `PIXORA_RECOVERY_DIR`, по умолчанию `<temp>/pixora-desktop/recovery`). Кнопка **Help** в меню открывает диалог **Recovery** со списком записей журнала и кнопками Restore/Discard; восстановленный документ открывается новой несохранённой вкладкой.

Отдельное окно через установленный Chromium (post-1.0, P10-01; без собственного WebView-крейта): добавьте `pixora-desktop --app-window` — Desktop найдёт Edge/Chrome/Chromium, запустит его в режиме `--app=<loopback-url>` с выделенным профилем (`<temp>/pixora-desktop/app-profile`) и откроет UI в окне без вкладок и адресной строки. Браузер можно задать явно через `PIXORA_DESKTOP_BROWSER`, каталог профиля — через `PIXORA_DESKTOP_APP_PROFILE_DIR`; если Chromium не найден, Desktop печатает предупреждение и продолжает работать с обычным URL ([`IADR-0011`](Documentation/Implementation/adr/IADR-0011-p10-desktop-app-window.md)).

Запуск MCP-агента, подключённого к тому же живому Desktop AppHost (общие документы, lease, события, staged preview, takeover; `--workspace`/`--headless` с `--attach` несовместимы):

```powershell
cargo run -p pixora-mcp -- --transport stdio --attach auto --profile editor
# профили: viewer | editor (artist — legacy-алиас) | exporter | admin
# или явный instance id / путь к приватному discovery JSON из %TEMP%\pixora-desktop\instances (override: PIXORA_DESKTOP_INSTANCE_DIR):
cargo run -p pixora-mcp -- --transport stdio --attach desktop-<pid>-<8hex>
```

Краткое руководство пользователя — [`P8_USER_GUIDE.md`](Documentation/Implementation/P8_USER_GUIDE.md); руководство по поставке, MCP-подключению, recovery и migration notes — [`P9_RELEASE_GUIDE.md`](Documentation/Implementation/P9_RELEASE_GUIDE.md); детали и ограничения — [`P9_CORE_REPORT.md`](Documentation/Implementation/P9_CORE_REPORT.md), [`P8_CORE_REPORT.md`](Documentation/Implementation/P8_CORE_REPORT.md), [`P10_PLAN.md`](Documentation/Implementation/P10_PLAN.md), [`IADR-0009`](Documentation/Implementation/adr/IADR-0009-p8-desktop-ui-decisions.md), [`IADR-0010`](Documentation/Implementation/adr/IADR-0010-p9-integration-hardening-release.md), [`IADR-0011`](Documentation/Implementation/adr/IADR-0011-p10-desktop-app-window.md), [`IADR-0012`](Documentation/Implementation/adr/IADR-0012-p10-native-window-adapter.md).

Сборка релизного переносимого бандла (release-бинари `pixora-desktop`/`pixora-desktop-native`/`pixora-mcp`, документация, `SHA256SUMS.txt`, smoke `--version`):

```powershell
# Windows PowerShell → dist\pixora-<version>-windows-<arch>\
.\scripts\package.ps1
```

```sh
# POSIX shell → dist/pixora-<version>-<os>-<arch>/
./scripts/package.sh
```

**Установщики и обновление (unsigned):**

- `package.ps1` при наличии `makensis` (NSIS; release workflow ставит его автоматически) собирает `dist/Pixora-<version>-windows-<arch>-setup.exe`: установка per-user в `%LOCALAPPDATA%\Programs\Pixora`, ярлыки в меню Пуск и на рабочем столе, uninstaller и запись в «Установка и удаление программ». Флаг `-SkipInstaller` отключает шаг.
- `package.sh` на Linux при наличии `dpkg-deb` собирает `dist/pixora-<version>-linux-<arch>.deb` (бинарники в `/usr/lib/pixora`, symlink’и в `/usr/bin`, `.desktop`-файл, `-Zxz`), на macOS при наличии `hdiutil` — `dist/pixora-<version>-darwin-<arch>.dmg` (бандл + ссылка на `/Applications`).
- В бандл кладутся `update.ps1` и `update.sh`: проверяют последний GitHub Release, сверяют SHA-256 скачанного архива по `release-archives.sha256` и всех файлов по `SHA256SUMS.txt`, сохраняют старые бинарники в `.backup-<version>` и заменяют файлы бандла. Это переносимый updater по ручному запуску (не фоновая самообновляющаяся служба):

```powershell
.\update.ps1 -InstallDir .\pixora-1.1.0-windows-amd64 -CheckOnly
.\update.ps1 -InstallDir .\pixora-1.1.0-windows-amd64
```

```sh
./update.sh --dir ./pixora-1.1.0-linux-x86_64 --check
./update.sh --dir ./pixora-1.1.0-linux-x86_64
```

Все установщики и архивы **unsigned** (без подписи кода): Windows SmartScreen/macOS Gatekeeper могут предупреждать; проверяйте `release-archives.sha256` и `SHA256SUMS.txt`.

Локальный полный прогон:

```powershell
# Windows PowerShell
.\scripts\check.ps1
```

```bash
# POSIX shell
./scripts/check.sh
```

### Специальные режимы тестовой инфраструктуры

| Переменная | Действие |
|---|---|
| `PIXORA_UPDATE_GOLDENS=1` | Перезаписывает golden-файлы при отличии (`GoldenStore`/PNG и `.pixora` P6), например: `PIXORA_UPDATE_GOLDENS=1 cargo test -p pixora-testkit --test golden_fixture`; для `.pixora`: `PIXORA_UPDATE_GOLDENS=1 cargo test -p pixora-core --test p6_pixora pixora_golden_bytes_for_fixed_documents` |
| `PIXORA_WRITE_P1_GOLDENS=1` | Перезаписывает golden JSON `ModelIr`: `PIXORA_WRITE_P1_GOLDENS=1 cargo test -p pixora-core --test p1_model_ir write_p1_goldens -- --ignored` |
| `PIXORA_UPDATE_BASELINES=1` | Записывает baseline бенчмарка при вызове `BenchHarness::record` |

Ручной прогон микробенчмарков (P1–P7 — наблюдение без порогов; B10/B12 `p8_benchmarks` имеют свободные debug-бюджеты медианы и запускаются в Linux CI шагом `Performance thresholds`):

```bash
cargo test -p pixora-testkit --test p1_benchmarks -- --ignored --nocapture
cargo test -p pixora-testkit --test p2_benchmarks -- --ignored --nocapture
cargo test -p pixora-app --test p3_benchmarks -- --ignored --nocapture
cargo test -p pixora-mcp --test p4_benchmarks -- --ignored --nocapture
cargo test -p pixora-app --test p5_benchmarks -- --ignored --nocapture
cargo test -p pixora-app --test p6_benchmarks -- --ignored --nocapture
cargo test -p pixora-mcp --test p7_benchmarks -- --ignored --nocapture
cargo test -p pixora-desktop --test p8_benchmarks -- --ignored --nocapture
```

MCP-адаптер (stdio + loopback HTTP, 68 инструментов; B16-замеры — в [`P4_CORE_REPORT.md`](Documentation/Implementation/P4_CORE_REPORT.md) §6.1 и [`P7_CORE_REPORT.md`](Documentation/Implementation/P7_CORE_REPORT.md) §6.1):

```bash
cargo test -p pixora-mcp --all-targets --locked
```

Golden-рендеры P2 и golden-инструменты P3/P5 (`PIXORA_UPDATE_GOLDENS=1` перезаписывает PNG при отличии):

```bash
cargo test -p pixora-testkit --test p2_render_goldens -- --nocapture
cargo test -p pixora-app --test p3_tool_goldens -- --nocapture
cargo test -p pixora-app --test p5_goldens -- --nocapture
cargo test -p pixora-desktop --test p8_goldens -- --nocapture
```

Desktop UI (shell/canvas/tools/AI Activity/dialogs+web/CLI/goldens):

```bash
cargo test -p pixora-desktop --all-targets --locked
```

---

## Что уже есть в P0

- **`pixora-core::util`** — полный каталог `ErrorCode` (66 кодов из архитектурного словаря), `CoreError`, `ResultEnvelope`/`ErrorEnvelope`/`ApiMeta`/`Warning`, префиксные ID (`DocumentId`, `LayerId`, …; `DocumentSelector` с `"active"`-alias), канонический JSON (`JsonValue`: детерминированная сериализация, строгий парсер с защитой от переполнения глубины и дублей ключей).
- **`pixora-core::geometry`** — `Point`, API `Rect`, внутренний полуоткрытый `IntRect`, нормализованный `Region` (union / intersect / subtract / clip / translate) с проверкой инвариантов и property-тестами против точечного оракула.
- **`pixora-core::ports`** — `Clock` (+`SystemClock`), `IdGenerator` (+`SystemIdGenerator`: ULID-подобные монотонные ID), `Scheduler` (+`ThreadScheduler`), `CancelToken`, `ProgressSink`/`NoopProgressSink`, `ByteSource`/`ByteSink` (+реализации для `&[u8]` и `Vec<u8>`).
- **`pixora-core::policy`** — `Policy` (лимиты документа/холста/пагинации/файлов, TTL транзакций, бюджеты истории, preview-лимиты, контексты, задачи, артефакты, идемпотентность, rate limits, MCP-политика) с `validate()`, `production_defaults()`, `for_tests()` и JSON-сериализацией.
- **`pixora-testkit`** — детерминированные часы/ID/планировщик, seeded PRNG, временные workspace-каталоги, запись прогресса, golden-хранилище с минимальным детерминированным PNG-кодеком (writer — stored DEFLATE для стабильных golden-байт; decoder читает сжатые PNG через `pixora-core`), benchmark-харнесс с JSON-результатами и baseline-сравнением, `TestHost`-каркас.
- **`pixora-observability`** — `Redactor` (Bearer/ключ-значение/абсолютные пути/JSON), структурированные JSON-логи (`Logger`, `StderrLogSink`, `MemoryLogSink`), `MetricsRegistry`.
- **`pixora-archtests`** — автоматическая проверка слоёв, запрета циклов, отсутствия зависимостей у core и отсутствия сетевых/процессных API в core.
- **CI и документация** — GitHub Actions (matrix по ОС), локальные скрипты проверки, отчёт P0 и план P1.

## Что добавлено в P1

- **`pixora-core::model`** — `Document`, `Sprite`, `CanvasSpec`, `Layer` (дерево, флаги, группы, clipping, фон), `Frame`, `Cel`, `FrameTag`, `Selection` (`BitMask`), `DocumentSettings`, `DocumentMetadata`, `Assets`, `GridSpec`, `ColorSpace`, `TagDirection`, `RgbColor`, `BackgroundPreference`, `PixelRatio`; чистые валидаторы инвариантов с политиками и структурированными ошибками; `ModelIr` с каноническим JSON (`documentFormat: 1`), строгим парсером и round-trip.
- **`pixora-core::pixel`** — `TileArena`/`Tile`/`TileRef` (refcount, поколения, пул), `PixelBuffer` (тайлы 64×64, разреженность, CoW через `Clone`/`Drop`), `PixelView`, `PixelDraft` (`set_pixel`, `write_span`, `fill_rect`, `blit`, `blit_masked`, точный/тайловый dirty `Region`, `no_op`), `TileDeltaSet` (`apply`/`revert`), `CelContent`/`ContentStore`.
- **`pixora-core::color`** — `Rgba8`, `ColorValue`, `ColorMode`/`PixelFormat`/`PixelValue`, палитры и `ColorMapper` (LRU), `rgba_to_index`/`indexed_to_rgba`, 19 blend-режимов и Q8 source-over (`composite_pixel`), `onion_tint`, `luma601`, детерминированный `median_cut` и `quantize_pixels` с golden-палитрами.
- **`pixora-testkit`** — генераторы `PixelGen`/`DocGen` с seed и ручные микробенчмарки P1 на `BenchHarness`.
- **Проверки** — 212 тестов на момент завершения P1; подробности — в [`P1_CORE_REPORT.md`](Documentation/Implementation/P1_CORE_REPORT.md).

## Что добавлено в P2

- **`pixora-core::document`** — `DocumentVersions` (монотонные версии дерева/слоёв/cel’ов/палитр/selection), `DocumentSnapshot` (`Arc<Document>` + версии + детерминированный `state_hash` по `ModelIr` и сырым пикселям referenced-контентов), `DocumentStore`, `prune_unreferenced_contents`.
- **`pixora-core::history`** — `Change` (`PixelContentDelta` с `TileDeltaSet::between` + структурные команды слоёв/кадров/cel’ов/тегов/палитр/selection) и атомарный `ChangeSet`; `DocumentMutator` (read-your-writes overlay, схлопывание повторных пиксельных правок cel’а в одну дельту, слияние property-команд, бюджеты staging) и `TransactionScope`; `HistoryTree`/`HistoryEngine` (commit/rollback, Undo/Redo без новых записей, ветвление и `preferredChild`, coalescing серий, `SavedState`/`isModified`), `CheckpointStore`, `HistoryMemoryPolicy` (вытеснение неактивных веток, компактизация с `BeforeCompaction` checkpoint, `HistoryStats`).
- **`pixora-core::render`** — `Surface` (RGBA8 straight), `RenderRequest`/`RenderBackground`/`OnionSkinOptions`, `RenderPlan` (порядок `(base_order + zIndex, zIndex, id)`, clip-группы, изолированные группы и pass-through, background-слой), CPU `Compositor` (`render`, `render_parallel`), независимый попиксельный `ReferenceCompositor`, `RenderBackend`/`CpuRenderBackend`; форматы RGBA8/Indexed8 (палитра кадра)/Gray8A, фон Transparent/Checker/Color, базовый onion skin (Merge/RedBlueTint, Behind/InFront, loop tag, scope layer).
- **`pixora-core::render::{cache,service}`** — `SceneTileCache` (ключ `(documentId, frameId, TileKey)`, fail-safe `SceneTileDeps`, LRU по байтам, регионная/кадровая/документная инвалидация, `CacheStats`) и `RenderService` (кэширующий рендер с частичными регионами; onion идёт напрямую и кэш не затрагивает).
- **`Policy`** — `TransactionPolicy::{max_staging_bytes, max_staging_commands}`, `HistoryPolicy::{retain_saved_path, max_branch_entries}`, `CachePolicy { scene_tile_bytes, preview_tile_bytes }`.
- **`pixora-testkit`** — 5 golden PNG-сценариев рендера P2 (`p2_blend_modes`, `p2_groups_clipping_zindex`, `p2_indexed_checker`, `p2_gray_background`, `p2_onion_tint`) и ручные ignored-бенчмарки `p2_benchmarks` (история, рендер 64×64, кэш hit/miss).
- **Проверки** — 239 passed, 0 failed, 3 ignored (`cargo test --workspace --all-targets --locked`); `fmt`/`clippy -D warnings`/`doc` зелёные; `pixora-archtests` 5/5; подробности и наблюдения бенчмарков — в [`P2_CORE_REPORT.md`](Documentation/Implementation/P2_CORE_REPORT.md).

## Что добавлено в P3

- **`pixora-app` (`PixoraApp`)** — единый Application API: `execute(operation, params, &CallOptions)` с `ResultEnvelope`/`ErrorEnvelope`, idempotency (FNV-1a дайджест, повтор сохранённого конверта, `IDEMPOTENCY_CONFLICT`), scopes (`documents:read/create/write`, `export`, `lease:revoke`), контексты (active layer/frame, FG/BG, TTL), аудит и housekeeping; новый workspace-крейт зависит только от `pixora-core` (dev — `pixora-testkit`), без внешних зависимостей и `unsafe`.
- **Транзакции/lease** — одна активная явная транзакция на документ, auto-transaction для одиночных мутаций, `begin/commit/rollback/renew/get_transaction_status/revoke_write_lease`, TTL + `renew_on_use` + `max_lifetime`, ленивое истечение, идемпотентные commit/rollback, `TRANSACTION_ACTIVE`/`WRITE_LEASE_HELD`/`TRANSACTION_NOT_OWNER`/`TRANSACTION_EXPIRED`/`LEASE_REVOKED`/`REVISION_CONFLICT`, staged-чтение и staged-preview владельцем.
- **Документ, запросы, мутации** — `create/close_document`, workspace/capabilities/roots-заготовка; запросы info/structure/canvas/layers/layer_info/pixel/selection/timeline/animation_info/frame_info/palette(s)/artifact(s) с курсорами (`cs:`, `l:`, `li:`, `o:`, `h:`); мутации слоёв (дерево, clipping, lock/unlock, подтверждения), рисования (`draw_pixel/line/rectangle/ellipse/polygon/polyline`, `fill_area`, `erase_area`, `move_layer_content`, `sample_color`), выделения (`create/clear/invert/move_selection`, `delete_selection_content`), кадров/тегов/палитр — всё через `DocumentMutator`.
- **`core::tools`** — геометрия (Bresenham, pixel-perfect, rectangle/ellipse/polygon runs, flood fill), `Ink::{Normal,Copy}`, `Brush` (square/circle/pixel, 1..=64), `ToolRegistry::builtin()` (12 инструментов, JSON-schema-подобные дескрипторы, `catalog_version: "1.0"`), `ToolSession`/`PointerEvent`/`ToolPreview`/`ToolChangeSet`; в ядре добавлен `DocumentMutator::set_cel_content_with_delta` и JSON-хелперы.
- **`apply_operations` и задачи** — атомарный план (одна запись Undo; ошибка → откат с `operation_index`/`completed_count`/`rolled_back`; присоединение к явной TX), `atomic=false` (по одной TX на операцию, `stop_on_error`), `background=true` (синхронный in-process baseline + `TaskRecord`, `get_task_status/list_tasks/cancel_task`).
- **Preview/Render и артефакты** — детерминированный PNG RGBA8 (реальный DEFLATE через `pixora-core`, Stage 9) в `pixora-app`; цели document/frame/layer/region/spritesheet, `scale`/`max_width`/`max_height`, `effective_scale`, `truncated`, байтовый лимит с ×2-даунскейлом, checker 8×8 в итоговых координатах, onion skin, staged-preview, Artifact Store с TTL и лимитом.
- **События и интерактивные сессии** — bounded EventBus, `subscribe/unsubscribe/poll_events`, фильтры, `seq`, `resync_required`; `begin_tool_session/tool_pointer/tool_end/tool_cancel` с трансляцией жестов в примитивы (общая история/parity), read-only `zoom`/`eyedropper` без lease, откат при отмене/ошибке/TTL; `ArtifactCreated`/`DocumentCommitted`/`UndoRedoApplied` и др. события с `dirty`.
- **Проверки** — **262 passed, 0 failed, 4 ignored** (`cargo test --workspace --all-targets --locked`); `fmt`/`clippy -D warnings`/`doc` зелёные; `pixora-archtests` **7/7**; 5 golden PNG P3 (`crates/pixora-app/tests/goldens/p3_*.png`); ручные ignored-бенчмарки B4/B6 (`p3_benchmarks`); подробности, отклонения и наблюдения — в [`P3_CORE_REPORT.md`](Documentation/Implementation/P3_CORE_REPORT.md) и [`IADR-0004`](Documentation/Implementation/adr/IADR-0004-p3-application-api-decisions.md).

## Что добавлено в P4

- **`pixora-mcp` (Adapter layer, lib + bin `pixora-mcp`)** — тонкий stateless MCP-адаптер поверх `PixoraApp::execute`: normal-зависимости только `pixora-app` + `pixora-observability`, dev — `pixora-testkit`, без внешних крейтов и `unsafe`; archtests 9/9 (добавлены правила зависимостей и чистоты исходников адаптера). Каждый инструмент — одна операция API; геометрии, рендера, истории и файловой логики в адаптере нет.
- **CLI и профили:** `--transport stdio`, `--headless` (встроенный in-memory AppHost; режим по умолчанию), `--profile viewer|editor|exporter|admin` (`artist` — legacy-алиас `editor`), `--read-only`, `--workspace <dir>` (метка до P6), `--log-level`, `--version`, `--help`; `--attach`/`--instance`/`--legacy-compat`/не-stdio транспорт → ошибка exit 2; EOF → exit 0. Профили только сужают scopes (`viewer` — `documents:read`; `editor`/`artist`/`admin` — read/create/write/export; `exporter` — read/export; `--read-only` → read); `lease:revoke` не выдаётся; principal `mcp_<profile>`, в attached-режиме capability-токен и scopes проверяются сервером.
- **Протокол `2026-07-28`:** newline-delimited JSON-RPC stdio (stdout — только протокол, структурированные JSON-логи — в stderr, лимит строки 1 MiB) и `MemoryTransport`; `_meta` (`protocolVersion` обязателен везде, кроме bootstrap `server/discover`; `clientInfo`, `clientCapabilities`, `progressToken`), `server/discover`, `ping`, `tools/list` (пагинация, курсоры, `cacheScope`, `ttlMs`, фильтрация по scopes), `tools/call` (`resultType: "complete"`, `content`, `structuredContent`, `isError`, ошибки protocol vs tool), `notifications/progress`, `notifications/cancelled`, `initialize` → `-32601`.
- **Каталог вертикального среза (22 инструмента):** `create_document`, `get_document_info`, `get_document_structure`, `get_canvas_info`, `create_layer`, `delete_layer`, `draw_pixel`, `draw_line`, `draw_rectangle`, `fill_area`, `erase_area`, `create_frame`, `duplicate_frame`, `undo`, `redo`, `begin_transaction`, `commit_transaction`, `rollback_transaction`, `get_document_preview`, `apply_operations`, `get_task_status`, `cancel_task`; строгие JSON Schema 2020-12 subset (`$defs`, `additionalProperties: false`, общий `outputSchema`), destructive — `delete_layer`/`erase_area`, task-capable — `apply_operations`.
- **Preview:** `get_document_preview` → `content = [image/png (base64), text JSON, resource_link pixora://artifacts/art_…]`; `structuredContent` без дублирования `preview.bytes_base64`; staged-preview по `transaction_id`; PNG детерминирован и совпадает с артефактом.
- **MRTR-подтверждения:** политики `Elicitation` (по умолчанию), `ExplicitArg`, `Deny`, `Disabled`; stateless HMAC-SHA256 `requestState` (привязка principal/tool/args-digest/TTL, per-instance секрет, одноразовый nonce при accept; повтор → `CONFIRMATION_STATE_INVALID`/`replayed_state`), `input_required` с `elicitation/create`, accept/decline/cancel, истечение → свежий токен, `confirm=true` не обходит `Elicitation`.
- **Tasks extension и progress:** `apply_operations(background=true)` + `clientCapabilities.extensions["io.modelcontextprotocol/tasks"]` → `CreateTaskResult` (`resultType: "task"`), `tasks/get` (вложенный `CallToolResult`/ошибка), `tasks/cancel`/`tasks/update` (ack), без capability — принудительно синхронный вызов; `notifications/progress` перед финальным ответом; `notifications/cancelled` закрывает подписку (`unsubscribe`).
- **Resources, подписки, промпты (P4-срез; актуальные счётчики — Stage 6):** `resources/list` (workspace, 7 ресурсов на документ, 6 alias’ов `pixora://document/current…`, артефакты; курсоры/`ttlMs`/`cacheScope`), `resources/templates/list` (8 шаблонов), `resources/read` (JSON `text`, PNG `blob`, preview-query `frame_index/scale/max_width/max_height`; коды `RESOURCE_NOT_FOUND`/`FRAME_NOT_FOUND`/`LIMIT_EXCEEDED`/`INVALID_URI`); `subscriptions/listen` (первым — `notifications/subscriptions/acknowledged` с `_meta.subscriptionId`, только `resourcesListChanged`/`resourceSubscriptions`, лимиты, `notifications/resources/list_changed|updated`); 6 статических промптов (`prompts/list|get`, валидация аргументов/дефолтов/диапазонов).
- **Исправление ядра:** `Change::RemoveLayer` теперь уплотняет `order` оставшихся siblings (`reordered_siblings`, apply/revert, undo восстанавливает `0,1,2`); регрессионный тест `p2_history` — найден при MRTR-тестировании `delete_layer` среднего из трёх слоёв.
- **Проверки:** **287 passed, 0 failed, 5 ignored** (`cargo test --workspace --all-targets --locked`); `fmt`/`clippy -D warnings`/`doc` зелёные; `pixora-archtests` **9/9**; `pixora-mcp` — 22 passed + 1 ignored (`p4_protocol` 3, `p4_security` 4, `p4_tasks` 3, `p4_resources` 3, `p4_stdio` 2, `p4_parity` 1, unit 6) + `p4_benchmarks` (ignored, B16); подробности, ограничения и числа B16 — в [`P4_CORE_REPORT.md`](Documentation/Implementation/P4_CORE_REPORT.md) и [`IADR-0005`](Documentation/Implementation/adr/IADR-0005-p4-mcp-vertical-slice-decisions.md).

## Что добавлено в P5

- **Tool Engine (все 12 инструментов через `ToolSession`)** — `pencil`, `eraser`, `eyedropper`, `paint_bucket`, `line`, `rectangle`, `filled_rectangle`, `ellipse`, `filled_ellipse`, `selection`, `move` (`cel`/`pixels`), `zoom`→`ViewIntent`; плоские и вложенные pointer-события (`down/move/up/cancel`), начальный `pointer` в `begin_tool_session`, проверка порядка, `pressure` 0..1, модификаторы `shift`/`angle_snap` (45°), live-preview с derived primitive, отмена/rollback/lease, read-only zoom/eyedropper без lease. `derive_primitive` переиспользует программные mutation-операции — parity по пикселям в RGBA/Indexed/Grayscale; поддержаны `Ink::{Normal,Copy}`, `opacity`, кисти square/circle/pixel (1..=64). Интерактивный eraser переведён на свободный штрих и новую API-операцию `erase_stroke` (в `OPERATIONS`/`get_capabilities`); consecutive-дубли координат схлопываются, `shape` выделения не конфликтует с формой кисти.
- **Анимация (`pixora-core::animation`)** — `Timeline`, `PlaybackMode::{Once,Loop,LoopTag,AllFrames}`, `PlaybackPlan` (направления/повторы, ping-pong без дублей границ, авто-выбор тега по специфичности), `PlaybackSession` (монотонные часы `Clock`, скорость 0.05..=16, пауза/шаг/стоп, catch-up коалесинг, синхронизация таймлайна с сравнением `FrameId`), `neighbor_frames`/`FrameNavigator` (общий источник для onion skin), `export_sequence` (тайминги GIF/листа, предупреждения).
- **Playback API и ViewState** — `playback_play` (`mode`, `tag_id`, `speed`, `start_frame_id`/`start_frame_index`, `subtags`→`UNSUPPORTED_PARAMETER`, resume из `Paused`, конфликт при `Playing`), `playback_pause`, `playback_stop`, `playback_step`, `playback_set_speed`, `playback_set_loop_mode`, `get_playback_state` (события `frame_changed`/`state_changed`/`finished` в ответах), `apply_view_intent` (zoom factor/delta/set/fit/pan, clamp 0.05..=64); runtime/ViewState привязаны к контексту и очищаются при закрытии документа/истечении TTL; `context.active_frame_id` синхронизируется с playback.
- **Frame ops/теги/linked cels** — покрыты `create/duplicate/delete/reorder_frames`, `set_frame_duration(s)` (`all`/`range`/`items`), `create/update/delete_animation_tag`, `get_timeline`/`get_animation_info`/`get_frame_info`; исправлены copy-режимы `duplicate_frame`/`create_frame` (новый cel получает `ContentId` CoW-копии), linked cels разделяют только `ContentId` с CoW-разрывом только целевого cel’а, `continuous` слои дают linked cels в `duplicate_frame(mode=auto)`.
- **Кэш рендера и `get_render_tiles`** — `PreviewTileCache` (отдельный budget/TTL 5000 мс, LRU, deps по всем кадрам для onion fail-safe, stats), `scene_token` (FNV-1a), `preview_options_hash`/`preview_token`, onion-рендер через preview-кэш без загрязнения scene-кэша; `get_render_tiles` (tiles ≤256 или region, `options`, staged overlay без записи в кэш, `scene_token`/`render_token`, `cache{scene,preview}`, `rgba_base64`), `render_cache_stats/limits`; committed-preview идёт через `RenderService`.
- **Проверки** — **312 passed, 0 failed, 6 ignored** (`cargo test --workspace --all-targets --locked`); `fmt`/`clippy -D warnings`/`doc` зелёные; `pixora-archtests` **9/9**; `pixora-mcp` — **22 passed + 1 ignored** (срез P4 не расширялся, все `p4_*` зелёные); новые тесты: core `p5_animation` 6 + `p5_render_cache` 3; app `p5_render_api` 2, `p5_tools` 6, `p5_animation_api` 5, `p5_goldens` 3 (5 новых golden PNG `p5_*.png`); обновлены P3 parity eraser и golden `p3_spritesheet_frames.png`; ручные ignored-бенчмарки B5/B7/B9/B11 (`p5_benchmarks`, 15 замеров); подробности, ограничения и числа — в [`P5_CORE_REPORT.md`](Documentation/Implementation/P5_CORE_REPORT.md) и [`IADR-0006`](Documentation/Implementation/adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md).

## Что добавлено в P6

- **`pixora-core::formats` (dependency-free, без `unsafe`):**
  - `compression` — CRC32C/CRC32-IEEE/Adler32, детерминированный zlib-writer (LZ77 + fixed/dynamic Huffman DEFLATE, выбор наименьшего из stored/fixed/dynamic, RFC 1950; Stage 9) и полный inflate-reader (stored/fixed/dynamic Huffman) с лимитом вывода (`LIMIT_EXCEEDED`); проверен на реальных потоках `sample.aseprite`.
  - `pixora` — `.pixora` v1.0: Header/Chunk records/TOC/Footer, CRC32C хранимого и распакованного payload, raw/zlib, чанки `META`/`DOCM`/`PLTE`/`PIXL` (тайлы 64×64, `empty_value`, только присутствующие тайлы, `pixelHash`)/`THMB`/`PREV`/`EXTN`; `DOCM` = канонический JSON `ModelIr` с палитрами в `PLTE`; строгий reader (границы/CRC/дубликаты/синглтоны/`tile_size`/`present_count`/PLTE-ссылки/неизвестные чанки/будущие версии); recovery-скан чанков при повреждённых TOC/footer с заменой недоступных `PIXL` пустым контентом (`RECOVERY_PARTIAL`/`CHUNK_CRC_MISMATCH`/`CONTENT_MISSING`); `MigrationRegistry` с миграцией `documentFormat 0→1` (`FORMAT_MIGRATED`); writer детерминирован (golden-байты `p6_fixture_rgba.pixora` / `p6_fixture_indexed.pixora`).
  - `png` — reader color types 0/2/3/4/6, bit depth 1/2/4/8/16 (16-bit → 8-bit с округлением), Adam7 interlace, все 5 фильтров, `tRNS` (сравнение по исходной глубине), `tEXt`, CRC/лимиты/ошибки; writer RGBA8/RGB8/Indexed8+tRNS/Gray/GrayA8 (filter 0, DEFLATE).
  - `palette_codecs` — GPL/ACT/JASC-PAL/RIFF PAL/COL/HEX, probe по magic/расширению, round-trip, loss-warnings (`ALPHA_DROPPED`/`PALETTE_NAMES_DROPPED`), лимит 256.
  - `spritesheet` — `horizontal`/`vertical`/`rows`/`columns`/`packed` (детерминированный shelf), padding/trim/extrude/scale/power_of_two/background/ignore_empty, JSON `hash`/`array` (`frames`, `meta.frameTags/layers/size/scale/format/image`).
  - `gif` — GIF89a export: точная палитра при ≤ `max_colors` или median cut + `COLORS_REDUCED`, `auto`/`global`/`per_frame`, прозрачность (alpha<128), disposal 2/1, `NETSCAPE2.0` loop 0..65535, задержки `clamp(round(ms/10),1,65535)` + `GIF_DELAY_ROUNDED`, LZW-кодер/декодер; **импорт** animated GIF через `parse_gif_with_limits` (GIF87a/89a, global/local palette, transparency, frame rects, disposal 0–3, interlaced 4-pass, лимиты кадров/пикселей) и `DecodedGif::frame_rgba` (композитинг RGBA8-кадров).
  - `ase` — ASE import/export RGBA/Grayscale/Indexed, слои/группы (`child_level`), флаги/blend/UUID, raw/linked/zlib/tilemap cels (linked наследует placement/opacity цели; writer линкует только идентичные слой+контент+placement), палитры `0x2019` и старые `0x0004`/`0x0011` по кадрам, теги `0x2018`, user data `0x2020`, color profile `0x2007`, rawChunks для slices/tilesets/external/ICC; опции `keep_groups`/`import_tilemaps`/`preserve_indexed`/`allow_partial`/`skip_unsupported_layers`; проверен на `sample.aseprite`.
- **FileService и API (`pixora-app`):**
  - `files.rs` — `WorkspaceRoot`, относительные POSIX-пути, root-jail с canonicalize и проверкой симлинков, `read_file_limited` (`max_file_bytes`), `write_files_atomic` (temp в том же каталоге + backup/rollback, проверка `FILE_EXISTS` до записи, парная атомарная запись), FNV-1a fingerprint диска, `roots_json` без абсолютных путей; `PixoraApp::set_workspace_root`/`add_workspace_root`/`clear_workspace_roots`.
  - `ops_files.rs` — `open_document` (probe `.pixora`/PNG/GIF/ASE; прочее → `FORMAT_UNSUPPORTED`; PNG/ASE/`.pixora` → `ModelIr`+`ContentStore`, GIF → `gif_to_model` с анимированными RGBA8-кадрами/длительностями/`GIF_FRAME_DELAY_DEFAULT`/metadata.gif; remap всех ID, пересборка буферов в единую `TileArena`, валидация, `mark_saved`; `already_open`, `FILE_CHANGED_ON_DISK`, `allow_partial`/recovery, `bind_context`, события `DocumentOpened`/`WorkspaceChanged`), `save_document`/`save_document_as` (`.pixora`, `compression_level` 0..9, `include_thumbnails`/`include_preview`/`include_extn`, overwrite/self-overwrite, внешние изменения, `saved_revision`, событие `DocumentSaved`), `import_palette` (`new`/`replace_active`, probe, свободный кадр, `PALETTE_INDEX_REMAP_REQUIRED` для indexed, имена записей), `export_palette` (файл/артефакт), `list_roots`; `close_document(save=true)` сохраняет документ; `get_document_info.saved.saved_revision` заполняется.
  - `ops_export.rs` — `export_png` (artifact/file, frame/region/scale/background, `rgba`/`rgb` + `TRANSPARENCY_DROPPED`, `grayscale` + `HUE_LOST`, `indexed` только для точного индексированного композита иначе `UNSUPPORTED_COLOR_MODE`, `auto` → RGBA8), `export_gif` (выбор кадров tag/frame_ids/frame_indices, направления/повторы тегов, `loop`, `scale`, `background`, палитры/квантование, лимит `max_gif_frames`), `export_spritesheet` (раскладки, padding/trim/extrude/scale/POT/background, `layer_id`, tag/frames-фильтры, JSON hash/array, artifact-bundle или атомарная пара файлов), `export_json_metadata` (схема 1.0, флаги, pretty/compact, лимиты), `export_ase` (roundtrip через `open_document`, резерв селекторов кадров → `UNSUPPORTED_PARAMETER`); все экспорты читают только committed snapshot и требуют scope `export`.
  - `get_capabilities.operations` дополнен `open_document`, `save_document`, `save_document_as`, `export_png/gif/spritesheet/json_metadata/ase/palette`, `import_palette`; MCP-срез P4 (22 инструмента) не расширялся и остался зелёным.
- **Тесты, golden, fuzz и бенчмарки:** core `p6_formats` (18), `p6_pixora` (14), `p6_ase` (11); app `p6_files` (9), `p6_export` (11); golden `.pixora` (`p6_fixture_rgba.pixora` 2 188 Б, `p6_fixture_indexed.pixora` 2 087 Б после Stage 9; исторически 20 936/8 727 Б); детерминированный SplitMix64-fuzz для `.pixora`/PNG/GIF/ASE/палитр; ручные ignored-бенчмарки B1/B2/B3/B13 (`p6_benchmarks`, 15 замеров); **375 passed, 0 failed, 7 ignored**, archtests **9/9**, `pixora-mcp` — 22 passed + 1 ignored. Подробности и числа — в [`P6_CORE_REPORT.md`](Documentation/Implementation/P6_CORE_REPORT.md) и [`IADR-0007`](Documentation/Implementation/adr/IADR-0007-p6-file-format-engine-decisions.md).

## Что добавлено в P7

- **Полный каталог 68 инструментов** (`pixora-mcp/src/catalog.rs`): 59 инструментов v1.0 в порядке `14_MCP_TOOLS_SPECIFICATION.md` (`TOOL_ORDER`, `CATALOG_VERSION="p7-full-1"`), плюс post-1.0 `draw_pixels`, `import_image`, `outline_region`, `transform_region`; строгие JSON Schema 2020-12 с общими `$defs` (`Direction`, `task_id` у `begin_transaction`/`apply_operations`, `confirm` у условно-destructive), `outputSchema`, аннотации; фильтрация профилями: `viewer`/`--read-only` — 14 read-only, `artist` — 63, `exporter` — 19 (14 read + 5 `export_*`); пагинация `tools/list` 50/100 с `ttlMs`/`cacheScope`.
- **Подтверждения (MRTR + политики):** статические destructive (`delete_layer`, `delete_frame`, `delete_selection_content`, `erase_area`, `remove_palette_color`) и условные (`open_document` с `options.allow_partial`/`recover_partial`, `close_document` с `discard=true`, `save_document`/`export_*` с `overwrite=true`); `confirm=true` не обходит `elicitation`; `explicit_arg` (включая `close_document` + `discard=true`), `deny`, `disabled`; адаптерные `confirm`/`background_task`/`background` не передаются в API условных инструментов; `open_document.options` валидируется whitelist’ом; `task_id` из аргументов попадает в `OriginMeta`.
- **Rate limit и квоты:** запросы/с (`requests_per_second`) → JSON-RPC `-32000`/`RATE_LIMITED` (`retryable:true`, `retry_after_ms`); категории mutations/exports/previews в минуту → tool execution error `RATE_LIMITED` с деталями (отклонённый вызов не меняет документ); транспортный лимит в HTTP → `429` + `Retry-After`; окна по `app.now_ms()`, счётчики в экземпляре адаптера.
- **Streamable HTTP (`pixora-mcp/src/http.rs`):** `HttpConfig`/`HttpRequest`/`HttpResponse`/`HttpServer`/`handle_http_request`; только `POST /mcp`; JSON или request-scoped SSE (`Accept: text/event-stream`, multi-output с progress, `subscriptions/listen` с ack и освобождением подписки); bearer constant-time (исключение — `server/discover` без токена), `Host`/`Origin` только loopback или явный allowlist, без CORS; проверка `MCP-Protocol-Version`/`Mcp-Method`/`Mcp-Name`; запрет `Mcp-Session-Id`/`Last-Event-ID`/GET; статусы 200/202/400/401/403/404/405/413/415/429/431; `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`; loopback TCP-сервер с таймаутами и лимитами тела/заголовков.
- **CLI и workspace root:** `--transport stdio|http`, `--bind 127.0.0.1|[::1]`, `--port 0..65535`, `PIXORA_MCP_TOKEN` (≥32 символа, только env, не логируется), `--headless`, `--workspace <dir>` реально настраивает writable root через `PixoraApp::set_workspace_root`; `--attach`/`--instance`/`--legacy-compat 2025-11-25` явно отклоняются (см. ограничения).
- **Archtest:** `std::net` разрешён только в `crates/pixora-mcp/src/http.rs`; запреты `pixora-core`, `std::fs`, `std::process::Command` и границы зависимостей крейтов сохранены (`pixora-archtests` 9/9 на момент P7; после P8 — 11/11).
- **Тесты и B16:** `p7_catalog` (4: docs-as-code `14`/`15`, профили, пагинация), `p7_parity` (1: все 68 инструментов MCP ↔ API), `p7_security` (7: условные/статические подтверждения и политики, rate limits, path traversal/root-jail, scopes, prompt injection), `p7_http` (5: auth/заголовки/ошибки/SSE/429, реальный TCP, реальный процесс CLI HTTP), `p7_benchmarks` (ignored B16: direct API vs stdio vs HTTP, `tools/list` 59); обновлены `p4_protocol`/`p4_stdio`; **393 passed, 0 failed, 8 ignored**, `pixora-mcp` — 40 passed + 2 ignored. Числа B16 и ограничения — в [`P7_CORE_REPORT.md`](Documentation/Implementation/P7_CORE_REPORT.md) §5–6 и [`IADR-0008`](Documentation/Implementation/adr/IADR-0008-p7-full-mcp-decisions.md).

## Что добавлено в P8

- **`pixora-desktop` (границы):** новый workspace-крейт (`lib` + bin `pixora-desktop`), зависит только от `pixora-app` + `pixora-observability` (dev — `pixora-testkit`), без внешних крейтов, `unsafe`, `pixora-core`/`pixora-mcp` и `std::process::Command` в `src`; archtests +2 (11/11).
- **Application Shell + reducer:** `DesktopApp` поверх `PixoraApp` (ui-principal `ui_desktop`, подписка на события, tasks/playback polling); `UiState`/`UiSettings`/`ViewState`/`ToolOptions`/`DocumentTab`/`Toast`/`DialogState`/`AiState`/`QueryCounters`; `load_document` + инкрементальный `refresh_after_commit` (пиксельные коммиты не перечитывают layers/timeline, структурные/метаданные/теги обновляют нужные панели, `TransactionCommitted` без `dirty` дедуплицируется по ревизии); каталог команд и шорткаты (12 инструментов + меню/история/playback), тосты с локализацией ошибок по кодам, стартовый экран и File Browser по workspace roots.
- **Canvas View (CPU):** `TileCache` (клиентский LRU 24 МиБ, ключ с render-token, инвалидация document/frame/region, `retain_frames`, stats); `compose_viewport` (checkerboard, source-over nearest-neighbor, сетка, пунктирное выделение, ToolPreview, курсор кисти, AI staged-рамка); PNG через `encode_png_rgba`; `render_canvas` с протоколом `tiles_valid` (pan/zoom по кэшу — 0 вызовов `get_render_tiles`; после событий — probe одного тайла; pan в новые тайлы — только недостающие); SPA учитывает `devicePixelRatio`.
- **Input System + инструменты:** pointer down/move/up/cancel → `begin_tool_session`/`tool_pointer`/`tool_end`/`tool_cancel` для всех 12 инструментов; Tool Options (size/opacity/ink/brush shape/selection op/move mode/tolerance/contiguous/sample merged); eyedropper обновляет FG; zoom сохраняет точку под якорем и вызывает `apply_view_intent`; Escape/`pointer_cancel` откатывают жест.
- **Панели и диалоги:** Layers (create image/group, select, rename, visibility, lock, opacity, blend, move, delete с подтверждением), Timeline (frames create/duplicate/delete/duration/select, теги create/update/delete, cel-сетка, playback play/pause/stop/step/speed/mode, onion skin в `get_render_tiles`), Palette (свотчи, FG/BG, swap, add/set/remove, create palette), Properties, Status Bar; диалоги new/open/save-as/export (PNG/GIF/Sprite Sheet/JSON/ASE + preview)/settings/confirm/recovery (пустой журнал v1.0); темы dark/light/system + high contrast + reduce motion; ru/en; aria/focus.
- **AI Activity/lease/takeover/staged preview:** lease читается из `get_document_info.lease.holder`; при AI lease редактирование/undo/redo/save блокируются `WRITE_LEASE_HELD` (retryable, с локализованным тостом), баннер и кнопки Take over / Staged preview / Undo AI; `takeover` → `revoke_write_lease` (`LEASE_REVOKED` для агента); staged preview — через новый `PixoraApp::read_view_scoped` + `include_staged=true` только для `PrincipalKind::Ui` (read-only; owner-only запись и `TRANSACTION_NOT_OWNER` для MCP сохранены), staged-тайлы и magenta-рамка на Canvas; `undo_ai` только для верхней записи `origin.kind="mcp"`; `cancel_task`/`ai.stop_task`, recent AI actions, сброс staged при commit/rollback/expiry/takeover.
- **Loopback web-shell + CLI:** `WebServer` только `127.0.0.1`/`[::1]`; `Host`/`Origin` только loopback; `/api/*` только POST с ровно одним `X-Pixora-Token` (constant-time, токен в `#token=...` fragment, query игнорируется); лимиты тела/заголовков; статусы 200/204/400/401/403/404/405/413/415/431; `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`, без CORS; встроенная SPA `app.html` (canvas `<img>`, панели, модальные диалоги, polling); CLI `pixora-desktop [--workspace] [--bind] [--port] [--token] [--log-level] [--version] [--help]`.
- **Тесты, golden, B10/B12:** `pixora-desktop` — 24 passed + 1 ignored (`web.rs` 2, `p8_shell` 6, `p8_canvas` 4, `p8_tools_parity` 4, `p8_ai_activity` 2, `p8_dialogs_web` 3, `p8_goldens` 3, `p8_benchmarks` ignored); golden PNG `p8_canvas_scene.png`, `p8_canvas_overlays.png`, `p8_canvas_ai_staged.png`; B10/B12 smoke-числа — в [`P8_CORE_REPORT.md`](Documentation/Implementation/P8_CORE_REPORT.md) §6; всего по workspace **419 passed, 0 failed, 9 ignored**, archtests **11/11**, `scripts/check.ps1` — **All checks passed**. Краткое руководство — [`P8_USER_GUIDE.md`](Documentation/Implementation/P8_USER_GUIDE.md), решения/ограничения — [`IADR-0009`](Documentation/Implementation/adr/IADR-0009-p8-desktop-ui-decisions.md).

## Что добавлено в P9

- **Attached AppHost RPC (Desktop ↔ MCP):** новый `crates/pixora-desktop/src/attached_rpc.rs` — loopback-only (`127.0.0.1:0`) JSON-lines TCP endpoint, discovery-файл `pixora-attach/1` в `<temp>/pixora-desktop/instances` (override `PIXORA_DESKTOP_INSTANCE_DIR`) с capability-токенами профилей `viewer`/`editor`/`exporter`/`admin` в приватном discovery-файле (`0700`/`0600` или owner-only DACL, атомарная запись, удаление при `Drop`), запросы `{id, token, action:"now"|"execute", operation?, params?, options?}` / ответы `{id, ok, result?|error?, server_time_ms}`; принимаются только principal `kind="mcp"`; сервер сам выводит `principal.id = mcp_<profile>` и scopes из capability-токена (клиент может только сузить scopes; расширение/`lease:revoke` → `PERMISSION_DENIED`), токен сравнивается constant-time (неверный → `UNAUTHORIZED`), лимит строки 16 МиБ, таймауты 60 с. `WebServer::bind_with_options`/`bind_loopback_with_attached` + `attached_info()`; `DesktopApp::set_mcp_attach_info` кладёт в snapshot безопасный `mcp_attach {enabled, protocol, instance_id, endpoint, attach_command}` без токена; SPA Settings показывает Attached AppHost; CLI Desktop включает attached RPC по умолчанию (`--no-mcp-attach` отключает) и печатает вторую строку `Pixora Desktop MCP attach: pixora-mcp --attach <instance_id>`.
- **`pixora-mcp --attach`:** новый `crates/pixora-mcp/src/attached.rs` — `AttachedClient`/`AttachedInstance`, resolution `auto`/`latest`/instance id/путь к discovery JSON, проверка приватности discovery-файла/loopback-адреса/протокола/размера файла, выбор capability-токена по `--profile` (`artist` → `editor`), handshake `now`, сериализация `CallOptions` (`principal`, `origin`, `transaction_id`, `expected_revision`, `idempotency_key`, `context_id`, `timeout_ms`), ленивое подключение и автопереподключение (`AttachedClient::lazy` для CLI: старт без запущенного Desktop, параллельный опрос кандидатов с коротким loopback-таймаутом, пропуск stale discovery, переподключение к новому экземпляру после перезапуска Desktop), при недоступности/обрыве — API-envelope `ATTACHED_UNAVAILABLE` (`retryable:true`, `details.reason=desktop_unavailable|connection_lost`, `hint`, `discovery_dir`, `attach_reference`) вместо завершения процесса; `McpServer` хранит backend `Local(Box<PixoraApp>) | Attached(Box<AttachedClient>)` (`attached_with_logger`/`attached_with_secret_and_logger`/`is_attached`, `app()`/`app_mut()` только для локального); CLI `--attach <instance-id|auto|discovery.json>` и алиас `--instance`, конфликты с `--headless`/`--workspace` отклоняются, в `server_started` логируются `attached=true`, `attach_reference`, `attached_connected` и `instance_id` (если подключено) без токена. Archtest-исключения: `std::net` в `pixora-mcp/src/http.rs` + `attached.rs`, `std::fs` только в `attached.rs`; остальные запреты и границы крейтов сохранены.
- **Crash-recovery journal:** `HistoryEngine::mark_unsaved()` в ядре; `crates/pixora-app/src/recovery.rs` + хуки в `app.rs`/`ops_transactions.rs`/`ops_files.rs`/`ops_document.rs`: `PixoraApp::enable_recovery_journal(dir)` (по умолчанию выключен для embedded, включён в CLI Desktop), атомарные `<doc_id>.pixora`-снимок (без preview/thumbnail, с EXTN) + `<doc_id>.json` sidecar на каждый commit/undo/redo при `is_modified()`, удаление записи при save/close/discard/undo к сохранённому baseline, очистка `*.tmp`; операции `recovery_list`/`recovery_restore`/`recovery_discard` (в `OPERATIONS`/`get_capabilities`), валидация `entry_id` `[A-Za-z0-9_-]{1,128}` (path traversal → `INVALID_ARGUMENT`), restore создаёт новый unsaved-документ (`saved_revision=null`, свежая история, без привязки к файлу; исходный файл не перезаписывается) и заменяет старую запись новой под новым `document_id`. Desktop: `enable_recovery_journal`/`recovery_enabled`/`recovery_list`/`recovery_restore`/`recovery_discard`, поле `recovery` в snapshot, web endpoints `recovery/list|restore|discard`, диалог **Recovery** (кнопка **Help** в меню) со списком записей и кнопками Restore/Discard (i18n `dialog.recovery_title`, `action.restore`, `action.discard`), CLI `--recovery-dir`/`PIXORA_RECOVERY_DIR` (по умолчанию `<temp>/pixora-desktop/recovery`).
- **Приёмка S01–S28 и тесты:** [`P9_ACCEPTANCE_MATRIX.md`](Documentation/Implementation/P9_ACCEPTANCE_MATRIX.md) — 28/28 сценариев с явным маппингом на тесты/наборы; новые наборы: `p9_acceptance.rs` (6: S01, S02, S06, S22, S25, S26), `p9_recovery.rs` (2), `p9_soak.rs` (1: 350 детерминированных шагов draw/undo/redo против эталонной модели + save/reopen), `p9_attached.rs` (3: реальный процесс `pixora-mcp --attach` с mock AppHost + ленивый старт без Desktop, автопереподключение после перезапуска и пропуск stale discovery, выбор viewer-токена и отказ небезопасному discovery), `p9_hardening.rs` (1: кэш `tools/list`), `p9_attached_rpc.rs` (2: приватный discovery/токены/principal/shared state/cleanup + capability-профили без эскалации scopes), `p9_recovery_ui.rs` (1: Desktop recovery restore/discard/render); обновлён `p4_stdio.rs`; выполнен ручной E2E на реальных процессах Desktop + `pixora-mcp --attach auto` (создание документа, lease/`WRITE_LEASE_HELD` в UI, takeover через web API, `LEASE_REVOKED` для агента, новый commit с общей ревизией, save в workspace root).
- **Производительность (B10, B16):** `compose_viewport` предвычисляет nearest-neighbor колонки/строки на тайл и использует быстрый путь source-over для `alpha=255` (golden-пиксели не изменились); в debug-профиле compose 512×512 с оверлеями 37.8→29.6 мс (−22%), cached pan 33.2→29.0 мс (−13%), cached zoom 38.7→28.6 мс (−26%); B12 (preview 35.99 мс, export PNG 40.82 мс, staged preview 79.48 мс) не менялся. `McpServer::tools_list_cache` кэширует страницы `tools/list` по `(scope_hash, cursor)` без кэширования ошибок курсора. Числа и остаточные ограничения — в [`P9_CORE_REPORT.md`](Documentation/Implementation/P9_CORE_REPORT.md) §1.4/§5.
- **Поставка и документация:** `scripts/package.ps1` и `scripts/package.sh` собирают `dist/pixora-<version>-<os>-<arch>/` (`pixora-desktop`, `pixora-mcp`, README, P8_USER_GUIDE, P9_RELEASE_GUIDE, P9_CORE_REPORT, IADR-0010, `SHA256SUMS.txt`) и проверяют `--version` упакованных бинарей; собраны `P9_PLAN.md`, `P9_CORE_REPORT.md`, `P9_ACCEPTANCE_MATRIX.md`, `P9_RELEASE_GUIDE.md`, `IADR-0010`; обновлены `P8_USER_GUIDE.md`, [`Documentation/Implementation/README.md`](Documentation/Implementation/README.md) и этот README. Итоговые проверки: **432 passed, 0 failed, 9 ignored** (`cargo test --workspace --all-targets --locked`), `fmt`/`clippy -D warnings`/`doc`/`scripts/check.ps1` зелёные, archtests **11/11**, packaging smoke и `SHA256SUMS.txt` проверены.

## Что добавлено в P10 (post-1.0)

- **Нативное окно ОС (`pixora-desktop-native`):** новый адаптерный крейт `crates/pixora-adapter-native` на `wry 0.58` + `tao 0.38` (Windows WebView2, macOS WKWebView, Linux WebKitGTK через `build_gtk`) поверх существующего `pixora-desktop`: создаёт `DesktopApp`/`WebServer` (loopback, attached RPC, recovery journal), поднимает сервер в фоновом потоке (`WebServer::serve_until(stop)`), открывает окно «Pixora Desktop» (1440×900, минимум 800×600) с SPA внутри нативного WebView; навигация ограничена origin loopback-сервера и `about:blank`, новые окна запрещены, autofill/hotkeys zoom отключены; закрытие окна останавливает сервер и штатно удаляет discovery-файл attached RPC. CLI: `--workspace`, `--bind`, `--port`, `--token`, `--no-mcp-attach`, `--recovery-dir`, `--version`, `--help`. Внешние зависимости изолированы в `pixora-adapter-native`; `pixora-core`/`pixora-app`/`pixora-mcp`/`pixora-desktop` остаются без внешних крейтов, `#![forbid(unsafe_code)]` сохранён во всех собственных крейтах. Archtest `native_crate_isolates_external_window_deps_and_stays_safe` (archtests **12/12**); 6 unit-тестов в `pixora-adapter-native`. Ручная проверка Windows: окно открывается (WebView2-процессы запущены), `GET /` → `HTTP 200`, закрытие окна → exit 0 и удаление discovery-файла. Решения — [`IADR-0012`](Documentation/Implementation/adr/IADR-0012-p10-native-window-adapter.md).
- **App-mode окно (`pixora-desktop --app-window`):** `crates/pixora-desktop/src/app_window.rs` — поиск Chromium (Edge → Chrome → Chromium; `PIXORA_DESKTOP_BROWSER`, `PIXORA_DESKTOP_APP_PROFILE_DIR`) и запуск `--app=<loopback-url>` с выделенным профилем; fallback с предупреждением, если браузер не найден; без флага поведение 1.0 не меняется. Archtest разрешает `process::Command` только в `app_window.rs`; тесты `p10_app_window.rs` (3) + unit (3).
- **Проверки и поставка:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **442 passed, 0 failed, 9 ignored** (63 сьюта); archtests **12/12**; `cargo doc` без ошибок; CI дополнен установкой Linux WebKitGTK/GTK-пакетов, debug-порогами B10/B12 (Ubuntu) и publish-job для тегов; `scripts/package.ps1`/`package.sh` собирают `pixora-desktop`, `pixora-desktop-native`, `pixora-mcp`, кладут в бандл три бинаря + `P10_PLAN.md`/`IADR-0011`/`IADR-0012` и проверяют `--version` всех трёх; `SHA256SUMS.txt` сверен.

### Pixora 1.1.0 — Creative Studio UI Redesign и UX Polish

- **Creative Studio UI:** тёмная графитовая палитра (`#111318 / #171A22 / #1C202A / #242936`) с фиолетовым акцентом `#9875F5`, семантика success/warning/error, токены геометрии/отступов, единый SVG-набор иконок и анимации 120–180 мс (с `reduce_motion`). Application Bar с меню File / Edit / View / Image / Layer / Animation / Help, статусом документа, Undo/Redo, Command Palette, AI Assistant и настройками; вкладки документов с контекстным меню и прокруткой; левая панель на всю высоту (12 инструментов + динамические Tool Properties, Layers, Palette); Canvas Workspace с плавающим toolbar, zoom-меню и контекстным меню; Inspector с вкладками Документ / Слой / Кадр / Выделение / Инструмент; отдельная панель AI Activity (lease, задачи, прогресс, история, Review changes / Take over / Undo); Timeline с реальными миниатюрами кадров, тегами, cel-сеткой и режимами Compact / Expanded / Collapsed.
- **Workspace Presets и UX-компоненты:** Drawing / Animation / AI Studio (сохраняются в `localStorage`), Command Palette (`Ctrl+K`: команды, инструменты, workspace, панели, настройки; категории, горячие клавиши, disabled-причины), Welcome Screen с реальными недавними документами и миниатюрами, обновлённые диалоги New / Open / Save As / Export / Settings / Recovery / Shortcuts / About, контекстные меню и уведомления, адаптивность до 1024×720 (ru/en).
- **UX-полировка (18 исправлений):** debounce и коалесценция preview-миниатюр (10 быстрых правок в документе с 24 кадрами → 25 preview-запросов вместо 250+); авто-прокрутка Timeline к активному кадру/слою и сохранение скролла Layers/Palette; авто-Fit при первой активации документа; выбор нового кадра при New Frame / Duplicate Frame; 1-based диапазоны тегов; закреплённая кнопка `+` и авто-показ активной вкладки при 13 документах; контекстное меню неактивной вкладки; защита от переполнения длинных имён; отсутствие ложного error-toast при `Ctrl+S` без пути; `exports/` не засоряет Recent; перенос toolbar Timeline на 1024 px.
- **Архитектура:** `pixora-core` и `pixora-app` не изменялись; добавлены только тонкие web-endpoints `layer/duplicate` (обёртка над `duplicate_layer`) и `recent/list` (read-only листинг workspace), а также `modified_ms` в `roots/files`. `scripts/check.ps1` исправлен для Windows PowerShell 5 (native stderr `cargo`/`clippy`).
- **Проверки 1.1.0:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --offline --locked` — **552 passed, 0 failed, 10 ignored**; `p22_browser_smoke` и `p23_ui_redesign` (2) проходят; CDP-валидация: 27/27 проверок пользовательского сценария за 21 клик, сложные состояния 31 слой / 24 кадра / 13 вкладок / 1024×720. Отчёты: [`UI_REDESIGN_AUDIT.md`](Documentation/Implementation/UI_REDESIGN_AUDIT.md), [`UI_REDESIGN_REPORT.md`](Documentation/Implementation/UI_REDESIGN_REPORT.md), [`UX_POLISH_VALIDATION_REPORT.md`](Documentation/Implementation/UX_POLISH_VALIDATION_REPORT.md).
- **Релиз 1.1.0:** `[workspace.package] version = "1.1.0"`, `Cargo.lock` синхронизирован; переносимый бандл `dist/pixora-1.1.0-windows-amd64/` + zip, `SHA256SUMS.txt` (включая `Documentation/Implementation/screenshots/`), release notes — [`RELEASE_NOTES_v1.1.0.md`](Documentation/Implementation/RELEASE_NOTES_v1.1.0.md). GitHub Release `v1.1.0` опубликован с Windows-архивом; тег указывает на `047317c`.

### Post-1.1.0 readiness improvements (main, после релиза v1.1.0)

- **Accessibility-режим:** новый параметр `large_targets` («Крупные области нажатия») увеличивает кнопки, вкладки, tool-grid, swatches, чекбоксы, поля и focus-ring; `high_contrast` получил усиленные токены `muted`/акцента/статусов; добавлены `@media (prefers-contrast: more)` и `@media (prefers-reduced-motion: reduce)`.
- **SPA разделена на встроенные ассеты:** `app.html` (~23 КБ) + `app.css` + восемь `app-*.js` (`i18n`, `core`, `canvas`, `actions`, `menus`, `panels`, `dialogs`, `main`), отдаваемых loopback-сервером с `no-store`/`nosniff` и строгими security-заголовками; без сборщика и внешних запросов.
- **Интерактивный native E2E:** `pixora-desktop-native --smoke` создаёт документ 16×16 через диалог, рисует `filled_rectangle` через tool/pointer API и проверяет красные пиксели canvas в системном WebView (локально Windows WebView2 — `ok`; в CI прошли Windows и Linux Xvfb, macOS — при назначении runner’а).
- **Пороги производительности:** `p8_benchmarks` проверяет debug-бюджеты медианы (300–600 мс) и запускается в Linux CI; локальные медианы 15–76 мс.
- **Release workflow:** добавлены явные `permissions`, `timeout-minutes`, проверка/установка NSIS на Windows и job `publish GitHub Release assets` для тегов `v*` (zip/tar.gz + exe/dmg/deb + `release-archives.sha256`). После мержа PR #18 и повторного запуска `Release bundle` (run #8) успешно собраны все три ОС; к GitHub Release `v1.1.0` прикреплены `pixora-1.1.0-windows-amd64.zip`, `pixora-1.1.0-linux-x86_64.tar.gz`, `pixora-1.1.0-darwin-arm64.tar.gz`, установщики `Pixora-1.1.0-windows-amd64-setup.exe` / `pixora-1.1.0-linux-x86_64.deb` / `pixora-1.1.0-darwin-arm64.dmg` (из run #12 на tag-коде) и `release-archives.sha256` (6 файлов). macOS job в CI (#110) также прошёл, включая интерактивный native `--smoke`.
- **Установщики и portable updater:** `scripts/package.ps1` собирает NSIS-установщик Windows (`Pixora-<version>-windows-amd64-setup.exe`), `scripts/package.sh` — Linux `.deb` и macOS `.dmg`; в бандл добавлены `update.ps1`/`update.sh` (проверка последнего GitHub Release, проверка SHA-256 архива и `SHA256SUMS.txt`, backup и замена файлов). Все сборки unsigned; проверены в CI (run #10/#11), затем из tag-кода `v1.1.0` собраны run #12 и прикреплены к GitHub Release: `Pixora-1.1.0-windows-amd64-setup.exe` (4 346 514 Б), `pixora-1.1.0-linux-x86_64.deb` (5 730 356 Б), `pixora-1.1.0-darwin-arm64.dmg` (9 810 037 Б); `release-archives.sha256` дополнен SHA-256 всех 6 файлов.
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `p22_browser_smoke` проходит с accessibility-сценарием; `p8_benchmarks` 6/6 PASS; `pixora-adapter-native` unit 6 + native smoke `ok`; локально проверены `update.ps1 -CheckOnly` (up to date) и `-Force` (загрузка, checksum, backup, замена). Подробности — [`POST_1_1_0_READINESS_REPORT.md`](Documentation/Implementation/POST_1_1_0_READINESS_REPORT.md).

### Readiness Round 2 (main, после post-1.1.0)

- **Security:** CSP (`script-src 'self'`, `object-src 'none'`, `frame-ancestors 'none'`), `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, `COOP`/`CORP: same-origin`, `Permissions-Policy`; общий fixed-window rate limit attached RPC (600 запросов / 10 с по умолчанию, `RATE_LIMITED` + `retry_after_ms`, тест `p13` 7/7).
- **Reliability:** recovery journal хранит до 5 архивных ревизий на документ (`history/<entry_id>/<rev>.pixora`), `recovery_list.history`, `recovery_restore`/`recovery_discard` с `revision`, восстановление исторических версий из Recovery dialog; автосохранение документов с путём на диске (`autosave_enabled` по умолчанию, `autosave_interval_secs` 5..=3600, по умолчанию 60 с; `DesktopApp::autosave_now`, проверка в `poll`).
- **Formats:** импорт анимированного GIF в `open_document` (auto по сигнатуре или `format:"gif"`): композитинг кадров, disposal/transparency/diff frames, interlaced, длительности (0 → 100 мс + `GIF_FRAME_DELAY_DEFAULT`), лимиты `max_frames`/`max_gif_frames`; MCP-каталог обновлён; тесты `p24_gif_import` (3) и core interlace.
- **Accessibility:** дефолтные токены приведены к WCAG AA — тёмная тема `--text-muted #9099AD`, `--accent-fg #0E0A1A` на accent (5.75:1); светлая тема `--text-muted #5F687A`, accent `#6C4ADF`/`#7652E8`/`#5E3DCB` с белым (5.07–6.99:1); AI-кнопка с тёмным текстом на осветлённом градиенте.
- **Maintainability/QA:** `app-ui.js` разделён на `app-actions.js`, `app-menus.js`, `app-panels.js`; добавлен `scripts/check-ui.mjs` (syntax через `node:vm.Script`, manifest/order vs `web.rs`, offline-safety, CSS balance) в `check.ps1`/`check.sh`/CI; `p8_benchmarks` получил отдельные release-бюджеты (150/100/100/150/150/200 мс) и шаг `cargo test --release` в Ubuntu CI; локально release-медианы 1.29–13.10 мс.
- **Проверки Round 2:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **559 passed, 0 failed, 10 ignored**; `p8_benchmarks` 6/6 PASS в debug и release; `p22_browser_smoke` passed. Подробности и оставшиеся внешние пункты — [`READINESS_ROUND_2_REPORT.md`](Documentation/Implementation/READINESS_ROUND_2_REPORT.md).

### Раннее обновление интерфейса (post-1.0 UX refresh, до 1.1.0)

- **Оригинальный дизайн без внешних ассетов:** обновлены тёмная и светлая темы, типографика, панели и модальные окна; все иконки — собственные встроенные SVG-символы, без CDN/шрифтов/картинок извне. Добавлена иконка приложения Pixora: окно и панель задач нативного окна, `/favicon.svg` для вкладки браузера и встроенный Windows-ресурс exe (`assets/icon.ico` → `assets/pixora.res`).
- **Удобная работа с холстом:** панель инструментов с иконками, подсказками и бейджами горячих клавиш; плавающая панель масштаба (`−`, `%`, `+`, «Вписать», `100%`, переключатели сетки и onion skin); локальные `Ctrl + / − / 0`, `?` — окно со всеми горячими клавишами; живой предпросмотр рисования без задержки и без оранжевой рамки.
- **Сохранение:** «Сохранить как» открывает файловый браузер с выбором workspace root, навигацией по папкам, отображением конкретного абсолютного пути, именем файла и добавлением новой папки; выбранный root запоминается для `Ctrl+S`.
- **Панели:** Layers с иконками видимости/блокировки, Palette с крупными свотчами FG/BG и hex-кодами, Timeline с компактным транспортом, чипами кадров/тегов и таблицей cel’ов, Properties с секциями, AI Activity с понятным пустым состоянием, стартовый экран с быстрыми действиями и подсказками.
- **I18n:** новые строки добавлены в RU/EN (`panel.options`, `zoom.fit`, `view.grid`, `view.onion`, `dialog.shortcuts_title`, `start.*`, `save.*`, `dialog.confirm_close_app` и др.).

### Усиление безопасности MCP (Stage 1: attached RPC и подтверждения)

- **Приватный discovery:** discovery-файл `pixora-attach/1` публикуется атомарно (temp+rename) в per-user каталоге с правами `0700`/`0600` и проверкой владельца по uid на Unix; на Windows — защищённый DACL только для SID текущего пользователя (owner-only FullControl; `whoami`/`icacls`/`cmd /u`) и проверка владельца; symlink/reparse points и небезопасные файлы отклоняются. Новый крейт `pixora-platform` (Infrastructure, без внешних зависимостей и `unsafe`) содержит эти OS-примитивы; `pixora-mcp` проверяет приватность файла и каталога до чтения.
- **Capability-профили:** Desktop создаёт отдельные токены для `viewer` (read), `editor` (read/create/write/export), `exporter` (read/export), `admin` (полный MCP-capability, пока editor-scopes); поле `token` остаётся `editor` для совместимости. Сервер в attached RPC сам выводит `principal.id = mcp_<profile>` и scopes из токена: клиент может только сузить grant, расширение/`lease:revoke` → `PERMISSION_DENIED`; `--profile artist` — legacy-алиас `editor`. Токены сравниваются constant-time и redacted в `Debug`, логах и UI snapshot. `AttachedClient::connect_with_profile`/`lazy_with_profile` выбирают токен по профилю.
- **Одноразовые подтверждения:** `ConfirmationReplayGuard` погашает nonce `requestState` только при `accept` и хранит до `expires_at`; повторное использование → `CONFIRMATION_STATE_INVALID` с `details.reason="replayed_state"`; `decline`/`cancel` токен не расходуют; истёкшие записи очищаются.
- **Проверки:** `cargo test --workspace --all-targets --offline` — **469 passed, 0 failed, 9 ignored**; `scripts/check.ps1` — **All checks passed**; `pixora-platform` unit **4**; `pixora-desktop` `p9_attached_rpc` **2** (приватный discovery, 4 уникальных токена, viewer/exporter/admin без эскалации scopes); `pixora-mcp` `p9_attached` **3** (включая выбор viewer-токена и отказ небезопасному discovery), `p4_security` **5** (replay). Подробности и критерии приёмки — [`MCP_SECURITY_STAGE1_REPORT.md`](Documentation/Implementation/MCP_SECURITY_STAGE1_REPORT.md).

### Усиление безопасности MCP (Stage 2: реестр разрешений и аудит)

- **Единый реестр разрешений:** `pixora-app/src/operations.rs` — 121 операция с `required_scopes`, `read_only`, `destructive` и `confirmation` (`None`/`Static`/`Conditional`). `PixoraApp::execute_inner` выполняет fail-closed проверку scopes из реестра до dispatch; `get_capabilities.operations`/`scopes` строятся из реестра (включая post-1.0 `draw_pixels`, `outline_region`, `transform_region` и др.). MCP-каталог не дублирует разрешения: `ToolDef::required_scopes()`/`allowed_for()` берутся из реестра, parity проверяется на всех 63 инструментах; подтверждения используют общие `requires_confirmation`/`is_statically_destructive`.
- **Аудит:** `AuditRecord` расширен категориями `api_call`/`authorization`/`confirmation`/`policy`, `principal_kind`/`principal_display_name`, `origin`, `args_digest` (dependency-free SHA-256 канонического JSON, без сырых аргументов), `outcome`/`error_code`/`decision`, `duration_ms`, `revision`/`warnings_count` и идентификаторами; ёмкость ограничена `AUDIT_LOG_CAPACITY = 10_000` записей. `get_audit_log` требует `audit:read` (есть у UI/system, отсутствует у MCP- и attached capability-профилей), отказ фиксируется в журнале.
- **События адаптера:** отказы по scope, неизвестный/незарегистрированный инструмент, невалидные аргументы, решения подтверждений (`accept`/`decline`/`cancel`/`replayed_state`/`invalid_state`/`expired`/policy) и rate limit пишутся в аудит AppHost: локально через `PixoraApp::record_audit_event`, attached — через RPC `action:"audit"` с белым списком полей/категорий, проверкой длин/hex-digest и server-derived principal из capability-токена.
- **Проверки:** `cargo test --workspace --all-targets --offline` — **480 passed, 0 failed, 9 ignored**; `scripts/check.ps1` — **All checks passed**; `pixora-app` `p12_permissions_audit` **3**; `pixora-mcp` `p12_permissions_audit` **2**; `pixora-desktop` `p9_attached_rpc` **3**; `pixora-platform` unit **6** (ACL dump для путей на диске `D:`, owner-аккаунт без domain-префикса и SID-fallback для elevated Windows). Подробности и критерии приёмки — [`MCP_SECURITY_STAGE2_REPORT.md`](Documentation/Implementation/MCP_SECURITY_STAGE2_REPORT.md).

### Усиление безопасности MCP (Stage 3: конкурентность и надёжность attached RPC)

- **Пул и лимиты сервера:** `AttachedHostConfig`/`start_attached_host_with_config` (по умолчанию: до 32 соединений, 8 воркеров, 64 in-flight глобально, 8 на соединение, idle 60 с, write 10 с, queue wait 30 с, ответ до 64 МиБ). `ConnectionRegistry` с RAII-lease отклоняет лишние соединения немедленным `SERVER_BUSY`; превышение in-flight лимитов даёт `SERVER_BUSY` (`retryable=true`, `retry_after_ms=25`) без разрыва здорового соединения; токен проверяется pre-auth до пула.
- **Диспетчеризация и очередь:** запросы одного соединения могут пайплайниться и выполняться асинхронно, ответы пишутся через writer mutex и сопоставляются по `id`; дедлайн ожидания в очереди берётся из `options.timeout_ms` (clamp 1 мс…300 с) или `max_queue_wait`, timer-поток проактивно отвечает `REQUEST_TIMEOUT` на просроченные задания, не выполняя операцию; гигантский ответ заменяется fallback `RESPONSE_TOO_LARGE`.
- **Устойчивость и завершение:** poll-цикл idle-таймаута закрывает простаивающих и медленных peer'ов; malformed JSON/UTF-8 закрывает только своё соединение; `AttachedHost::drop` останавливает accept-loop, shutdown-ит активные сокеты, сбрасывает очередь, джойнит воркеры/соединения и удаляет discovery-файл.
- **Клиент:** `RequestFailure::{Transport, Timeout, Protocol, Host{retryable, retry_after_ms, close_connection}}`, per-request timeout из `options.timeout_ms` (по умолчанию 60 с), проверка `id` ответа; `Transport`/`Timeout`/`Protocol`/`UNAUTHORIZED`/`close:true` закрывают соединение и дают `ATTACHED_UNAVAILABLE` с reasons `connection_lost`/`request_timeout`/`protocol_error`; `SERVER_BUSY`/`REQUEST_TIMEOUT` возвращаются как retryable-envelope с `details.retry_after_ms` и переиспользуют живое соединение.
- **Проверки:** `cargo test --workspace --all-targets --offline` — **493 passed, 0 failed, 9 ignored**; `scripts/check.ps1` — **All checks passed**; `pixora-desktop` `p13_rpc_reliability` **6**; `pixora-desktop` unit `attached_rpc::tests` **2**; `pixora-mcp` unit `attached::tests` **5**. Подробности и критерии приёмки — [`MCP_SECURITY_STAGE3_REPORT.md`](Documentation/Implementation/MCP_SECURITY_STAGE3_REPORT.md).

### AI Context API (Stage 4)

- **4 новые read-only операции** `get_document_context`, `get_document_changes`, `get_image_diff`, `inspect_region` + аддитивное расширение `get_document_preview` (`revision?`, `revision_epoch?`); всего 125 операций в реестре.
- **Core:** bounded `RevisionLedger` в `HistoryEngine`, `revision_epoch` (`ep_...`/`IdKind::HistoryEpoch`), `snapshot_at_revision`/`retained_revision_range`/`ledger_stats`, `AiContextPolicy` (count+byte cap, token/delta/region/diff limits).
- **App:** `context_seq` для ephemeral-состояния, two-phase `prepare_operation` → `PreparedOperation::run` (pure `Compositor`, без `PixoraApp`/кэшей) → `finish_operation` (artifact/event/audit), facts vs advisory `analysis`, `pixora-token-v1` бюджет, delta с `revision_epoch`/`since_state_hash`/`resync_required`, визуальный diff с нормализацией `alpha==0`, inspect региона, исторический preview, redaction/prompt-injection canary.
- **MCP/Desktop:** 68 инструментов (профили viewer 19 / editor·artist 68 / exporter 24 / admin 68), `visual_tool_result` (image content + resource_link + base64 stripping), rate category `Previews`, attached RPC отпускает `DesktopApp` lock на Phase B.
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **509 passed, 0 failed, 9 ignored**; archtests **12/12**; отчёт — [`AI_CONTEXT_API_STAGE4_REPORT.md`](Documentation/Implementation/AI_CONTEXT_API_STAGE4_REPORT.md).

### Operation Plan / Commit Planner (Stage 5)

- **Новая read-only операция `plan_operations`** (two-phase: Phase A снимок базы → Phase B симуляция на изолированном `DocumentMutator` с локальным детерминированным ID-генератором + pure preview → Phase C артефакт): валидация шагов, `valid/completed_count/failed_step`, `impact` (counts/changed_sections/pixel_changes/dirty), `destructive_steps`, `revision`/`revision_epoch`/`state_hash_before`, опциональный `preview` PNG; документ/revision/lease не меняются.
- **`apply_operations` guard-коммит:** добавлены `expected_revision_epoch` и `expected_state_hash` (вместе с `expected_revision`) — планировщик возвращает базу, коммит проверяет её до любых изменений; несовпадение → `REVISION_CONFLICT` (`revision_epoch_mismatch`/`state_hash_mismatch`), в т.ч. для staged-overlay (`transaction_id`).
- **MCP/Desktop:** каталог 68 инструментов (viewer 19 / editor·artist 68 / exporter 24 / admin 68), строгие схемы, preview планировщика упаковывается как image content + resource_link; attached RPC использует two-phase split для `plan_operations`.
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **513 passed, 0 failed, 9 ignored**; archtests **12/12**; отчёт — [`STAGE5_OPERATION_PLAN_REPORT.md`](Documentation/Implementation/STAGE5_OPERATION_PLAN_REPORT.md).

### MCP resources/prompts AI Context (Stage 6)

- **`context` resource:** `pixora://documents/{document_id}/context` и алиас `pixora://document/current/context` — read-only JSON-снимок AI Context API (`get_document_context`) с query `detail=summary|standard|full`, `token_budget=<int>`, `sections=<comma-separated>`; обёртка `resource:"context"`/`resolved_uri`, `_meta` с `revision`/`revision_epoch`/`state_hash`/`context_seq`/`staged`/`resolved_from?`, `ttlMs: 5000`; только committed-состояние, строки документа недоверенные, `analysis` advisory.
- **Шаблоны/список/уведомления:** `resources/templates/list` — 9 шаблонов (+`context{?detail,token_budget,sections}`), `resources/list` — 8 явных ресурсов на документ + 7 alias’ов; подписки на explicit/alias/query context URI получают `notifications/resources/updated` по commit/undo/redo/tx commit (staged — нет).
- **2 новых промпта** (`prompts/list|get`, всего 8): `plan_and_apply_edit` (контекст → `plan_operations` → guard-`apply_operations` → визуальная проверка, обработка `REVISION_CONFLICT`/`resync_required`, подтверждения destructive) и `review_visual_changes` (строго read-only обзор через `get_document_changes`/`get_image_diff`/`inspect_region`/`get_document_preview`).
- **Без изменений API/каталога:** 68 инструментов, 126 операций; MCP остаётся тонким адаптером, семантика контекста — в `pixora-app`.
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **515 passed, 0 failed, 9 ignored**; archtests **12/12**; отчёт — [`STAGE6_MCP_CONTEXT_RESOURCES_REPORT.md`](Documentation/Implementation/STAGE6_MCP_CONTEXT_RESOURCES_REPORT.md).

### AI Context E2E hardening & acceptance (Stage 7)

- **Сквозные сценарии:** MCP in-memory, реальный stdio-бинарь, loopback HTTP (`handle_http_request`) и attached Desktop RPC — `context` resource → delta → `plan_operations` (preview) → guard-`apply_operations` → `get_image_diff`/`inspect_region` → undo/redo; промпт `plan_and_apply_edit` в контуре.
- **Fault matrix:** malformed query context-ресурса, malformed plan/guard (включая все 7 запрещённых вложенных ключей и лимит операций), `REVISION_CONFLICT` (epoch/state hash/revision) в atomic/partial/background без побочных эффектов, `resync_required`, чужие/просроченные транзакции, `WRITE_LEASE_HELD` и takeover между `mcp_admin`/`mcp_editor`.
- **Детерминизм и двухфазность:** 48-кейсовая матрица `detail × token_budget × sections` (оценка токенов, бюджет, канонический порядок секций, redaction, повторяемость JSON); `PreparedOperation: Send`, Phase B в потоках после мутации документа, артефакты только в Phase C, без загрязнения кэшей; параллельные attached-читатели во время commit.
- **Бенчмарки:** ручной ignored smoke-benchmark `p16_ai_context_benchmarks` на 128×128 (4 слоя/4 кадра): context/delta/planner/inspect_region/historical diff; числа — в отчёте, без CI-порогов.
- **Без изменений production-кода/контракта:** 68 инструментов, 126 операций, 9 шаблонов, 8 промптов; уточнена документация о каноническом порядке `sections`.
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **524 passed, 0 failed, 10 ignored** (80 сьютов); archtests **12/12**; отчёт — [`STAGE7_AI_CONTEXT_HARDENING_REPORT.md`](Documentation/Implementation/STAGE7_AI_CONTEXT_HARDENING_REPORT.md).

### Live-уведомления AI Context и lease-события (Stage 8)

- **`EditingContextChanged`:** аддитивное событие AppHost для `create_context`/`update_context`/`set_foreground_color`/`set_background_color`/`begin_tool_session`/`tool_end`/`tool_cancel`; payload только `{reason}`, без цветов/context_id/session_id/tool_id/principal; `renew_transaction` эмитит `DocumentLeaseChanged(renewed)`. `tool_pointer`/playback/`apply_view_intent` только меняют `context_seq` (TTL 5s fallback).
- **MCP-подписки:** адресный матчинг по типу ресурса: context получает commit/undo/redo/tx commit, `DocumentSaved`, lease-события и `EditingContextChanged`; summary/metadata/history/workspace — только релевантные события; `TransactionStaged` не уведомляет никого; `DocumentOpened` даёт `resources/list_changed` и обновляет alias/workspace; уведомления коалесцируются по URI за poll.
- **Тесты:** `pixora-app/tests/p17_context_events.rs` (2) и `pixora-mcp/tests/p18_context_notifications.rs` (3); регрессия существующих ресурсных/подписочных тестов.
- **Контракт:** 68 инструментов, 126 операций, 9 шаблонов, 8 промптов; новых зависимостей/`unsafe` нет.
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **529 passed, 0 failed, 10 ignored** (82 сьюта); archtests **12/12**; отчёт — [`STAGE8_LIVE_CONTEXT_NOTIFICATIONS_REPORT.md`](Documentation/Implementation/STAGE8_LIVE_CONTEXT_NOTIFICATIONS_REPORT.md).

### Реальный DEFLATE-энкодер для `.pixora` и PNG (Stage 9)

- **Encoder:** `pixora-core::formats::compression::zlib_compress` теперь реализует LZ77 (окно 32 KiB, hash chains) и RFC 1951 Huffman (fixed/dynamic, канонические коды, ограничение длин 15/15/7, RLE code-length заголовка) с автоматическим выбором наименьшего из stored/fixed/dynamic; zlib header `0x78 0x01`, Adler-32; декодер не менялся и читает старые stored-потоки.
- **Интеграция:** PNG `IDAT`, `.pixora` (`META`/`DOCM`/`PIXL`/`EXTN`), ASE compressed cel’ы и preview-энкодер `pixora-app::support` используют общий writer; локальный `zlib_stored` удалён. Формат `.pixora` v1.0 и API не менялись.
- **Golden:** `p6_fixture_rgba.pixora` 20 936→**2 188 Б** (−89.6%), `p6_fixture_indexed.pixora` 8 727→**2 087 Б** (−76.1%); B2 `.pixora` 128×128 full 284 087→**3 493 Б** (−98.8%); preview/export PNG 64×64 в тесте 151 Б. `p5_rgba_tools.png` обновлён до 256×256: сжатый preview теперь помещается в byte-budget без downscale. Golden-декодер testkit читает сжатые PNG через `pixora-core`.
- **Тесты:** `pixora-core/tests/stage9_deflate.rs` (3), unit-тест ограничения длин Huffman, `pixora-app/tests/p18_compression.rs` (1); внешняя проверка потоков Python `zlib.decompress`; ручной `p6_benchmarks`.
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **534 passed, 0 failed, 10 ignored** (84 сьюта); archtests **12/12**; отчёт — [`STAGE9_DEFLATE_ENCODER_REPORT.md`](Documentation/Implementation/STAGE9_DEFLATE_ENCODER_REPORT.md).

### Desktop UI: preview через two-phase Phase B (Stage 10)

- **Phase B вне `Mutex<DesktopApp>`:** web-shell endpoints `document/export_preview` и `ai/staged_preview` выполняют `get_document_preview` через two-phase split: `DesktopApp::prepare_export_preview`/`prepare_staged_preview` (Phase A под блокировкой) → `PreparedUiPreview::run_if_current` (pure рендер + PNG-кодирование без блокировки) → `DesktopApp::finish_ui_preview` (Phase C: артефакт/событие/audit/UI-сводка). Остальные UI-запросы, Canvas View и attached MCP-вызовы не блокируются на время тяжёлого preview.
- **Latest-wins:** поколения по `(kind, document_id)`; вытесненный до Phase B запрос не рендерится (`CANCELLED`, `reason=preview_superseded`), вытесненный во время/после Phase B отбрасывает результат без артефакта и возвращает `{superseded:true, preview_png_base64:null, ...}`. Staged preview в Phase C проверяет соответствие AI lease/транзакции и не перезаписывает `staged_preview` устаревшим PNG.
- **SPA:** sequence-guard’ы `exportPreviewSeq`/`stagedPreviewSeq` (инкремент в `openModal`/`closeModal`) и проверка `superseded` игнорируют устаревшие ответы; форма ответов, ошибки, локализация и `web_command`/прямые методы `export_preview`/`staged_preview` сохранены.
- **Тесты:** `pixora-desktop/tests/p19_ui_preview.rs` (3 теста: HTTP/controller parity и ошибки, superseding/lease-stale без артефактов и stale-сводок, наблюдение свободного mutex во время Phase B).
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **537 passed, 0 failed, 10 ignored** (85 сьютов); archtests **12/12**; отчёт — [`STAGE10_UI_PHASE_B_PREVIEW_REPORT.md`](Documentation/Implementation/STAGE10_UI_PHASE_B_PREVIEW_REPORT.md).

### Desktop Canvas View: Phase B вне lock (Stage 11)

- **Phase B вне `Mutex<DesktopApp>`:** web-shell `/api/canvas_raw` и `/api/canvas` выполняют Canvas View через two-phase split: `DesktopApp::prepare_canvas_raw`/`prepare_canvas` (Phase A: view patch, `get_render_tiles`/`TileCache`, снимок тайлов/оверлеев/метаданных) → `PreparedCanvasRender::render_if_current` (pure `compose_viewport`; для PNG-таргета также `encode_viewport_png` + base64) без блокировки → `finish_canvas_render` (Phase C: `canvas_renders += 1`, `frame_png_base64`/`superseded`). Перетаскивание/зум и большие вьюпорты не блокируют остальные UI-запросы и attached MCP.
- **Latest-wins:** независимые поколения `Raw`/`Png` по `document_id`; вытесненный до Phase B запрос не компонуется (`render_if_current() == None`), вытесненный во время/после Phase B отбрасывает `RenderedCanvas` в Phase C (`superseded:true`, без пикселей/PNG и без инкремента `canvas_renders`). Вытесненный `canvas_raw` отвечает JSON `{ok:true,data:{superseded:true,...}}`; SPA `apiFrame` возвращает `null`, `refreshCanvas` тихо игнорирует.
- **Совместимость:** `render_canvas_frame`/`render_canvas_raw`/`render_canvas`, `web_command("canvas")`, metadata-prefixed RGBA/JSON/PNG формат и ошибки сохранены; Canvas golden’ы и `p8_canvas`/`p8_dialogs_web` зелёные.
- **Тесты:** `pixora-desktop/tests/p20_canvas_phase_b.rs` (3 теста: HTTP/controller parity и ошибки, superseding/in-flight discard, наблюдение свободного mutex во время композиции 1536×1536).
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **540 passed, 0 failed, 10 ignored** (86 сьютов); archtests **12/12**; отчёт — [`STAGE11_CANVAS_PHASE_B_REPORT.md`](Documentation/Implementation/STAGE11_CANVAS_PHASE_B_REPORT.md).

### Release readiness: single-instance native + оценка готовности (Stage 12)

- **Single-instance native:** `pixora-desktop-native` по умолчанию удерживает per-user OS advisory lock (`pixora_desktop::SingleInstanceLock`, std `File::try_lock`, stale-safe, без `unsafe`/внешних зависимостей); второй запуск печатает сообщение в stderr и выходит с кодом 0. Флаг `--allow-multiple` отключает lock; каталог lock-файла переопределяется `PIXORA_DESKTOP_SINGLE_INSTANCE_DIR` (по умолчанию `<temp>/pixora-desktop`).
- **Упаковка:** `scripts/package.ps1`/`package.sh` включают `PRODUCT_READINESS_ASSESSMENT.md` в бандл; `P9_RELEASE_GUIDE.md` дополнен составом бандла, single-instance и `--allow-multiple`.
- **Оценка готовности продукта:** [`PRODUCT_READINESS_ASSESSMENT.md`](Documentation/Implementation/PRODUCT_READINESS_ASSESSMENT.md) — актуальный вердикт **Release Candidate (9.2/10; локально 9.5/10, публичный GA 8.5/10)**, матрица по направлениям, закрытые post-1.0 Stages 1–15 + 1.1.0 + post-1.1.0/Readiness Round 2 улучшения (CSP/rate limit, recovery history/autosave, GIF import, WCAG AA, 8 SPA-модулей + JS-линтер, debug/release пороги) и оставшиеся внешние блокеры (подпись кода/нотаризация, фоновое автообновление, ротация токена/подтверждение email).
- **Тесты:** 2 unit-теста `single_instance` (блокировка/повторный захват после drop, stale-safe, `write_pid`, независимые имена) + расширенный CLI-тест `pixora-adapter-native` (`--allow-multiple`).
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **542 passed, 0 failed, 10 ignored** (86 сьютов); archtests **12/12**; отчёт — [`STAGE12_RELEASE_READINESS_REPORT.md`](Documentation/Implementation/STAGE12_RELEASE_READINESS_REPORT.md).

### Release pipeline: CI-упаковка, архивы, native window smoke (Stage 15)

- **Native `--smoke`:** `pixora-desktop-native --smoke` открывает реальное окно с системным WebView (WebView2/WKWebView/WebKitGTK), ждёт загрузку SPA (`document.title === "Pixora"` + кнопка New) через IPC (`pixora:smoke-ok`/`pixora:smoke-fail`), таймаут 20 с, exit 0/2. Локально Windows: `Pixora Desktop native smoke: ok`, exit 0. WebView data directory вынесен в `<temp>/pixora-desktop/webview-data` (override `PIXORA_DESKTOP_WEBVIEW_DATA_DIR`) — `<exe>.WebView2` рядом с бинарём больше не создаётся.
- **CI:** `.github/workflows/ci.yml` собирает native-бинарь и запускает `--smoke` на Windows, Linux (Xvfb + `GDK_BACKEND=x11`, `WEBKIT_DISABLE_COMPOSITING_MODE=1`, `WEBKIT_DISABLE_DMABUF_RENDERER=1`) и macOS. Новый `.github/workflows/release.yml` (`workflow_dispatch`/теги `v*`) собирает бандл на Ubuntu/Windows/macOS через `scripts/package.sh`/`package.ps1` и загружает `dist/` артефактами.
- **Архивы:** `scripts/package.ps1` создаёт `dist/pixora-1.0.0-windows-amd64.zip`, `scripts/package.sh` — `dist/pixora-<version>-<os>-<arch>.tar.gz`; checksums внутри бандла валидны.
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **550 passed, 0 failed, 10 ignored** (89 сьютов); archtests **12/12**; отчёт — [`STAGE15_RELEASE_PIPELINE_REPORT.md`](Documentation/Implementation/STAGE15_RELEASE_PIPELINE_REPORT.md).

### Release readiness: версия 1.0.0, browser smoke E2E, бандл (Stage 14)

- **Версия 1.0.0:** `[workspace.package] version = "1.0.0"`, `Cargo.lock` синхронизирован; MCP-тесты и mock discovery используют `env!("CARGO_PKG_VERSION")`; release-бинари и бандл — `pixora-1.0.0-<os>-<arch>`.
- **Автоматизированный browser smoke E2E:** `pixora-desktop/tests/p22_browser_smoke.rs` запускает установленный Edge/Chrome/Chromium в headless-режиме против реального loopback `WebServer`, подключается по Chrome DevTools Protocol через собственный минимальный WebSocket-клиент (только `std`), создаёт документ 32×32 через реальный SPA-диалог, рисует `filled_rectangle` через UI-инструменты и проверяет красные пиксели в canvas 2D, сохраняет `.pixora` и экспортирует PNG через `fetch` с токеном; проверяет сигнатуру `PIXORA\r\n` и декодирует PNG (32×32, красные углы). Без браузера тест корректно пропускается.
- **Бандл:** `scripts/package.ps1`/`package.sh` дополнены отчётами Stage 12/13/14; локально пересобран и проверен `dist/pixora-1.0.0-windows-amd64/` (19 файлов, `SHA256SUMS.txt` сверен, версии бинарей `1.0.0`, release HTTP smoke `/api/state` → HTTP 200 `ok:true`). `dist/` в `.gitignore` и не коммитится.
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **549 passed, 0 failed, 10 ignored** (89 сьютов); archtests **12/12**; отчёт — [`STAGE14_RELEASE_E2E_REPORT.md`](Documentation/Implementation/STAGE14_RELEASE_E2E_REPORT.md).

### Форматы: PNG 16-bit/Adam7 reader + GIF dither/diff (Stage 13)

- **PNG reader:** поддержаны 16-битные PNG (color types 0/2/4/6; конвертация сэмплов в 8 бит с округлением, `tRNS` по исходной 16-битной глубине) и Adam7 interlace для всех color types/глубин (1/2/4/8/16), включая 4-bit indexed/gray; unfilter по проходам с корректным `bpp`, суммарный лимит `max_uncompressed`, неизвестный interlace → `FORMAT_CORRUPT`. Writer остаётся 8-бит non-interlaced filter 0.
- **GIF export:** `GifDitherMode::{None, FloydSteinberg, Bayer}` (`dither: none|floyd_steinberg|bayer`) и `optimize_frames` (diff-кадры изменённым прямоугольником с disposal 1, прозрачным skip и 1×1 для идентичных кадров; при переходах «непрозрачный → прозрачный» — fallback на полные кадры). Прозрачная запись палитры исключена из кандидатов для непрозрачных пикселей; тестовый парсер композитирует кадры с учётом прямоугольников/disposal.
- **API/MCP/UI:** `export_gif` принимает `dither`/`optimize_frames`, возвращает `color_handling.dither`/`optimized_frames`; схема MCP и docs-as-code (`14`) обновлены; в SPA-диалоге Export добавлены Dither и Optimize frames.
- **Измерения:** 48×48 opaque 4-кадровая анимация: 403 → **231 байт** (−42.7%) с `optimize_frames=true`; 16-bit/Adam7 PNG и GIF dither/diff проверены round-trip’ом.
- **Тесты:** `pixora-core/tests/stage13_formats.rs` (4), `pixora-app/tests/p21_formats.rs` (2); обновлены `p6_formats`/`p6_export`; `p7_catalog` docs-as-code зелёный.
- **Проверки:** `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **548 passed, 0 failed, 10 ignored** (88 сьютов); archtests **12/12**; отчёт — [`STAGE13_FORMATS_REPORT.md`](Documentation/Implementation/STAGE13_FORMATS_REPORT.md).

## Остаточные ограничения (Pixora 1.1.0 + P10)

- **UI 1.1.0 (Creative Studio):** AI Approve/Reject и drag-and-drop вкладок/слоёв не реализованы из-за отсутствия публичных операций API (используются Review changes / Take over / Undo AI и перемещение слоёв через контекстное меню/Inspector); миниатюры недавних документов для никогда не открывавшихся файлов показывают иконку типа; дефолтные токены проходят WCAG AA (`--text-muted` `#9099AD`/`#5F687A`, accent-fg ≥4.5:1 на всех состояниях), `high_contrast`/`prefers-contrast: more` дают дополнительное усиление; компактные icon-button 23–26 px рассчитаны на desktop-плотность — режим `large_targets` увеличивает hit-area; SPA разделена на встроенные ассеты `app.html`/`app.css`/8 `app-*.js` с линтером `scripts/check-ui.mjs`, без сборщика и внешних запросов; миниатюры/раскладка хранятся локально в браузере (`localStorage`).

- **P10:** нативное окно использует системный WebView (WebView2 Runtime на Windows — входит в Windows 10/11 с Edge; WKWebView на macOS; WebKitGTK на Linux), а не собственный GPU-UI (вариант C `IADR-0011` не реализовывался); Linux/macOS-рантайм нативного окна локально не проверялся (Windows-прогон + CI-сборка); release-бинарь `pixora-desktop-native.exe` на Windows собран как GUI-subsystem (без консольного окна при запуске из Проводника), с иконкой приложения, favicon и Save As с выбором пути; единый экземпляр — реализован в Stage 12 (`SingleInstanceLock`, `--allow-multiple`, `PIXORA_DESKTOP_SINGLE_INSTANCE_DIR`); сборка `pixora-adapter-native` требует crates.io (или кэша/вендоринга) и GTK/WebKitGTK-пакетов на Linux; `--app-window` требует установленный Chromium. См. [`IADR-0012`](Documentation/Implementation/adr/IADR-0012-p10-native-window-adapter.md) §3.
- **AI Context hardening (Stage 7):** P1–P7 бенчмарки остаются ручными (B10/B12 имеют debug+release пороги в CI); browser E2E `p22_browser_smoke` и интерактивный native `--smoke` автоматизированы; live-уведомления `context_seq` без commit; фоновый UI-preview (Stage 4 §10.3) и post-1.0 кодеки остаются будущими направлениями.
- **Release pipeline (Stage 15+):** `pixora-desktop-native --smoke` теперь интерактивный (New-диалог → рисование rectangle → проверка пикселей canvas в системном WebView), но не заменяет полный browser E2E (`p22_browser_smoke`); Linux smoke требует Xvfb и отключения compositing/DMABUF WebKitGTK; macOS smoke зависит от GUI-сессии runner’а; release workflow собирает бандлы и установщики на трёх ОС и для тегов `v*` публикует архивы/установщики в GitHub Release. Временные `startup_failure` runs #2–#5 и очередь macOS jobs прошли на повторных запусках: run #8 собрал архивы Ubuntu/Windows/macOS, CI run #110 прошёл все три ОС (включая native `--smoke`); установщики (NSIS `.exe`, `.dmg`, `.deb`) проверены в CI run #10/#11. **Код-подпись** (Authenticode/Developer ID/notarization) остаётся внешним пайплайном; portable updater (`update.ps1`/`update.sh`) запускается вручную и не является фоновым автообновлением.
- **Release readiness (Stage 14):** browser smoke требует установленный Chromium (Edge/Chrome/Chromium); без него тест пропускается. Системный WebView нативного окна в CI запускается шагом `--smoke` на Windows/Linux(Xvfb)/macOS (интерактивный сценарий), но локально проверен только на Windows (WebView2 `ok`). `dist/` не коммитится — бандл нужно пересобирать на релизной машине/CI; установщики NSIS/dmg/deb добавлены (unsigned), подпись кода остаётся внешним пайплайном. CDP-клиент в тесте минимальный (loopback smoke, не общего назначения).
- **Форматы (Stage 13):** 16-битные PNG конвертируются в 8-бит (младшие 8 бит теряются, `PngDecoded.bit_depth` сохраняет 16); PNG writer не пишет 16-bit/Adam7; GIF `optimize_frames` по умолчанию выключен и отключается для всей анимации при переходах «непрозрачный → прозрачный»; импорт GIF поддержан (RGBA8-кадры, interlaced/disposal/transparency, без сохранения исходных палитр кадров); дизеринг не адаптивен к палитре (фиксированные веса/сила); UI-контролы Dither/Optimize frames без браузерного E2E.
- **Release readiness (Stage 12):** single-instance native не фокусирует уже открытое окно (второй процесс завершается); lock общий на пользователя, не на workspace (для параллельных workspace — `--allow-multiple` или отдельный `PIXORA_DESKTOP_SINGLE_INSTANCE_DIR`); предсобранный `dist/` от 20.12.2026 устарел относительно Stages 4–12 и требует пересборки; оценка готовности внутренняя, без внешних UX-исследований; GA-блокеры — в `PRODUCT_READINESS_ASSESSMENT.md` §4.
- **Desktop Canvas View (Stage 11):** отмена вытесненного рендера кооперативная между фазами (начавшийся `compose_viewport`/PNG доходит до конца, результат отбрасывается; прерывания внутри композитора нет); `get_render_tiles` и `TileCache` остаются в Phase A под lock; вытесненный `canvas_raw` — JSON-envelope `superseded` (SPA возвращает `null`, сторонние клиенты проверяют `Content-Type`); автотестов реального браузера нет.
- **Desktop UI preview (Stage 10):** отмена вытесненного preview кооперативная между фазами (уже стартовавший Phase B доходит до конца, результат отбрасывается; прерывания внутри pure-рендера нет); исходное ограничение «`canvas_raw`/`render_canvas` синхронны под `Mutex<DesktopApp>`» закрыто в Stage 11 (Phase B без lock для `canvas_raw`/`canvas`); staged lease в Phase C проверяется по UI-состоянию (обновляется poll/событиями/takeover); автотестов реального браузера нет (SPA-guard’ы проверяются статически + ручной сценарий).
- **DEFLATE/форматы (Stage 9, 13):** единая детерминированная политика сжатия (`compression_level` 0..9 по-прежнему зарезервирован и не меняет алгоритм); LZ77 greedy без lazy matching; нет параллельной/потоковой компрессии; PNG writer остаётся 8-бит non-interlaced filter 0 (16-bit/Adam7 поддержаны только в reader, 16-bit импорт конвертируется в 8-bit); GIF: `optimize_frames` opt-in с fallback при стираниях, импорт GIF поддержан; golden-writer testkit остаётся stored (декодер читает сжатые PNG).
- **AI Context live-уведомления (Stage 8):** уведомления ресурсного уровня (не персональные) и не содержат payload; `tool_pointer`/playback/view-intent не эмитят live-событий (только `context_seq`/TTL 5s); коалесцирование выполняется в пределах одного poll; `DocumentLeaseChanged` при renewal имеет дополнительные поля `renewed`/`expires_at`.
- **MCP resources/prompts (Stage 6):** `context` resource отражает только committed-состояние (staged-overlay — через `get_document_context` с `transaction_id`); query в resolved URI сохраняется как передан; live-уведомления по editing context/lease/save добавлены в Stage 8 (оставшиеся ephemeral-изменения — TTL 5s); промпты — статические текстовые шаблоны без принудительного исполнения.
- **AI Context API (Stage 4):** revision ledger in-memory (структурная оценка памяти, не RSS); `state_hash` — FNV-1a 64-bit без selection; исходное ограничение «UI in-process preview синхронен под `Mutex<DesktopApp>`» закрыто в Stage 10 (Phase B без lock для export/staged preview); default editing context может лениво создаваться при первом `get_document_context` (инкремент `context_seq`).
- **MCP Hardening (Stage 1–3):** транспорт attached RPC — loopback TCP JSON-lines + приватный per-user discovery-файл (не named pipe/UDS); `admin` capability пока с editor-scopes; реестр разрешений покрывает все 126 операций, но набор scopes остаётся компактным (`documents:read/create/write`, `export`, `lease:revoke`, `audit:read`); аудит in-memory (10 000 записей) без персистентного append-only файла/ротации; attached-аудит adapter-событий best-effort (при недоступном Desktop событие не доходит до журнала). Лимиты attached RPC (32 соединения, 8 воркеров, 64/8 in-flight, 60 с idle, 10 с write, 30 с queue wait, общий rate limit 600 запросов/10 с → retryable `RATE_LIMITED`) задаются `AttachedHostConfig` без CLI-флагов; `max_queue_wait` не ограничивает длительность самой операции, отмена выполняющейся операции не реализована (клиентский timeout рвёт соединение с предупреждением «могла выполниться или нет»); graceful shutdown ждёт завершения уже исполняющихся воркеров; timer-поток пишет `REQUEST_TIMEOUT` синхронно и может задержаться на `write_timeout` при нечитающем peer'е.
- **P9 (зафиксированы в [`P9_CORE_REPORT.md`](Documentation/Implementation/P9_CORE_REPORT.md) §5 и [`IADR-0010`](Documentation/Implementation/adr/IADR-0010-p9-integration-hardening-release.md) §3):** attached RPC — loopback TCP JSON-lines + приватный per-user discovery-файл (`0700`/`0600` или owner-only DACL) с capability-токенами профилей и одноразовыми подтверждениями (не named pipe/UDS; stale-файл после аварийного завершения безвреден, `auto` его пропускает; `admin` пока с editor-scopes); централизованный rate limit attached-клиентов добавлен (600 запросов/10 с на AppHost, настраивается `AttachedHostConfig`); recovery journal хранит последний снимок + до 5 архивных ревизий на документ (без полноценного WAL/поколений и троттлинга), каталог принадлежит одному AppHost, восстановленный документ не наследует `source_path`; автосохранение на диск доступно для документов с путём (`autosave_enabled`, интервал 5..=3600 с, по умолчанию 60 с); релизный бандл переносимый и **unsigned** (добавлены NSIS/dmg/deb-установщики и portable updater, но без код-подписи) — проверяйте `SHA256SUMS.txt`; автоматизированный browser E2E smoke (`p22_browser_smoke`) и интерактивный native `--smoke` добавлены (Stage 14/post-1.1.0); реальный LZ77/fixed-Huffman DEFLATE-кодер реализован в Stage 9 (`.pixora`/PNG сжимаются, размеры B2/B13 радикально уменьшены; параллельная/потоковая компрессия — future); PNG/превью-B12 остаются CPU и в debug дают десятки мс на кадр; из оптимизаций B1–B17 в P9 выполнены B10 и B16, остальное — закрытые ранее пункты или post-1.0 (`GroupTileCache`, параллельная/потоковая сборка форматов, PNG 16-bit/Adam7, GIF dither/diff-кадры, ASE userData/slices export, `pressure_size`).
- **MCP — ограничения P7 (сохраняются):** legacy-протокол до `2025-11-25` поддерживается автоматически через стандартный `initialize` (флаг `--legacy-compat` не требуется; MRTR `input_required` доступен только modern-клиентам `2026-07-28`, в legacy-режиме destructive-инструменты требуют `confirm=true`, а `notifications/progress` не отправляются; `resources/list` при недоступном Desktop возвращает статический `pixora://workspace/documents`); фоновые Tasks для `open_document`/`save_document`/`export_*` не создаются (API P6 синхронный, поля `background_task`/`background` принимаются и снимаются; `CreateTaskResult` работает для `apply_operations(background=true)`); HTTP Streamable — request-scoped SSE и однопоточный (долгоживущие потоки/параллельные соединения не поддерживаются); условные подтверждения консервативнее `16` §4.1 (проверяются по аргументам, без чтения ФС/состояния документа); rate limiter локальный для экземпляра. Post-1.0 каталог расширен до 63 инструментов: `draw_pixels` (пакет пикселей/runs до 65536 записей за одну правку cel, `apply_operations`-совместим), `import_image` (PNG из workspace root в слой/кадр, `replace`/`overlay`), `outline_region` (автоматическая внешняя обводка cel толщиной 1..8 px с `connectivity=4|8`, не перезаписывает существующие пиксели) и `transform_region` (перенос/копирование/отражение/поворот на 0/90/180/270° прямоугольного участка внутри или между слоями/кадрами, `erase_source`), плюс API-примитивы в `apply_operations`: `flip_layer`/`flip_frame`/`rotate_layer`/`rotate_frame`/`replace_color`/`copy_region`/`duplicate_layer`; повторные пиксельные правки одного cel в транзакции схлопываются в одну `PixelSession` и не раздувают staging-бюджет. В OpenCode/OpenChamber для `pixora` рекомендуется `"timeout": 120000` (дефолт 5000 мс) и правило в `AGENTS.md`/MCP instructions: авторить спрайты инструментами Pixora, а не Python/Pillow-генераторами; см. [`P9_RELEASE_GUIDE.md`](Documentation/Implementation/P9_RELEASE_GUIDE.md) §3.4.
- **Desktop UI — ограничения P8 (сохраняются):** эвристика инкрементальности по `dirty` (комбинированный коммит «пиксели + свойства слоя» может обновить панель слоёв позже); минимальная виртуализация списков и штатные IME/drag-and-drop браузера. См. [`P8_CORE_REPORT.md`](Documentation/Implementation/P8_CORE_REPORT.md) §5 и [`IADR-0009`](Documentation/Implementation/adr/IADR-0009-p8-desktop-ui-decisions.md).
- **Ограничения P6:** синхронные импорт/экспорт без фоновых задач/прогресса/`CANCELLED`/`meta.task_id`; документы/история/артефакты/аудит in-memory (между перезапусками переносится только сохранённый `.pixora`-файл; дискового Artifact Store нет; recovery journal и autosave реализованы в AppHost/Desktop (см. Readiness Round 2); GIF импорт/экспорт поддержаны; PNG writer без 16-bit/Adam7; `.pixora` recovery только при `allow_partial=true` и целых `META`/`DOCM`; ASE tilemap-слои не рендерятся и не экспортируются без `skip_unsupported_layers`, `clipping`/userData/slices не реэкспортируются; явный `export_png(indexed)` при неточном композите → `UNSUPPORTED_COLOR_MODE`. См. [`P6_CORE_REPORT.md`](Documentation/Implementation/P6_CORE_REPORT.md) §5.
- **Ограничения P5 (сохраняются):** staged-тайлы не кэшируются; preview-кэш консервативно инвалидируется при structural/palette/multi-frame изменениях; `apply_view_intent.fit` — базовый zoom=1/pan=0 без реального viewport; playback-события не публикуются в `EventBus`; `delta` трактуется как двоичный exponent (`2^delta`). См. [`P5_CORE_REPORT.md`](Documentation/Implementation/P5_CORE_REPORT.md) §5.

---

## Лицензия

Исходный код и документация Pixora доступны под двойной лицензией **MIT OR Apache-2.0**:

- [`LICENSE-MIT`](LICENSE-MIT) — лицензия MIT;
- [`LICENSE-APACHE`](LICENSE-APACHE) — Apache License 2.0.

Вы можете использовать проект на условиях любой из этих лицензий по своему выбору. Если вы используете внешние зависимости, они распространяются на собственных условиях (см. их манифесты и `Cargo.lock`).
