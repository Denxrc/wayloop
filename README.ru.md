<div align="center">

```text
█   █ ▄▀▀▄ █  █ █    █▀▀█ █▀▀█ █▀▀█
█ █ █ ████ █▄▄█ █    █  █ █  █ █▀▀ 
▀▄▀▄▀ █  █ ▄▄▄█ █▄▄█ █▄▄█ █▄▄█ █   
```

**Монолитная утилита для скриншотов, постоянного буфера обмена и визуального поиска на Wayland (Rust)**

[![CI](https://img.shields.io/github/actions/workflow/status/Denxrc/wayloop/ci.yml?branch=master&label=CI&logo=githubactions&logoColor=white)](https://github.com/Denxrc/wayloop/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/release-v1.0.2-blue?logo=github&logoColor=white)](https://github.com/Denxrc/wayloop/releases)
[![Rust](https://img.shields.io/badge/rust-edition_2024-orange?logo=rust&logoColor=white)](Cargo.toml)
[![Platform](https://img.shields.io/badge/wayland-linux_x86__64_%7C_arm64-blueviolet?logo=wayland&logoColor=white)]()
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

[English](README.md) · [Русский](README.ru.md) · [Архитектура](ARCHITECTURE.ru.md) · [Релизы](https://github.com/Denxrc/wayloop/releases) · [Баг-репорт](.github/ISSUE_TEMPLATE/bug_report.md)

</div>

---

## ▸ Обзор

**Wayloop** заменяет хрупкие связки `grim`, `slurp`, `wl-copy` и bash-скриптов единым защищённым бинарником на Rust (`wayloop`). Захват экрана, постоянное удержание буфера обмена Wayland, изолированная обработка фоновых задач и будущий интерактивный визуальный поиск *Circle to Search* объединены в одном монолите с нулевым расходом VRAM в простое.

> **Статус (`v1.0.2`)**: Уже работают headless-демон, полноэкранный захват через `zwlr-screencopy-v1`, атомарное сохранение PNG, постоянный буфер обмена Wayland, защищённый бинарный IPC и D-Bus уведомления. Интерактивный CPU-оверлей, Google Lens и Vision LLM/OCR запланированы в **Дорожной карте** ниже.

---

## ▸ Быстрый старт

Скачайте готовую сборку (`x86_64` или `aarch64`), запустите фоновый демон и снимите первый скриншот:

```bash
# 1. Скачивание и установка v1.0.2 (поддерживает x86_64 и aarch64 через uname -m)
VERSION="v1.0.2" ARCH="$(uname -m)"
curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/wayloop-${VERSION}-linux-${ARCH}.tar.gz"
curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/SHA256SUMS.txt"
sha256sum --ignore-missing -c SHA256SUMS.txt
tar -xzf "wayloop-${VERSION}-linux-${ARCH}.tar.gz"
install -Dm755 "wayloop-${VERSION}-linux-${ARCH}/wayloop" ~/.local/bin/wayloop

# 2. Запуск фонового демона (добавьте в автозапуск композитора)
wayloop daemon &

# 3. Снимок всего экрана в постоянный буфер обмена или на диск
wayloop capture --mode full --action copy
wayloop capture --mode full --action save
```

---

## ▸ Принципы и возможности

| Столп | Реализация в `v1.0.2` |
| :--- | :--- |
| **0 МБ VRAM в простое** | `wayloop daemon` работает полностью headless без инициализации GPU и GUI-контекстов. |
| **Нативный захват** | Прямой захват через `zwlr-screencopy-v1` v1–v3 (`overlay_cursor = 0`, согласование форматов `buffer_done`), чанковая нормализация 6 форматов `wl_shm` + `y_invert` в `RGBA8` PNG. |
| **Постоянный буфер обмена** | Выделенные OS-потоки через `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`) с защитой поколений и RAII-откатом при ошибках или паниках. |
| **RAM-first и атомарность** | Кадры живут в оперативной памяти; явный `save` очищает пути, пишет временный файл `0600`, вызывает `sync_all()` и атомарно публикует через `RENAME_NOREPLACE` (`_1`, `_2`) без TOCTOU-перезаписей. |
| **Защищённый IPC** | Блокировка `flock`, сокет `0600` (отказ перезаписывать не-сокет) со сверкой `SO_PEERCRED`, семафоры параллельности, нижний порог 1 МБ, лимит (`<= 50 МБ`) до аллокации, drain задач при остановке и строгая валидация `config.toml`. |
| **Безопасность и i18n** | `#![forbid(unsafe_code)]`, запреты Clippy на `unwrap`/`expect`/`panic`, кешированное `zbus` D-Bus соединение, уведомления в `full --action save`, локализация `EN`/`RU` и ненулевые коды выхода CLI при сбоях. |

---

## ▸ Архитектура

```text
Композитор Wayland (Хоткеи: wayloop capture --mode full --action copy|save)
        │
        ▼
┌────────────────────────────────────────┐
│  wayloop daemon                        │  Headless · 0 МБ VRAM
│  · flock ($XDG_RUNTIME_DIR/wayloop.lock)
│  · Сокет 0600 + сверка SO_PEERCRED     │
│  · ClipboardManager (wl-clipboard-rs)  │◄─── SubmitCrop + PNG (full --action copy)
│  · Задачи tokio::spawn + zbus notify   │◄─── CLI (status / stop / capture)
│  · OverlayManager (SIGTERM -> SIGKILL) │
└────────────────────────────────────────┘
        ┆
        └─► [Этапы 3–5] wayloop __overlay (CPU SCTK + tiny-skia) · __result (LLM/OCR)
```

> Подробные схемы процессов, нюансы протоколов Wayland, инварианты безопасности, контракты модулей и плейбук расширения: **[ARCHITECTURE.ru.md](ARCHITECTURE.ru.md)** ([English](ARCHITECTURE.md)).

<details>
<summary>Структура Cargo Workspace</summary>

```text
wayloop/
├── Cargo.toml                  # Манифест Workspace, запреты Clippy, panic = "abort"
├── src/
│   ├── main.rs                 # Двуязычный CLI (daemon, capture, status, stop)
│   ├── daemon.rs               # Демон, flock, сокет 0600, SO_PEERCRED, бинарный IPC
│   ├── client.rs               # Транспорт Unix-сокета (3 с команды / 10 с бинарный PNG)
│   ├── notify.rs               # Локализованные D-Bus уведомления (zbus)
│   └── overlay_mgr.rs          # Жизненный цикл дочернего оверлея (SIGTERM -> SIGKILL)
└── crates/
    ├── wayloop-core/           # Конфиг (TOML), геометрия, атомарный save, i18n, IPC
    ├── wayloop-capture/        # CaptureBackend, zwlr-screencopy-v1, нормализация RGBA8, PNG
    ├── wayloop-clipboard/      # Движок постоянного буфера Wayland (wl-clipboard-rs)
    ├── wayloop-overlay/        # [Запланировано — Этап 3] CPU layer-shell оверлей (SCTK + tiny-skia)
    ├── wayloop-providers/      # [Запланировано — Этап 4] ActionProvider, Google Lens, allowlist
    └── wayloop-result/         # [Запланировано — Этап 5] Плавающее окно xdg-toplevel
```

</details>

---

## ▸ CLI и интеграция с композиторами

### Основные команды

```bash
wayloop daemon                                # Запуск фонового демона (для отладки: RUST_LOG=debug)
wayloop status                                # Проверка PID, времени работы, статуса оверлея и буфера
wayloop capture --mode full --action copy     # Снимок основного wl_output в постоянный буфер Wayland
wayloop capture --mode full --action save     # Атомарное сохранение основного wl_output на диск (без демона)
wayloop stop                                  # Корректная остановка фонового демона
```

<details>
<summary>Справка CLI и зарезервированные флаги</summary>

- Интерактивные флаги (`--mode rect`, `--mode lasso`, `--action lens`, `--action ai`, `--no-toolbar`) уже принимаются командой `wayloop capture`, но до реализации Этапов 3–5 возвращают от демона сообщение `Интерактивный оверлей выделения ещё не реализован (используйте --mode full)`.

```text
Использование: wayloop <COMMAND>

Команды:
  daemon   Запуск фонового демона
  capture  Вызов захвата экрана и оверлея
  status   Проверка статуса фонового демона
  stop     Остановка фонового демона

Опции захвата (wayloop capture --help):
  -m, --mode <MODE>      Режим выделения области (rect, lasso, full)
  -a, --action <ACTION>  Целевое действие над вырезкой (copy, save, lens, ai)
      --no-toolbar       Скрыть верхнюю капсулу (мгновенный жест без интерфейса)
```

</details>

### Совместимость с Wayland-композиторами

- **Поддерживаются**: **Niri**, **Hyprland**, **Sway**, **River** и композиторы на базе wlroots/Smithay с протоколами `zwlr-screencopy-v1` и `zwlr-data-control-v1` / `ext-data-control-v1` (для уведомлений нужен демон вроде `mako`, `dunst` или `swaync`, если сборка не без `notify`).
- **В планах**: GNOME / Mutter (фоллбэк через XDG Desktop Portal `ashpd`) — Этап 5.

<details>
<summary>Хоткеи для композиторов и systemd user-сервис (Hyprland, Niri, Sway, systemd)</summary>

#### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
exec-once = wayloop daemon

bind = , Print, exec, wayloop capture --mode full --action copy
bind = SUPER, Print, exec, wayloop capture --mode full --action save

# Запланировано (Этапы 3–4):
# bind = SUPER SHIFT, S, exec, wayloop capture --mode lasso --action lens --no-toolbar
# bind = SUPER SHIFT, C, exec, wayloop capture --mode rect --action copy --no-toolbar
```

#### Niri (`~/.config/niri/config.kdl`)

```kdl
spawn-at-startup "wayloop" "daemon"

binds {
    Print     { spawn "wayloop" "capture" "--mode" "full" "--action" "copy"; }
    Mod+Print { spawn "wayloop" "capture" "--mode" "full" "--action" "save"; }

    // Запланировано (Этапы 3–4):
    // Mod+Shift+S { spawn "wayloop" "capture" "--mode" "lasso" "--action" "lens" "--no-toolbar"; }
    // Mod+Shift+C { spawn "wayloop" "capture" "--mode" "rect"  "--action" "copy" "--no-toolbar"; }
}
```

#### Sway (`~/.config/sway/config`)

```ini
exec wayloop daemon

bindsym Print exec wayloop capture --mode full --action copy
bindsym $mod+Print exec wayloop capture --mode full --action save
```

#### systemd user-сервис (`~/.config/systemd/user/wayloop.service`)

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

```bash
systemctl --user daemon-reload && systemctl --user enable --now wayloop.service
```

</details>

---

## ▸ Конфигурация

Файл читается по пути `$XDG_CONFIG_HOME/wayloop/config.toml` или `~/.config/wayloop/config.toml` (при отсутствии применяются значения по умолчанию; при синтаксической ошибке существующего файла утилита завершается с ошибкой вместо молчаливого сброса настроек безопасности).

```toml
[general]
language = "auto"                 # "en" | "ru" | "auto"

[security]
max_ipc_payload_mb = 50           # Лимит IPC в МБ до аллокации буфера
overlay_kill_grace_ms = 200       # Пауза перед SIGKILL при отмене оверлея

[storage]
save_dir = "~/Pictures/Screenshots"
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"   # В v1.0.2 используется UTC

[notifications]
on_error = true
on_save = true
on_copy = false
```

<details>
<summary>Полная схема config.toml (включая зарезервированные секции Этапов 3–5)</summary>

```toml
[general]
language = "auto"                 # Активно: "en" | "ru" | "auto"
default_mode = "lasso"            # Резерв (Этап 3): "rect" | "lasso" | "full"
default_action = "copy"           # Резерв (Этап 3): "copy" | "save" | "lens" | "ai"
show_toolbar = true               # Резерв (Этап 3)
scroll_switches_action = true     # Резерв (Этап 3)

[security]
overlay_idle_timeout_secs = 90    # Резерв (Этап 3): watchdog бездействия оверлея
overlay_kill_grace_ms = 200       # Активно
max_ipc_payload_mb = 50           # Активно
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

## ▸ Сборка из исходников и проверки

Требуется Linux (Wayland), Rust (`edition = "2024"`, `1.85+`), `pkg-config` и заголовочные файлы Wayland (`dev-libs/wayland` в Gentoo, `libwayland-dev` в Debian/Ubuntu).

```bash
git clone https://github.com/Denxrc/wayloop.git && cd wayloop
cargo build --release                              # Стандартная сборка (с D-Bus уведомлениями)
cargo build --release --no-default-features        # Минимальная сборка без D-Bus уведомлений
install -Dm755 target/release/wayloop ~/.local/bin/wayloop
```

<details>
<summary>Команды контроля качества для контрибьюторов</summary>

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo check --workspace --no-default-features --locked
```

</details>

---

## ▸ Дорожная карта (Roadmap)

История вышедших версий (`v0.5.0`, `v1.0.0`, `v1.0.1`, `v1.0.2`) доступна в разделе [GitHub Releases](https://github.com/Denxrc/wayloop/releases).

- [ ] **Этап 3 — CPU-оверлей, капсула и Watchdog** *(Следующий)*
  - [ ] Мультимониторные поверхности `zwlr-layer-shell-v1` (`smithay-client-toolkit` + `tiny-skia`)
  - [ ] Динамическая капсула с зажимом по краям, переключением скроллом и отслеживанием активного монитора
  - [ ] Свободное лассо и прямоугольное выделение (`min_selection_px`, `lasso_padding`, `--no-toolbar`)
  - [ ] 90-секундный watchdog бездействия и опциональная изоляция `landlock`
- [ ] **Этап 4 — Google Lens и сетевая безопасность**
  - [ ] Трейт `ActionProvider` в `wayloop-providers` с `requires_network()` и флагом `offline_only`
  - [ ] Даунскейл (~1100 px), очистка EXIF и multipart POST через `rustls`
  - [ ] Строгая валидация URL (только HTTPS + allowlist доменов) перед открытием браузера
- [ ] **Этап 5 — Окно результатов, Vision LLM и локальный OCR**
  - [ ] Плавающее окно `xdg-toplevel` (`wayloop-result`) на `iced` или `egui`
  - [ ] Стриминг Vision LLM по SSE (Gemini, OpenAI-совместимые, Ollama) с хранением ключей в `oo7` / `0600`
  - [ ] Автономный OCR на чистом Rust (`ocrs`) и фоллбэк XDG Desktop Portal (`ashpd`) для GNOME/KDE

---

<div align="center">

<sub>Лицензия MIT · Написано на Rust для Wayland · <a href="ARCHITECTURE.ru.md">Архитектура</a> · <a href="README.md">English version</a></sub>

</div>
