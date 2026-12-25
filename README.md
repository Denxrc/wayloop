<div align="center">

```text
█   █ ▄▀▀▄ █  █ █    █▀▀█ █▀▀█ █▀▀█
█ █ █ ████ █▄▄█ █    █  █ █  █ █▀▀ 
▀▄▀▄▀ █  █ ▄▄▄█ █▄▄█ █▄▄█ █▄▄█ █   
```

**Monolithic Wayland screenshot, clipboard history manager, and visual search utility in Rust**

[![CI](https://img.shields.io/github/actions/workflow/status/Denxrc/wayloop/ci.yml?branch=master&label=CI&logo=githubactions&logoColor=white)](https://github.com/Denxrc/wayloop/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/release-v1.2.1-blue?logo=github&logoColor=white)](https://github.com/Denxrc/wayloop/releases)
[![Rust](https://img.shields.io/badge/rust-1.89+-orange?logo=rust&logoColor=white)](Cargo.toml)
[![Platform](https://img.shields.io/badge/wayland-linux_x86__64_%7C_arm64-blueviolet?logo=wayland&logoColor=white)]()
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

[English](README.md) · [Русский](README.ru.md) · [Architecture](ARCHITECTURE.md) · [Releases](https://github.com/Denxrc/wayloop/releases) · [Report Bug](.github/ISSUE_TEMPLATE/bug_report.md)

</div>

---

## ▸ Overview

**Wayloop** replaces fragile pipelines of `grim`, `slurp`, `wl-copy`, `cliphist`, and `rofi` scripts with a single hardened Rust binary (`wayloop`). Multi-monitor screen capture, persistent Wayland clipboard ownership with RAM-first history and an interactive M3E picker, isolated background execution, and upcoming *Circle to Search* visual actions live inside one executable with zero idle VRAM overhead.

**Requirements**: Linux (Wayland with `zwlr-screencopy-v1`, `zwlr-layer-shell-v1`, and `ext-data-control-v1` / `zwlr-data-control-v1`), **Rust 1.89+** (`edition = "2024"`), `pkg-config`, `libwayland-dev` (`dev-libs/wayland`), and `libxkbcommon-dev` (`x11-libs/libxkbcommon`). A D-Bus notification daemon (`mako`, `dunst`, `swaync`) is optional when built with default features.

---

## ▸ Installation

Download a prebuilt release archive (`x86_64` or `aarch64`), verify its SHA-256 checksum, and install the binary:

```bash
VERSION="v1.2.1" ARCH="$(uname -m)"
curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/wayloop-${VERSION}-linux-${ARCH}.tar.gz"
curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/SHA256SUMS.txt"
sha256sum --ignore-missing -c SHA256SUMS.txt
tar -xzf "wayloop-${VERSION}-linux-${ARCH}.tar.gz"
install -Dm755 "wayloop-${VERSION}-linux-${ARCH}/wayloop" ~/.local/bin/wayloop
```

Or build from source:

```bash
git clone https://github.com/Denxrc/wayloop.git && cd wayloop
cargo build --release                              # Default build (includes zbus D-Bus notifications)
cargo build --release --no-default-features        # Minimal build without D-Bus notifications
install -Dm755 target/release/wayloop ~/.local/bin/wayloop
```

| Cargo Feature | Default | Description |
| :--- | :---: | :--- |
| `notify` | Yes | Localized D-Bus desktop notifications via cached `zbus` session connection |
| `--no-default-features` | No | Headless minimal build with zero D-Bus runtime dependency |

First run:

```bash
wayloop config init       # Create commented config.toml (0600, atomic)
wayloop daemon &          # Start background daemon (add to compositor autostart)
wayloop capture           # Open interactive overlay (7 modes + M3E toolbar)
wayloop clip              # Open interactive clipboard history picker
```

<details>
<summary>Contributor QA checks & micro-benchmarks</summary>

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo check --workspace --no-default-features --locked

# Reproducible release micro-benchmarks (#[ignore] by default)
cargo test --release -p wayloop-overlay bench_bake_dimmed_pixmap_4k -- --ignored --nocapture
cargo test --release -p wayloop-core bench_from_unix_secs_far_future -- --ignored --nocapture
```

</details>

---

## ▸ Design & Capabilities

| Pillar | Implementation |
| :--- | :--- |
| **Zero Idle VRAM** | `wayloop daemon` runs completely headless without GPU or GUI initialization. Both transient subprocesses (`__overlay`, `__clip`) render purely on CPU (`tiny-skia`) and release 100% of RAM on exit. |
| **Native Multi-Monitor Capture** | Direct `zwlr-screencopy-v1` v1–v3 grab across all outputs (`overlay_cursor = 0`, `buffer_done` format negotiation), normalizing 6 `wl_shm` formats, `y_invert`, and upright output transforms (`apply_output_transform`). |
| **CPU Overlay & Smart Selection** | Multi-output `zwlr-layer-shell-v1` surfaces (`smithay-client-toolkit`, `wp_viewporter`, `wp_fractional_scale_v1`), `zwp-keyboard-shortcuts-inhibit-v1`, 7 selection modes (`smart` Circle-to-Search snapping, `rect`, `lasso`, `cutout`, `ellipse`, `rounded`, `full`), and `Shift`/`Ctrl`/`Space` modifiers. |
| **Material 3 Expressive HUD & Controls** | Edge-to-edge off-screen slide-in/slide-out toolbar animation (on open, drag start, and cancel), spring physics (`expressive` / `standard` / `off`), **5-tab live settings sheet** (`Toolbar`, `Selection`, `Theme`, `Clipboard`, `System`), and one-handed mouse wheel controls (`wheel_mode`, `RMB+wheel`, middle-click, `Shift+wheel`). |
| **System-Wide Clipboard Manager & M3E Picker** | Native Wayland watcher (`ext-data-control-v1` → `zwlr-data-control-v1` fallback), **RAM-only by default** with optional atomic `0600` disk persistence (`WLCH\x01`), FNV-1a deduplication, pin protection, password-manager filtering (`x-kde-passwordManagerHint`), opaque CPU M3E picker (`wayloop clip`) with UTF-8 search, filters, PNG thumbnails, and full CLI. |
| **Combined Copy & Save (`both`)** | Included in the default toolbar (`["copy", "save", "both"]`): saves atomically to disk and keeps the PNG held in the Wayland clipboard in a single zero-copy worker with independent partial-failure handling and a combined D-Bus notification. |
| **Material You, Crisp Text & Fused Rendering** | 9 built-in Material 3 presets + Termonet 19-role `colors.toml` loader (`~/.config/wayloop/colors.toml`), static `fontconfig` glyph rendering via `fontdue` (variable fonts excluded, live `font_size` `11..=18 px`), single-pass fused `bake_dimmed_pixmap`, and partial SHM HUD blitting with `damage_buffer`. |
| **Hardened IPC, Async Safety & Watchdog** | Single-instance `flock`, `0600` Unix socket (refuses non-sockets) with `SO_PEERCRED`, pre-allocation IPC limit (`<= 50 MB`, 1 MB floor), blocking disk IO / `fsync` offloaded to `spawn_blocking`, atomic `RENAME_NOREPLACE` (`_1`, `_2`) saves, mutual exclusion & `SIGTERM→SIGKILL` toggle for `__overlay`/`__clip`, and 90s overlay inactivity watchdog. |
| **Memory-Safe, Tested & Bilingual** | `#![forbid(unsafe_code)]`, Clippy `unwrap`/`expect`/`panic` denies, O(1) Gregorian calendar formatting, 187+ unit tests isolated in sibling `*_test.rs` files, verified `Rust 1.89` MSRV in CI, and full `EN`/`RU` CLI, UI, settings, and config templates. |

---

## ▸ Architecture

```text
Wayland Compositor (Shortcuts: wayloop capture / wayloop clip)
        │
        ▼
┌───────────────────────────────────────────┐      ┌──────────────────────────────────────────┐
│  wayloop daemon                           │      │  wayloop __overlay (transient CPU proc)  │
│  · flock ($XDG_RUNTIME_DIR/wayloop.lock)  │      │  · zwlr-screencopy-v1 (all outputs)      │
│  · 0600 Unix socket + SO_PEERCRED         ├─────►│  · zwlr-layer-shell-v1 + viewporter      │
│  · ClipboardManager + native watcher      │spawn │  · 7 modes + off-screen M3E toolbar      │
│    (ext/wlr-data-control, RAM / 0600)     │◄─────┤  · 5-tab live settings + wheel profiles  │
│  · Live ReloadConfig + zbus notify        │ IPC  │  · Fused dimming + 90s idle watchdog     │
│  · OverlayManager (mutual excl. / toggle) ├─────►├──────────────────────────────────────────┤
└───────────────────────────────────────────┘spawn │  wayloop __clip (transient CPU proc)     │
        ┆                                          │  · Opaque M3E clipboard history picker   │
        └─► wayloop-providers (Stage 4, opt.)        │  · UTF-8 search, filters, PNG thumbnails │
            [Planned Stage 5] wayloop __result     │  · Pin, delete, 2-step clear, RAM/Disk   │
                                                   └──────────────────────────────────────────┘
```

> [!TIP]
> For sequence diagrams, Wayland protocol edge cases, security invariants, workspace contracts, and the extension playbook, see **[ARCHITECTURE.md](ARCHITECTURE.md)** ([Русский](ARCHITECTURE.ru.md)).

<details>
<summary>Workspace layout (crates & binary modules)</summary>

```text
wayloop/
├── Cargo.toml                  # Workspace manifest, rust-version = "1.89", Clippy deny rules
├── src/
│   ├── main.rs                 # Bilingual CLI (daemon, capture, clip, status, stop, config)
│   ├── daemon.rs               # Headless daemon, flock, 0600 socket, SO_PEERCRED, ReloadConfig
│   ├── client.rs               # Unix socket IPC transport (async + sync SubmitCrop / preview)
│   ├── notify.rs               # Localized D-Bus notifications (zbus, copy/save/both/error)
│   └── overlay_mgr.rs          # Child tracking & SIGTERM-to-SIGKILL toggle/mutual exclusion
└── crates/
    ├── wayloop-core/           # Config (TOML), WheelMode, theme, O(1) storage, geometry, i18n, IPC
    ├── wayloop-capture/        # CaptureBackend, multi-output zwlr-screencopy-v1, crop, PNG
    ├── wayloop-clipboard/      # ClipboardHistory (RAM/0600), native data-control watcher, wl-clipboard-rs
    ├── wayloop-overlay/        # CPU overlay & clip_ui picker (SCTK, tiny-skia, motion, toolbar, smart, text)
    ├── wayloop-providers/      # Visual search providers, loopback browser trampoline, URL allowlist
    └── wayloop-result/         # [Planned — Stage 5] Floating xdg-toplevel window
```

*Every production module's unit tests live in a sibling `<name>_test.rs` file.*

</details>

---

## ▸ CLI & Integration

### Commands

```bash
wayloop daemon                                          # Start background daemon (RUST_LOG=debug for verbose logs)
wayloop status                                          # PID, uptime, overlay/picker state, clipboard stats
wayloop capture                                         # Open interactive overlay with configured defaults
wayloop capture --mode smart --action copy              # Circle-to-Search smart snap to clipboard
wayloop capture --mode rect --action both               # Copy to clipboard AND save atomically to disk
wayloop capture --mode rect --action copy --no-toolbar  # Instant single-gesture capture without toolbar
wayloop capture --mode full --action save               # Standalone full-screen save (primary wl_output)
wayloop clip                                            # Open/toggle interactive M3E clipboard history picker
wayloop clip list --limit 20 --json                     # Inspect clipboard history as JSON
wayloop clip select <ID>                                # Restore history entry to Wayland clipboard
wayloop clip pin <ID> / wayloop clip unpin <ID>         # Protect or unprotect an entry from eviction
wayloop clip delete <ID>                                # Remove a single history entry
wayloop clip clear [--all]                              # Clear unpinned entries (--all wipes pinned & active)
wayloop config init / wayloop config path               # Create or print active config.toml path
wayloop stop                                            # Gracefully stop the background daemon
```

**Overlay Controls**: `Wheel` cycles the primary group (`wheel_mode`); `RMB + Wheel`, `Middle-Click`, or `Shift + Wheel` switches the secondary group with one hand. During drag, hold `Shift` (1:1 aspect), `Ctrl` (centered), or `Space` (pan). Press `Esc`, `✕`, or plain `RMB` click for an animated slide-out cancel (repeat to exit immediately).

<details>
<summary>Full CLI help reference</summary>

```text
Usage: wayloop <COMMAND>

Commands:
  daemon   Run background daemon
  capture  Trigger screen capture and overlay
  status   Check background daemon status
  stop     Stop background daemon
  config   Manage Wayloop configuration file
  clip     Manage clipboard history and open picker
  help     Print this message or the help of the given subcommand(s)

Capture Options (wayloop capture --help):
  -m, --mode <MODE>      rect, lasso, smart, cutout, ellipse, rounded, full
  -a, --action <ACTION>  copy, save, both, lens, ai (Stage 5)
      --no-toolbar       Hide top toolbar capsule (instant capture with one gesture)

Clipboard Commands (wayloop clip --help):
  open              Open or toggle interactive clipboard history picker
  list [-l] [--json] List clipboard history entries
  select <ID>       Restore a history entry to the Wayland clipboard
  delete <ID>       Delete an entry from clipboard history
  pin <ID>          Pin a clipboard history entry
  unpin <ID>        Unpin a clipboard history entry
  clear [--all]     Clear clipboard history (--all removes pinned and active selection)

Config Commands (wayloop config --help):
  init  Create default config.toml with comments
  path  Print configuration file path
```

*Action `lens` opens search results in your default browser via a one-time loopback trampoline (`google-lens` feature). Action `ai` remains reserved for Stage 5.*

</details>

### Compositor Support

- **Supported**: **Niri**, **Hyprland**, **Sway**, **River**, and wlroots/Smithay compositors exposing `zwlr-screencopy-v1`, `zwlr-layer-shell-v1`, and `ext-data-control-v1` / `zwlr-data-control-v1` (plus `zwp-keyboard-shortcuts-inhibit-v1` for shortcut capture).
- **Planned**: GNOME / Mutter (`ashpd` XDG Desktop Portal fallback) is scheduled for Stage 5.

<details>
<summary>Compositor keybindings & systemd user service (Hyprland, Niri, Sway, systemd)</summary>

#### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
exec-once = wayloop daemon

bind = SUPER SHIFT, S, exec, wayloop capture
bind = SUPER SHIFT, C, exec, wayloop capture --mode rect --action copy --no-toolbar
bind = SUPER, V, exec, wayloop clip
bind = , Print, exec, wayloop capture --mode full --action both
```

#### Niri (`~/.config/niri/config.kdl`)

> Add `allow-inhibiting=false` to toggle binds when `security.inhibit_shortcuts = true` so pressing the shortcut again cancels the active overlay or picker.

```kdl
spawn-at-startup "wayloop" "daemon"

binds {
    Mod+Shift+S allow-inhibiting=false { spawn "wayloop" "capture"; }
    Mod+Shift+C allow-inhibiting=false { spawn "wayloop" "capture" "--mode" "rect" "--action" "copy" "--no-toolbar"; }
    Mod+V       allow-inhibiting=false { spawn "wayloop" "clip"; }
    Print                              { spawn "wayloop" "capture" "--mode" "full" "--action" "both"; }
}
```

#### Sway (`~/.config/sway/config`)

```ini
exec wayloop daemon

bindsym $mod+Shift+s exec wayloop capture
bindsym $mod+Shift+c exec wayloop capture --mode rect --action copy --no-toolbar
bindsym $mod+v exec wayloop clip
bindsym Print exec wayloop capture --mode full --action both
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

Run `wayloop config init` to generate `$XDG_CONFIG_HOME/wayloop/config.toml` (fallback: `~/.config/wayloop/config.toml`). Missing files use built-in defaults; malformed files fail fast. Changes saved from the overlay's **5-tab live settings sheet** (`Toolbar`, `Selection`, `Theme`, `Clipboard`, `System`) write atomically (`0600`) and trigger a live `ReloadConfig` in the daemon. For **Termonet** dynamic palettes, set `theme.preset = "termonet"` and place `colors.toml` at `~/.config/wayloop/colors.toml`.

```toml
# Minimal highlights (delete any key to use built-in defaults)
[general]
wheel_mode = "modes"              # "modes" | "actions" | "off" (legacy scroll_switches_action auto-migrates)

[toolbar]
actions = ["copy", "save", "both", "lens"]

[clipboard]
persist = false                   # false = RAM-only (default), true = atomic 0600 file on disk
```

<details>
<summary>Full config.toml schema (including Stage 4 visual search and Stage 5 reserved section)</summary>

```toml
[general]
language = "auto"                 # "auto" | "en" | "ru"
default_mode = "lasso"            # "rect" | "lasso" | "smart" | "cutout" | "ellipse" | "rounded" | "full"
default_action = "copy"           # "copy" | "save" | "both" | "lens" | "ai" (Stage 5)
show_toolbar = true
wheel_mode = "modes"              # "modes" | "actions" | "off"

[security]
overlay_idle_timeout_secs = 90
overlay_kill_grace_ms = 200
inhibit_shortcuts = true          # zwp-keyboard-shortcuts-inhibit-v1 while overlay is open
max_ipc_payload_mb = 50           # Pre-allocation IPC limit (floor: 1 MB)
offline_only = false              # Block all external visual search providers

[toolbar]
position = "top-center"           # Preset or { x = 640, y = 24 }
margin = 16
modes = ["smart", "rect", "lasso", "cutout", "ellipse", "rounded"]
actions = ["copy", "save", "both", "lens"]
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
font_size = 13                    # Logical pixels (11..=18)
motion = "expressive"             # "expressive" | "standard" | "off"

[storage]
save_dir = "~/Pictures/Screenshots"
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"   # UTC placeholders

[clipboard]
enabled = true
persist = false                   # $XDG_STATE_HOME/wayloop/clipboard_history.bin (0600)
max_entries = 100                 # 10..=500
max_memory_mb = 64                # 8..=512
max_entry_mb = 10                 # 1..=50
ignore_passwords = true
ignore_mime_types = ["x-kde-passwordManagerHint"]

[providers.google_lens]
engine = "google"                 # "google" | "google-lens-v3" | "bing"
max_dimension = 1100
upload_format = "jpeg"            # "jpeg" | "png"
quality = 85
timeout_secs = 10
# Bare hostnames only; "www." is mandatory for Google and Bing.
allowed_domains = ["www.google.com", "lens.google.com", "www.bing.com"]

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

## ▸ Roadmap

Past release history is available on [GitHub Releases](https://github.com/Denxrc/wayloop/releases).

- [x] **Stage 4 — Circle to Search (Visual Search via Loopback Trampoline)**
  - [x] `wayloop-providers` crate behind optional `google-lens` Cargo feature (`default = ["notify", "google-lens"]`)
  - [x] RAM-only PNG→JPEG/PNG preprocessing (`64 MP` cap, `#FFFFFF` alpha flatten, EXIF stripped)
  - [x] Ephemeral `127.0.0.1:0` HTTP/1.1 trampoline (`Connection: close`, `form-action https:`, `/dev/urandom` token, `2s` `/ack/` & `/fail/` grace window) supporting `google`, `google-lens-v3`, and `bing` (`FileReader.readAsDataURL`)
  - [x] Strict HTTPS bare-host `allowed_domains` validation with EN/RU `AllowlistHint` diagnostics, `offline_only` enforcement, isolated `lens_semaphore`, and overlay engine selector
- [ ] **Stage 5 — Result Window, Vision LLM & Local OCR** *(Next)*
  - [ ] Floating `xdg-toplevel` window (`wayloop-result`) on `iced` or `egui`
  - [ ] Vision LLM SSE streaming (Gemini, OpenAI-compatible, Ollama) with `oo7` / `0600` secret storage
  - [ ] Offline pure-Rust OCR (`ocrs`) & XDG Desktop Portal fallback (`ashpd`) for GNOME/KDE
- [ ] **Optional Hardening**
  - [ ] Linux `landlock` filesystem sandboxing for transient capture/picker subprocesses

---

<div align="center">

<sub>MIT License · Crafted in Rust for Wayland · <a href="ARCHITECTURE.md">Architecture</a> · <a href="README.ru.md">Русская версия</a></sub>

</div>
