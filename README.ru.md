<div align="center">

```text
█   █ ▄▀▀▄ █  █ █    █▀▀█ █▀▀█ █▀▀█
█ █ █ ████ █▄▄█ █    █  █ █  █ █▀▀ 
▀▄▀▄▀ █  █ ▄▄▄█ █▄▄█ █▄▄█ █▄▄█ █   
```

**Монолитная утилита для скриншотов, постоянного буфера обмена и визуального поиска на Wayland (Rust)**

[![CI](https://img.shields.io/github/actions/workflow/status/Denxrc/wayloop/ci.yml?branch=master&label=CI&logo=githubactions&logoColor=white)](https://github.com/Denxrc/wayloop/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/release-v1.1.2-blue?logo=github&logoColor=white)](https://github.com/Denxrc/wayloop/releases)
[![Rust](https://img.shields.io/badge/rust-edition_2024-orange?logo=rust&logoColor=white)](Cargo.toml)
[![Platform](https://img.shields.io/badge/wayland-linux_x86__64_%7C_arm64-blueviolet?logo=wayland&logoColor=white)]()
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

[English](README.md) · [Русский](README.ru.md) · [Архитектура](ARCHITECTURE.ru.md) · [Релизы](https://github.com/Denxrc/wayloop/releases) · [Баг-репорт](.github/ISSUE_TEMPLATE/bug_report.md)

</div>

---

## ▸ Обзор

**Wayloop** заменяет хрупкие связки `grim`, `slurp`, `wl-copy` и bash-скриптов единым защищённым бинарником на Rust (`wayloop`). Захват экрана, постоянное удержание буфера обмена Wayland, изолированная обработка фоновых задач и будущий интерактивный визуальный поиск *Circle to Search* объединены в одном монолите с нулевым расходом VRAM в простое.

> **Статус (`v1.1.2`)**: Готовы к работе headless-демон, мультимониторный CPU-оверлей `zwlr-layer-shell-v1`, 7 режимов выделения (включая умный режим Circle to Search), плавающий тулбар Material 3 Expressive с пружинной физикой и 4-вкладочной панелью живых настроек, темы Material You / Termonet, атомарное сохранение PNG, постоянный буфер обмена Wayland, защищённый бинарный IPC и D-Bus уведомления. Google Lens (Этап 4), Vision LLM / локальный OCR (Этап 5) и опциональная изоляция `landlock` отслеживаются в **Дорожной карте** ниже.

---

## ▸ Быстрый старт

Скачайте готовую сборку (`x86_64` или `aarch64`), создайте конфиг, запустите фоновый демон и снимите первый скриншот:

```bash
# 1. Скачивание и установка v1.1.2 (поддерживает x86_64 и aarch64 через uname -m)
VERSION="v1.1.2" ARCH="$(uname -m)"
curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/wayloop-${VERSION}-linux-${ARCH}.tar.gz"
curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/SHA256SUMS.txt"
sha256sum --ignore-missing -c SHA256SUMS.txt
tar -xzf "wayloop-${VERSION}-linux-${ARCH}.tar.gz"
install -Dm755 "wayloop-${VERSION}-linux-${ARCH}/wayloop" ~/.local/bin/wayloop

# 2. Создание комментированного config.toml (опционально)
wayloop config init

# 3. Запуск фонового демона (добавьте в автозапуск композитора)
wayloop daemon &

# 4. Интерактивный оверлей (7 режимов + тулбар Material 3 Expressive) или снимок всего экрана
wayloop capture
wayloop capture --mode smart --action copy
wayloop capture --mode rect --action copy --no-toolbar
wayloop capture --mode full --action save
```

---

## ▸ Принципы и возможности

| Столп | Реализация в `v1.1.2` |
| :--- | :--- |
| **0 МБ VRAM в простое** | `wayloop daemon` работает полностью headless без инициализации GPU и GUI-контекстов. Временный процесс `__overlay` рисуется на CPU (`tiny-skia`) и освобождает 100% RAM при выходе. |
| **Мультимониторный захват** | Прямой захват через `zwlr-screencopy-v1` v1–v3 на всех выходах (`overlay_cursor = 0`, согласование форматов `buffer_done`), нормализация 6 форматов `wl_shm`, `y_invert` и поворотов мониторов (`apply_output_transform`). |
| **CPU-оверлей и умное выделение** | Поверхности `zwlr-layer-shell-v1` на всех мониторах (`smithay-client-toolkit`, `wp_viewporter`, `wp_fractional_scale_v1`), `zwp-keyboard-shortcuts-inhibit-v1`, 7 режимов (`smart` Circle to Search, `rect`, `lasso`, `cutout`, `ellipse`, `rounded`, `full`) и модификаторы `Shift`/`Ctrl`/`Space`. |
| **Material 3 Expressive HUD** | Компактный иконочный тулбар + отдельная капсула действий (`⚙`/`✕`), пружинная физика (`expressive` / `standard` / `off`), 4-вкладочные живые настройки (`Тулбар`, `Выделение`, `Тема`, `Система`) со слайдерами и вводом с клавиатуры, атомарное сохранение `config.toml` и живая перезагрузка конфига в демоне. |
| **Material You и чёткий шрифт** | 9 встроенных пресетов Material 3 + загрузчик 19-ролевой палитры Termonet (`~/.config/wayloop/colors.toml`), статический `fontconfig`-рендер текста через `fontdue` (без вариативных шрифтов, живой `font_size` `11..=18 px`) и частичный SHM-блит HUD с `damage_buffer`. |
| **Постоянный буфер обмена** | Выделенные OS-потоки через `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`) с защитой поколений и RAII-откатом при ошибках или паниках. |
| **RAM-first и атомарность** | Кадры живут в оперативной памяти; явный `save` очищает пути, пишет временный файл `0600`, вызывает `sync_all()` и атомарно публикует через `RENAME_NOREPLACE` (`_1`, `_2`) без TOCTOU-перезаписей. |
| **Защищённый IPC и Watchdog** | Блокировка `flock`, сокет `0600` (отказ перезаписывать не-сокет) со сверкой `SO_PEERCRED`, семафоры параллельности, нижний порог 1 МБ, лимит (`<= 50 МБ`) до аллокации, проверка PNG magic, отмена `SIGTERM→SIGKILL` и 90-секундный watchdog бездействия оверлея. |
| **Безопасность и i18n** | `#![forbid(unsafe_code)]`, запреты Clippy на `unwrap`/`expect`/`panic`, кешированное `zbus` D-Bus соединение, локализация `EN`/`RU` в CLI, оверлее, настройках и шаблонах конфига, ненулевые коды выхода при сбоях. |

---

## ▸ Архитектура

```text
Композитор Wayland (Хоткеи: wayloop capture [--mode ...] [--action ...] [--no-toolbar])
        │
        ▼
┌────────────────────────────────────────┐      ┌──────────────────────────────────────────┐
│  wayloop daemon                        │      │  wayloop __overlay (временный CPU-проц.) │
│  · flock ($XDG_RUNTIME_DIR/wayloop.lock)      │  · zwlr-screencopy-v1 (все мониторы)     │
│  · Сокет 0600 + сверка SO_PEERCRED     ├─────►│  · zwlr-layer-shell-v1 + viewporter      │
│  · ClipboardManager (wl-clipboard-rs)  │spawn │  · zwp-keyboard-shortcuts-inhibit-v1     │
│  · Живой reload конфига + zbus notify  │◄─────┤  · 7 режимов выделения + Smart snap      │
│  · OverlayManager (SIGTERM -> SIGKILL) │ IPC  │  · Тулбар M3E, пружины, 4-tab настройки  │
└────────────────────────────────────────┘      │  · Текст fontdue + частичный SHM-блит    │
        ┆                                       │  · 90 с watchdog -> exit(0)              │
        └─► [Этапы 4–5] wayloop-providers (Lens) · wayloop __result (LLM/OCR)
```

> Подробные схемы процессов, нюансы протоколов Wayland, инварианты безопасности, контракты модулей и плейбук расширения: **[ARCHITECTURE.ru.md](ARCHITECTURE.ru.md)** ([English](ARCHITECTURE.md)).

<details>
<summary>Структура Cargo Workspace</summary>

```text
wayloop/
├── Cargo.toml                  # Манифест Workspace, запреты Clippy, panic = "abort"
├── src/
│   ├── main.rs                 # Двуязычный CLI (daemon, capture, status, stop, config, __overlay)
│   ├── daemon.rs               # Демон, flock, сокет 0600, SO_PEERCRED, живой reload конфига
│   ├── client.rs               # Транспорт Unix-сокета (async + sync SubmitCrop)
│   ├── notify.rs               # Локализованные D-Bus уведомления (zbus)
│   └── overlay_mgr.rs          # Жизненный цикл дочернего оверлея (SIGTERM -> SIGKILL)
└── crates/
    ├── wayloop-core/           # Конфиг (TOML), тема (M3/Termonet), геометрия, атомарный save, i18n, IPC
    ├── wayloop-capture/        # CaptureBackend, мультимониторный screencopy, повороты, кроп, PNG
    ├── wayloop-clipboard/      # Движок постоянного буфера Wayland (wl-clipboard-rs)
    ├── wayloop-overlay/        # CPU layer-shell оверлей (SCTK, tiny-skia, smart, motion, text, toolbar)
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
wayloop capture                               # Открыть интерактивный оверлей с настройками по умолчанию
wayloop capture --mode smart --action copy    # Умное выделение Circle to Search в буфер обмена
wayloop capture --mode rect --action copy --no-toolbar  # Мгновенный жест без тулбара
wayloop capture --mode full --action save     # Атомарное сохранение основного wl_output на диск (без демона)
wayloop config init                           # Создать комментированный config.toml (0600, атомарно)
wayloop config path                           # Показать путь к активному config.toml
wayloop stop                                  # Корректная остановка фонового демона
```

<details>
<summary>Справка CLI и зарезервированные флаги</summary>

- Режимы выделения `rect`, `lasso`, `smart`, `cutout`, `ellipse`, `rounded` и `full` полностью работают в `v1.1.2`. Действия `lens` и `ai` уже принимаются CLI и зарезервированы для Этапов 4–5.

```text
Использование: wayloop <COMMAND>

Команды:
  daemon   Запуск фонового демона
  capture  Вызов захвата экрана и оверлея
  status   Проверка статуса фонового демона
  stop     Остановка фонового демона
  config   Управление файлом конфигурации Wayloop

Опции захвата (wayloop capture --help):
  -m, --mode <MODE>      Режим выделения области (rect, lasso, smart, cutout, ellipse, rounded, full)
  -a, --action <ACTION>  Целевое действие над вырезкой (copy, save, lens, ai)
      --no-toolbar       Скрыть верхнюю капсулу (мгновенный жест без интерфейса)

Команды конфига (wayloop config --help):
  init  Создать config.toml по умолчанию с комментариями
  path  Показать путь к файлу конфигурации
```

</details>

### Совместимость с Wayland-композиторами

- **Поддерживаются**: **Niri**, **Hyprland**, **Sway**, **River** и композиторы на базе wlroots/Smithay с протоколами `zwlr-screencopy-v1`, `zwlr-layer-shell-v1` и `zwlr-data-control-v1` / `ext-data-control-v1` (плюс `zwp-keyboard-shortcuts-inhibit-v1` для перехвата хоткеев и демон уведомлений вроде `mako`, `dunst` или `swaync`, если сборка не без `notify`).
- **В планах**: GNOME / Mutter (фоллбэк через XDG Desktop Portal `ashpd`) — Этап 5.

<details>
<summary>Хоткеи для композиторов и systemd user-сервис (Hyprland, Niri, Sway, systemd)</summary>

#### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
exec-once = wayloop daemon

bind = SUPER SHIFT, S, exec, wayloop capture
bind = SUPER SHIFT, C, exec, wayloop capture --mode rect --action copy --no-toolbar
bind = , Print, exec, wayloop capture --mode full --action copy
bind = SUPER, Print, exec, wayloop capture --mode full --action save
```

#### Niri (`~/.config/niri/config.kdl`)

> **Совет для Niri**: При `security.inhibit_shortcuts = true` (по умолчанию) добавьте `allow-inhibiting=false` к бинду вызова оверлея, чтобы повторное нажатие хоткея закрывало активный оверлей.

```kdl
spawn-at-startup "wayloop" "daemon"

binds {
    Mod+Shift+S allow-inhibiting=false { spawn "wayloop" "capture"; }
    Mod+Shift+C allow-inhibiting=false { spawn "wayloop" "capture" "--mode" "rect" "--action" "copy" "--no-toolbar"; }
    Print                              { spawn "wayloop" "capture" "--mode" "full" "--action" "copy"; }
    Mod+Print                          { spawn "wayloop" "capture" "--mode" "full" "--action" "save"; }
}
```

#### Sway (`~/.config/sway/config`)

```ini
exec wayloop daemon

bindsym $mod+Shift+s exec wayloop capture
bindsym $mod+Shift+c exec wayloop capture --mode rect --action copy --no-toolbar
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

Выполните `wayloop config init`, чтобы создать комментированный `$XDG_CONFIG_HOME/wayloop/config.toml` (по умолчанию: `~/.config/wayloop/config.toml`). При отсутствии применяются значения по умолчанию; при синтаксической ошибке существующего файла утилита завершается с ошибкой вместо молчаливого сброса настроек безопасности. Изменения из 4-вкладочной панели настроек оверлея сохраняются атомарно (`0600`) и подхватываются демоном на лету.

Для динамических палитр Material You из **Termonet** установите `theme.preset = "termonet"` и разместите 19-ролевой файл `colors.toml` по пути `~/.config/wayloop/colors.toml` (или укажите его в `theme.colors_file`).

<details>
<summary>Полная схема config.toml (включая зарезервированные секции Этапов 4–5)</summary>

```toml
[general]
language = "auto"                 # "auto" | "en" | "ru"
default_mode = "lasso"            # "rect" | "lasso" | "smart" | "cutout" | "ellipse" | "rounded" | "full"
default_action = "copy"           # "copy" | "save" | "lens" (Этап 4) | "ai" (Этап 5)
show_toolbar = true
scroll_switches_action = true

[security]
overlay_idle_timeout_secs = 90    # Watchdog бездействия оверлея
overlay_kill_grace_ms = 200       # Пауза перед SIGKILL при повторном вызове хоткея
inhibit_shortcuts = true          # zwp-keyboard-shortcuts-inhibit-v1 при открытом оверлее
max_ipc_payload_mb = 50           # Лимит IPC в МБ до аллокации (минимум 1 МБ)
offline_only = false              # Резерв (Этап 4): блокировка сетевых провайдеров

[toolbar]
position = "top-center"           # Пресет или { x = 640, y = 24 }
margin = 16
modes = ["smart", "rect", "lasso", "cutout", "ellipse", "rounded"]
actions = ["copy", "save"]
show_labels = false               # false = компактные иконки с подсказкой при наведении

[selection]
min_selection_px = 8
lasso_padding = 4
dim_opacity = 0.42
stroke_width = 2.5

[theme]
preset = "material-blue"          # material-{blue,lavender,sage,rose,amber,mono,light} | termonet | custom
colors_file = "~/.config/wayloop/colors.toml"
background = "#111318F0"
accent = "#A8C7FAFF"
foreground = "#E2E2E9FF"
corner_radius = 16
font_family = "Noto Sans"
font_size = 13                    # Базовый размер шрифта в логических пикселях (11..=18)
motion = "expressive"             # "expressive" | "standard" | "off"

[storage]
save_dir = "~/Pictures/Screenshots"
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"   # UTC-плейсхолдеры

[providers.google_lens]           # Резерв (Этап 4)
max_dimension = 1100
upload_format = "jpeg"
quality = 85
timeout_secs = 10
allowed_domains = ["lens.google.com", "www.google.com"]

[notifications]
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

История вышедших версий (`v0.5.0`, `v1.0.0`, `v1.0.1`, `v1.0.2`, `v1.1.2`) доступна в разделе [GitHub Releases](https://github.com/Denxrc/wayloop/releases).

- [x] **Этап 3 — CPU-оверлей, тулбар и Watchdog** (`v1.1.2`)
  - [x] Мультимониторные поверхности `zwlr-layer-shell-v1` (`smithay-client-toolkit` + `tiny-skia`, `wp_viewporter`, `wp_fractional_scale_v1`, `zwp-keyboard-shortcuts-inhibit-v1`)
  - [x] 7 режимов выделения (`smart` Circle to Search, `rect`, `lasso`, `cutout`, `ellipse`, `rounded`, `full`) с модификаторами `Shift`/`Ctrl`/`Space`
  - [x] Тулбар Material 3 Expressive, пружинные анимации, 4-вкладочные живые настройки, 9 пресетов Material You + загрузчик Termonet `colors.toml`, статический рендер текста `fontdue` и частичный SHM-блит HUD
  - [x] 90-секундный watchdog бездействия и живая перезагрузка конфига в демоне *(опциональная изоляция `landlock` остаётся в планах)*
- [ ] **Этап 4 — Google Lens и сетевая безопасность** *(Следующий)*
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
