# Оценка готовности продукта Pixora

- **Дата оценки:** 24.12.2026
- **База:** `main` после релиза `v1.1.0` (`047317c`, PR #17) + post-1.1.0 улучшения готовности (`POST_1_1_0_READINESS_REPORT.md`)
- **Обновление 1.1.0:** Creative Studio UI, UX Polish (18 исправлений), версия `1.1.0`, README с реальными скриншотами; GitHub Release `v1.1.0` опубликован с Windows-архивом и release notes, тег `v1.1.0` указывает на `047317c`.
- **Обновление post-1.1.0:** добавлены accessibility-режим (`large_targets`, усиленный `high_contrast`, `prefers-contrast`/`prefers-reduced-motion`), разделение SPA на встроенные ассеты (`app.html` + `app.css` + 6 `app-*.js`), интерактивный native E2E в `pixora-desktop-native --smoke`, debug-пороги производительности B10/B12 в CI, job `publish GitHub Release assets` в release workflow.
- **Метод:** аудит кода, тестов, бенчмарков, упаковки и документации; локальный прогон `scripts/check.ps1`, `p22_browser_smoke` (реальный Edge/Chrome headless, включая accessibility-сценарий), `p8_benchmarks` (6/6 PASS), `pixora-desktop-native --smoke` (WebView2, `ok`), упаковка и проверка бандла. Это внутренняя оценка команды реализации; внешние пользовательские исследования/бета-тесты не проводились.

## 1. Итоговый вердикт

**Pixora 1.1.0 — уверенный Release Candidate / Production-ready для локального использования и early-adopter релиза; для публичного GA остаются внешние блокеры: подпись/ОС-инсталляторы/автообновление, стабильный release workflow GitHub Actions и ротация засвеченного токена/подтверждение email.**

- **Ядро, Application API, MCP и AI-контур:** технически зрелые — **9.0/10** (552 теста, archtests 12/12, 9/9 ручных performance-тестов; в 1.1.0 core/app не менялись).
- **Desktop UI и UX:** **9.2/10** — Creative Studio, accessibility-режим контраста/крупных hit-area, SPA разделена на модули без сборщика и внешних запросов, реальные скриншоты.
- **Форматы файлов:** **8.5/10** — `.pixora`/PNG (16-bit/Adam7 import)/ASE/GIF (dither/diff)/спрайт-листы/JSON/палитры; PNG writer 8-bit/filter 0, импорта GIF нет.
- **Дистрибуция и релиз-инженерия:** **7.0/10** — Windows- и Linux-бандлы `1.1.0` собраны/проверены и приложены к GitHub Release (плюс `release-archives.sha256`), в release workflow добавлен publish-job; но бандл unsigned, без ОС-инсталляторов/автообновления, а macOS job остаётся в очереди `queued` из-за недоступности macOS runner’а GitHub, поэтому macOS-архив `v1.1.0` пока не приложен.
- **Качество и безопасность:** **8.3/10** — loopback-only, capability-токены, audit, path-jail, `forbid(unsafe_code)`; нужны ротация GitHub PAT и подпись бинарей.

**Итоговая оценка:** **8.7/10** — локальное использование **9/10**, публичный GA **7/10**.

## 2. Матрица готовности

| Направление | Оценка | Что подтверждено | Основные пробелы |
|---|---|---|---|
| Ядро (модель, пиксели, цвет, история, рендер, анимация, инструменты) | 9.0 | CoW-тайлы 64×64, 19 blend-режимов, undo/redo/checkpoint’ы, linked cels, playback, 12 инструментов, golden’ы рендера | Нет известных блокеров; очень большие документы и многопоточная композиция не оптимизированы |
| Application API | 9.0 | 126 операций, единый реестр разрешений/подтверждений, lease/TTL, идемпотентность, two-phase Phase A/B/C, audit | In-memory документы/история/артефакты/аудит между перезапусками (переносится `.pixora` + recovery journal) |
| MCP-адаптер и AI Context | 9.0 | 68 инструментов, stdio + Streamable HTTP, attached RPC, MRTR/подтверждения, rate limit, resources/prompts, context/delta/diff/inspect, `plan_operations`, live-уведомления, E2E/fault-matrix | Нет live-событий для `tool_pointer`/playback/view; фоновые Tasks только для `apply_operations` |
| Форматы файлов | 8.5 | `.pixora` v1.0, реальный DEFLATE, PNG 8/16-bit + Adam7 reader, ASE, GIF export с дизерингом/`optimize_frames`, спрайт-листы, JSON, палитры | PNG writer 8-bit/filter 0/non-interlaced; импорт GIF отсутствует; ограничения ASE tilemap; синхронная компрессия |
| Desktop UI (`pixora-desktop` + native) | 9.2 | SPA на встроенных модулях (`app.css` + 6 `app-*.js`), ru/en, темы, accessibility (`high_contrast`, `large_targets`, `reduce_motion`, `prefers-contrast`/`prefers-reduced-motion`), Canvas View с LRU, инструменты/панели/таймлайн/AI Activity, диалоги, loopback web-shell, `--app-window`, нативное окно (WebView2/WKWebView/WebKitGTK), Phase B preview/canvas, single-instance, browser E2E + интерактивный native `--smoke` | `app.html` разделён по ответственности, но без сборщика/минификации; эвристика инкрементального reducer по `dirty`; минимальная виртуализация списков; фоновых задач экспорта с прогрессом/отменой нет |
| Производительность | 8.3 | B10/B12 debug-бюджеты медианы (300–600 мс) и запуск в Linux CI; двухфазный preview/Canvas View без удержания общего lock; детерминированный DEFLATE; лимиты кэшей | Пороговые значения только debug-профиля и намеренно свободные (ловят регрессии на порядок); CPU-композитор и PNG-кодирование без параллелизма; `get_render_tiles`/`TileCache` в Phase A под lock |
| Безопасность | 8.3 | Loopback-only bind/Host/Origin, per-run токен, capability-профили, constant-time, path-jail/симлинки, атомарная запись, лимиты, redaction/audit, prompt-injection тесты, `#![forbid(unsafe_code)]` | Нет централизованного rate limit между attached-клиентами; нет подписи бинарей; нужна ротация засвеченного GitHub PAT и подтверждение email |
| Надёжность/восстановление | 8.0 | Crash-recovery journal, восстановление/discard, проверка повреждённых `.pixora`, идемпотентность, graceful shutdown, single-instance lock | Один последний снимок recovery на документ без WAL/поколений; нет автосохранения на диск |
| Тестирование и CI | 9.0 | **552 passed, 0 failed, 10 ignored** (workspace), archtests **12/12**, golden PNG/Canvas/onion, `scripts/check.ps1`, browser smoke E2E (`p22_browser_smoke`, включая accessibility-настройки), интерактивный native `--smoke` (Windows и Linux Xvfb прошли в CI), debug-пороги B10/B12 в Ubuntu CI; Windows/Ubuntu CI зелёные | macOS job остаётся в `queued`/отменяется без назначенного runner’а (инфраструктура GitHub); runs #2–#5 release workflow дали `startup_failure` до повторного запуска #6 |
| Дистрибуция и релиз | 7.0 | `scripts/package.ps1`/`package.sh`: три бинаря, проверка версий, `SHA256SUMS.txt`, zip/tar.gz; GitHub Release `v1.1.0` опубликован с Windows- и Linux-архивами (Linux: 31/31 checksum’ов совпали) и `release-archives.sha256`; release workflow собирает 3 ОС и (для тегов) публикует архивы + checksums | Бандл **unsigned**, без ОС-инсталляторов (MSI/NSIS, dmg/pkg, deb/AppImage) и автообновления; macOS-архив `v1.1.0` не приложен — macOS job в `queued` из-за недоступности runner’а; post-1.1.0 правки в `main` не входят в тег `v1.1.0` |
| Документация | 9.0 | README с реальными скриншотами и разделами post-1.1.0, release notes, аудит/отчёты UX, руководства, ограничения, `POST_1_1_0_READINESS_REPORT.md` | Оценка готовности внутренняя, без внешних UX-исследований |
| Сопровождаемость | 8.8 | Чистые границы крейтов, SPA разделена на 6 JS-модулей + CSS + HTML-оболочку, единые `APP_SCRIPTS`/`APP_JS` для отдачи и аудита | Нет сборщика/линтера JS/бандлинга; `app-ui.js` остаётся крупным модулем (~130 КБ) |

## 3. Что уже закрыто после 1.0

- **Stages 1–15:** MCP hardening (attached RPC, permissions/audit, concurrency, AI Context, Operation Plan, resources/prompts, live-уведомления), реальный DEFLATE, Phase B preview/canvas, single-instance, форматы (PNG 16-bit/Adam7, GIF dither/diff), browser smoke E2E, CI-упаковка и native window smoke.
- **1.1.0:** Creative Studio UI redesign, UX polish, версия `1.1.0`, README со скриншотами, пересобранный и проверенный Windows-бандл, GitHub Release `v1.1.0`.
- **Post-1.1.0:** accessibility-режим (контраст + крупные hit-area + системные prefers-*), разделение `app.html` на встроенные ассеты, интерактивный native E2E, debug-пороги производительности в CI, publish-job для тегов в release workflow.

## 4. Блокеры для публичного GA (P0)

1. **Подпись и ОС-инсталляторы + автообновление.** Нужны подпись артефактов (Windows Authenticode/EV, Apple Developer ID + notarization, Linux), инсталляторы/пакеты (MSI/NSIS, dmg/pkg, deb/AppImage) и механизм обновлений.
2. **macOS runner / нестабильный GitHub Actions.** `Release bundle` runs #2–#5 завершились `startup_failure` с 0 jobs, run #4 завис в `queued`; после мержа PR #18 run #6 успешно собрал Ubuntu и Windows, но macOS job (как и macOS jobs CI #105, #108–#110) остаётся в `queued` без runner’а. Windows- и Linux-архивы `v1.1.0` опубликованы; после назначения macOS runner’а нужно скачать macOS-архив из run #6 и приложить к релизу.
3. **Гигиена аккаунта:** ротировать GitHub PAT, ранее попавший в вывод (значение не воспроизводится), и подтвердить email (из-за неподтверждённой почты `git push` тега был отклонён 403; тег создан через API).

## 5. Рекомендуемые следующие шаги (P1)

- Live-события AI Context для `tool_pointer`/playback/view-intent; фоновые задачи экспорта/сохранения с прогрессом/отменой.
- Централизованный rate limit между attached-клиентами; опциональный named pipe/UDS транспорт.
- Многоснимковый recovery journal/WAL и автосохранение; дисковый Artifact Store.
- Параллельная/потоковая компрессия и PNG-фильтры; пользовательские уровни сжатия.
- Сборщик/линтер для SPA-модулей (без потери офлайн-встроенности) и дальнейшее дробление `app-ui.js`.
- Импорт GIF и 16-bit/Adam7 PNG writer.

## 6. Вывод для принятия решения

- **Можно ли использовать Pixora сейчас локально?** Да: цикл «создать → рисовать/анимировать → AI-агент через MCP → preview/diff/plan → guarded commit/undo → сохранить/экспортировать» покрыт тестами и приёмкой; Desktop UI и нативное окно работают на Windows, web-вариант кроссплатформенный; accessibility-режим и интерактивный native smoke добавлены.
- **Можно ли публиковать как GA-продукт сегодня?** Ещё нет: Windows- и Linux-релиз `v1.1.0` опубликованы, но нет подписи/инсталляторов/автообновления и macOS-архива из-за недоступности macOS runner’а GitHub.
- **Что даст наибольший прирост готовности?** (1) подпись/инсталляторы/автообновление, (2) публикация macOS-архива `v1.1.0` и стабильность macOS runner’а/release workflow, (3) ротация токена и подтверждение email, (4) фоновые задачи/live-события и параллельная компрессия.
