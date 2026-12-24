# Post-1.1.0 readiness improvements

- **Дата:** 24.12.2026
- **База:** `main` после релиза `v1.1.0` (`047317c`, PR #17) + изменения готовности пост-релиза
- **Область:** выполнимые пункты из оценки готовности 8.5/10 без изменения `pixora-core`/`pixora-app` и без перевыпуска тега `v1.1.0`.

## 1. Что сделано

### 1.1 Accessibility-режим (контраст и крупные hit-area)

- Новый параметр настроек `large_targets` (`settings/update`, `UiSettings::to_json`, i18n ru/en `option.large_targets`) с чекбоксом «Крупные области нажатия» в Settings → Доступность.
- CSS-режим `html.large-targets`: увеличенные кнопки, icon-button’ы, вкладки, меню, tool-grid, swatches, чекбоксы, поля ввода, range-thumb и splitter’ы; увеличенные `:focus-visible`-кольца; размеры (`--appbar-h`, `--tabs-h`, `--status-h`, `--split`) подстроены под крупные цели.
- `high-contrast` усилен: `--text-secondary/#E4E7EF`, `--text-muted/#BEC4D2`, `--accent-border`, статусные цвета, радиус focus-ring; добавлен `@media (prefers-contrast: more)` с теми же токенами.
- Добавлен `@media (prefers-reduced-motion: reduce)` (автоуважение системной настройки) помимо ручного `reduce_motion`.
- `p22_browser_smoke` расширен реальным сценарием: Settings → включение High contrast / Larger hit targets / Reduce motion → проверка классов на `<html>`, persisted `settings.large_targets` и фактической высоты `.tool-btn` (≥ 36 px).

### 1.2 Разделение `app.html`

- Вместо одного файла ~4 700 строк SPA разделена на встраиваемые ассеты, отдаваемые loopback-сервером с теми же строгими заголовками (`no-store`, `nosniff`, без CORS):
  - `app.html` — HTML-оболочка и ссылки на ассеты (~23 КБ);
  - `app.css` — стили и accessibility-режимы;
  - `app-i18n.js` — каталог строк `UI_TEXT`;
  - `app-core.js` — состояние, API-хелперы, тема, snapshot;
  - `app-canvas.js` — раскладка, миниатюры, Canvas View;
  - `app-ui.js` — панели, меню, command palette, рендер UI;
  - `app-dialogs.js` — модальные окна и диалоги;
  - `app-main.js` — делегирование событий, горячие клавиши, polling, boot.
- Классические same-origin скрипты загружаются по порядку и разделяют глобальное лексическое окружение (каждый файл в `"use strict"`), внешних запросов/CDN/сборщика нет.
- `web.rs` экспортирует `APP_CSS`, `APP_SCRIPTS` (маршрут → исходник) и `APP_JS` (конкатенация для аудит-проверок); тесты проверяют отдачу `/app.css` и `/app-*.js`, Content-Type, HEAD, 404 и отсутствие токена.

### 1.3 Интерактивный native E2E

- `pixora-desktop-native --smoke` теперь не только ждёт загрузку SPA: скрипт в реальном системном WebView открывает диалог New, создаёт документ 16×16, выбирает `filled_rectangle`, задаёт цвет через `palette/color`, проводит `pointer/down → move → up`, обновляет состояние и проверяет красные пиксели через `canvas.getContext("2d").getImageData`.
- Таймаут увеличен до 45 с; результат `pixora-smoke-ok`/`pixora-smoke-fail` возвращается через IPC, как и раньше.
- Локальная проверка на Windows (WebView2): `Pixora Desktop native smoke: ok` (exit 0). В CI шаг выполняется на Windows/Linux (Xvfb)/macOS.

### 1.4 Пороги производительности в CI

- `p8_benchmarks` получил debug-бюджеты по медиане (`MEDIAN_BUDGET_MS`) и печатает `median_ms`/`budget_ms`/`PASS|FAIL`:

| Замер | Бюджет медианы (debug) | Локальная медиана (24.12.2026) |
|---|---:|---:|
| `p8_b10_compose_viewport_512_overlays` | 500 мс | 29.0 мс |
| `p8_b10_pan_render_canvas_256_cached` | 300 мс | 15.2 мс |
| `p8_b10_zoom_render_canvas_256_cached` | 300 мс | 14.9 мс |
| `p8_b12_export_preview_png_256` | 400 мс | 52.3 мс |
| `p8_b12_export_png_artifact_256` | 400 мс | 44.7 мс |
| `p8_b12_staged_preview_png_256` | 600 мс | 76.3 мс |

- Бюджеты намеренно свободные (8–20× локального debug-замера), чтобы не флейкать на общих CI-раннерах, но ловить регрессии на порядок.
- В `.github/workflows/ci.yml` добавлен шаг `Performance thresholds (B10/B12)` на `ubuntu-latest`: `cargo test --locked -p pixora-desktop --test p8_benchmarks -- --ignored --nocapture`.

### 1.5 Release workflow

- В `.github/workflows/release.yml` добавлены явные `permissions: contents: read`, `timeout-minutes: 45` для матрицы упаковки и job `publish GitHub Release assets` (только для тегов `v*`): скачивает все три артефакта, создаёт release при отсутствии, загружает `*.zip`, `*.tar.gz` и `release-archives.sha256` через `gh release upload --clobber`.
- **Итог по `startup_failure` и артефактам:** причина runs #2–#5 не подтверждена (вероятно, временная проблема GitHub Actions); после мержа PR #18 (`09a70dc`) и повторного `workflow_dispatch` на теге `v1.1.0` run #6 собрал Ubuntu и Windows, а run #8 (`51626127387`) успешно завершил все три jobs, включая macOS. Из run #8 скачаны и проверены: `pixora-1.1.0-linux-x86_64.tar.gz` (9 619 921 Б), `pixora-1.1.0-darwin-arm64.tar.gz` (8 753 885 Б, 31/31 checksum’ов совпали), `pixora-1.1.0-windows-amd64.zip` (уже опубликован локальный бандл); все три архива и обновлённый `release-archives.sha256` (295 Б, SHA-256 всех трёх архивов) прикреплены к GitHub Release `v1.1.0`, тело релиза дополнено разделом «Бандлы релиза». macOS runner периодически остаётся в очереди (CI #110 macOS job прошёл успешно, включая интерактивный native `--smoke`).

### 1.6 Unsigned OS-установщики и portable updater

- **Windows NSIS:** `packaging/windows/pixora.nsi` + `scripts/package.ps1` — `Pixora-<version>-windows-<arch>-setup.exe` (per-user установка в `%LOCALAPPDATA%\Programs\Pixora`, ярлыки Start Menu/Desktop, uninstaller, запись в Uninstall registry). Release workflow автоматически проверяет/ставит NSIS (`choco install nsis`, если `makensis` не найден). Флаг `-SkipInstaller` отключает сборку.
- **Linux `.deb`:** `scripts/package.sh` при наличии `dpkg-deb` собирает `pixora-<version>-linux-<arch>.deb` (`-Zxz`): `/usr/lib/pixora/*`, symlink’и `/usr/bin/pixora-{desktop,desktop-native,mcp}`, `/usr/share/applications/pixora.desktop`, `Depends: libc6, libgcc-s1`, `Recommends` WebKitGTK/GTK/soup.
- **macOS `.dmg`:** `scripts/package.sh` при наличии `hdiutil` собирает `pixora-<version>-darwin-<arch>.dmg` (бандл + symlink `Applications`).
- **Portable updater:** `scripts/update.ps1` и `scripts/update.sh` кладутся в бандл:
  - запрашивают `releases/latest` GitHub, сравнивают версию с локальным `pixora-desktop --version` (`--check`/`-CheckOnly` → exit 10, если доступно обновление);
  - скачивают архив для текущей ОС/архитектуры, проверяют SHA-256 по `release-archives.sha256` и все файлы бандла по `SHA256SUMS.txt`;
  - сохраняют старые бинарники в `.backup-<version>`, заменяют файлы бандла. Требует закрыть запущенный Pixora; не является фоновым/тихим автообновлением и не требует прав администратора для portable-бандла.
- **CI-проверка:** ветка `feature/installers-and-updater` — run #11 (Windows NSIS `Pixora-1.1.0-windows-amd64-setup.exe` и Ubuntu `.deb`) и run #10 (macOS `.dmg`); внутренние checksums бандлов 34/34. Локально: `package.ps1 -SkipBuild -SkipInstaller` (34 checksum’а), `update.ps1 -CheckOnly` (up to date, exit 0) и `update.ps1 -Force` (download → archive checksum → bundle checksums → backup → replace, exit 0).
- **Публикация `v1.1.0`:** run #12 (`51634925665`) собрал установщики из tag-кода `047317c` на всех трёх ОС (success); к GitHub Release `v1.1.0` прикреплены `Pixora-1.1.0-windows-amd64-setup.exe` (4 346 514 Б), `pixora-1.1.0-linux-x86_64.deb` (5 730 356 Б), `pixora-1.1.0-darwin-arm64.dmg` (9 810 037 Б); внутренние `SHA256SUMS.txt` бандлов — 33/33; `release-archives.sha256` обновлён (590 Б, SHA-256 всех 6 архивов/установщиков), тело релиза дополнено списком установщиков.

## 2. Проверки

- `scripts/check.ps1` — **All checks passed** (`fmt --check`, `clippy -D warnings`, workspace tests, `cargo doc`).
- `cargo test --locked -p pixora-desktop --test p22_browser_smoke -- --nocapture` — passed (реальный headless Chromium/Edge, включая accessibility-сценарий).
- `cargo test --locked -p pixora-desktop --test p8_benchmarks -- --ignored --nocapture` — 6/6 PASS.
- `cargo test --locked -p pixora-adapter-native` — 6 passed; локальный `pixora-desktop-native --smoke` — `ok`.
- CI run #110 на `main` — success на Ubuntu, Windows и macOS; интерактивный native `--smoke` прошёл на всех трёх ОС (Windows, Linux Xvfb, macOS), debug-пороги B10/B12 — на Ubuntu.
- `cargo test --locked -p pixora-desktop --test p8_shell --test p8_dialogs_web --test p19_ui_preview --test p20_canvas_phase_b --test p23_ui_redesign` — passed.
- Release bundle run #8 (тег `v1.1.0`) — success на Ubuntu/Windows/macOS; Linux и macOS архивы и `release-archives.sha256` прикреплены к GitHub Release `v1.1.0`.
- `bash -n scripts/package.sh`, `bash -n scripts/update.sh` — syntax OK; PowerShell parser — `scripts/package.ps1`/`scripts/update.ps1` syntax OK.
- CI installers: ветка run #11 — Windows NSIS + Ubuntu `.deb`, run #10 — macOS `.dmg`; tag-код run #12 — все три ОС, установщики прикреплены к GitHub Release `v1.1.0`; внутренние checksums бандлов 33/33 (tag-код) и 34/34 (ветка).

## 3. Что остаётся внешним / требует действий пользователя

1. **Ротация GitHub PAT**, случайно попавшего в вывод ранее (значение не воспроизводится), и **подтверждение email** аккаунта GitHub (из-за него `git push` тега был отклонён 403).
2. **Подпись кода** (Windows Authenticode/EV, Apple Developer ID + notarization, Linux signing) — требуются сертификаты/аккаунты; установщики пока unsigned.
3. **Полноценное фоновое автообновление внутри приложения** — portable updater (`update.ps1`/`update.sh`) требует ручного запуска; для silent/self-update нужны подписанные артефакты, канал обновлений и политика отката.
4. **Примечание:** новые правки post-1.1.0 в `main` (`09a70dc`, `99a30b3` и последующие) не входят в тег `v1.1.0`; архивы `v1.1.0` собраны из тега `047317c`. macOS runner GitHub Actions периодически ставит jobs в очередь на несколько минут, но сборка и smoke на macOS проходят.
