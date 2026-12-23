# Оценка готовности продукта Pixora

- **Дата оценки:** 23.12.2026
- **База:** `main` (`3b31c17`, после Stage 14) + Stage 15 (CI-упаковка, архивы бандла, native window smoke)
- **Обновление Stage 13:** GA-блокер форматов закрыт — PNG 16-bit/Adam7 импортируются, GIF получил дизеринг (`floyd_steinberg`/`bayer`) и `optimize_frames` (diff-кадры); оценка форматов повышена до 8.5/10.
- **Обновление Stage 14:** версия продукта приведена к `1.0.0`; добавлен автоматизированный browser smoke E2E (Edge/Chrome/Chromium headless через dependency-free CDP); релизный бандл `dist/pixora-1.0.0-windows-amd64/` пересобран, checksums и HTTP-smoke release-бинаря проверены.
- **Обновление Stage 15:** добавлены native `--smoke` (загрузка SPA в системном WebView, CI на Windows/Linux/macOS), CI release workflow (сборка бандла на трёх ОС + артефакты), архивы zip/tar.gz и вынос WebView data directory из каталога бинаря (`PIXORA_DESKTOP_WEBVIEW_DATA_DIR`). Оценка Desktop UI/тестирования/дистрибуции повышена, общая — до ~8.7/10; остался 1 GA-блокер — подпись/ОС-инсталлятор и публикация релиза.
- **Метод:** аудит кода, тестов, бенчмарков, упаковки и документации; локальный прогон `scripts/check.ps1`, `scripts/package.ps1` (скрипт поставки), ручные `p8_benchmarks`/`p6_benchmarks` (debug, без CI-порогов). Это внутренняя оценка команды реализации; внешние пользовательские исследования/бета-тесты не проводились.
- **Связанные документы:** [`P9_CORE_REPORT.md`](P9_CORE_REPORT.md) §5, [`P9_RELEASE_GUIDE.md`](P9_RELEASE_GUIDE.md), [`P9_ACCEPTANCE_MATRIX.md`](P9_ACCEPTANCE_MATRIX.md), [`P10_PLAN.md`](P10_PLAN.md), [`STAGE10_UI_PHASE_B_PREVIEW_REPORT.md`](STAGE10_UI_PHASE_B_PREVIEW_REPORT.md), [`STAGE11_CANVAS_PHASE_B_REPORT.md`](STAGE11_CANVAS_PHASE_B_REPORT.md), [`STAGE12_RELEASE_READINESS_REPORT.md`](STAGE12_RELEASE_READINESS_REPORT.md), [`STAGE13_FORMATS_REPORT.md`](STAGE13_FORMATS_REPORT.md), [`STAGE14_RELEASE_E2E_REPORT.md`](STAGE14_RELEASE_E2E_REPORT.md), [`STAGE15_RELEASE_PIPELINE_REPORT.md`](STAGE15_RELEASE_PIPELINE_REPORT.md).

## 1. Итоговый вердикт

**Pixora готова к локальному использованию как Release Candidate / Beta для пиксель-арта и AI-ассистированных пайплайнов; для публичного GA-релиза как коммерческого desktop-продукта остаётся закрыть подпись/ОС-инсталлятор и публикацию релиза.**

- **Ядро, Application API, MCP и AI-контур:** технически зрелые — 9/10.
- **Desktop UI и UX:** функционально полный, browser smoke E2E автоматизирован (Stage 14), native window `--smoke` проверяет загрузку SPA в системном WebView в CI на Windows/Linux/macOS (Stage 15); интерактивный native E2E не автоматизирован — 8.5/10.
- **Форматы файлов:** `.pixora`/PNG/ASE/GIF/спрайт-листы/JSON/палитры; PNG reader с 16-bit и Adam7 (Stage 13), реальный DEFLATE, GIF export с дизерингом и diff-кадрами (Stage 13) — 8.5/10.
- **Дистрибуция и релиз-инженерия:** бандл `1.0.0` пересобран и проверен (Stage 14), добавлены CI release workflow (сборка на Ubuntu/Windows/macOS + артефакты) и архивы zip/tar.gz (Stage 15), но бандл остаётся unsigned и без ОС-инсталлятора/автообновления; `dist/` не коммитится — 7/10.
- **Качество и безопасность:** сильные стороны (549+ автотестов, включая реальный browser smoke E2E, golden’ы, archtests, loopback-only транспорт, capability-токены, audit, path-jail, лимиты); слабые — нет реального браузерного E2E, macOS job периодически застревает в `queued` (инфраструктура), нет централизованного rate limit для attached-клиентов — 8/10.

**Итоговая оценка:** **~8.7/10** — «условно готово» (Release Candidate). После закрытия оставшегося GA-блокера из §4 ожидаемая оценка — **9/10**.

## 2. Матрица готовности

| Направление | Оценка | Что подтверждено | Основные пробелы |
|---|---|---|---|
| Ядро (модель, пиксели, цвет, история, рендер, анимация, инструменты) | 9/10 | CoW-тайлы 64×64, 19 blend-режимов, undo/redo/checkpoint’ы, linked cels, playback, 12 инструментов, golden’ы рендера | Нет известных блокеров; сложные сценарии (очень большие документы, многопоточная композиция) не оптимизированы |
| Application API | 9/10 | 126 операций, единый реестр разрешений/подтверждений, lease/TTL, идемпотентность, two-phase Phase A/B/C, audit | Документы/история/артефакты/аудит in-memory между перезапусками (переносится `.pixora` + recovery journal) |
| MCP-адаптер и AI Context | 9/10 | 68 инструментов, stdio + Streamable HTTP, attached RPC, MRTR/подтверждения, rate limit, 9 шаблонов, 8 промптов, context/delta/diff/inspect, `plan_operations` (dry-run + guard-apply), live-уведомления, E2E/fault-matrix | Нет live-событий для `tool_pointer`/playback/view (только `context_seq`/TTL); условные подтверждения по аргументам; фоновые Tasks только для `apply_operations` |
| Форматы файлов | 8.5/10 | `.pixora` v1.0 (CRC32C, TOC/footer, recovery, миграции, tiled PIXL), реальный DEFLATE (LZ77 + fixed/dynamic Huffman, Stage 9), PNG reader 8-bit/16-bit + Adam7 (Stage 13), ASE import/export, GIF export с точной палитрой/median cut, дизерингом (`floyd_steinberg`/`bayer`) и diff-кадрами (`optimize_frames`, Stage 13), спрайт-листы, JSON metadata, палитровые кодеки | PNG writer 8-bit/filter 0/non-interlaced (16-bit импорт конвертируется в 8-bit); импорт GIF не поддерживается; `optimize_frames` opt-in с fallback при стираниях; ASE tilemap-слои ограничены; нет параллельной/потоковой компрессии и пользовательских уровней сжатия |
| Desktop UI (`pixora-desktop` + native) | 8.5/10 | SPA без внешних ассетов, ru/en, темы, Canvas View с тайловым LRU, инструменты, панели, таймлайн/playback/onion, AI Activity/lease/takeover/staged preview/Undo AI, диалоги/настройки, loopback web-shell, `--app-window`, нативное окно `pixora-desktop-native` (WebView2/WKWebView/WebKitGTK), crash-recovery UI, Stage 10/11: preview и Canvas View рендерятся в Phase B вне `Mutex<DesktopApp>`, Stage 12: single-instance native, Stage 14: browser smoke E2E (headless Edge/Chrome/Chromium через CDP: SPA-диалог, рисование, canvas-пиксели, save, PNG export), Stage 15: native `--smoke` в CI на Windows/Linux(Xvfb)/macOS | Интерактивный native E2E не автоматизирован (smoke проверяет загрузку SPA; интерактив — browser smoke); эвристика инкрементального reducer по `dirty`; минимальная виртуализация списков; фоновых задач экспорта с прогрессом/отменой нет |
| Производительность | 7.5/10 | B10/B16, двухфазный preview/Canvas View без удержания общего lock, детерминированный DEFLATE, лимиты памяти/кэшей; ручные бенчмарки P1–P8/P9–Stage 11 | Числа в debug-профиле без CI-порогов; CPU-композитор и PNG-кодирование без параллелизма; `get_render_tiles` и `TileCache` остаются под lock в Phase A Canvas View; большие экспорт/импорт синхронны |
| Безопасность | 8.5/10 | Loopback-only bind/Host/Origin, per-run токен, capability-профили, constant-time сравнение, path-jail/симлинки, атомарная запись, лимиты zip-bomb/размеров, redaction/audit с SHA-256 digest, prompt-injection тесты, `#![forbid(unsafe_code)]` во всех крейтах | Нет централизованного rate limit между несколькими attached MCP-клиентами; нет подписи бинарей; transport attached RPC — TCP JSON-lines, не named pipe/UDS |
| Надёжность/восстановление | 8/10 | Crash-recovery journal (снимок + sidecar, restore/discard, очистка .tmp), повреждённые `.pixora` (CRC/TOC/truncation), идемпотентность, graceful shutdown attached RPC, single-instance lock устойчив к crash (ОС снимает advisory lock) | Recovery journal хранит один последний снимок на документ без WAL/поколений/троттлинга; нет автосохранения на диск |
| Тестирование и CI | 9/10 | **550 passed, 0 failed, 10 ignored** (89 сьютов), archtests **12/12**, golden PNG/Canvas/onion/рендер, `scripts/check.ps1`, ручные ignored-бенчмарки, реальный browser smoke E2E (`p22_browser_smoke`, graceful skip без Chromium), native window `--smoke` в CI на Windows/Linux(Xvfb)/macOS; Windows/Ubuntu CI зелёные | macOS runner периодически застревает в `queued`/apt-get (инфраструктура); бенчмарки без CI-порогов; интерактивный native E2E не автоматизирован |
| Дистрибуция и релиз | 7/10 | `scripts/package.ps1`/`package.sh` собирают переносимый бандл с тремя бинарями, проверкой версий, `SHA256SUMS.txt` и архивами zip/tar.gz; версия `1.0.0` (Stage 14), `dist/pixora-1.0.0-windows-amd64/` пересобран и проверен; CI release workflow (`.github/workflows/release.yml`) собирает бандл на Ubuntu/Windows/macOS и загружает артефакты (Stage 15) | Бандл **unsigned**, без ОС-инсталлятора/автообновления и автоматической публикации GitHub Release; `dist/` не коммитится |
| Документация | 8.5/10 | Архитектура (24 документа, 16 ADR, диаграммы), планы/отчёты/спеки всех этапов, IADR, руководства пользователя/релиза, актуальные ограничения | Некоторые исторические отчёты сохраняют устаревшие формулировки (закрыты заметками Stage 9–15); оценка готовности — внутренняя, без внешних UX-исследований |

## 3. Что уже закрыто после 1.0 (Stages 1–15)

- **Stage 1–3:** безопасность attached RPC (capability-токены, discovery-файл, replay-защита), единый реестр разрешений и аудит, конкурентность/надёжность attached RPC (пул воркеров, backpressure, таймауты, graceful shutdown).
- **Stage 4–5:** AI Context API (facts/delta/visual context, revision ledger/epoch, `state_hash`, two-phase выполнение, исторические preview/diff/inspect) и Operation Plan (`plan_operations` dry-run с impact/preview, guard-поля `expected_revision`/`expected_revision_epoch`/`expected_state_hash` для `apply_operations`).
- **Stage 6–8:** MCP resources/prompts (`context` resource с query `detail`/`token_budget`/`sections`, 9 шаблонов, 8 промптов), E2E/fault-matrix приёмка (MCP stdio/HTTP, attached, concurrency), live-уведомления AI Context и lease-события.
- **Stage 9:** реальный детерминированный DEFLATE-энкодер (LZ77 + fixed/dynamic Huffman) для `.pixora`/PNG/ASE/preview — кратное уменьшение файлов (golden `.pixora` 20 936→2 188 Б и 8 727→2 087 Б; B2 `.pixora` 128×128 full 284 087→3 493 Б).
- **Stage 10:** Desktop UI preview через two-phase Phase B без `Mutex<DesktopApp>` с latest-wins и stale lease guard.
- **Stage 11:** Desktop Canvas View (`canvas_raw`/`canvas`) — композиция/PNG в Phase B без lock, latest-wins; SPA тихо игнорирует вытесненные кадры.
- **Stage 12:** single-instance для нативного окна (ОС advisory lock, `--allow-multiple`, `PIXORA_DESKTOP_SINGLE_INSTANCE_DIR`), обновление упаковочных скриптов и эта оценка готовности.
- **Stage 13:** PNG reader 16-bit и Adam7; GIF dither (`floyd_steinberg`/`bayer`) и diff-кадры (`optimize_frames` с disposal 1, прозрачным skip, fallback при стираниях); обновлены MCP-схема/доки и SPA Export.
- **Stage 14:** версия workspace/бинарей/бандла `1.0.0`; автоматизированный browser smoke E2E (headless Chromium через dependency-free CDP/WebSocket: SPA-диалог, рисование, canvas-пиксели, save, PNG export); бандл `dist/pixora-1.0.0-windows-amd64` пересобран, checksums и release HTTP smoke проверены.
- **Stage 15:** native `--smoke` (загрузка SPA в системном WebView, CI на Windows/Linux Xvfb/macOS); CI release workflow для сборки бандла на трёх ОС и загрузки артефактов; архивы zip/tar.gz в упаковочных скриптах.

## 4. Блокеры для публичного GA (P0)

**Закрыто в Stage 13–15:** форматы (PNG 16-bit/Adam7, GIF dither/diff), пересборка/верификация бандла и версия `1.0.0`, автоматизированный browser smoke E2E, CI-упаковка с архивами и native window `--smoke` в CI на Windows/Linux/macOS.

Оставшийся блокер:

1. **Подпись и ОС-инсталлятор + публикация релиза.** Нужны ОС-инсталлятор/пакет (MSI/NSIS, pkg/dmg, deb/AppImage), подпись артефактов и автоматическая публикация GitHub Release (workflow уже собирает и загружает артефакты, но не создаёт подписанный релиз); без этого публичное распространение уязвимо к предупреждениям ОС и неудобно пользователям.

## 5. Рекомендуемые следующие шаги (P1, post-GA)

- Live-события AI Context для `tool_pointer`/playback/view-intent (сейчас только `context_seq`/TTL 5s).
- Фоновые задачи для `export_*`/`save_document`/`open_document` с прогрессом/отменой (сейчас синхронно; `background=true` только у `apply_operations`).
- Централизованный rate limit между attached-клиентами и опциональный named pipe/UDS транспорт.
- Многоснимковый recovery journal/WAL и автосохранение; дисковый Artifact Store.
- Параллельная/потоковая компрессия и PNG-фильтры (улучшение B2/B13), пользовательские уровни сжатия.
- Расширение live-бенчмарков и CI-порогов (сейчас ручные ignored-прогоны в debug).

## 6. Вывод для принятия решения

- **Можно ли использовать Pixora сейчас локально?** Да: основной цикл «создать → рисовать/анимировать → AI-агент через MCP → preview/diff/plan → guarded commit/undo → сохранить/экспортировать» покрыт тестами и приёмкой S01–S28; Desktop UI и нативное окно работают на Windows, web-вариант кроссплатформенный.
- **Можно ли публиковать как GA-продукт сегодня?** Почти: бандл пересобран, версия выровнена, browser E2E и native WebView smoke автоматизированы, CI собирает бандлы на трёх ОС (Stage 14–15); остаётся подпись/ОС-инсталлятор и публикация подписанного релиза.
- **Что даст наибольший прирост готовности?** В порядке приоритета: (1) подпись/ОС-инсталлятор и автоматическая публикация GitHub Release, (2) live-события и фоновые задачи экспорта, (3) параллельная компрессия/PNG-фильтры и импорт GIF, (4) интерактивный native E2E.
