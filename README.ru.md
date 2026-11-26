<div align="center">

```text
█   █ ▄▀▀▄ █  █ █    █▀▀█ █▀▀█ █▀▀█
█ █ █ ████ █▄▄█ █    █  █ █  █ █▀▀ 
▀▄▀▄▀ █  █ ▄▄▄█ █▄▄█ █▄▄█ █▄▄█ █   
```

# Wayloop

**Монолитная отказоустойчивая утилита для скриншотов, постоянного буфера обмена и визуального поиска на Wayland (Rust)**

[![CI](https://github.com/Denxrc/wayloop/actions/workflows/ci.yml/badge.svg)](https://github.com/Denxrc/wayloop/actions/workflows/ci.yml)
[![Rust Edition 2024](https://img.shields.io/badge/rust-edition_2024-orange.svg)](https://www.rust-lang.org/)
[![Version](https://img.shields.io/badge/version-1.0.1-blue.svg)](Cargo.toml)
[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Linux%20%2F%20Wayland-lightgrey.svg)]()
[![Safety: Forbid Unsafe](https://img.shields.io/badge/unsafe-forbid-success.svg)]()
[![Clippy: Strict](https://img.shields.io/badge/clippy-deny_panics-brightgreen.svg)]()

[English](README.md) | [Русский](README.ru.md) · [Архитектура](ARCHITECTURE.ru.md)

</div>

---

## 🌟 Обзор проекта

> [!NOTE]
> **Цель**: Wayloop переносит скорость и удобство мобильного **Circle to Search** на рабочий стол Linux / Wayland в виде единого защищённого бинарника на Rust — без связок `grim`, `slurp`, `wl-copy` и bash-скриптов.

В обычных Wayland-окружениях скриншоты и буфер обмена собираются из разрозненных утилит и скриптов. Это приводит к потере картинки в буфере после выхода порождающего процесса, проблемам с дробным масштабированием и хрупкой обработке ошибок.

**Wayloop** объединяет захват экрана, постоянное удержание буфера обмена Wayland, изолированное выполнение фоновых задач и будущий интерактивный визуальный поиск в **одном нативном бинарнике на Rust**.

### Текущее состояние (`v1.0.1`)

| Возможность | Статус в `v1.0.1` | Примечания |
| :--- | :--- | :--- |
| Headless-демон (`flock`, сокет `0600`, `SO_PEERCRED`) | **Реализовано** | Защита от дублей и проверка UID клиента |
| Нативный полноэкранный захват `zwlr-screencopy-v1` | **Реализовано** | `overlay_cursor = 0`, 6 форматов `wl_shm` + `y_invert`, первый `wl_output` |
| Атомарное сохранение PNG (`0600` temp + `sync_all` + `rename`) | **Реализовано** | Защита от path traversal, суффиксы `_1`/`_2`, время в UTC |
| Постоянный буфер обмена Wayland (`wl-clipboard-rs`) | **Реализовано** | `ext-data-control-v1` / `zwlr-data-control-v1`, OS-потоки с защитой поколений |
| Бинарный IPC `SubmitCrop` и изоляция задач в `tokio::spawn` | **Реализовано** | Лимит `<= max_ipc_payload_mb` до аллокации, проверка сигнатуры PNG |
| Локализованные D-Bus уведомления (`zbus`) и CLI EN/RU | **Реализовано** | Опциональная фича `notify`, автовыбор `EN`/`RU`/`auto` |
| Менеджер отмены оверлея (`SIGTERM` -> `SIGKILL`) | **Реализовано** | Инфраструктура демона готова к Этапу 3 |
| Интерактивный CPU-оверлей, капсула, лассо и 90s watchdog | *Запланировано (Этап 3)* | `wayloop-overlay` (`smithay-client-toolkit` + `tiny-skia`) |
| Визуальный поиск Google Lens и режим `offline_only` | *Запланировано (Этап 4)* | `wayloop-providers` |
| Плавающее окно ответов, Vision LLM и локальный OCR | *Запланировано (Этап 5)* | `wayloop-result`, `oo7`, `ocrs`, фоллбэк `ashpd` |

---

## 🎯 Ключевые архитектурные принципы

- ⚡ **RAM-first (Ноль мусора на диске)**: Кадры экрана и буфер обмена живут только в оперативной памяти; запись на диск происходит лишь при явном действии `save` и строго атомарно с правами `0600`.
- ❄️ **0 МБ VRAM в простое**: `wayloop daemon` работает полностью headless без инициализации GUI и GPU-контекстов.
- 🛡️ **Минимальные привилегии и отказоустойчивость**: Не требует `root`, SUID или доступа к `/dev/input`. Защищён `#![forbid(unsafe_code)]`, запретами Clippy на `unwrap`/`expect`/`panic`, блокировкой `flock`, сокетом `0600` со сверкой UID (`SO_PEERCRED`) и проверкой лимитов IPC до аллокации.
- 🌐 **Двуязычная модель (i18n)**: Канонический английский (`en`) и полная русская локализация (`ru`) во всех сообщениях CLI, логах, ответах IPC и D-Bus уведомлениях (`language = "auto"` проверяет `LC_ALL`, `LC_MESSAGES`, `LANG`).

Подробные схемы, инварианты безопасности и контракты модулей описаны в [ARCHITECTURE.ru.md](ARCHITECTURE.ru.md).

---

## 🏗️ Архитектура процессов и Workspace

> [!TIP]
> Хотите глубже разобраться, как устроен Wayloop внутри? Откройте [**ARCHITECTURE.ru.md**](ARCHITECTURE.ru.md) ([English](ARCHITECTURE.md)) — там приведены подробные схемы процессов, нюансы протоколов Wayland (`zwlr-screencopy-v1`, `data-control`, HiDPI), инварианты безопасности, правила локализации и руководство по расширению кодовой базы.

```text
┌────────────────────────────────────────────────────────────────────────┐
│                        Композитор Wayland                              │
│   (Хоткеи: 'wayloop capture --mode full --action copy / save')         │
└──────────────────┬─────────────────────────────────────────────────────┘
                   │
                   ▼
┌──────────────────────────────────────────────┐
│           wayloop daemon                     │  Headless
│  - flock ($XDG_RUNTIME_DIR/wayloop.lock)     │  0 МБ VRAM
│  - Сокет 0600 + проверка UID (SO_PEERCRED)   │
│  - Постоянный буфер (wl-clipboard-rs)        │
│  - Изолированные задачи (tokio::spawn)       │
│  - Уведомления D-Bus (zbus)                  │
│  - OverlayManager (SIGTERM -> SIGKILL)       │
└──────▲───────────────────────────────▲───────┘
       │ IPC                           │ [Запланировано — Этап 3]
       │ (Status / Stop / SubmitCrop)  │ Бинарный SubmitCrop + PNG
┌──────┴──────────────────────┐ ┌──────┴───────────────────────────────┐
│ wayloop CLI                 │ │ wayloop __overlay [Этап 3]           │
│  - capture --mode full      │ │  - CPU layer-shell (SCTK + tiny-skia)│
│  - status / stop            │ │  - Свободное лассо и капсула         │
└─────────────────────────────┘ │  - Watchdog бездействия 90 с         │
                                └──────────────────────────────────────┘
```

### Структура Cargo Workspace

```text
wayloop/
├── Cargo.toml                  # Манифест Workspace, запреты Clippy, panic = "abort"
├── src/
│   ├── main.rs                 # Двуязычный CLI (daemon, capture, status, stop)
│   ├── daemon.rs               # Демон, flock, сокет 0600, SO_PEERCRED и бинарный IPC
│   ├── client.rs               # IPC-клиент Unix-сокета (команды и бинарный PNG)
│   ├── notify.rs               # Локализованные D-Bus уведомления (zbus)
│   └── overlay_mgr.rs          # Жизненный цикл дочернего оверлея (SIGTERM -> SIGKILL)
└── crates/
    ├── wayloop-core/           # Конфиг (TOML), геометрия, атомарный save, i18n и IPC
    ├── wayloop-capture/        # CaptureBackend, zwlr-screencopy-v1, нормализация RGBA8 и PNG
    ├── wayloop-clipboard/      # Движок постоянного буфера Wayland (wl-clipboard-rs)
    ├── wayloop-overlay/        # [Запланировано — Этап 3] CPU layer-shell оверлей (SCTK + tiny-skia)
    ├── wayloop-providers/      # [Запланировано — Этап 4] ActionProvider: Google Lens, allowlist URL
    └── wayloop-result/         # [Запланировано — Этап 5] Плавающее окно xdg-toplevel
```

---

## ✨ Реализованные возможности (`v1.0.1`)

- 📸 **Нативный захват экрана в Wayland**: Прямой захват через `zwlr-screencopy-v1` без курсора мыши (`overlay_cursor = 0`).
- 🎨 **Нормализация пикселей**: Преобразование `ARGB8888`, `XRGB8888`, `ABGR8888`, `XBGR8888`, `RGBA8888`, `BGRA8888`, padding `stride` и `y_invert` в чистый `RGBA8` PNG.
- 📋 **Постоянный буфер обмена Wayland**: Выделенные OS-потоки через `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`) с защитой по поколениям: `wayloop stop` не блокируется, а быстрые повторные копирования не конфликтуют.
- 🔒 **Атомарное сохранение файлов**: Защита от path traversal (отклоняются `/`, `\`, `..`, нулевые байты), временный файл `0600` + `sync_all()` + `rename`, автосуффиксы коллизий `_1`, `_2`.
- ⚡ **Защищённый IPC**: 4-байтовый заголовок длины (big-endian), проверка `0 < byte_len <= max_ipc_payload_mb` до аллокации, валидация 8-байтового заголовка PNG (`PNG_MAGIC`) и таймауты чтения/записи (`3` с клиент / `5` с сервер на команды, `10` с на передачу PNG).
- 🔔 **Локализованные D-Bus уведомления**: Отправка системных уведомлений через `zbus` (`org.freedesktop.Notifications.Notify`, таймаут `3` с), управляемая секцией `[notifications]` или отключаемая при сборке через `--no-default-features`.

---

## 💻 Использование CLI

### Рабочие команды в `v1.0.1`

```bash
# Запуск фонового демона (добавьте в автозапуск композитора или systemd --user)
wayloop daemon

# Запуск с подробным отладочным логированием
RUST_LOG=debug wayloop daemon

# Проверка статуса демона (PID, время работы, статус оверлея и буфера)
wayloop status

# Прямой снимок всего экрана с атомарным сохранением на диск (работает без демона)
wayloop capture --mode full --action save

# Прямой снимок всего экрана в постоянный буфер обмена Wayland через демон
wayloop capture --mode full --action copy

# Корректная остановка фонового демона
wayloop stop
```

> [!NOTE]
> Интерактивные режимы выделения (`--mode rect`, `--mode lasso` или запуск без `--mode full`) и сетевые/ИИ-действия (`--action lens`, `--action ai`, `--no-toolbar`) уже принимаются парсером CLI для совместимости, но до реализации Этапов 3–5 возвращают от демона локализованное сообщение (`Интерактивный оверлей выделения ещё не реализован (используйте --mode full)`).

### Справка CLI

```text
Монолитная утилита визуального поиска, скриншотов и буфера обмена для Wayland

Использование: wayloop <COMMAND>

Команды:
  daemon   Запуск фонового демона
  capture  Вызов захвата экрана и оверлея
  status   Проверка статуса фонового демона
  stop     Остановка фонового демона

Опции:
  -h, --help     Вывод справочной информации
  -V, --version  Вывод информации о версии
```

Опции подкоманды захвата (`wayloop capture --help`):

```text
Вызов захвата экрана и оверлея

Использование: wayloop capture [OPTIONS]

Опции:
  -m, --mode <MODE>      Режим выделения области (rect, lasso, full)
  -a, --action <ACTION>  Целевое действие над вырезкой (copy, save, lens, ai)
      --no-toolbar       Скрыть верхнюю капсулу (мгновенный жест без интерфейса)
  -h, --help             Вывод справочной информации
```

---

## ⌨️ Интеграция в Wayland-композиторы и сессию

Wayloop делегирует глобальные хоткеи вашему композитору.

### Совместимость
- **Поддерживаемые композиторы**: **Niri**, **Hyprland**, **Sway**, **River** и композиторы на базе wlroots/Smithay, поддерживающие `zwlr-screencopy-v1` и `zwlr-data-control-v1` / `ext-data-control-v1`.
- **GNOME / Mutter**: Не поддерживает `zwlr-screencopy-v1` и `data-control`; фоллбэк через XDG Desktop Portal (`ashpd`) запланирован на Этап 5.
- **Уведомления**: Требуется запущенный D-Bus демон уведомлений (`mako`, `dunst`, `swaync` и т.п.), если проект не собран с `--no-default-features`.

### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
# Автозапуск демона при старте сессии
exec-once = wayloop daemon

# Снимок всего экрана в постоянный буфер обмена (v1.0.1)
bind = , Print, exec, wayloop capture --mode full --action copy

# Снимок всего экрана с атомарным сохранением на диск (v1.0.1)
bind = SUPER, Print, exec, wayloop capture --mode full --action save

# Запланировано на Этапы 3–4 (интерактивный оверлей / Circle to Search):
# bind = SUPER SHIFT, S, exec, wayloop capture --mode lasso --action lens --no-toolbar
# bind = SUPER SHIFT, C, exec, wayloop capture --mode rect --action copy --no-toolbar
```

### Niri (`~/.config/niri/config.kdl`)

```kdl
spawn-at-startup "wayloop" "daemon"

binds {
    // Работает в v1.0.1
    Print     { spawn "wayloop" "capture" "--mode" "full" "--action" "copy"; }
    Mod+Print { spawn "wayloop" "capture" "--mode" "full" "--action" "save"; }

    // Запланировано на Этапы 3–4 (интерактивный оверлей / Circle to Search):
    // Mod+Shift+S { spawn "wayloop" "capture" "--mode" "lasso" "--action" "lens" "--no-toolbar"; }
    // Mod+Shift+C { spawn "wayloop" "capture" "--mode" "rect"  "--action" "copy" "--no-toolbar"; }
}
```

### Sway (`~/.config/sway/config`)

```ini
exec wayloop daemon

bindsym Print exec wayloop capture --mode full --action copy
bindsym $mod+Print exec wayloop capture --mode full --action save
```

### Опциональный systemd user-сервис (`~/.config/systemd/user/wayloop.service`)

```ini
[Unit]
Description=Wayloop background clipboard and capture daemon
PartOf=graphical-session.target
After=graphical-session.target

[Service]
ExecStart=%h/.local/bin/wayloop daemon
Restart=on-failure
RestartSec=1

[Install]
WantedBy=graphical-session.target
```

Активация:

```bash
systemctl --user daemon-reload
systemctl --user enable --now wayloop.service
```

---

## ⚙️ Конфигурация

Файл конфигурации читается из `$XDG_CONFIG_HOME/wayloop/config.toml` или `~/.config/wayloop/config.toml` (при отсутствии применяются значения по умолчанию).

### Минимальный конфиг для `v1.0.1`

```toml
[general]
language = "auto"                 # "en" | "ru" | "auto"

[security]
max_ipc_payload_mb = 50           # Лимит кадра IPC в МБ до аллокации буфера
overlay_kill_grace_ms = 200       # Пауза перед SIGKILL при отмене оверлея

[storage]
save_dir = "~/Pictures/Screenshots"
# Поддерживает %Y, %m, %d, %H, %M, %S (в v1.0.1 используется время UTC)
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"

[notifications]
on_error = true                   # Уведомлять об ошибках сохранения/буфера/IPC
on_save = true                    # Уведомление с путём к файлу при сохранении
on_copy = false                   # Тихое копирование в буфер без всплывашек
```

### Полная схема конфигурации (включая задел под Этапы 3–5)

<details>
<summary>Развернуть полную схему config.toml</summary>

```toml
[general]
language = "auto"                 # Активно: "en" | "ru" | "auto"
default_mode = "lasso"            # Резерв (Этап 3): "rect" | "lasso" | "full"
default_action = "copy"           # Резерв (Этап 3): "copy" | "save" | "lens" | "ai"
show_toolbar = true               # Резерв (Этап 3)
scroll_switches_action = true     # Резерв (Этап 3)

[security]
overlay_idle_timeout_secs = 90    # Резерв (Этап 3): watchdog бездействия оверлея
overlay_kill_grace_ms = 200       # Активно: пауза SIGTERM -> SIGKILL
max_ipc_payload_mb = 50           # Активно: лимит IPC до аллокации
offline_only = false              # Резерв (Этап 4): блокировка сетевых провайдеров

[toolbar]                         # Резерв (Этап 3)
position = "top-center"           # Пресет или { x = 640, y = 24 }
margin = 16

[selection]                       # Резерв (Этап 3)
min_selection_px = 8
lasso_padding = 4
dim_opacity = 0.42
stroke_width = 2.5

[theme]                           # Резерв (Этапы 3 и 5)
background = "#181825E6"
accent = "#38BDF8FF"
foreground = "#F8FAFCFF"
corner_radius = 12
font_family = "Noto Sans"

[storage]                         # Активно
save_dir = "~/Pictures/Screenshots"
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"

[providers.google_lens]           # Резерв (Этап 4)
max_dimension = 1100
upload_format = "jpeg"
quality = 85
timeout_secs = 10
allowed_domains = ["lens.google.com", "www.google.com"]

[notifications]                   # Активно
on_error = true
on_save = true
on_copy = false

[result_window]                   # Резерв (Этап 5)
backend = "toplevel"              # "toplevel" | "layer_shell"
width = 460
height = 540
```

</details>

---

## 🚀 Сборка и установка

### Установка готовых бинарников (GitHub Releases)

Готовые сборки для Linux под **x86_64** (`x86_64-unknown-linux-gnu`) и **ARM64** (`aarch64-unknown-linux-gnu`) публикуются в разделе [GitHub Releases](https://github.com/Denxrc/wayloop/releases).

```bash
# Пример для v1.0.1 (поддерживаются x86_64 и aarch64 через uname -m)
VERSION="v1.0.1"
TARGET="$(uname -m)-unknown-linux-gnu"
ARCHIVE="wayloop-${VERSION}-${TARGET}.tar.gz"

curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/${ARCHIVE}"
curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/${ARCHIVE}.sha256"

# Проверка контрольной суммы и установка в ~/.local/bin
sha256sum -c "${ARCHIVE}.sha256"
tar -xzf "${ARCHIVE}"
install -Dm755 "wayloop-${VERSION}-${TARGET}/wayloop" ~/.local/bin/wayloop
```

Убедитесь, что `~/.local/bin` добавлен в `$PATH`, и проверьте установку командой `wayloop --version`.

### Системные требования (для сборки из исходников)

- Linux с Wayland-композитором, поддерживающим `zwlr-screencopy-v1` и `zwlr-data-control-v1` / `ext-data-control-v1`
- Инструменты Rust (`edition = "2024"`, Rust `1.85+`)
- `pkg-config` и заголовочные файлы Wayland (`dev-libs/wayland` в Gentoo, `libwayland-dev` в Debian/Ubuntu)

### Сборка из исходников

```bash
git clone https://github.com/Denxrc/wayloop.git
cd wayloop
cargo build --release
```

Сборка без поддержки D-Bus уведомлений (`zbus`):

```bash
cargo build --release --no-default-features
```

Установка бинарника в пользовательский путь:

```bash
install -Dm755 target/release/wayloop ~/.local/bin/wayloop
```

### Верификация и контроль качества

```bash
# Проверка форматирования кода
cargo fmt --check

# Проверка строгим линтером с трактовкой предупреждений как ошибок
cargo clippy --workspace --all-targets -- -D warnings

# Запуск полного набора юнит- и интеграционных тестов
cargo test --workspace
```

---

## 🗺️ Дорожная карта (Roadmap)

История уже вышедших версий (`v0.5.0`, `v1.0.0`, `v1.0.1`) доступна в [GitHub Releases](https://github.com/Denxrc/wayloop/releases). Будущие этапы развития:

- [ ] **Этап 3: CPU-оверлей, капсула, лассо и Watchdog** *(Следующий этап)*
  - [ ] Мультимониторные поверхности `zwlr-layer-shell-v1` на CPU (`smithay-client-toolkit` + `tiny-skia`)
  - [ ] Динамическая капсула с ограничением по границам экрана, скроллом колесика и выбором активного монитора
  - [ ] Свободное лассо и прямоугольное выделение (`min_selection_px`, `lasso_padding`, `--no-toolbar`)
  - [ ] 90-секундный watchdog бездействия в оверлее и опциональная изоляция через `landlock`
- [ ] **Этап 4: Google Lens и сетевая безопасность**
  - [ ] Трейт `ActionProvider` в `wayloop-providers` с `requires_network()` и соблюдением `offline_only`
  - [ ] Даунскейл (~1100 px), очистка EXIF и multipart POST в Google Lens через `rustls`
  - [ ] Строгая валидация URL (только HTTPS + allowlist доменов) перед открытием браузера
- [ ] **Этап 5: Плавающее окно, Vision LLM и локальный OCR**
  - [ ] Плавающее окно `xdg-toplevel` (`wayloop-result`) на `iced` или `egui`
  - [ ] Стриминг ответов Vision LLM (Gemini, OpenAI-совместимые, Ollama) по SSE
  - [ ] Безопасное хранение ключей через `oo7` (Secret Service) и файлы токенов `0600`
  - [ ] Автономный OCR на чистом Rust (`ocrs`) и фоллбэк XDG Desktop Portal (`ashpd`) для GNOME/KDE

---

## 📄 Лицензия

Проект распространяется на условиях [лицензии MIT](LICENSE).
