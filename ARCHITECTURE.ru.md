# Wayloop — Архитектура, инварианты безопасности и руководство разработчика

[English](ARCHITECTURE.md) | [Русский](ARCHITECTURE.ru.md) · [README](README.ru.md)

> **Уведомление для разработчиков и ИИ-агентов**: Данный документ является каноническим справочником по архитектуре **Wayloop**, инвариантам безопасности, особенностям протоколов Wayland, правилам интернационализации (i18n) и поэтапной дорожной карте. Блоки с пометкой **Реализовано (Этап 4 + Локальный OCR / `v1.3.1`)** описывают фактический код в репозитории; блоки **Запланировано (Этап 5)** (а также опциональный `landlock`) фиксируют целевую архитектуру следующих этапов.

---

## Содержание

1. [Обзор системы и ключевая философия](#1-обзор-системы-и-ключевая-философия)
2. [Структура репозитория и Cargo Workspace](#2-структура-репозитория-и-cargo-workspace)
   - [2.1 Крейты и фича-флаги](#21-крейты-и-фича-флаги)
   - [2.2 Зоны ответственности файлов и ключевые типы](#22-зоны-ответственности-файлов-и-ключевые-типы)
3. [Архитектура процессов и жизненные циклы](#3-архитектура-процессов-и-жизненные-циклы)
   - [3.1 Мультипроцессная модель монолита](#31-мультипроцессная-модель-монолита)
   - [3.2 Жизненный цикл демона (`flock`, сокет `0600`, `SO_PEERCRED`)](#32-жизненный-цикл-демона-flock-сокет-0600-so_peercred)
   - [3.3 Жизненный цикл захвата и оверлея](#33-жизненный-цикл-захвата-и-оверлея)
   - [3.4 Двойной Watchdog и защита от зависания экрана](#34-двойной-watchdog-и-защита-от-зависания-экрана)
4. [Особенности и протокольные подводные камни Wayland](#4-особенности-и-протокольные-подводные-камни-wayland)
   - [4.1 Захват экрана и нормализация пикселей](#41-захват-экрана-и-нормализация-пикселей)
   - [4.2 Буфер обмена Wayland и время его жизни](#42-буфер-обмена-wayland-и-время-его-жизни)
   - [4.3 Мультимониторность и дробное масштабирование (HiDPI)](#43-мультимониторность-и-дробное-масштабирование-hidpi)
   - [4.4 Геометрия свободной обводки (лассо) и bounding box](#44-геометрия-свободной-обводки-лассо-и-bounding-box)
   - [4.5 Графический вывод: `layer-shell` против `xdg-toplevel`](#45-графический-вывод-layer-shell-против-xdg-toplevel)
5. [Двуязычная модель и интернационализация (i18n)](#5-двуязычная-модель-и-интернационализация-i18n)
6. [Базовые инварианты и контракты безопасности](#6-базовые-инварианты-и-контракты-безопасности)
7. [Поэтапный план разработки (Roadmap) и Definition of Done](#7-поэтапный-план-разработки-roadmap-и-definition-of-done)
8. [Плейбук расширения](#8-плейбук-расширения)
9. [Протокол верификации и правила Git](#9-протокол-верификации-и-правила-git)

---

## 1. Обзор системы и ключевая философия

**Wayloop** — монолитная отказоустойчивая утилита визуального поиска (*Circle to Search*), захвата скриншотов и управления буфером обмена для Linux / Wayland на Rust. Она заменяет разрозненные связки `grim + slurp + wl-copy + cliphist + rofi` единым нативным бинарником (`wayloop`).

### Шесть базовых архитектурных столпов

1. **UX «в один жест» без лишних кликов**:
   - Режим и целевое действие (`copy`, `save`, `both`, `ocr`, `lens`) задаются заранее (через флаги CLI, верхнюю плавающую капсулу тулбара или колесо мыши одной рукой). После отпускания ЛКМ действие выполняется мгновенно без окон подтверждения.
2. **RAM-first (ноль мусора на диске)**:
   - Кадры экрана, история буфера обмена (`persist = false` по умолчанию) и будущие сетевые пейлоады живут исключительно в RAM. Запись на диск происходит только при явном действии `save` / `both`, при явно включённом `[clipboard].persist = true` или при установке моделей через `wayloop ocr download|install` и строго атомарно с правами `0600`.
3. **0 МБ VRAM в простое демона и быстрый старт**:
   - `wayloop daemon` работает полностью headless (без GUI и GPU-контекстов). Временные подпроцессы (`__overlay`, `__clip` и `__ocr`) работают строго на CPU через `smithay-client-toolkit` + `tiny-skia` / `rten`, чтобы исключить задержки прогрева GPU-драйверов, и возвращают 100% RAM при выходе.
4. **Единый бинарник, модульный Cargo Workspace**:
   - Пользователь устанавливает один бинарный файл `wayloop`, а внутри код разделён на независимые крейты (`wayloop-core`, `wayloop-capture`, `wayloop-clipboard`, `wayloop-overlay`, `wayloop-providers`, `wayloop-ocr` и запланированный крейт Этапа 5 `wayloop-result`).
5. **Минимальные привилегии и изоляция сбоев**:
   - Не требуются `root`, SUID или доступ к `/dev/input`. Глобальные хоткеи настраиваются в композиторе Wayland. Фоновые действия над кропом выполняются в изолированных задачах `tokio::spawn`, чтобы сбой буфера или провайдера не уронил демон.
6. **Строгая поэтапность (No Feature Creep)**:
   - Разработка идёт строго по 5 этапам без затягивания зависимостей будущих этапов раньше срока.

---

## 2. Структура репозитория и Cargo Workspace

### 2.1 Крейты и фича-флаги

```text
wayloop/
├── Cargo.toml                          # Манифест Workspace: rust-version="1.94", edition="2024", resolver="3", forbid(unsafe_code), строгий Clippy, урезанные фичи tokio
├── Cargo.lock
├── .github/workflows/ci.yml            # Мультиархитектурный CI (x86_64/aarch64) + динамическая джоба MSRV
├── src/
│   ├── main.rs                         # Тонкая точка входа: tikv-jemallocator (background_threads), tracing (stderr для __ocr), sync / Tokio new_current_thread()
│   ├── cli.rs                          # Структуры clap и сборка двуязычной справки (build_cli_command)
│   ├── commands.rs                     # Обработчики CLI-команд и быстрый IPC PNG-путь
│   ├── ocr_cli.rs                      # CLI управления моделями `wayloop ocr` и JSON-воркер `wayloop __ocr`
│   ├── daemon.rs                       # Фасад демона: DaemonState, запуск flock/сокета, shutdown и drain lens/crop/ocr семафоров
│   ├── daemon/                         # socket.rs, spawner.rs, dispatch.rs, actions.rs, ocr_runner.rs (+ *_test.rs)
│   ├── client.rs                       # Async Unix IPC-клиент (с восстановлением ошибок на EPIPE; sync в wayloop-core::ipc::client)
│   ├── notify.rs                       # Локализованные D-Bus уведомления через zbus (copy, save, both, ocr, error)
│   └── overlay_mgr.rs                  # Единый UiProcessManager, мьютекс переходов и фоновый reaper (__overlay и __clip)
└── crates/
    ├── wayloop-core/                   # config/{io,templates/{en,ru}.toml}, i18n/{en,ru}, ipc/client, theme, geometry, storage
    ├── wayloop-capture/                # CaptureBackend, мультимониторный screencopy, 16x16 тайловые повороты, кроп, fast/default PNG
    ├── wayloop-clipboard/              # ClipboardHistory (Arc<[u8]>, BufWriter вне мьютекса), eventfd watcher, wl-clipboard-rs
    ├── wayloop-overlay/                # primitives, toolbar/*, state/*, clip_ui/*, smart, motion, text, render
    ├── wayloop-providers/              # Визуальный поиск, loopback HTTP-трамплин, fast-path RGB8 препроцессинг
    ├── wayloop-ocr/                    # Чистый Rust движок PP-OCRv5 (rten 0.26, rten-tensor 0.26), DBNet/CTC, фикс омоглифов, защищённый загрузчик ureq/rustls
    └── wayloop-result/                 # [Запланировано — Этап 5] Плавающее окно xdg-toplevel (Vision LLM)
```

*Модульные тесты каждого рабочего файла вынесены в соседний файл `<name>_test.rs` (подключается через `#[cfg(test)] #[path = "<name>_test.rs"] mod tests;`).*

#### Фича-флаги Cargo (`Cargo.toml`)

| Фича | Статус | Зависимости | Назначение |
| :--- | :--- | :--- | :--- |
| `default` | Реализовано | `["notify", "google-lens", "local-ocr"]` | Стандартная сборка с D-Bus уведомлениями, визуальным поиском и локальным OCR |
| `notify` | Реализовано | `dep:zbus` (`zbus` 6.x, `tokio`) | Локализованные системные уведомления `org.freedesktop.Notifications.Notify` |
| `portal-fallback` | Запланировано (Этап 5) | `ashpd` | Резервный захват экрана через XDG Desktop Portal для GNOME и KDE |
| `google-lens` | Реализовано | `dep:wayloop-providers` (`url`, `image/jpeg`) | Circle to Search через одноразовый loopback HTTP/1.1 трамплин в браузере (`Google`, `GoogleLensV3`, `Bing`) |
| `landlock` | Запланировано (опционально) | `landlock` | Изоляция процесса `__overlay` на уровне ядра Linux без root |
| `ai-window` | Запланировано (Этап 5) | `wayloop-result`, `iced`/`egui`, `oo7` | Плавающее окно вывода результатов и хранилище секретов |
| `local-ocr` | Реализовано | `dep:wayloop-ocr` (`rten` 0.26, `rten-tensor` 0.26, `ureq` 3.6, `rustls-rustcrypto`, `sha2`, `serde_yaml_ng`) | Автономный OCR на чистом Rust (`PP-OCRv5` det/rec, воркер `wayloop __ocr`, защищённый HTTPS-загрузчик; без `ring` на Linux) |

---

### 2.2 Зоны ответственности файлов и ключевые типы

| Путь к файлу | Статус | Назначение | Ключевые типы / функции |
| :--- | :--- | :--- | :--- |
| [src/main.rs](src/main.rs) | Реализовано | Тонкая точка входа бинарника (`tikv-jemallocator`, `tracing` в `stderr` для `__ocr`, мягкая загрузка конфига, sync оверлей/пикер/`__ocr` vs Tokio) | `main()`, `parse_log_targets()` |
| [src/cli.rs](src/cli.rs) | Реализовано | Определения CLI `clap` и двуязычная справка (`build_cli_command`), `config init\|path`, подкоманды `clip` и `ocr`, скрытые `__overlay`/`__clip`/`__ocr` | `Cli`, `Commands`, `CaptureArgs`, `ClipCommands`, `ConfigCommands`, `OcrCommands`, `OcrWorkerArgs`, `build_cli_command()` |
| [src/commands.rs](src/commands.rs) | Реализовано | Sync/async обработчики CLI, автономный `full --action save`, быстрый IPC PNG путь для `copy`/`ocr`/`lens` | `run_command()`, `run_overlay_command()`, `build_submit_crop_message()`, `capture_full_png()` |
| [src/ocr_cli.rs](src/ocr_cli.rs) | Реализовано | Обработчики `wayloop ocr download\|install\|status\|path\|remove` и ограниченный воркер `wayloop __ocr` (`stdin` PNG → `stdout` JSON) | `is_ocr_worker_invocation()`, `run_ocr_command()`, `run_ocr_worker()`, `run_ocr_worker_from_reader()`, `OcrWorkerResponse`, `OcrWorkerErrorKind` |
| [src/daemon.rs](src/daemon.rs) | Реализовано | Фасад демона (`DaemonState`), старт, остановка и дренирование (`crop_semaphore` + `lens_semaphore` + `ocr_semaphore`), блокировка reload конфига | `DaemonState`, `run_daemon()`, `read_config_meta()` |
| `src/daemon/{socket,spawner,dispatch,actions,ocr_runner}.rs` | Реализовано | `flock`, `bind_secure_socket()`, `SO_PEERCRED`, запуск подпроцессов, IPC-диспетчер (TOCTOU-безопасный `ReloadConfig`), изолированный запуск crop/lens/OCR, pipe watchdog `wayloop __ocr` (`4 МиБ` stdout / `64 КиБ` stderr) | `acquire_daemon_lock()`, `check_peer_credentials()`, `bind_secure_socket()`, `OverlaySpawner`, `handle_client()`, `execute_crop_action()`, `SubprocessOcrRunner`, `OcrRunner`, `MAX_INFLIGHT_OCR_TASKS` |
| [src/client.rs](src/client.rs) | Реализовано | Async Unix IPC-клиент (синхронные хелперы делегированы в `wayloop-core`) | `send_ipc_request()`, `send_ipc_crop()` |
| [src/notify.rs](src/notify.rs) | Реализовано | Локализованные D-Bus уведомления с кешированным `zbus::Connection` (переподключение при сбое) и таймаутом 3 с (`DBUS_NOTIFY_TIMEOUT`) | `Notifier` (`notify_saved()`, `notify_copied()`, `notify_both()`, `notify_ocr_copied()`, `notify_ocr_empty()`, `notify_error()`, `format_ocr_preview()`, `format_both_body()`) |
| [src/overlay_mgr.rs](src/overlay_mgr.rs) | Реализовано | Единый `UiProcessManager` для `__overlay`/`__clip`, блокировка переходов, флаг `shutting_down`, фоновый reaper зомби и `SIGTERM` -> grace -> `SIGKILL` | `UiProcessManager`, `ActiveUiKind`, `UiToggleOutcome`, `OverlayManager`, `OverlayCancelOutcome` |
| [crates/wayloop-core/src/lib.rs](crates/wayloop-core/src/lib.rs) | Реализовано | Корень крейта ядра и реэкспорты | `#![forbid(unsafe_code)]`, реэкспорты |
| [crates/wayloop-core/src/error.rs](crates/wayloop-core/src/error.rs) | Реализовано | Типизированные ошибки ядра (`thiserror`) | `CoreError`, `CoreResult<T>` |
| [crates/wayloop-core/src/config.rs](crates/wayloop-core/src/config.rs) | Реализовано | TOML-конфиг, `WheelMode` + миграция `scroll_switches_action`, `ClipboardConfig`, `OcrConfig`, `CaptureAction::{Both,Ocr}`, `NotificationsConfig::on_ocr`, EN/RU шаблоны, атомарное `0600` сохранение | `Config::load()`, `Config::save_to_path()`, `write_default_config()`, `WheelMode`, `ClipboardConfig`, `OcrConfig`, `CaptureAction`, `ToolbarConfig`, `SelectionConfig`, `ThemeConfig`, `SecurityConfig`, `ResolvedLanguage` |
| [crates/wayloop-core/src/theme.rs](crates/wayloop-core/src/theme.rs) | Реализовано | Движок 19-ролевых палитр Material You (M3), 9 пресетов, генерация из seed, загрузчик Termonet `colors.toml` | `MaterialPalette`, `ThemePreset`, `MotionScheme`, `ResolvedTheme`, `derive_m3_palette_from_seed()`, `load_termonet_palette()`, `resolve_theme()` |
| [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs) | Реализовано | Логическая/физическая геометрия кропа (защита от `NaN`/неположительного scale), bounding box лассо, clamp капсулы | `Point`, `Dimensions`, `CropRect`, `CropRect::to_physical()`, `bounding_box_from_points()`, `compute_toolbar_position()` |
| [crates/wayloop-core/src/storage.rs](crates/wayloop-core/src/storage.rs) | Реализовано | Атомарная запись PNG (`0600` temp с 64 попытками при коллизии + `sync_all` + `renameat_with(..., RenameFlags::NOREPLACE)`), O(1) григорианская дата, защита от path traversal, суффиксы `_1` | `sanitize_filename()`, `SimpleDateTime::from_unix_secs()`, `save_image_atomically()` |
| [crates/wayloop-core/src/ipc.rs](crates/wayloop-core/src/ipc.rs) | Реализовано | Фрейминг с 4-байтовым заголовком BE, общий sync Unix IPC-клиент (`ipc/client.rs` с чтением ошибки при `EPIPE`), сообщения буфера/reload, приватные пути runtime, проверка PNG | `IpcMessage`, `IpcResponse`, `DaemonStatus`, `ClipEntryMeta`, `ClipEntryKind`, `exchange_ipc_sync()`, `send_ipc_request_sync()`, `send_ipc_crop_sync()`, `fetch_clip_preview_sync()` |
| [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs) | Реализовано | Статические словари `EN_MESSAGES` / `RU_MESSAGES` (CLI включая `clip`, подсказки оверлея, 5-tab настройки, пикер) и русские шаблоны `clap` | `Messages`, `get_messages()`, `RU_ROOT_HELP_TEMPLATE`, `RU_SUBCOMMAND_HELP_TEMPLATE` |
| [crates/wayloop-capture/src/lib.rs](crates/wayloop-capture/src/lib.rs) | Реализовано | Корень модуля захвата, структуры мультимониторных кадров, трейт бэкенда | `CapturedFrame`, `CapturedOutput`, `CaptureBackend` |
| [crates/wayloop-capture/src/error.rs](crates/wayloop-capture/src/error.rs) | Реализовано | Типизированные ошибки захвата | `CaptureError`, `CaptureResult<T>` |
| [crates/wayloop-capture/src/pixel.rs](crates/wayloop-capture/src/pixel.rs) | Реализовано | Нормализация `wl_shm` форматов (`y_invert`, stride), повороты, кроп, кодирование PNG | `OutputTransform`, `ShmPixelFormat`, `normalize_to_rgba8()`, `apply_output_transform()`, `crop_rgba8()`, `encode_to_png()` |
| [crates/wayloop-capture/src/wlr_screencopy.rs](crates/wayloop-capture/src/wlr_screencopy.rs) | Реализовано | Одиночный и мультимониторный захват `zwlr-screencopy-v1` (`overlay_cursor = 0`) | `WlrScreencopyBackend`, `capture_all_outputs()` |
| [crates/wayloop-clipboard/src/lib.rs](crates/wayloop-clipboard/src/lib.rs) | Реализовано | Удержание буфера Wayland через `wl-clipboard-rs` в OS-потоке, счётчик поколений, интеграция с историей и подавление петли | `ClipboardPayload`, `ClipboardBackend`, `WlClipboardBackend`, `ClipboardManager` (`history()`, `select_from_history()`, `clear_clipboard()`) |
| [crates/wayloop-clipboard/src/history.rs](crates/wayloop-clipboard/src/history.rs) | Реализовано | Потокобезопасное RAM-first хранилище истории (`Arc<[u8]>`), вынесенная запись через `BufWriter` с монотонным `persist_seq` (`0600` `WLCH\x01`, 64 попытки temp-файла), lock-free `entry_count`, FNV-1a дедупликация, pin и PNG-миниатюры | `ClipboardHistory`, `HistoryEntry`, `ClipListSnapshot` |
| [crates/wayloop-clipboard/src/watcher.rs](crates/wayloop-clipboard/src/watcher.rs) | Реализовано | Нативный Wayland-watcher (`ext-data-control-v1` → `zwlr-data-control-v1`), `eventfd` + `poll` (ноль холостых пробуждений), ограниченное чтение fd, `OfferProxy::destroy()`, изоляция `PrimarySelection`, внутренний маркер и фильтр паролей | `spawn_clipboard_watcher()`, `INTERNAL_MARKER_MIME`, `should_ignore_offer()`, `select_best_mime()` |
| [crates/wayloop-clipboard/src/error.rs](crates/wayloop-clipboard/src/error.rs) | Реализовано | Типизированные ошибки буфера обмена | `ClipboardError`, `ClipboardResult<T>` |
| [crates/wayloop-overlay/src/lib.rs](crates/wayloop-overlay/src/lib.rs) | Реализовано | Корень крейта оверлея, опции, результаты и точки входа оверлея и пикера | `OverlayOptions`, `OverlayOutcome`, `ClipPickerOptions`, `run_overlay()`, `run_clip_picker()` |
| [crates/wayloop-overlay/src/state.rs](crates/wayloop-overlay/src/state.rs) | Реализовано | Цикл SCTK `calloop` (`state/{render_loop,settings,input,wayland}.rs`), мультимониторный layer-shell, `wp_viewporter`, `wp_fractional_scale_v1`, перехват хоткеев, динамический `WatchdogStatus` (`0` = выкл.), откат `AccentHex` по `Esc`, кеши `ToolbarLayout` и `smart_rect` | `OverlayState`, `WatchdogStatus`, `request_animated_cancel()`, `CLOSE_ANIM_MAX_DURATION` |
| [crates/wayloop-overlay/src/render.rs](crates/wayloop-overlay/src/render.rs) | Реализовано | Однопроходное слияние premul + dim в `tiny-skia`, композиция выделения, частичный SHM-блит с раздельными `src`/`dst` stride | `SelectionStyle`, `bake_dimmed_pixmap()`, `compose_selection_frame_mut()`, `copy_pixmap_rect_mut()`, `blit_pixmap_rect_to_shm()` |
| [crates/wayloop-overlay/src/selection.rs](crates/wayloop-overlay/src/selection.rs) | Реализовано | Интерактивные жесты выделения, модификаторы, сглаживание Чайкина, вырезка по альфа-маске (защита `Cutout` при `< 3` точках) | `InputModifiers`, `LogicalRect`, `ActiveGesture`, `smooth_curve_points()`, `extract_masked_crop()` |
| [crates/wayloop-overlay/src/smart.rs](crates/wayloop-overlay/src/smart.rs) | Реализовано | Чистый CPU-движок умного выделения Circle to Search (медианный фон + p75 MAD + L1-порог на уменьшенной сетке с расширением наружу) | `SmartSelectionResult`, `analyze_smart_selection()` |
| [crates/wayloop-overlay/src/motion.rs](crates/wayloop-overlay/src/motion.rs) | Реализовано | Пружинная физика Material 3 Expressive (`expressive` / `standard` / `off`), критически демпфированный уход панели | `SpringValue`, `SwitchId` (`COUNT = 10`), `dismiss_params()`, `UiMotionState` |
| [crates/wayloop-overlay/src/text.rs](crates/wayloop-overlay/src/text.rs) | Реализовано | Статический рендер текста через `fc-match` + `fontdue` (без вариативных шрифтов, кернинг, кеш глифов) | `TextRenderer` |
| [crates/wayloop-overlay/src/primitives.rs](crates/wayloop-overlay/src/primitives.rs) | Реализовано | Общие примитивы отрисовки `tiny-skia` (скруглённые прямоугольники/рамки), переиспользуемые в `toolbar` и `clip_ui` | `UiRect`, `fill_rounded_rect()`, `stroke_rounded_rect()` |
| [crates/wayloop-overlay/src/toolbar.rs](crates/wayloop-overlay/src/toolbar.rs) | Реализовано | Фасад (`toolbar/{types,layout,draw_capsule,draw_settings,icons}.rs`): капсула M3E, выезд за край, 5-tab живые настройки, `WheelMode`, иконка `Both`, слайдеры, тултипы | `SettingsTab`, `SliderKind`, `WheelTarget`, `ToolbarLayout`, `resolve_wheel_target()`, `draw_toolbar_capsule_mut()`, `draw_settings_panel_mut()` |
| [crates/wayloop-overlay/src/clip_ui.rs](crates/wayloop-overlay/src/clip_ui.rs) | Реализовано | Фасад (`clip_ui/{ipc,controller,layout,render,wayland}.rs`): непрозрачный CPU M3E-пикер, кеш фильтрации, O(1) `entry_index`, авто-сброс подтверждения очистки по таймеру, миниатюры PNG, переиспользуемый SHM `Buffer` | `ClipPickerController`, `render_clip_picker_mut()`, `run_clip_picker()` |
| [crates/wayloop-overlay/src/error.rs](crates/wayloop-overlay/src/error.rs) | Реализовано | Типизированные ошибки оверлея | `OverlayError`, `OverlayResult<T>` |
| `crates/wayloop-providers/src/lib.rs` | Реализовано | Оркестрация визуального поиска, препроцессинг PNG→JPEG/PNG в ОЗУ (лимит `64 MP`, композитинг на `#FFFFFF`), строгий allowlist HTTPS-хостов + `AllowlistHint`, токен `/dev/urandom`, параллельный `xdg-open`, защищённый loopback HTTP/1.1 трамплин (`Connection: close`, `form-action https:`, окно `2s` для `/ack/` и `/fail/`) | `VisualSearchProvider`, `BrowserLauncher`, `XdgOpenLauncher`, `ProviderError`, `AllowlistHint`, `PreparedImage`, `start_trampoline` |
| `crates/wayloop-ocr/src/{lib,manifest,download,preprocess,detect,recognize,postprocess,engine,error}.rs` | Реализовано | Чистый Rust движок PP-OCRv5 на `rten 0.26` (`rten-tensor 0.26`), закреплённый манифест (SHA-коммиты и SHA-256), HTTPS-загрузчик `ureq 3.6` + `rustls-rustcrypto` + `platform-verifier` + `webpki-roots` (`flock`, `0700`/`0600`), детекция DBNet + жадный CTC-декодер, нормализация омоглифов | `OcrEngine`, `OcrOutput`, `PPOCR_V5_CYRILLIC`, `HttpModelTransport`, `download_models()`, `install_from_dir()`, `inspect_models()`, `remove_models()`, `detect_text_boxes()`, `recognize_line()`, `normalize_mixed_script_homoglyphs()`, `OcrError` |
| `crates/wayloop-result/src/lib.rs` | Запланировано (Этап 5) | Плавающее окно `xdg-toplevel` для стриминга Vision LLM | `ResultWindow` |

---

## 3. Архитектура процессов и жизненные циклы

### 3.1 Мультипроцессная модель монолита

В Wayland данные буфера обмена живут только пока работает процесс, который их отдал, а постоянный GUI/GPU контекст в фоне занимал бы 50–100 МБ VRAM на дискретных видеокартах. Поэтому Wayloop разделяет роли между процессами одного исполняемого файла `wayloop`:

```mermaid
flowchart TD
    subgraph DProcess ["wayloop daemon (Реализовано — headless фоновый процесс)"]
        D_Lock["Блокировка flock (wayloop.lock)"]
        D_Sock["Unix-сокет 0600 (wayloop.sock)"]
        D_Auth["Сверка UID (SO_PEERCRED)"]
        D_Clip["ClipboardManager + История + Watcher"]
        D_Spawn["Изолированные задачи (tokio::spawn / spawn_blocking)"]
        D_Notify["D-Bus уведомления (zbus)"]
        D_OMgr["UiProcessManager (взаимн. искл. / SIGTERM -> SIGKILL)"]

        D_Lock --> D_Sock --> D_Auth --> D_Spawn
        D_Spawn --> D_Clip
        D_Spawn --> D_Notify
        D_Auth --> D_OMgr
    end

    subgraph CLIProcess ["wayloop capture / wayloop clip (Реализовано — CLI-триггеры)"]
        C_Args["Разбор флагов (--mode, --action, --no-toolbar, clip *)"]
        C_Full["Полный экран Save / Copy / Both"]
        C_Send["Отправка TriggerCapture / OpenClipboardPicker / Clip*"]
        C_Args --> C_Full
        C_Args --> C_Send
    end

    subgraph OProcess ["wayloop __overlay (Реализовано — временный CPU-процесс захвата)"]
        O_Cap["Заморозка всех мониторов (zwlr-screencopy-v1)"]
        O_SCTK["Layer-Shell + Viewporter + перехват хоткеев"]
        O_HUD["CPU-рендер M3E тулбара, выезд за край, 5-tab настройки и 7 режимов"]
        O_Crop["Кроп / маска / Smart snap в RAM"]
        O_IPC["Отправка SubmitCrop + raw PNG / ReloadConfig (sync)"]
        O_Exit["exit(0) -> 100% возврат RAM"]

        O_Cap --> O_SCTK --> O_HUD --> O_Crop --> O_IPC --> O_Exit
    end

    subgraph ClipProcess ["wayloop __clip (Реализовано — временный CPU-пикер буфера)"]
        P_SCTK["Layer-Shell непрозрачная M3E-карточка (прозрачный фон)"]
        P_UI["UTF-8 поиск, фильтры, миниатюры PNG, pin/delete/clear"]
        P_IPC["ClipList / ClipGetPreview / ClipSelect / Clip*"]
        P_Exit["exit(0) -> 100% возврат RAM"]

        P_SCTK --> P_UI --> P_IPC --> P_Exit
    end

    subgraph OcrProcess ["wayloop __ocr (Реализовано — временный CPU-воркер OCR)"]
        W_In["Чтение ограниченного PNG из stdin"]
        W_Run["OcrEngine::load + rten 0.26 PP-OCRv5 Det/Rec"]
        W_Out["Вывод одной JSON-строки OcrWorkerResponse в stdout (логи в stderr)"]
        W_Exit["exit(0) -> 0 МБ RAM / VRAM в простое"]

        W_In --> W_Run --> W_Out --> W_Exit
    end

    subgraph RProcess ["wayloop __result (Запланировано на Этапе 5 — окно результатов)"]
        R_Top["Плавающее окно xdg-toplevel (app_id: wayloop-result)"]
        R_Stream["Стриминг LLM (SSE)"]
        R_Top --> R_Stream
    end

    C_Send -- "Unix-сокет" --> D_Sock
    C_Full -- "SubmitCrop + PNG (copy / both / ocr / lens)" --> D_Sock
    D_OMgr -- "Запуск через current_exe()" --> OProcess
    D_OMgr -- "Запуск через current_exe()" --> ClipProcess
    D_Spawn -- "Запуск через current_exe() + stdin PNG" --> OcrProcess
    O_IPC -- "4-байта len + JSON + PNG" --> D_Sock
    P_IPC -- "Unix-сокет IPC" --> D_Sock
    D_Spawn -. "Запуск для LLM [Этап 5]" .-> RProcess
```

---

### 3.2 Жизненный цикл демона (`flock`, сокет `0600`, `SO_PEERCRED`)

Реализовано в [src/daemon.rs](src/daemon.rs):

```mermaid
flowchart TD
    Start["wayloop daemon"] --> LockCheck{"Взять неблокирующий flock на wayloop.lock?"}
    LockCheck -- "WouldBlock (уже запущен)" --> ExitOk["Лог и выход exit(0)"]
    LockCheck -- "Успех" --> CleanSock["Проверить wayloop.sock и удалить, если мёртвый"]

    CleanSock --> BindSock["Слушать $XDG_RUNTIME_DIR/wayloop.sock"]
    BindSock --> ChmodSock["Установить права 0600"]
    ChmodSock --> Loop["Цикл accept (UnixListener)"]

    Loop --> Conn["Входящее подключение"]
    Conn --> PeerCred{"SO_PEERCRED: UID клиента == UID демона?"}

    PeerCred -- "Не совпадает" --> Reject["Отклонить и закрыть соединение"]
    PeerCred -- "Совпадает" --> Task["tokio::spawn(handle_client)"]

    Task --> ReadHdr["Чтение 4 байт u32 BE длины (таймаут 5 с CLIENT_IO_TIMEOUT)"]
    ReadHdr --> LimitCheck{"len <= max_ipc_payload_mb (50 МБ)?"}

    LimitCheck -- "Превышен" --> ErrLimit["Вернуть IpcResponse::Error, закрыть сокет"]
    LimitCheck -- "В норме" --> Alloc["Аллокация буфера и декодирование IpcMessage"]

    Alloc --> Route["Маршрутизация: Status/Stop, TriggerCapture, SubmitCrop, OpenClipboardPicker, Clip*, ReloadConfig (дисковый IO в spawn_blocking)"]
    Reject --> Loop
    ErrLimit --> Loop
    Route --> Loop
```

---

### 3.3 Жизненный цикл захвата, оверлея и пикера буфера

Реализовано в `v1.3.1` (аллокатор: `tikv-jemallocator` с `background_threads`; async-рантайм: однопоточный Tokio `new_current_thread()` с выносом блокирующего дискового/буферного IO в `spawn_blocking`):
- `wayloop capture --mode full --action save` снимает первый `wl_output` через `WlrScreencopyBackend` внутри `tokio::task::spawn_blocking`, атомарно сохраняет PNG на диск без обращения к демону и отправляет уведомление через `Notifier::notify_saved`.
- `wayloop capture --mode full --action copy|both|ocr|lens` снимает экран через `WlrScreencopyBackend` внутри `tokio::task::spawn_blocking`, проверяет размеры и лимит payload (`build_submit_crop_message`) и передаёт `IpcMessage::SubmitCrop` + сырые байты PNG демону (`send_ipc_crop`). Для `CaptureAction::Both` одна задача `spawn_blocking` сохраняет по срезу и перемещает буфер в `ClipboardManager::copy_png()` с независимой обработкой частичных сбоев и объединённым уведомлением `Notifier::notify_both`.
- Любой интерактивный вызов `wayloop capture` отправляет демону `IpcMessage::TriggerCapture`: `UiProcessManager::toggle_or_spawn(ActiveUiKind::Overlay, ...)` атомарно закрывает активный оверлей (`SIGTERM` -> grace -> `SIGKILL`, ответ `"overlay_cancelled"`), либо завершает активный пикер буфера и запускает `wayloop __overlay` через `std::env::current_exe()` (отменяя запуск при остановке демона).
- Внутри `__overlay` функция `capture_all_outputs()` замораживает все подключённые мониторы, `zwlr-layer-shell-v1` + `wp_viewporter` + `wp_fractional_scale_v1` отображают корректно повёрнутые HiDPI-поверхности, `zwp-keyboard-shortcuts-inhibit-v1` блокирует хоткеи композитора, тулбар полностью выезжает/уходит за край экрана при открытии, старте выделения и закрытии (`Esc` / `✕` / короткий клик `ПКМ`), колесо мыши управляется одной рукой (`wheel_mode`, `ПКМ+колесо`, `СКМ`, `Shift+колесо`), а сохранение в **5-вкладочной панели живых настроек** атомарно пишет `config.toml` (`0600`) и отправляет `IpcMessage::ReloadConfig`.
- `wayloop clip [open]` отправляет `IpcMessage::OpenClipboardPicker`: `UiProcessManager::toggle_or_spawn(ActiveUiKind::ClipPicker, ...)` закрывает активный пикер либо сначала завершает активный `__overlay`, затем запускает `wayloop __clip` через `std::env::current_exe()`. Пикер получает записи (`ClipList`) и миниатюры PNG (`ClipGetPreview`), рисует непрозрачную M3E-карточку на прозрачном фоне с переиспользуемым SHM `Buffer` и сразу завершается при выборе (`ClipSelect`) или закрытии.
- Действие `ocr` (фича `local-ocr`) берёт слот `ocr_semaphore` (`MAX_INFLIGHT_OCR_TASKS = 2`) и сразу освобождает `crop_permit`, чтобы долгий инференс не блокировал `copy`/`save`/`both`. `SubprocessOcrRunner` запускает `wayloop __ocr` с явным снимком конфига в CLI-флагах (`--models-dir`, `--max-side-len`, `--min-confidence`, `--fix-homoglyphs`, `--max-input-bytes`), передаёт сырые байты PNG в `stdin`, параллельно читает ограниченный `stdout` (`4 МиБ`) и дренирует `stderr` (сохраняя до `64 КиБ`) под таймаутом `[ocr].timeout_secs` + `SIGTERM -> SIGKILL`, копирует распознанный UTF-8 текст через `ClipboardManager::copy_text` (`spawn_blocking`) и отправляет `Notifier::notify_ocr_copied` / `notify_ocr_empty` (в живом дымовом тесте на 4 фикстурах `wayloop __ocr` отработал за `46–184 мс` холодного старта при пике `69.5 МБ` RSS и выдал чистый JSON даже при `RUST_LOG=debug` и битом `config.toml`).
- Действие `lens` маршрутизируется через `wayloop-providers` (фича `google-lens`) с отдельным `lens_semaphore` (`4` слота; `crop_permit` освобождается сразу после препроцессинга). Действие `ai` остаётся зарезервированным для Этапа 5.

---

### 3.4 Двойной Watchdog и защита от зависания экрана

Поскольку полноэкранные поверхности используют `KeyboardInteractivity::Exclusive` на слое `Overlay`, их зависание заблокировало бы ввод пользователя. Защита строится на двух уровнях:

1. **Внешний Watchdog со стороны демона (`UiProcessManager`, реализован в [src/overlay_mgr.rs](src/overlay_mgr.rs))**:
   - `UiProcessManager` координирует слоты `__overlay` и `__clip` под единой блокировкой `transition_lock` с флагом `shutting_down` и фоновым reaper-ом зомби-процессов. При переключении, взаимном исключении или остановке демона `OverlayManager::cancel_active(grace_ms)` отправляет `SIGTERM` через `rustix::process::kill_process`, ждёт завершения до `security.overlay_kill_grace_ms` (по умолчанию `200` мс) и при таймауте добивает процесс через `SIGKILL` с `wait()` во избежание зомби-процессов.
2. **Внутренний таймер бездействия в оверлее (реализован в [crates/wayloop-overlay/src/state.rs](crates/wayloop-overlay/src/state.rs))**:
   - Внутри `__overlay` таймер (`security.overlay_idle_timeout_secs`, по умолчанию `90` с) сбрасывается событиями мыши и клавиатуры и принудительно закрывает процесс по истечении времени. В связке с `panic = "abort"` в `[profile.release]` упавший оверлей гарантированно исчезает с экрана.

---

## 4. Особенности и протокольные подводные камни Wayland

### 4.1 Захват экрана и нормализация пикселей

Реализовано в [crates/wayloop-capture](crates/wayloop-capture/src/lib.rs):
- **Трейт `CaptureBackend`**: сейчас реализован бэкендом `WlrScreencopyBackend` (`zwlr-screencopy-v1` v1–v3). Поддержка `ext-image-copy-capture-v1` и XDG Desktop Portal (`ashpd`) запланирована на следующие этапы.
- **Согласование v3 и безопасный SHM fallback**: `WlrScreencopyBackend` ожидает `Event::BufferDone` в v3 и выбирает поддерживаемый формат `wl_shm` (исключая сбои на 10-bit/HDR выходах), обрабатывает `WEnum::Unknown` без зависания, валидирует параметры SHM до аллокации и создаёт временный fallback-файл через `create_new(true)` (`O_EXCL`) + немедленный unlink.
- **Исключение курсора**: `capture_output(0, target_output, ...)` всегда передаёт `overlay_cursor = 0` (`false`), чтобы курсор не перекрывал текст на скриншотах и при поиске.
- **Нормализация пикселей ([pixel.rs](crates/wayloop-capture/src/pixel.rs))**: конвертирует форматы `Argb8888`, `Xrgb8888`, `Abgr8888`, `Xbgr8888`, `Rgba8888`, `Bgra8888`, учитывает padding `stride`, `y_invert` и повороты выходов (`apply_output_transform`) через `checked_mul` и чанковый проход (`as_chunks::<4>()`), поддерживает быстрый кроп в RAM (`crop_rgba8`) и кодирует чистый `RGBA8` PNG через `image`.
- **Мультимониторный захват (`v1.3.1`)**: `capture_all_outputs()` снимает каждый привязанный `wl_output` вместе с логической геометрией и трансформацией для заморозки экранов в `wayloop-overlay`; `pixel.rs` выполняет тайловые 16×16 повороты 90°/270° и предоставляет `encode_to_png_fast()` для временных IPC payload `copy`/`lens`, а `capture_screen()` остаётся для автономного режима `--mode full`.

### 4.2 Буфер обмена Wayland, история и нативный watcher

Реализовано в [crates/wayloop-clipboard](crates/wayloop-clipboard/src/lib.rs):
- В Wayland нет централизованного хранилища буфера: демон удерживает владение выделением через `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`).
- **Модель потоков**: `WlClipboardBackend::copy` синхронно вызывает `Options::prepare_copy_multi` (добавляя `INTERNAL_MARKER_MIME` рядом с основным MIME, чтобы ошибки протокола или подключения возвращались сразу как `ClipboardError`), после чего запускает выделенный OS-поток (`"wayloop-clipboard"`) с `prepared.serve()`. Использование `std::thread` вместо `tokio::task::spawn_blocking` гарантирует, что `wayloop stop` не зависнет при завершении Tokio-рантайма в ожидании перезаписи буфера другим приложением.
- **Защита по поколениям и RAII-откат**: `ClipboardManager` сериализует параллельные вызовы через устойчивый к отравлению `copy_lock: Mutex<()>` и отслеживает активные ID в `ClipboardState { next_gen, active_gens }`. `RollbackGuard` откатывает регистрацию при ошибке или панике бэкенда, а `ClearGuard` удаляет только свой ID и не сбрасывает `has_clipboard_data` у более нового выделения.
- **Нативный watcher ([watcher.rs](crates/wayloop-clipboard/src/watcher.rs))**: работает в отдельном OS-потоке, предпочитая `ext-data-control-v1` с автоматическим фоллбэком на `zwlr-data-control-v1`, неблокирующим `poll`, ограниченным чтением канала (`read_fd_bounded`), приоритетным выбором MIME и фильтрацией менеджеров паролей (`x-kde-passwordManagerHint` и `ignore_mime_types`).
- **Хранилище истории ([history.rs](crates/wayloop-clipboard/src/history.rs))**: `ClipboardHistory` держит записи **только в ОЗУ по умолчанию** (`persist = false`), подавляет петлю собственных записей (`WATCHER_SUPPRESS_TTL`), дедуплицирует по FNV-1a, защищает закреплённые записи при вытеснении, читает PNG IHDR и генерирует миниатюры вне мьютекса и опционально сохраняет историю атомарно с правами `0600` (`WLCH\x01`).

### 4.3 Мультимониторность и дробное масштабирование (HiDPI)

- Базовая геометрия реализована в [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs): `CropRect::to_physical(scale_factor)` переводит логические координаты в физические пиксели буфера (откатываясь на `1.0` для неположительных и не-конечных значений), а `compute_toolbar_position()` зажимает позицию капсулы внутри границ экрана.
- [crates/wayloop-overlay/src/state.rs](crates/wayloop-overlay/src/state.rs) создаёт поверхность `zwlr-layer-shell-v1` на каждом `wl_output`, определяет активный монитор по `wl_pointer::enter`, подключает `wp_viewporter` + `wp_fractional_scale_v1` для чёткого целочисленного и дробного HiDPI-масштаба и использует `zwp-keyboard-shortcuts-inhibit-v1` (управляется `security.inhibit_shortcuts`).
- `bake_dimmed_pixmap()` объединяет premultiplied-конверсию и чёрное `SourceOver`-затемнение в один проход CPU (`−15.5%` времени на 4K в `--release`). На QHD/4K мониторах обновления HUD (выезд панели за край, тултипы, слайдеры) восстанавливают и блитят только область `layout.hud_bounds()` через `copy_pixmap_rect_mut()` (с раздельными `src`/`dst` stride) + `blit_pixmap_rect_to_shm()` + `wl_surface.damage_buffer`.

### 4.4 Геометрия лассо, режимы выделения и Smart Snap

Реализовано в [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs), [crates/wayloop-overlay/src/selection.rs](crates/wayloop-overlay/src/selection.rs) и [crates/wayloop-overlay/src/smart.rs](crates/wayloop-overlay/src/smart.rs):
- `bounding_box_from_points(&[Point])` вычисляет охватывающий `CropRect`; `CropRect::is_valid(min_selection_px)` отсеивает случайные клики меньше `selection.min_selection_px` (по умолчанию `8` px); `CropRect::apply_padding_and_clamp(lasso_padding, screen)` расширяет рамку на `selection.lasso_padding` (по умолчанию `4` px) с ограничением по размерам экрана.
- **7 активных режимов**: `smart` (чистый CPU-анализ Circle to Search по границам/энергии и связным компонентам), `rect`, `lasso` (охватывающий кроп со сглаживанием кривой Чайкина), `cutout` (свободная вырезка с прозрачным фоном; отклоняет вырожденные жесты с `< 3` точками), `ellipse`, `rounded` и `full`, а также модификаторы `Shift` (квадрат/круг), `Ctrl` (от центра) и `Space` (перемещение).

### 4.5 Графический вывод: `layer-shell` против `xdg-toplevel`

| Подсистема | Протокол Wayland | Стек / Статус | Обоснование |
| :--- | :--- | :--- | :--- |
| **Оверлей и капсула** (Реализовано — `v1.3.1`) | `zwlr-layer-shell-v1` (слой `Overlay`) | `smithay-client-toolkit` + `tiny-skia` + `fontdue` | CPU-рендер, быстрый старт, 0 МБ VRAM в простое, слитный dim, выезд за край экрана, частичный SHM-блит HUD, нативный перехват Esc |
| **Пикер буфера (`__clip`)** (Реализовано — `v1.3.1`) | `zwlr-layer-shell-v1` (слой `Overlay`) | `smithay-client-toolkit` + `tiny-skia` + `fontdue` | Непрозрачная M3E-карточка на прозрачном фоне, переиспользуемый SHM `Buffer`, UTF-8 поиск, фильтры, миниатюры PNG, 0 МБ VRAM в простое |
| **Окно результатов** (Запланировано — Этап 5) | `xdg-toplevel` (`app_id = "wayloop-result"`) | `iced` или `egui` | Выделение текста, прокрутка, Markdown, свободное перетаскивание окна |

---

## 5. Двуязычная модель и интернационализация (i18n)

- **Английский язык (`ResolvedLanguage::En`)** — канонический язык по умолчанию; **русский язык (`ResolvedLanguage::Ru`)** — встроенная полная локализация.
- Выбор языка задаётся через `[general].language = "en" | "ru" | "auto"` (в режиме `auto` проверяются `LC_ALL` -> `LC_MESSAGES` -> `LANG`).
- **Запрет на захардкоженные пользовательские строки**: все строки CLI, пользовательские логи, ответы об ошибках IPC и D-Bus уведомления обязаны регистрироваться в структуре `Messages` (`EN_MESSAGES` и `RU_MESSAGES`) в [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs).
- Русская справка CLI (`--help`) собирается в `build_cli_command()` ([src/cli.rs](src/cli.rs)) с использованием `RU_ROOT_HELP_TEMPLATE`, `RU_SUBCOMMAND_HELP_TEMPLATE` и `.hide_possible_values(true)`.
- Комментарии в исходном коде (`//`, `///`) и сообщения коммитов Git пишутся строго на английском языке.

---

## 6. Базовые инварианты и контракты безопасности

1. **Zero-Panic, `#![forbid(unsafe_code)]` и изоляция тестов**: Во всех крейтах действует `#![forbid(unsafe_code)]`. `[workspace.lints.clippy]` запрещает `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented` вне соседних файлов `*_test.rs` (`#![allow(...)]` допускается строго внутри `*_test.rs`).
2. **Защита сокета IPC и runtime (`0600` + `SO_PEERCRED` + `0700`)**: `get_runtime_dir()` проверяет права `0700`, владельца и отсутствие симлинка для fallback-директорий. `bind_secure_socket()` отказывается перезаписывать не-сокеты, создаёт `$XDG_RUNTIME_DIR/wayloop.sock` с правами `0600` и при каждом подключении проверяет UID клиента через `rustix::net::sockopt::socket_peercred` (rustix `1.x`).
3. **Лимиты IPC, семафоры, вынос IO и строгий конфиг**: `Config::load()` (через `load_from_path_or_default()` с `Path::try_exists()`) завершается ошибкой на битом или недоступном `config.toml` при старте; во время живой обработки кропа `execute_crop_action()` проверяет `(mtime, len)` под `config_reload_lock` и сохраняет последнюю валидную конфигурацию `state.current_config()` при ошибке парсинга или прав доступа (никогда не откатываясь на `Config::default()` и не сбрасывая `offline_only`). `SecurityConfig::effective_max_ipc_payload_bytes()` гарантирует порог не ниже 1 МБ, `accept_loop` ограничивает число клиентов (`MAX_CONCURRENT_IPC_CONNECTIONS = 32`), `UiProcessManager` сериализует переходы `__overlay`/`__clip` с флагом `shutting_down` и фоновым reaper-ом зомби-процессов, а `handle_submit_crop` берёт разрешение `crop_semaphore` (`MAX_INFLIGHT_CROP_TASKS = 4`) и проверяет `0 < byte_len <= max_ipc_payload_bytes` **строго до** выделения `Vec<u8>`. Весь блокирующий дисковый IO / `fsync` в `ClipList`, `ClipDelete`, `ClipSetPin`, `ClipClear` и `ReloadConfig` вынесен в `tokio::task::spawn_blocking` (запись `ClipboardHistory` выполняется через `BufWriter` под монотонным счётчиком `persist_seq`). При остановке демон ждёт завершения `crop_semaphore`, `lens_semaphore` и `ocr_semaphore` в пределах `SHUTDOWN_DRAIN_TIMEOUT`.
4. **Атомарное сохранение и защита от Path Traversal**: [storage.rs](crates/wayloop-core/src/storage.rs) отклоняет `/`, `\`, `..`, нулевые байты и имена из одних точек (`sanitize_filename`), использует O(1) григорианское вычисление даты (Howard Hinnant, защита от зависания на экстремальных timestamp), пишет во временный файл `0600` в `save_dir`, вызывает `sync_all()`, атомарно публикует через `rustix::fs::renameat_with(..., RenameFlags::NOREPLACE)` (с фоллбэком на `fs::hard_link`) и добавляет суффиксы `_1`, `_2` при коллизиях без TOCTOU-перезаписи.
5. **Приватность буфера обмена и ограниченная персистентность**: `ClipboardHistory` по умолчанию работает **строго в ОЗУ** (`persist = false`). Опциональное сохранение выполняется атомарно с правами `0600` (`WLCH\x01`) со строгой проверкой заголовка, типов, UTF-8, PNG-сигнатуры и лимитов при загрузке. Нативный watcher отфильтровывает подсказки менеджеров паролей (`x-kde-passwordManagerHint` и `ignore_mime_types`).
6. **Двойной Watchdog**: `OverlayManager` обеспечивает взаимное исключение и `SIGTERM` -> `overlay_kill_grace_ms` -> `SIGKILL` для `__overlay` и `__clip` в связке с активным 90-секундным таймером бездействия в `__overlay` и `panic = "abort"`.
7. **Валидация URL и безопасность loopback-трамплина (Реализовано — Этап 4)**: Целевые URL визуального поиска разбираются через `url`, ограничиваются схемой `https://` без userinfo и строго сверяются с нормализованными голыми именами хостов в `[providers.google_lens].allowed_domains` (для `www.google.com` и `www.bing.com` префикс `www.` обязателен), выдавая локализованные подсказки `AllowlistHint` при частых ошибках ручного конфига. Одноразовый трамплин слушает строго `127.0.0.1:0` с 128-битным токеном из `/dev/urandom` (constant-time сравнение), `Connection: close` на каждом ответе, `Referrer-Policy: no-referrer`, `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`, `Content-Security-Policy: ... form-action https:`, лимитом `64 MP` до декодирования и мгновенным освобождением буфера изображения после отдачи `/i/<token>`. Флаг `security.offline_only = true` блокирует запуск до открытия порта и браузера.
8. **Целостность моделей локального OCR, загрузчик и изоляция воркера (Реализовано)**: `wayloop-ocr` фиксирует SHA-коммиты Hugging Face и SHA-256 хеши в `PPOCR_V5_CYRILLIC` (`PP-OCRv5_mobile_det_onnx` 4.83 МБ + `cyrillic_PP-OCRv5_mobile_rec_onnx` 8.05 МБ, ~12.9 МБ суммарно, Apache-2.0). `resolve_file_url()` допускает только `https://`-зеркала без пробелов, query-параметров, фрагментов и встроенного userinfo. `HttpModelTransport` использует чистый Rust стек `ureq 3.6` + `rustls-rustcrypto` + `platform-verifier` + фоллбэк `webpki-roots` (без линковки `ring` на Linux), уважает `security.offline_only`, берёт эксклюзивный `flock`, создаёт каталоги `0700` и файлы атомарно с правами `0600`, ограничивает пользовательские ONNX при `--skip-verify` до `64 МиБ` (`1 МиБ` YAML) и изолирует инференс в `wayloop __ocr` с перенаправлением `tracing` в `stderr` до `init()`, ограничением `stdin` по `max_ipc_payload_mb`, лимитами `4 МиБ` stdout / `64 КиБ` stderr и отменой через `SIGTERM -> SIGKILL`.
9. **Стерильность логов и защита секретов**: Запрещено логировать сырые байты PNG, распознанный OCR-текст, содержимое буфера обмена, куки (`SOCS`), query/userinfo-токены presigned/mirror URL (`sanitize_url_for_error`) и токены API. На Этапе 5 ключи API загружаются из Secret Service (`oo7`), переменных окружения или файлов с правами `0600`, но не из открытого `config.toml`.

---

## 7. Поэтапный план разработки (Roadmap) и Definition of Done

```mermaid
flowchart LR
    S1["Этап 1: База и захват (v0.5.0)"] --> S2["Этап 2: Буфер и IPC (v1.0.2)"]
    S2 --> S3["Этап 3: CPU-оверлей и M3E UI (v1.1.2)"]
    S3 --> S35["v1.2.0: Менеджер буфера, анимации, both"]
    S35 --> S4["Этап 4: Circle to Search (Завершён)"]
    S4 --> S45["Локальный OCR: rten 0.26 + PP-OCRv5 (Завершён)"]
    S45 --> S5["Этап 5: Окно результатов, Vision LLM и портал (Далее)"]
```

- **Этап 1 (`v0.5.0`, завершён)**: Workspace, `#![forbid(unsafe_code)]`, `flock`, сокет `0600` + `SO_PEERCRED`, `WlrScreencopyBackend`, нормализация пикселей, атомарное сохранение, двуязычный CLI/i18n.
- **Этап 2 (`v1.0.0`–`v1.0.2`, завершён)**: `wayloop-clipboard` (`wl-clipboard-rs` + счётчик поколений + RAII-откат), бинарный `SubmitCrop` IPC с проверкой лимитов до аллокации, семафорами и валидацией PNG, изоляция задач в `tokio::spawn` с drain при остановке, кешированные D-Bus уведомления (`zbus` 6.x), жизненный цикл `OverlayManager` без гонки `SIGTERM` -> `SIGKILL`, `RENAME_NOREPLACE` в `storage.rs`, согласование `zwlr-screencopy-v1` v3 и сквозной маршрут `wayloop capture --mode full --action copy|save`.
- **Этап 3 (`v1.1.2`, завершён)**: `wayloop-overlay` (`smithay-client-toolkit` + `tiny-skia` + `fontdue`), мультимониторный `zwlr-layer-shell-v1` + `wp_viewporter` + `wp_fractional_scale_v1` + `zwp-keyboard-shortcuts-inhibit-v1`, 7 режимов выделения включая умный CPU-режим Circle to Search, тулбар Material 3 Expressive и пружинная физика, 4-вкладочные живые настройки, 9 пресетов Material You + загрузчик 19-ролевой палитры Termonet `colors.toml`, частичный SHM-блит HUD, `wayloop config init|path`, живой reload конфига в демоне и 90-секундный watchdog бездействия *(опциональный `landlock` остаётся в планах)*.
- **Менеджер буфера, управление и закалка (`v1.2.0`, завершён)**: `ClipboardHistory` (ОЗУ по умолчанию + опциональный `0600` `WLCH\x01`), нативный watcher `ext/wlr-data-control`, непрозрачный CPU M3E-пикер (`wayloop __clip` / `wayloop clip`), 5-tab настройки, полный выезд тулбара за край экрана, действие `both`, настраиваемый `WheelMode` одной рукой, слитный однопроходный `bake_dimmed_pixmap`, O(1) `SimpleDateTime::from_unix_secs`, вынос IO демона в `spawn_blocking`, урезанные фичи `tokio`, вынос всех тестов в `*_test.rs` (`187` тестов), динамическая CI `msrv`-джоба и документация в стиле `Terminal-Clean`.
- **Этап 4 (завершён)**: `wayloop-providers` (опциональная фича `google-lens`, включена по умолчанию), loopback HTTP/1.1 трамплин без API-ключей (`127.0.0.1:0`, токен `/dev/urandom`, `Connection: close`, `form-action https:`, окно `2s` для `/ack/` и `/fail/`), `VisualSearchEngine` (`google` / `google-lens-v3` / `bing` через `FileReader.readAsDataURL`), RAM-препроцессинг PNG→JPEG/PNG (лимит `64 MP`, композитинг альфы на `#FFFFFF`, удаление EXIF), строгий allowlist голых HTTPS-хостов с EN/RU подсказками `AllowlistHint`, параллельный мониторинг `xdg-open` в `tokio::select!`, изолированный `lens_semaphore` (`4` слота) в `daemon.rs`, `wayloop capture --mode full --action lens` и переключатель движка во вкладке `System` с адаптивным тултипом.
- **Локальный OCR на чистом Rust (завершён)**: `crates/wayloop-ocr` (опциональная фича `local-ocr`, включена по умолчанию), `rten 0.26` (`rten-tensor 0.26`) с закреплёнными моделями PaddleOCR **PP-OCRv5** для детекции (`4.83 МБ`) и кириллического/латинского распознавания (`8.05 МБ`, ~12.9 МБ суммарно, Apache-2.0, смешанный RU+EN включая `ё`/`й`), unclipping боксов DBNet + группировка строк + жадный CTC-декодер + нормализация омоглифов, HTTPS-загрузчик на чистом Rust (`ureq 3.6`, `rustls-rustcrypto`, `platform-verifier`, `webpki-roots`, `sha2`, `flock`, `0700`/`0600`, без `ring` на Linux), CLI `wayloop ocr download|install|status|path|remove`, временный воркер `wayloop __ocr` (`stdin` PNG, `stdout` JSON `OcrWorkerResponse`, логи в `stderr`, `MAX_INFLIGHT_OCR_TASKS = 2`, лимиты `4 МиБ`/`64 КиБ`, watchdog `SIGTERM -> SIGKILL`), `wayloop capture --action ocr` (интерактивно и `--mode full`), секция `[ocr]`, `notifications.on_ocr`, действие `"ocr"` в `toolbar.actions` по умолчанию и поднятый MSRV до **`Rust 1.94`** (`358` юнит-тестов по workspace).
- **Этап 5 (следующий)**: `wayloop-result` (`xdg-toplevel` на `iced`/`egui`), стриминг Vision LLM по SSE, хранение секретов в `oo7`, фоллбэк `ashpd` через XDG Desktop Portal.

---

## 8. Плейбук расширения

### Добавление флага или подкоманды CLI
1. Добавить локализованные строки в `Messages`, `EN_MESSAGES` и `RU_MESSAGES` в [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs).
2. Добавить аргумент в [src/cli.rs](src/cli.rs) и подключить русскую локализацию внутри `build_cli_command()`.
3. Обновить или добавить тесты справки (`test_cli_english_help`, `test_cli_russian_help`, `test_cli_russian_capture_subcommand_help`).

### Добавление параметра конфигурации
1. Добавить поле с `#[serde(default = "...")]` и обновить `Default` в [crates/wayloop-core/src/config.rs](crates/wayloop-core/src/config.rs).
2. Добавить юнит-тесты парсинга TOML с явным значением и со значением по умолчанию.

### Добавление бэкенда захвата экрана
1. Реализовать трейт `CaptureBackend` (`name(&self) -> &'static str`, `capture_screen(&self) -> CaptureResult<CapturedFrame>`, `capture_all_outputs(&self) -> CaptureResult<Vec<CapturedOutput>>`) в [crates/wayloop-capture](crates/wayloop-capture/src/lib.rs).
2. Нормализовать буфер в `RGBA8` через `normalize_to_rgba8()` с обязательным `overlay_cursor = false`.

### Стандарт размещения тестов
- Запрещено писать тела `mod tests { ... }` внутри рабочих `.rs`-файлов. Модульные тесты выносятся в соседний файл `<name>_test.rs` (с `#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]` в шапке) и подключаются в конце `<name>.rs` строго тремя строками:
  ```rust
  #[cfg(test)]
  #[path = "<name>_test.rs"]
  mod tests;
  ```

---

## 9. Протокол верификации и правила Git

Перед закрытием любой задачи обязательно запускаются и проверяются (включая проверку MSRV `Rust 1.94`, совпадающую с `.github/workflows/ci.yml`):

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings -D clippy::incompatible_msrv
cargo test --workspace --locked
cargo check --workspace --no-default-features --locked
cargo clippy --workspace --all-targets --no-default-features --locked -- -D warnings
# Проверка MSRV-границы зависимостей (аналог джобы `msrv` в .github/workflows/ci.yml)
cargo metadata --format-version 1 --filter-platform x86_64-unknown-linux-gnu --locked --offline
```

- Индексировать только целевые файлы (`git add <files>`); `git add .` и `git add -A` запрещены.
- Сообщения коммитов оформляются на английском по стандарту Conventional Commits (`feat(<scope>): ...`, `fix(<scope>): ...`, `docs: ...`, `ci: ...`).
- `git push` выполняется только по прямому указанию пользователя.
