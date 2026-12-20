<div align="center">

```text
█   █ ▄▀▀▄ █  █ █    █▀▀█ █▀▀█ █▀▀█
█ █ █ ████ █▄▄█ █    █  █ █  █ █▀▀ 
▀▄▀▄▀ █  █ ▄▄▄█ █▄▄█ █▄▄█ █▄▄█ █   
```

**Monolithic Wayland screenshot, persistent clipboard, and visual search utility in Rust**

[![CI](https://img.shields.io/github/actions/workflow/status/Denxrc/wayloop/ci.yml?branch=master&label=CI&logo=githubactions&logoColor=white)](https://github.com/Denxrc/wayloop/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/release-v1.1.2-blue?logo=github&logoColor=white)](https://github.com/Denxrc/wayloop/releases)
[![Rust](https://img.shields.io/badge/rust-edition_2024-orange?logo=rust&logoColor=white)](Cargo.toml)
[![Platform](https://img.shields.io/badge/wayland-linux_x86__64_%7C_arm64-blueviolet?logo=wayland&logoColor=white)]()
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

[English](README.md) · [Русский](README.ru.md) · [Architecture](ARCHITECTURE.md) · [Releases](https://github.com/Denxrc/wayloop/releases) · [Report Bug](.github/ISSUE_TEMPLATE/bug_report.md)

</div>

---

## ▸ Overview

**Wayloop** replaces fragile pipelines of `grim`, `slurp`, `wl-copy`, and shell scripts with a single hardened Rust binary (`wayloop`). Screen capture, persistent Wayland clipboard ownership, isolated background execution, and upcoming *Circle to Search* visual actions live inside one monolithic executable with zero idle VRAM overhead.

> **Status (`v1.1.2`)**: Headless daemon, multi-monitor `zwlr-layer-shell-v1` pure-CPU overlay, 7 selection modes (including Circle-to-Search smart snapping), Material 3 Expressive floating toolbar with spring motion and a 4-tab live settings sheet, Material You / Termonet theming, atomic PNG saving, persistent Wayland clipboard, protected binary IPC, and D-Bus notifications are production-ready. Google Lens (Stage 4), Vision LLM / local OCR (Stage 5), and optional `landlock` sandboxing are tracked in the **Roadmap** below.

---

## ▸ Quick Start

Download a prebuilt release binary (`x86_64` or `aarch64`), initialize your config, start the headless daemon, and capture your screen:

```bash
# 1. Download and install v1.1.2 (auto-detects x86_64 / aarch64)
VERSION="v1.1.2" ARCH="$(uname -m)"
curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/wayloop-${VERSION}-linux-${ARCH}.tar.gz"
curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/SHA256SUMS.txt"
sha256sum --ignore-missing -c SHA256SUMS.txt
tar -xzf "wayloop-${VERSION}-linux-${ARCH}.tar.gz"
install -Dm755 "wayloop-${VERSION}-linux-${ARCH}/wayloop" ~/.local/bin/wayloop

# 2. Generate a commented config.toml (optional)
wayloop config init

# 3. Start background daemon (add to compositor autostart)
wayloop daemon &

# 4. Interactive overlay (7 modes + Material 3 Expressive toolbar) or instant full-screen capture
wayloop capture
wayloop capture --mode smart --action copy
wayloop capture --mode rect --action copy --no-toolbar
wayloop capture --mode full --action save
```

---

## ▸ Design & Capabilities

| Pillar | Implementation (`v1.1.2`) |
| :--- | :--- |
| **Zero Idle VRAM** | `wayloop daemon` runs completely headless without GPU or GUI initialization. The transient `__overlay` subprocess renders purely on CPU (`tiny-skia`) and reclaims 100% of RAM on exit. |
| **Native Multi-Monitor Capture** | Direct `zwlr-screencopy-v1` v1–v3 grab across all outputs (`overlay_cursor = 0`, `buffer_done` multi-format negotiation), normalizing 6 `wl_shm` formats, `y_invert`, and upright output transforms (`apply_output_transform`). |
| **CPU Overlay & Smart Selection** | Multi-output `zwlr-layer-shell-v1` surfaces (`smithay-client-toolkit`, `wp_viewporter`, `wp_fractional_scale_v1`), `zwp-keyboard-shortcuts-inhibit-v1`, 7 modes (`smart` Circle-to-Search snapping, `rect`, `lasso`, `cutout`, `ellipse`, `rounded`, `full`), and `Shift`/`Ctrl`/`Space` modifiers. |
| **Material 3 Expressive HUD** | Floating icon-first toolbar + detached companion pill (`⚙`/`✕`), spring physics (`expressive` / `standard` / `off`), 4-tab live settings sheet (`Toolbar`, `Selection`, `Theme`, `System`) with draggable sliders and inline keyboard editing, atomic `config.toml` saving, and live daemon reload. |
| **Material You & Crisp Text** | 9 built-in Material 3 presets + Termonet 19-role `colors.toml` loader (`~/.config/wayloop/colors.toml`), static `fontconfig` glyph rendering via `fontdue` (excludes variable fonts, live `font_size` `11..=18 px`), and partial SHM HUD blitting with `damage_buffer`. |
| **Persistent Clipboard** | Dedicated OS threads via `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`) with generation tracking and RAII rollback protection on errors or panics. |
| **RAM-First & Atomic** | Captures live in memory; explicit `save` sanitizes paths, writes `0600` temp files, calls `sync_all()`, and atomically publishes via `RENAME_NOREPLACE` (`_1`, `_2`) without TOCTOU overwrites. |
| **Hardened IPC & Dual Watchdog** | Single-instance `flock`, `0600` Unix socket (refuses non-sockets) with `SO_PEERCRED`, bounded concurrency semaphores, 1 MB minimum floor, pre-allocation limits (`<= 50 MB`), PNG magic validation, 5s daemon capture-lock / `SIGTERM→SIGKILL` toggle, and 90s overlay inactivity watchdog. |
| **Memory-Safe & Bilingual** | `#![forbid(unsafe_code)]`, Clippy `unwrap`/`expect`/`panic` denies, cached `zbus` D-Bus connection, localized `EN`/`RU` CLI, overlay UI, settings sheet, and config templates, plus non-zero exit codes on errors. |

---

## ▸ Architecture

```text
Wayland Compositor (Shortcuts: wayloop capture [--mode ...] [--action ...] [--no-toolbar])
        │
        ▼
┌────────────────────────────────────────┐      ┌──────────────────────────────────────────┐
│  wayloop daemon                        │      │  wayloop __overlay (transient CPU proc)  │
│  · flock ($XDG_RUNTIME_DIR/wayloop.lock)      │  · zwlr-screencopy-v1 (all outputs)      │
│  · 0600 Unix socket + SO_PEERCRED      ├─────►│  · zwlr-layer-shell-v1 + viewporter      │
│  · ClipboardManager (wl-clipboard-rs)  │spawn │  · zwp-keyboard-shortcuts-inhibit-v1     │
│  · Live config reload + zbus notify    │◄─────┤  · 7 selection modes + Smart snap        │
│  · OverlayManager (SIGTERM -> SIGKILL) │ IPC  │  · M3E toolbar, springs, 4-tab settings  │
└────────────────────────────────────────┘      │  · fontdue text + partial SHM HUD blit   │
        ┆                                       │  · 90s idle watchdog -> exit(0)          │
        └─► [Planned Stage 4–5] wayloop-providers (Lens) · wayloop __result (LLM/OCR)
```

> Deep dive into sequence diagrams, Wayland protocol edge cases, security invariants, workspace crates, and the extension playbook: **[ARCHITECTURE.md](ARCHITECTURE.md)** ([Русский](ARCHITECTURE.ru.md)).

<details>
<summary>Workspace layout (crates & binary modules)</summary>

```text
wayloop/
├── Cargo.toml                  # Workspace manifest, Clippy deny rules, panic = "abort"
├── src/
│   ├── main.rs                 # Bilingual CLI (daemon, capture, status, stop, config, __overlay)
│   ├── daemon.rs               # Headless daemon, flock, 0600 socket, SO_PEERCRED, live config reload
│   ├── client.rs               # Unix socket IPC transport (async + sync SubmitCrop)
│   ├── notify.rs               # Localized D-Bus notifications (zbus)
│   └── overlay_mgr.rs          # Overlay child tracking & SIGTERM-to-SIGKILL grace toggle
└── crates/
    ├── wayloop-core/           # Config (TOML), theme (M3/Termonet), geometry, atomic storage, i18n, IPC
    ├── wayloop-capture/        # CaptureBackend, multi-output zwlr-screencopy-v1, transforms, crop, PNG
    ├── wayloop-clipboard/      # Persistent Wayland clipboard engine (wl-clipboard-rs)
    ├── wayloop-overlay/        # CPU layer-shell overlay (SCTK, tiny-skia, smart, motion, text, toolbar)
    ├── wayloop-providers/      # [Planned — Stage 4] ActionProvider, Google Lens, URL allowlist
    └── wayloop-result/         # [Planned — Stage 5] Floating xdg-toplevel window
```

</details>

---

## ▸ CLI & Compositor Integration

### Commands

```bash
wayloop daemon                                # Start background daemon (use RUST_LOG=debug for verbose logs)
wayloop status                                # Inspect PID, uptime, overlay state, and clipboard status
wayloop capture                               # Open interactive overlay with configured defaults
wayloop capture --mode smart --action copy    # Circle-to-Search smart snap selection to clipboard
wayloop capture --mode rect --action copy --no-toolbar  # Single-gesture capture without toolbar
wayloop capture --mode full --action save     # Capture primary wl_output atomically to disk (standalone)
wayloop config init                           # Create commented default config.toml (0600, atomic)
wayloop config path                           # Print active config.toml path
wayloop stop                                  # Gracefully stop the background daemon
```

<details>
<summary>CLI help reference & forward-compatibility flags</summary>

- Selection modes `rect`, `lasso`, `smart`, `cutout`, `ellipse`, `rounded`, and `full` are active in `v1.1.2`. Actions `lens` and `ai` are already parsed by the CLI and remain reserved for Stage 4–5.

```text
Usage: wayloop <COMMAND>

Commands:
  daemon   Run background daemon
  capture  Trigger screen capture and overlay
  status   Check background daemon status
  stop     Stop background daemon
  config   Manage Wayloop configuration file
  help     Print this message or the help of the given subcommand(s)

Capture Options (wayloop capture --help):
  -m, --mode <MODE>      Screen selection mode [possible values: rect, lasso, smart, cutout, ellipse, rounded, full]
  -a, --action <ACTION>  Target action on cropped area [possible values: copy, save, lens, ai]
      --no-toolbar       Hide top toolbar capsule (instant capture with one gesture)

Config Commands (wayloop config --help):
  init  Create default config.toml with comments
  path  Print configuration file path
```

</details>

### Compositor Support

- **Supported**: **Niri**, **Hyprland**, **Sway**, **River**, and wlroots/Smithay compositors providing `zwlr-screencopy-v1`, `zwlr-layer-shell-v1`, and `zwlr-data-control-v1` / `ext-data-control-v1` (plus `zwp-keyboard-shortcuts-inhibit-v1` for shortcut capture and a D-Bus notification daemon such as `mako`, `dunst`, or `swaync` when built with default features).
- **Planned**: GNOME / Mutter (`ashpd` XDG Desktop Portal fallback) is scheduled for Stage 5.

<details>
<summary>Compositor keybindings & systemd user service (Hyprland, Niri, Sway, systemd)</summary>

#### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
exec-once = wayloop daemon

bind = SUPER SHIFT, S, exec, wayloop capture
bind = SUPER SHIFT, C, exec, wayloop capture --mode rect --action copy --no-toolbar
bind = , Print, exec, wayloop capture --mode full --action copy
bind = SUPER, Print, exec, wayloop capture --mode full --action save
```

#### Niri (`~/.config/niri/config.kdl`)

> **Tip for Niri**: When `security.inhibit_shortcuts = true` (default), add `allow-inhibiting=false` to your overlay toggle bind so pressing the shortcut again cancels the active overlay.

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

#### systemd User Service (`~/.config/systemd/user/wayloop.service`)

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

## ▸ Configuration

Run `wayloop config init` to generate a commented `$XDG_CONFIG_HOME/wayloop/config.toml` (fallback: `~/.config/wayloop/config.toml`). Defaults apply when absent; an existing invalid file fails fast rather than silently resetting security settings. Changes saved via the overlay's 4-tab settings sheet are written atomically (`0600`) and picked up live by the daemon.

For **Termonet** dynamic Material You palettes, set `theme.preset = "termonet"` and place your 19-role `colors.toml` at `~/.config/wayloop/colors.toml` (or point `theme.colors_file` to it).

<details>
<summary>Full config.toml schema (including Stage 4–5 reserved sections)</summary>

```toml
[general]
language = "auto"                 # "auto" | "en" | "ru"
default_mode = "lasso"            # "rect" | "lasso" | "smart" | "cutout" | "ellipse" | "rounded" | "full"
default_action = "copy"           # "copy" | "save" | "lens" (Stage 4) | "ai" (Stage 5)
show_toolbar = true
scroll_switches_action = true

[security]
overlay_idle_timeout_secs = 90    # Overlay inactivity watchdog
overlay_kill_grace_ms = 200       # Grace period before SIGKILL on toggle
inhibit_shortcuts = true          # zwp-keyboard-shortcuts-inhibit-v1 while overlay is open
max_ipc_payload_mb = 50           # Pre-allocation IPC limit (MB, floor: 1 MB)
offline_only = false              # Reserved (Stage 4): block all network providers

[toolbar]
position = "top-center"           # Preset or { x = 640, y = 24 }
margin = 16
modes = ["smart", "rect", "lasso", "cutout", "ellipse", "rounded"]
actions = ["copy", "save"]
show_labels = false               # false = compact icons with hover tooltips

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
font_size = 13                    # Base logical pixel size (11..=18)
motion = "expressive"             # "expressive" | "standard" | "off"

[storage]
save_dir = "~/Pictures/Screenshots"
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"   # UTC placeholders

[providers.google_lens]           # Reserved (Stage 4)
max_dimension = 1100
upload_format = "jpeg"
quality = 85
timeout_secs = 10
allowed_domains = ["lens.google.com", "www.google.com"]

[notifications]
on_error = true
on_save = true
on_copy = false

[result_window]                   # Reserved (Stage 5)
backend = "toplevel"              # "toplevel" | "layer_shell"
width = 460
height = 540
```

</details>

---

## ▸ Build from Source & Verification

Requires Linux (Wayland), Rust (`edition = "2024"`, `1.85+`), `pkg-config`, and Wayland headers (`libwayland-dev` / `dev-libs/wayland`).

```bash
git clone https://github.com/Denxrc/wayloop.git && cd wayloop
cargo build --release                              # Standard build (with zbus notifications)
cargo build --release --no-default-features        # Minimal build without D-Bus notifications
install -Dm755 target/release/wayloop ~/.local/bin/wayloop
```

<details>
<summary>Contributor QA checks</summary>

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo check --workspace --no-default-features --locked
```

</details>

---

## ▸ Roadmap

Release history (`v0.5.0`, `v1.0.0`, `v1.0.1`, `v1.0.2`, `v1.1.2`) is tracked on [GitHub Releases](https://github.com/Denxrc/wayloop/releases).

- [x] **Stage 3 — CPU Overlay, Toolbar & Watchdog** (`v1.1.2`)
  - [x] Multi-output `zwlr-layer-shell-v1` surfaces (`smithay-client-toolkit` + `tiny-skia`, `wp_viewporter`, `wp_fractional_scale_v1`, `zwp-keyboard-shortcuts-inhibit-v1`)
  - [x] 7 selection modes (`smart` Circle-to-Search, `rect`, `lasso`, `cutout`, `ellipse`, `rounded`, `full`) with `Shift`/`Ctrl`/`Space` modifiers
  - [x] Material 3 Expressive toolbar, spring motion, 4-tab live settings sheet, 9 Material You presets + Termonet `colors.toml` loader, static `fontdue` text rendering, and partial SHM HUD blitting
  - [x] 90s overlay inactivity watchdog and live daemon config reload *(optional Linux `landlock` sandboxing remains planned)*
- [ ] **Stage 4 — Google Lens & Network Security** *(Next)*
  - [ ] `ActionProvider` trait in `wayloop-providers` with `requires_network()` and `offline_only`
  - [ ] Long-edge downscaling (~1100 px), EXIF stripping, and multipart POST via `rustls`
  - [ ] Strict HTTPS + domain allowlist URL validation before browser launch
- [ ] **Stage 5 — Result Window, Vision LLM & Local OCR**
  - [ ] Floating `xdg-toplevel` window (`wayloop-result`) on `iced` or `egui`
  - [ ] Vision LLM SSE streaming (Gemini, OpenAI-compatible, Ollama) with `oo7` / `0600` secret storage
  - [ ] Offline pure-Rust OCR (`ocrs`) & XDG Desktop Portal fallback (`ashpd`) for GNOME/KDE

---

<div align="center">

<sub>MIT License · Crafted in Rust for Wayland · <a href="ARCHITECTURE.md">Architecture</a> · <a href="README.ru.md">Русская версия</a></sub>

</div>
