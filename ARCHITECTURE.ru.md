# Wayloop — Архитектура, инварианты безопасности и руководство разработчика

[English](ARCHITECTURE.md) | [Русский](ARCHITECTURE.ru.md) · [README](README.ru.md)

> **Уведомление для разработчиков и ИИ-агентов**: Данный документ является каноническим справочником по архитектуре **Wayloop**, инвариантам безопасности, особенностям протоколов Wayland, правилам интернационализации (i18n) и поэтапной дорожной карте. Блоки с пометкой **Реализовано (`v1.0.2`)** описывают фактический код в репозитории; блоки **Запланировано (Этапы 3–5)** фиксируют целевую архитектуру следующих этапов.

---

## Содержание

1. [Обзор системы и ключевая философия](#1-обзор-системы-и-ключевая-философия)
2. [Структура репозитория и Cargo Workspace](#2-структура-репозитория-и-cargo-workspace)
   - [2.1 Крейты и фича-флаги](#21-крейты-и-фича-флаги)
   - [2.2 Зоны ответственности файлов и ключевые типы](#22-зоны-ответственности-файлов-и-ключевые-типы)
3. [Архитектура процессов и жизненные циклы](#3-архитектура-процессов-и-жизненные-циклы)
   - [3.1 Мультипроцессная модель монолита](#31-мультипроцессная-модель-монолита)
   - [3.2 Жизненный цикл демона (`flock`, сокет `0600`, `SO_PEERCRED`)](#32-жизненный-цикл-демона-flock-сокет-0600-so_peercred)
   - [3.3 Жизненный цикл захвата и планируемого оверлея](#33-жизненный-цикл-захвата-и-планируемого-оверлея)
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
   - Режим и целевое действие задаются заранее (через флаги CLI сейчас и через верхнюю капсулу на Этапе 3). После отпускания ЛКМ действие выполняется мгновенно без окон подтверждения.
2. **RAM-first (ноль мусора на диске)**:
   - Кадры экрана, буфер обмена и будущие сетевые пейлоады живут исключительно в RAM. Запись на диск происходит только при явном действии `save` и строго атомарно.
3. **0 МБ VRAM в простое демона и быстрый старт**:
   - `wayloop daemon` работает полностью headless (без GUI и GPU-контекстов). Оверлей Этапа 3 проектируется с CPU-рендером через `smithay-client-toolkit` + `tiny-skia`, чтобы исключить задержки прогрева GPU-драйверов.
4. **Единый бинарник, модульный Cargo Workspace**:
   - Пользователь устанавливает один бинарный файл `wayloop`, а внутри код разделён на независимые крейты (`wayloop-core`, `wayloop-capture`, `wayloop-clipboard` и запланированные крейты Этапов 3–5).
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
│   ├── main.rs                         # Точка входа CLI (daemon, capture, status, stop)
│   ├── daemon.rs                       # Фоновый демон: flock, сокет 0600, SO_PEERCRED, бинарный IPC
│   ├── client.rs                       # IPC-клиент Unix-сокета (управляющие и бинарные PNG-кадры)
│   ├── notify.rs                       # Локализованные D-Bus уведомления через zbus
│   └── overlay_mgr.rs                  # Отслеживание дочернего оверлея и toggle SIGTERM -> SIGKILL
└── crates/
    ├── wayloop-core/                   # Конфиг (TOML), геометрия, атомарный save, i18n, протокол IPC
    ├── wayloop-capture/                # Трейт CaptureBackend, WlrScreencopyBackend, нормализация RGBA8, PNG
    ├── wayloop-clipboard/              # Удержание буфера обмена Wayland (wl-clipboard-rs)
    ├── wayloop-overlay/                # [Запланировано — Этап 3] CPU layer-shell оверлей (SCTK + tiny-skia)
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
| [src/main.rs](src/main.rs) | Реализовано | CLI `clap`, двуязычная справка (`build_cli_command`), маршрутизация `full` save/copy | `Cli`, `Commands`, `CaptureArgs`, `build_cli_command()`, `build_submit_crop_message()`, `capture_full_png()` |
| [src/daemon.rs](src/daemon.rs) | Реализовано | Демон: `flock`, async `bind_secure_socket()`, `SO_PEERCRED`, семафоры (`MAX_CONCURRENT_IPC_CONNECTIONS`, `MAX_INFLIGHT_CROP_TASKS`), drain при остановке (`SHUTDOWN_DRAIN_TIMEOUT`) | `run_daemon()`, `run_daemon_with_parts()`, `handle_client()`, `handle_submit_crop()`, `execute_crop_action()`, `acquire_daemon_lock()`, `check_peer_credentials()`, `bind_secure_socket()` |
| [src/client.rs](src/client.rs) | Реализовано | Транспорт IPC-клиента по Unix-сокету (таймауты 3 с для команд и 10 с для PNG) | `send_ipc_request()`, `send_ipc_crop()` |
| [src/notify.rs](src/notify.rs) | Реализовано | Локализованные D-Bus уведомления с кешированным `zbus::Connection` (переподключение при сбое) и таймаутом 3 с (`DBUS_NOTIFY_TIMEOUT`) | `Notifier` (`notify_saved()`, `notify_copied()`, `notify_error()`) |
| [src/overlay_mgr.rs](src/overlay_mgr.rs) | Реализовано | Менеджер активного оверлея и отмена `SIGTERM` -> grace -> `SIGKILL` | `OverlayManager`, `OverlayCancelOutcome` |
| [crates/wayloop-core/src/lib.rs](crates/wayloop-core/src/lib.rs) | Реализовано | Корень крейта ядра и реэкспорты | `#![forbid(unsafe_code)]`, реэкспорты |
| [crates/wayloop-core/src/error.rs](crates/wayloop-core/src/error.rs) | Реализовано | Типизированные ошибки ядра (`thiserror`) | `CoreError`, `CoreResult<T>` |
| [crates/wayloop-core/src/config.rs](crates/wayloop-core/src/config.rs) | Реализовано | Загрузка TOML-конфига (`~/.config/wayloop/config.toml` / `$XDG_CONFIG_HOME`) | `Config::load()`, `Config::load_or_default()`, `SecurityConfig::effective_max_ipc_payload_bytes()`, `ToolbarPosition`, `StorageConfig`, `NotificationsConfig`, `ResolvedLanguage` |
| [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs) | Реализовано | Логическая/физическая геометрия кропа, bounding box лассо, clamp капсулы | `Point`, `Dimensions`, `CropRect`, `bounding_box_from_points()`, `compute_toolbar_position()` |
| [crates/wayloop-core/src/storage.rs](crates/wayloop-core/src/storage.rs) | Реализовано | Атомарная запись PNG (`0600` temp + `sync_all` + `renameat_with(..., RenameFlags::NOREPLACE)`), защита от path traversal, суффиксы `_1` | `sanitize_filename()`, `resolve_unique_target_path()`, `SimpleDateTime`, `save_image_atomically()` |
| [crates/wayloop-core/src/ipc.rs](crates/wayloop-core/src/ipc.rs) | Реализовано | Фрейминг с 4-байтовым заголовком длины BE, декодирование payload без копирования, приватные пути runtime, валидация PNG | `IpcMessage`, `IpcResponse`, `DaemonStatus`, `PNG_MAGIC`, `is_valid_png_header()`, `encode_ipc_frame()`, `decode_ipc_frame()`, `decode_ipc_payload()` |
| [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs) | Реализовано | Статические словари `EN_MESSAGES` / `RU_MESSAGES` и русские шаблоны `clap` | `Messages`, `get_messages()`, `RU_ROOT_HELP_TEMPLATE`, `RU_SUBCOMMAND_HELP_TEMPLATE` |
| [crates/wayloop-capture/src/lib.rs](crates/wayloop-capture/src/lib.rs) | Реализовано | Корень модуля захвата, структура кадра, трейт бэкенда | `CapturedFrame`, `CaptureBackend` (`name()`, `capture_screen()`) |
| [crates/wayloop-capture/src/error.rs](crates/wayloop-capture/src/error.rs) | Реализовано | Типизированные ошибки захвата | `CaptureError`, `CaptureResult<T>` |
| [crates/wayloop-capture/src/pixel.rs](crates/wayloop-capture/src/pixel.rs) | Реализовано | Нормализация `wl_shm` форматов в `RGBA8` (`y_invert`, stride) и кодирование PNG | `ShmPixelFormat`, `normalize_to_rgba8()`, `encode_to_png()` |
| [crates/wayloop-capture/src/wlr_screencopy.rs](crates/wayloop-capture/src/wlr_screencopy.rs) | Реализовано | Захват через `zwlr-screencopy-v1` (`overlay_cursor = 0`) на основном `wl_output` | `WlrScreencopyBackend` |
| [crates/wayloop-clipboard/src/lib.rs](crates/wayloop-clipboard/src/lib.rs) | Реализовано | Удержание буфера Wayland через `wl-clipboard-rs` в выделенном OS-потоке + счётчик поколений | `ClipboardPayload`, `ClipboardBackend`, `WlClipboardBackend`, `ClipboardManager` |
| [crates/wayloop-clipboard/src/error.rs](crates/wayloop-clipboard/src/error.rs) | Реализовано | Типизированные ошибки буфера обмена | `ClipboardError`, `ClipboardResult<T>` |
| `crates/wayloop-overlay/src/lib.rs` | Запланировано (Этап 3) | Полноэкранный CPU оверлей layer-shell (SCTK + `tiny-skia`) | `OverlayApp`, `run_overlay()` |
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
        C_Full["Полный экран Save / SubmitCrop Copy (v1.0.2)"]
        C_Send["Отправка TriggerCapture по IPC"]
        C_Args --> C_Full
        C_Args --> C_Send
    end

    subgraph OProcess ["wayloop __overlay (Запланировано на Этапе 3 — короткоживущий оверлей)"]
        O_Cap["Захват кадра (zwlr-screencopy-v1)"]
        O_SCTK["Layer-shell поверхности на все мониторы (SCTK)"]
        O_HUD["CPU-рендер капсулы и выделения (tiny-skia)"]
        O_Crop["Вырезка кропа в RAM"]
        O_IPC["Отправка SubmitCrop + raw PNG"]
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
    D_OMgr -. "Запуск через current_exe() [Этап 3]" .-> OProcess
    O_IPC -. "4-байта len + JSON + PNG [Этап 3]" .-> D_Sock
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

### 3.3 Жизненный цикл захвата и планируемого оверлея

- **Текущее поведение (`v1.0.2`)**:
  - `wayloop capture --mode full --action save` снимает первый `wl_output` через `WlrScreencopyBackend` внутри `tokio::task::spawn_blocking`, атомарно сохраняет PNG на диск без обращения к демону и отправляет уведомление через `Notifier::notify_saved`.
  - `wayloop capture --mode full --action copy` снимает экран через `WlrScreencopyBackend` внутри `tokio::task::spawn_blocking`, проверяет размеры и лимит payload (`build_submit_crop_message`) и передаёт `IpcMessage::SubmitCrop` + сырые байты PNG демону (`send_ipc_crop`).
  - Любой другой вызов `wayloop capture` отправляет демону `IpcMessage::TriggerCapture`: если активен дочерний процесс в `OverlayManager`, демон завершает его (`"overlay_cancelled"`), иначе возвращает `IpcResponse::Error` с локализованным сообщением `overlay_not_implemented`. Команды CLI (`capture`, `status`, `stop`) завершаются с ненулевым кодом выхода при ошибке или недоступности демона.
- **Запланировано (Этап 3)**: `TriggerCapture` запускает `wayloop __overlay` через `std::env::current_exe()`, снимает все мониторы, рисует капсулу и выделение на CPU, отправляет `SubmitCrop` + PNG демону и сразу завершается.

---

### 3.4 Двойной Watchdog и защита от зависания экрана

Поскольку полноэкранный оверлей Этапа 3 использует `KeyboardInteractivity::Exclusive` на слое `Overlay`, его зависание заблокировало бы ввод пользователя. Защита строится на двух уровнях:

1. **Внешний Watchdog со стороны демона (`OverlayManager`, реализован в [src/overlay_mgr.rs](src/overlay_mgr.rs))**:
   - При повторном `TriggerCapture` во время активного оверлея (или при остановке демона) `OverlayManager::cancel_active(grace_ms)` отправляет процессу `SIGTERM` через `rustix::process::kill_process`, ждёт завершения до `security.overlay_kill_grace_ms` (по умолчанию `200` мс) и при таймауте добивает процесс через `SIGKILL` с `wait()` во избежание зомби-процессов.
2. **Внутренний таймер бездействия в оверлее (Запланировано — Этап 3)**:
   - Внутри `__overlay` таймер (`security.overlay_idle_timeout_secs`, по умолчанию `90` с) сбрасывается событиями мыши и клавиатуры и принудительно закрывает процесс (`exit(0)`) по истечении времени. В связке с `panic = "abort"` в `[profile.release]` упавший оверлей гарантированно исчезает с экрана.

---

## 4. Особенности и протокольные подводные камни Wayland

### 4.1 Захват экрана и нормализация пикселей

Реализовано в [crates/wayloop-capture](crates/wayloop-capture/src/lib.rs):
- **Трейт `CaptureBackend`**: сейчас реализован бэкендом `WlrScreencopyBackend` (`zwlr-screencopy-v1` v1–v3). Поддержка `ext-image-copy-capture-v1` и XDG Desktop Portal (`ashpd`) запланирована на следующие этапы.
- **Согласование v3 и безопасный SHM fallback**: `WlrScreencopyBackend` ожидает `Event::BufferDone` в v3 и выбирает поддерживаемый формат `wl_shm` (исключая сбои на 10-bit/HDR выходах), обрабатывает `WEnum::Unknown` без зависания, валидирует параметры SHM до аллокации и создаёт временный fallback-файл через `create_new(true)` (`O_EXCL`) + немедленный unlink.
- **Исключение курсора**: `capture_output(0, target_output, ...)` всегда передаёт `overlay_cursor = 0` (`false`), чтобы курсор не перекрывал текст на скриншотах и при поиске.
- **Нормализация пикселей ([pixel.rs](crates/wayloop-capture/src/pixel.rs))**: конвертирует форматы `Argb8888`, `Xrgb8888`, `Abgr8888`, `Xbgr8888`, `Rgba8888`, `Bgra8888`, учитывает padding `stride` и `y_invert` через `checked_mul` и чанковый проход (`as_chunks::<4>()`), а затем кодирует чистый `RGBA8` PNG через `image`.
- **Текущее ограничение (`v1.0.2`)**: `WlrScreencopyBackend::capture_screen()` снимает первый найденный выход (`&outputs[0]`); мультимониторный захват и привязка к активному выходу будут реализованы на Этапе 3.

### 4.2 Буфер обмена Wayland и время его жизни

Реализовано в [crates/wayloop-clipboard](crates/wayloop-clipboard/src/lib.rs):
- В Wayland нет централизованного хранилища буфера: демон удерживает владение выделением через `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`).
- **Модель потоков**: `WlClipboardBackend::copy` синхронно вызывает `Options::prepare_copy` (чтобы ошибки протокола или подключения возвращались сразу как `ClipboardError`), после чего запускает выделенный OS-поток (`"wayloop-clipboard"`) с `prepared.serve()`. Использование `std::thread` вместо `tokio::task::spawn_blocking` гарантирует, что `wayloop stop` не зависнет при завершении Tokio-рантайма в ожидании перезаписи буфера другим приложением.
- **Защита по поколениям и RAII-откат**: `ClipboardManager` сериализует параллельные вызовы через устойчивый к отравлению `copy_lock: Mutex<()>` и отслеживает активные ID в `ClipboardState { next_gen, active_gens }`. `RollbackGuard` откатывает регистрацию при ошибке или панике бэкенда, а `ClearGuard` удаляет только свой ID и не сбрасывает `has_clipboard_data` у более нового выделения.

### 4.3 Мультимониторность и дробное масштабирование (HiDPI)

- Базовая геометрия уже реализована в [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs): `CropRect::to_physical(scale_factor)` переводит логические координаты в физические пиксели буфера, а `compute_toolbar_position()` зажимает позицию капсулы внутри границ экрана.
- Создание layer-shell поверхностей на всех `wl_output`, определение активного монитора по `wl_pointer::enter` и учёт `wp-fractional-scale-v1` будут подключены в `wayloop-overlay` (Этап 3).

### 4.4 Геометрия свободной обводки (лассо) и bounding box

Реализовано в [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs):
- `bounding_box_from_points(&[Point])` вычисляет охватывающий `CropRect` по массиву точек кривой.
- `CropRect::is_valid(min_selection_px)` отсеивает случайные клики меньше `selection.min_selection_px` (по умолчанию `8` px).
- `CropRect::apply_padding_and_clamp(lasso_padding, screen)` расширяет рамку на `selection.lasso_padding` (по умолчанию `4` px) с ограничением по размерам экрана.

### 4.5 Графический вывод: `layer-shell` против `xdg-toplevel`

| Подсистема | Протокол Wayland | Планируемый стек | Обоснование |
| :--- | :--- | :--- | :--- |
| **Оверлей и капсула** (Этап 3) | `zwlr-layer-shell-v1` (слой `Overlay`) | `smithay-client-toolkit` + `tiny-skia` | CPU-рендер, старт за ~10–15 мс, 0 МБ VRAM, без прогрева GPU, нативный перехват Esc |
| **Окно результатов** (Этап 5) | `xdg-toplevel` (`app_id = "wayloop-result"`) | `iced` или `egui` | Выделение текста, прокрутка, Markdown, свободное перетаскивание окна |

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
5. **Двойной Watchdog**: `OverlayManager` обеспечивает `SIGTERM` -> `overlay_kill_grace_ms` -> `SIGKILL` в связке с планируемым 90-секундным таймером бездействия в `__overlay` и `panic = "abort"`.
6. **Валидация URL и allowlist (Этап 4)**: Ссылки от провайдеров разбираются через `url`, допускается только схема `https://` и хосты из `allowed_domains`; флаг `security.offline_only = true` блокирует все сетевые провайдеры.
7. **Стерильность логов и защита секретов**: Запрещено логировать сырые байты PNG, содержимое буфера обмена, куки (`SOCS`) и токены API. На Этапе 5 ключи API загружаются из Secret Service (`oo7`), переменных окружения или файлов с правами `0600`, но не из открытого `config.toml`.

---

## 7. Поэтапный план разработки (Roadmap) и Definition of Done

```mermaid
flowchart LR
    S1["Этап 1: База и захват (Готово — v0.5.0)"] --> S2["Этап 2: Буфер и бинарный IPC (Готово — v1.0.0)"]
    S2 --> S3["Этап 3: CPU оверлей, лассо и Watchdog (Далее)"]
    S3 --> S4["Этап 4: Google Lens и сетевая безопасность"]
    S4 --> S5["Этап 5: Окно результатов, Vision LLM и OCR"]
```

- **Этап 1 (`v0.5.0`, завершён)**: Workspace, `#![forbid(unsafe_code)]`, `flock`, сокет `0600` + `SO_PEERCRED`, `WlrScreencopyBackend`, нормализация пикселей, атомарное сохранение, двуязычный CLI/i18n.
- **Этап 2 (`v1.0.0`–`v1.0.2`, завершён)**: `wayloop-clipboard` (`wl-clipboard-rs` + счётчик поколений + RAII-откат), бинарный `SubmitCrop` IPC с проверкой лимитов до аллокации, семафорами и валидацией PNG, изоляция задач в `tokio::spawn` с drain при остановке, кешированные D-Bus уведомления (`zbus` 6.x), жизненный цикл `OverlayManager` без гонки `SIGTERM` -> `SIGKILL`, `RENAME_NOREPLACE` в `storage.rs`, согласование `zwlr-screencopy-v1` v3 и сквозной маршрут `wayloop capture --mode full --action copy|save`.
- **Этап 3 (следующий)**: `wayloop-overlay` (`smithay-client-toolkit` + `tiny-skia`), мультимониторный `zwlr-layer-shell-v1`, динамическая капсула, свободное лассо, `--no-toolbar`, 90-секундный watchdog бездействия, опциональный `landlock`.
- **Этап 4**: `wayloop-providers`, трейт `ActionProvider`, даунскейл и очистка EXIF перед отправкой в Google Lens поверх `rustls`, строгая валидация HTTPS/allowlist URL, поддержка `offline_only`.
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
