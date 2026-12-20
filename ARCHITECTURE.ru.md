# Wayloop — Архитектура, инварианты безопасности и руководство разработчика

[English](ARCHITECTURE.md) | [Русский](ARCHITECTURE.ru.md) · [README](README.ru.md)

> **Уведомление для разработчиков и ИИ-агентов**: Данный документ является каноническим справочником по архитектуре **Wayloop**, инвариантам безопасности, особенностям протоколов Wayland, правилам интернационализации (i18n) и поэтапной дорожной карте. Блоки с пометкой **Реализовано (`v1.1.2`)** описывают фактический код в репозитории; блоки **Запланировано (Этапы 4–5)** (а также опциональный `landlock`) фиксируют целевую архитектуру следующих этапов.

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

**Wayloop** — монолитная отказоустойчивая утилита визуального поиска (*Circle to Search*), захвата скриншотов и управления буфером обмена для Linux / Wayland на Rust. Она заменяет разрозненные связки `grim + slurp + wl-copy + bash-скрипты` единым нативным бинарником (`wayloop`).

### Шесть базовых архитектурных столпов

1. **UX «в один жест» без лишних кликов**:
   - Режим и целевое действие задаются заранее (через флаги CLI или верхнюю плавающую капсулу тулбара). После отпускания ЛКМ действие выполняется мгновенно без окон подтверждения.
2. **RAM-first (ноль мусора на диске)**:
   - Кадры экрана, буфер обмена и будущие сетевые пейлоады живут исключительно в RAM. Запись на диск происходит только при явном действии `save` и строго атомарно.
3. **0 МБ VRAM в простое демона и быстрый старт**:
   - `wayloop daemon` работает полностью headless (без GUI и GPU-контекстов). Подпроцесс `__overlay` использует CPU-рендер через `smithay-client-toolkit` + `tiny-skia`, чтобы исключить задержки прогрева GPU-драйверов, и возвращает 100% RAM при выходе.
4. **Единый бинарник, модульный Cargo Workspace**:
   - Пользователь устанавливает один бинарный файл `wayloop`, а внутри код разделён на независимые крейты (`wayloop-core`, `wayloop-capture`, `wayloop-clipboard`, `wayloop-overlay` и запланированные крейты Этапов 4–5).
5. **Минимальные привилегии и изоляция сбоев**:
   - Не требуются `root`, SUID или доступ к `/dev/input`. Глобальные хоткеи настраиваются в композиторе Wayland. Фоновые действия над кропом выполняются в изолированных задачах `tokio::spawn`, чтобы сбой буфера или провайдера не уронил демон.
6. **Строгая поэтапность (No Feature Creep)**:
   - Разработка идёт строго по 5 этапам без затягивания зависимостей будущих этапов раньше срока.

---

## 2. Структура репозитория и Cargo Workspace

### 2.1 Крейты и фича-флаги

```text
wayloop/
├── Cargo.toml                          # Манифест Workspace, forbid(unsafe_code), строгий Clippy, panic="abort"
├── Cargo.lock
├── src/
│   ├── main.rs                         # Точка входа CLI (daemon, capture, status, stop, config, __overlay)
│   ├── daemon.rs                       # Фоновый демон: flock, сокет 0600, SO_PEERCRED, живой reload конфига
│   ├── client.rs                       # IPC-клиент Unix-сокета (async + sync SubmitCrop кадры)
│   ├── notify.rs                       # Локализованные D-Bus уведомления через zbus
│   └── overlay_mgr.rs                  # Отслеживание дочернего оверлея и toggle SIGTERM -> SIGKILL
└── crates/
    ├── wayloop-core/                   # Конфиг (TOML), тема (M3/Termonet), геометрия, storage, i18n, IPC
    ├── wayloop-capture/                # CaptureBackend, мультимониторный screencopy, повороты, кроп, PNG
    ├── wayloop-clipboard/              # Удержание буфера обмена Wayland (wl-clipboard-rs)
    ├── wayloop-overlay/                # CPU layer-shell оверлей (SCTK, tiny-skia, smart, motion, text, toolbar)
    ├── wayloop-providers/              # [Запланировано — Этап 4] ActionProvider, Google Lens, allowlist URL
    └── wayloop-result/                 # [Запланировано — Этап 5] Плавающее окно xdg-toplevel (LLM/OCR)
```

#### Фича-флаги Cargo (`Cargo.toml`)

| Фича | Статус | Зависимости | Назначение |
| :--- | :--- | :--- | :--- |
| `default` | Реализовано | `["notify"]` | Стандартная сборка с D-Bus уведомлениями |
| `notify` | Реализовано | `dep:zbus` (`zbus` 6.x, `tokio`) | Локализованные системные уведомления `org.freedesktop.Notifications.Notify` |
| `portal-fallback` | Запланировано (Этап 5) | `ashpd` | Резервный захват экрана через XDG Desktop Portal для GNOME и KDE |
| `google-lens` | Запланировано (Этап 4) | `reqwest` (`rustls`), `url`, `open` | Прямая отправка в Google Lens и безопасное открытие HTTPS URL |
| `landlock` | Запланировано (Этап 3) | `landlock` | Изоляция процесса `__overlay` на уровне ядра Linux без root |
| `ai-window` | Запланировано (Этап 5) | `wayloop-result`, `iced`/`egui`, `oo7` | Плавающее окно вывода результатов и хранилище секретов |
| `local-ocr` | Запланировано (Этап 5) | `ocrs`, `rten` | Автономный движок OCR на чистом Rust |

---

### 2.2 Зоны ответственности файлов и ключевые типы

| Путь к файлу | Статус | Назначение | Ключевые типы / функции |
| :--- | :--- | :--- | :--- |
| [src/main.rs](src/main.rs) | Реализовано | CLI `clap`, двуязычная справка (`build_cli_command`), `config init\|path`, точка входа `__overlay`, маршрутизация `full` save/copy | `Cli`, `Commands`, `CaptureArgs`, `ConfigCommands`, `build_cli_command()`, `build_submit_crop_message()`, `capture_full_png()` |
| [src/daemon.rs](src/daemon.rs) | Реализовано | Демон: `flock`, async `bind_secure_socket()`, `SO_PEERCRED`, семафоры, drain при остановке, живой reload конфига, `OverlaySpawner` | `run_daemon()`, `run_daemon_with_parts()`, `handle_client()`, `handle_submit_crop()`, `execute_crop_action()`, `acquire_daemon_lock()`, `check_peer_credentials()`, `bind_secure_socket()`, `OverlaySpawner` |
| [src/client.rs](src/client.rs) | Реализовано | Транспорт IPC-клиента по Unix-сокету (таймауты 3 с для команд, 10 с для PNG, sync-отправка из `__overlay`) | `send_ipc_request()`, `send_ipc_crop()`, `send_ipc_crop_sync()` |
| [src/notify.rs](src/notify.rs) | Реализовано | Локализованные D-Bus уведомления с кешированным `zbus::Connection` (переподключение при сбое) и таймаутом 3 с (`DBUS_NOTIFY_TIMEOUT`) | `Notifier` (`notify_saved()`, `notify_copied()`, `notify_error()`) |
| [src/overlay_mgr.rs](src/overlay_mgr.rs) | Реализовано | Менеджер активного оверлея и отмена `SIGTERM` -> grace -> `SIGKILL` | `OverlayManager`, `OverlayCancelOutcome` |
| [crates/wayloop-core/src/lib.rs](crates/wayloop-core/src/lib.rs) | Реализовано | Корень крейта ядра и реэкспорты | `#![forbid(unsafe_code)]`, реэкспорты |
| [crates/wayloop-core/src/error.rs](crates/wayloop-core/src/error.rs) | Реализовано | Типизированные ошибки ядра (`thiserror`) | `CoreError`, `CoreResult<T>` |
| [crates/wayloop-core/src/config.rs](crates/wayloop-core/src/config.rs) | Реализовано | Загрузка TOML-конфига, комментированные EN/RU шаблоны, атомарное `0600` сохранение `config init` и живые правки | `Config::load()`, `Config::load_or_default()`, `Config::save_to_path()`, `write_default_config()`, `ToolbarConfig`, `SelectionConfig`, `ThemeConfig`, `SecurityConfig`, `ResolvedLanguage` |
| [crates/wayloop-core/src/theme.rs](crates/wayloop-core/src/theme.rs) | Реализовано | Движок 19-ролевых палитр Material You (M3), 9 пресетов, генерация из seed, загрузчик Termonet `colors.toml` | `MaterialPalette`, `ThemePreset`, `MotionScheme`, `ResolvedTheme`, `derive_m3_palette_from_seed()`, `load_termonet_palette()`, `resolve_theme()` |
| [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs) | Реализовано | Логическая/физическая геометрия кропа, bounding box лассо, clamp капсулы | `Point`, `Dimensions`, `CropRect`, `bounding_box_from_points()`, `compute_toolbar_position()` |
| [crates/wayloop-core/src/storage.rs](crates/wayloop-core/src/storage.rs) | Реализовано | Атомарная запись PNG (`0600` temp + `sync_all` + `renameat_with(..., RenameFlags::NOREPLACE)`), защита от path traversal, суффиксы `_1` | `sanitize_filename()`, `resolve_unique_target_path()`, `SimpleDateTime`, `save_image_atomically()` |
| [crates/wayloop-core/src/ipc.rs](crates/wayloop-core/src/ipc.rs) | Реализовано | Фрейминг с 4-байтовым заголовком длины BE, декодирование payload без копирования, приватные пути runtime, валидация PNG | `IpcMessage`, `IpcResponse`, `DaemonStatus`, `PNG_MAGIC`, `is_valid_png_header()`, `encode_ipc_frame()`, `decode_ipc_frame()`, `decode_ipc_payload()` |
| [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs) | Реализовано | Статические словари `EN_MESSAGES` / `RU_MESSAGES` (CLI, подсказки оверлея, 4-tab настройки) и русские шаблоны `clap` | `Messages`, `get_messages()`, `RU_ROOT_HELP_TEMPLATE`, `RU_SUBCOMMAND_HELP_TEMPLATE` |
| [crates/wayloop-capture/src/lib.rs](crates/wayloop-capture/src/lib.rs) | Реализовано | Корень модуля захвата, структуры мультимониторных кадров, трейт бэкенда | `CapturedFrame`, `CapturedOutput`, `CaptureBackend` |
| [crates/wayloop-capture/src/error.rs](crates/wayloop-capture/src/error.rs) | Реализовано | Типизированные ошибки захвата | `CaptureError`, `CaptureResult<T>` |
| [crates/wayloop-capture/src/pixel.rs](crates/wayloop-capture/src/pixel.rs) | Реализовано | Нормализация `wl_shm` форматов (`y_invert`, stride), повороты, кроп, кодирование PNG | `OutputTransform`, `ShmPixelFormat`, `normalize_to_rgba8()`, `apply_output_transform()`, `crop_rgba8()`, `encode_to_png()` |
| [crates/wayloop-capture/src/wlr_screencopy.rs](crates/wayloop-capture/src/wlr_screencopy.rs) | Реализовано | Одиночный и мультимониторный захват `zwlr-screencopy-v1` (`overlay_cursor = 0`) | `WlrScreencopyBackend`, `capture_all_outputs()` |
| [crates/wayloop-clipboard/src/lib.rs](crates/wayloop-clipboard/src/lib.rs) | Реализовано | Удержание буфера Wayland через `wl-clipboard-rs` в выделенном OS-потоке + счётчик поколений | `ClipboardPayload`, `ClipboardBackend`, `WlClipboardBackend`, `ClipboardManager` |
| [crates/wayloop-clipboard/src/error.rs](crates/wayloop-clipboard/src/error.rs) | Реализовано | Типизированные ошибки буфера обмена | `ClipboardError`, `ClipboardResult<T>` |
| [crates/wayloop-overlay/src/lib.rs](crates/wayloop-overlay/src/lib.rs) | Реализовано | Корень крейта оверлея, опции, результат и точка входа | `OverlayOptions`, `OverlayOutcome`, `run_overlay()` |
| [crates/wayloop-overlay/src/state.rs](crates/wayloop-overlay/src/state.rs) | Реализовано | Цикл событий SCTK `calloop`, мультимониторный layer-shell, `wp_viewporter`, `wp_fractional_scale_v1`, перехват хоткеев, watchdog 90 с, частичный damage HUD | Состояние Wayland-обработчиков и VSync-цикл пружин |
| [crates/wayloop-overlay/src/render.rs](crates/wayloop-overlay/src/render.rs) | Реализовано | Подготовка затемнённых/чистых пиксмапов `tiny-skia`, композиция выделения, частичный SHM-блит | `SelectionStyle`, `bake_dimmed_pixmap()`, `compose_selection_frame()`, `copy_pixmap_rect()`, `blit_pixmap_rect_to_shm()` |
| [crates/wayloop-overlay/src/selection.rs](crates/wayloop-overlay/src/selection.rs) | Реализовано | Интерактивные жесты выделения, модификаторы, сглаживание Чайкина, вырезка по альфа-маске | `InputModifiers`, `LogicalRect`, `ActiveGesture`, `smooth_curve_points()`, `extract_masked_crop()` |
| [crates/wayloop-overlay/src/smart.rs](crates/wayloop-overlay/src/smart.rs) | Реализовано | Чистый CPU-движок умного выделения Circle to Search (анализ краёв/энергии и связных компонент) | `SmartSelectionResult`, `analyze_smart_selection()` |
| [crates/wayloop-overlay/src/motion.rs](crates/wayloop-overlay/src/motion.rs) | Реализовано | Пружинная физика Material 3 Expressive на чистом Rust (`expressive` / `standard` / `off`) | `SpringValue`, `SwitchId`, `UiMotionState` |
| [crates/wayloop-overlay/src/text.rs](crates/wayloop-overlay/src/text.rs) | Реализовано | Статический рендер текста через `fc-match` + `fontdue` (без вариативных шрифтов, кернинг, кеш глифов) | `TextRenderer` |
| [crates/wayloop-overlay/src/toolbar.rs](crates/wayloop-overlay/src/toolbar.rs) | Реализовано | Плавающая капсула M3E, отдельная капсула `⚙`/`✕`, 4-tab живые настройки, 9 слайдеров, тултипы | `SettingsTab`, `SliderKind`, `ToolbarLayout`, `compute_toolbar_layout()`, `draw_toolbar_capsule()`, `draw_settings_panel()`, `draw_tooltip()` |
| [crates/wayloop-overlay/src/error.rs](crates/wayloop-overlay/src/error.rs) | Реализовано | Типизированные ошибки оверлея | `OverlayError`, `OverlayResult<T>` |
| `crates/wayloop-providers/src/lib.rs` | Запланировано (Этап 4) | Трейт `ActionProvider`, клиент Google Lens, allowlist URL | `ActionProvider`, `ActionOutcome` |
| `crates/wayloop-result/src/lib.rs` | Запланировано (Этап 5) | Плавающее окно `xdg-toplevel` для стриминга LLM и OCR | `ResultWindow` |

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
        D_Clip["ClipboardManager (OS-потоки wl-clipboard-rs)"]
        D_Spawn["Изолированные задачи (tokio::spawn)"]
        D_Notify["D-Bus уведомления (zbus)"]
        D_OMgr["OverlayManager (SIGTERM -> SIGKILL)"]

        D_Lock --> D_Sock --> D_Auth --> D_Spawn
        D_Spawn --> D_Clip
        D_Spawn --> D_Notify
        D_Auth --> D_OMgr
    end

    subgraph CLIProcess ["wayloop capture [args] (Реализовано — CLI-триггер)"]
        C_Args["Разбор флагов (--mode, --action, --no-toolbar)"]
        C_Full["Полный экран Save / SubmitCrop Copy"]
        C_Send["Отправка TriggerCapture по IPC"]
        C_Args --> C_Full
        C_Args --> C_Send
    end

    subgraph OProcess ["wayloop __overlay (Реализовано — временный CPU-процесс захвата)"]
        O_Cap["Заморозка всех мониторов (zwlr-screencopy-v1)"]
        O_SCTK["Layer-Shell + Viewporter + перехват хоткеев"]
        O_HUD["CPU-рендер M3E тулбара, пружин и 7 режимов (tiny-skia)"]
        O_Crop["Кроп / маска / Smart snap в RAM"]
        O_IPC["Отправка SubmitCrop + raw PNG (sync)"]
        O_Exit["exit(0) -> 100% возврат RAM"]

        O_Cap --> O_SCTK --> O_HUD --> O_Crop --> O_IPC --> O_Exit
    end

    subgraph RProcess ["wayloop __result (Запланировано на Этапе 5 — окно результатов)"]
        R_Top["Плавающее окно xdg-toplevel (app_id: wayloop-result)"]
        R_Stream["Стриминг LLM (SSE) / локальный OCR"]
        R_Top --> R_Stream
    end

    C_Send -- "Unix-сокет" --> D_Sock
    C_Full -- "SubmitCrop + PNG (full --action copy)" --> D_Sock
    D_OMgr -- "Запуск через current_exe()" --> OProcess
    O_IPC -- "4-байта len + JSON + PNG" --> D_Sock
    D_Spawn -. "Запуск для LLM / OCR [Этап 5]" .-> RProcess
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

    Alloc --> Route["Маршрутизация: StatusRequest / StopRequest / TriggerCapture / SubmitCrop"]
    Reject --> Loop
    ErrLimit --> Loop
    Route --> Loop
```

---

### 3.3 Жизненный цикл захвата и оверлея

Реализовано в `v1.1.2`:
- `wayloop capture --mode full --action save` снимает первый `wl_output` через `WlrScreencopyBackend` внутри `tokio::task::spawn_blocking`, атомарно сохраняет PNG на диск без обращения к демону и отправляет уведомление через `Notifier::notify_saved`.
- `wayloop capture --mode full --action copy` снимает экран через `WlrScreencopyBackend` внутри `tokio::task::spawn_blocking`, проверяет размеры и лимит payload (`build_submit_crop_message`) и передаёт `IpcMessage::SubmitCrop` + сырые байты PNG демону (`send_ipc_crop`).
- Любой интерактивный вызов `wayloop capture` отправляет демону `IpcMessage::TriggerCapture`: если активен дочерний процесс в `OverlayManager`, демон завершает его (`SIGTERM` -> grace -> `SIGKILL`, ответ `"overlay_cancelled"`). В противном случае `OverlaySpawner` запускает `wayloop __overlay` через `std::env::current_exe()`, передавая явные переопределения CLI и позволяя `__overlay` прочитать актуальный `config.toml`.
- Внутри `__overlay` функция `capture_all_outputs()` замораживает все подключённые мониторы, `zwlr-layer-shell-v1` + `wp_viewporter` + `wp_fractional_scale_v1` отображают корректно повёрнутые HiDPI-поверхности, `zwp-keyboard-shortcuts-inhibit-v1` блокирует хоткеи композитора (при включённой опции), пользователь выделяет область в любом из 7 режимов (или меняет настройки в 4-tab панели Material 3 Expressive), кроп/маска в формате PNG передаётся через `send_ipc_crop_sync()` (`IpcMessage::SubmitCrop`), и процесс сразу завершается (`exit(0)`), возвращая 100% RAM.
- Действия `lens` и `ai` остаются зарезервированы для Этапов 4–5.

---

### 3.4 Двойной Watchdog и защита от зависания экрана

Поскольку полноэкранный оверлей использует `KeyboardInteractivity::Exclusive` на слое `Overlay`, его зависание заблокировало бы ввод пользователя. Защита строится на двух уровнях:

1. **Внешний Watchdog со стороны демона (`OverlayManager`, реализован в [src/overlay_mgr.rs](src/overlay_mgr.rs))**:
   - При повторном `TriggerCapture` во время активного оверлея (или при остановке демона) `OverlayManager::cancel_active(grace_ms)` отправляет процессу `SIGTERM` через `rustix::process::kill_process`, ждёт завершения до `security.overlay_kill_grace_ms` (по умолчанию `200` мс) и при таймауте добивает процесс через `SIGKILL` с `wait()` во избежание зомби-процессов.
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
- **Мультимониторный захват (`v1.1.2`)**: `capture_all_outputs()` снимает каждый привязанный `wl_output` вместе с логической геометрией и трансформацией для заморозки экранов в `wayloop-overlay`; `capture_screen()` остаётся для автономного режима `--mode full`.

### 4.2 Буфер обмена Wayland и время его жизни

Реализовано в [crates/wayloop-clipboard](crates/wayloop-clipboard/src/lib.rs):
- В Wayland нет централизованного хранилища буфера: демон удерживает владение выделением через `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`).
- **Модель потоков**: `WlClipboardBackend::copy` синхронно вызывает `Options::prepare_copy` (чтобы ошибки протокола или подключения возвращались сразу как `ClipboardError`), после чего запускает выделенный OS-поток (`"wayloop-clipboard"`) с `prepared.serve()`. Использование `std::thread` вместо `tokio::task::spawn_blocking` гарантирует, что `wayloop stop` не зависнет при завершении Tokio-рантайма в ожидании перезаписи буфера другим приложением.
- **Защита по поколениям и RAII-откат**: `ClipboardManager` сериализует параллельные вызовы через устойчивый к отравлению `copy_lock: Mutex<()>` и отслеживает активные ID в `ClipboardState { next_gen, active_gens }`. `RollbackGuard` откатывает регистрацию при ошибке или панике бэкенда, а `ClearGuard` удаляет только свой ID и не сбрасывает `has_clipboard_data` у более нового выделения.

### 4.3 Мультимониторность и дробное масштабирование (HiDPI)

- Базовая геометрия реализована в [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs): `CropRect::to_physical(scale_factor)` переводит логические координаты в физические пиксели буфера, а `compute_toolbar_position()` зажимает позицию капсулы внутри границ экрана.
- [crates/wayloop-overlay/src/state.rs](crates/wayloop-overlay/src/state.rs) создаёт поверхность `zwlr-layer-shell-v1` на каждом `wl_output`, определяет активный монитор по `wl_pointer::enter`, подключает `wp_viewporter` + `wp_fractional_scale_v1` для чёткого целочисленного и дробного HiDPI-масштаба и использует `zwp-keyboard-shortcuts-inhibit-v1` (управляется `security.inhibit_shortcuts`).
- На QHD/4K мониторах обновления HUD (пружинные анимации `motion.rs`, тултипы, слайдеры) восстанавливают и блитят только область `layout.hud_bounds()` через `copy_pixmap_rect()` + `blit_pixmap_rect_to_shm()` + `wl_surface.damage_buffer`, исключая полное копирование SHM-кадра на каждом кадре анимации.

### 4.4 Геометрия лассо, режимы выделения и Smart Snap

Реализовано в [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs), [crates/wayloop-overlay/src/selection.rs](crates/wayloop-overlay/src/selection.rs) и [crates/wayloop-overlay/src/smart.rs](crates/wayloop-overlay/src/smart.rs):
- `bounding_box_from_points(&[Point])` вычисляет охватывающий `CropRect`; `CropRect::is_valid(min_selection_px)` отсеивает случайные клики меньше `selection.min_selection_px` (по умолчанию `8` px); `CropRect::apply_padding_and_clamp(lasso_padding, screen)` расширяет рамку на `selection.lasso_padding` (по умолчанию `4` px) с ограничением по размерам экрана.
- **7 активных режимов**: `smart` (чистый CPU-анализ Circle to Search по границам/энергии и связным компонентам), `rect`, `lasso` (охватывающий кроп со сглаживанием кривой Чайкина), `cutout` (свободная вырезка с прозрачным фоном), `ellipse`, `rounded` и `full`, а также модификаторы `Shift` (квадрат/круг), `Ctrl` (от центра) и `Space` (перемещение).

### 4.5 Графический вывод: `layer-shell` против `xdg-toplevel`

| Подсистема | Протокол Wayland | Стек / Статус | Обоснование |
| :--- | :--- | :--- | :--- |
| **Оверлей и капсула** (Реализовано — `v1.1.2`) | `zwlr-layer-shell-v1` (слой `Overlay`) | `smithay-client-toolkit` + `tiny-skia` + `fontdue` | CPU-рендер, быстрый старт, 0 МБ VRAM в простое, без прогрева GPU, статические шрифты `fc-match` (без вариативных), частичный SHM-блит HUD, нативный перехват Esc |
| **Окно результатов** (Запланировано — Этап 5) | `xdg-toplevel` (`app_id = "wayloop-result"`) | `iced` или `egui` | Выделение текста, прокрутка, Markdown, свободное перетаскивание окна |

---

## 5. Двуязычная модель и интернационализация (i18n)

- **Английский язык (`ResolvedLanguage::En`)** — канонический язык по умолчанию; **русский язык (`ResolvedLanguage::Ru`)** — встроенная полная локализация.
- Выбор языка задаётся через `[general].language = "en" | "ru" | "auto"` (в режиме `auto` проверяются `LC_ALL` -> `LC_MESSAGES` -> `LANG`).
- **Запрет на захардкоженные пользовательские строки**: все строки CLI, пользовательские логи, ответы об ошибках IPC и D-Bus уведомления обязаны регистрироваться в структуре `Messages` (`EN_MESSAGES` и `RU_MESSAGES`) в [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs).
- Русская справка CLI (`--help`) собирается в `build_cli_command()` ([src/main.rs](src/main.rs)) с использованием `RU_ROOT_HELP_TEMPLATE`, `RU_SUBCOMMAND_HELP_TEMPLATE` и `.hide_possible_values(true)`.
- Комментарии в исходном коде (`//`, `///`) и сообщения коммитов Git пишутся строго на английском языке.

---

## 6. Базовые инварианты и контракты безопасности

1. **Zero-Panic & `#![forbid(unsafe_code)]`**: Во всех крейтах действует `#![forbid(unsafe_code)]`. `[workspace.lints.clippy]` запрещает `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented` вне `#[cfg(test)]`.
2. **Защита сокета IPC и runtime (`0600` + `SO_PEERCRED` + `0700`)**: `get_runtime_dir()` проверяет права `0700`, владельца и отсутствие симлинка для fallback-директорий. `bind_secure_socket()` отказывается перезаписывать не-сокеты, создаёт `$XDG_RUNTIME_DIR/wayloop.sock` с правами `0600` и при каждом подключении проверяет UID клиента через `rustix::net::sockopt::socket_peercred` (rustix `1.x`).
3. **Лимиты IPC, семафоры и строгий конфиг**: `Config::load()` завершается ошибкой на битом `config.toml`, не сбрасывая молча флаги безопасности вроде `offline_only`. `SecurityConfig::effective_max_ipc_payload_bytes()` гарантирует порог не ниже 1 МБ, `accept_loop` ограничивает число клиентов (`MAX_CONCURRENT_IPC_CONNECTIONS = 32`), а `handle_submit_crop` берёт разрешение `crop_semaphore` (`MAX_INFLIGHT_CROP_TASKS = 4`) и проверяет `0 < byte_len <= max_ipc_payload_bytes` **строго до** выделения `Vec<u8>`. Демон проверяет сигнатуру PNG (`PNG_MAGIC`) через `is_valid_png_header()`, использует таймауты `5` с (`CLIENT_IO_TIMEOUT`) / `10` с (`BINARY_READ_TIMEOUT`) и ожидает завершения активных задач при остановке (`SHUTDOWN_DRAIN_TIMEOUT`).
4. **Атомарное сохранение и защита от Path Traversal**: [storage.rs](crates/wayloop-core/src/storage.rs) отклоняет `/`, `\`, `..`, нулевые байты и имена из одних точек (`sanitize_filename`), пишет во временный файл `0600` в `save_dir`, вызывает `sync_all()`, атомарно публикует через `rustix::fs::renameat_with(..., RenameFlags::NOREPLACE)` (с фоллбэком на `fs::hard_link`) и добавляет суффиксы `_1`, `_2` при коллизиях без TOCTOU-перезаписи.
5. **Двойной Watchdog**: `OverlayManager` обеспечивает `SIGTERM` -> `overlay_kill_grace_ms` -> `SIGKILL` в связке с активным 90-секундным таймером бездействия в `__overlay` и `panic = "abort"`.
6. **Валидация URL и allowlist (Этап 4)**: Ссылки от провайдеров разбираются через `url`, допускается только схема `https://` и хосты из `allowed_domains`; флаг `security.offline_only = true` блокирует все сетевые провайдеры.
7. **Стерильность логов и защита секретов**: Запрещено логировать сырые байты PNG, содержимое буфера обмена, куки (`SOCS`) и токены API. На Этапе 5 ключи API загружаются из Secret Service (`oo7`), переменных окружения или файлов с правами `0600`, но не из открытого `config.toml`.

---

## 7. Поэтапный план разработки (Roadmap) и Definition of Done

```mermaid
flowchart LR
    S1["Этап 1: База и захват (Готово — v0.5.0)"] --> S2["Этап 2: Буфер и бинарный IPC (Готово — v1.0.2)"]
    S2 --> S3["Этап 3: CPU-оверлей, Smart и M3E UI (Готово — v1.1.2)"]
    S3 --> S4["Этап 4: Google Lens и сетевая безопасность (Далее)"]
    S4 --> S5["Этап 5: Окно результатов, Vision LLM и OCR"]
```

- **Этап 1 (`v0.5.0`, завершён)**: Workspace, `#![forbid(unsafe_code)]`, `flock`, сокет `0600` + `SO_PEERCRED`, `WlrScreencopyBackend`, нормализация пикселей, атомарное сохранение, двуязычный CLI/i18n.
- **Этап 2 (`v1.0.0`–`v1.0.2`, завершён)**: `wayloop-clipboard` (`wl-clipboard-rs` + счётчик поколений + RAII-откат), бинарный `SubmitCrop` IPC с проверкой лимитов до аллокации, семафорами и валидацией PNG, изоляция задач в `tokio::spawn` с drain при остановке, кешированные D-Bus уведомления (`zbus` 6.x), жизненный цикл `OverlayManager` без гонки `SIGTERM` -> `SIGKILL`, `RENAME_NOREPLACE` в `storage.rs`, согласование `zwlr-screencopy-v1` v3 и сквозной маршрут `wayloop capture --mode full --action copy|save`.
- **Этап 3 (`v1.1.2`, завершён)**: `wayloop-overlay` (`smithay-client-toolkit` + `tiny-skia` + `fontdue`), мультимониторный `zwlr-layer-shell-v1` + `wp_viewporter` + `wp_fractional_scale_v1` + `zwp-keyboard-shortcuts-inhibit-v1`, 7 режимов выделения включая умный CPU-режим Circle to Search, тулбар Material 3 Expressive и пружинная физика, 4-вкладочные живые настройки, 9 пресетов Material You + загрузчик 19-ролевой палитры Termonet `colors.toml`, частичный SHM-блит HUD, `wayloop config init|path`, живой reload конфига в демоне и 90-секундный watchdog бездействия *(опциональный `landlock` остаётся в планах)*.
- **Этап 4 (следующий)**: `wayloop-providers`, трейт `ActionProvider`, даунскейл и очистка EXIF перед отправкой в Google Lens поверх `rustls`, строгая валидация HTTPS/allowlist URL, поддержка `offline_only`.
- **Этап 5**: `wayloop-result` (`xdg-toplevel` на `iced`/`egui`), стриминг Vision LLM по SSE, хранение секретов в `oo7`, автономный OCR (`ocrs`), фоллбэк `ashpd` через XDG Desktop Portal.

---

## 8. Плейбук расширения

### Добавление флага или подкоманды CLI
1. Добавить локализованные строки в `Messages`, `EN_MESSAGES` и `RU_MESSAGES` в [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs).
2. Добавить аргумент в [src/main.rs](src/main.rs) и подключить русскую локализацию внутри `build_cli_command()`.
3. Обновить или добавить тесты справки (`test_cli_english_help`, `test_cli_russian_help`, `test_cli_russian_capture_subcommand_help`).

### Добавление параметра конфигурации
1. Добавить поле с `#[serde(default = "...")]` и обновить `Default` в [crates/wayloop-core/src/config.rs](crates/wayloop-core/src/config.rs).
2. Добавить юнит-тесты парсинга TOML с явным значением и со значением по умолчанию.

### Добавление бэкенда захвата экрана
1. Реализовать трейт `CaptureBackend` (`name(&self) -> &'static str`, `capture_screen(&self) -> CaptureResult<CapturedFrame>`) в [crates/wayloop-capture](crates/wayloop-capture/src/lib.rs).
2. Нормализовать буфер в `RGBA8` через `normalize_to_rgba8()` с обязательным `overlay_cursor = false`.

---

## 9. Протокол верификации и правила Git

Перед закрытием любой задачи обязательно запускаются и проверяются:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --no-default-features
```

- Индексировать только целевые файлы (`git add <files>`); `git add .` и `git add -A` запрещены.
- Сообщения коммитов оформляются на английском по стандарту Conventional Commits (`feat(<scope>): ...`, `fix(<scope>): ...`, `docs: ...`, `ci: ...`).
- `git push` выполняется только по прямому указанию пользователя.
