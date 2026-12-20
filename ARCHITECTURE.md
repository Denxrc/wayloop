# Wayloop — Architecture, Security Invariants & Development Guide

[English](ARCHITECTURE.md) | [Русский](ARCHITECTURE.ru.md) · [README](README.md)

> **Notice for contributors and AI agents**: This document is the canonical reference for the **Wayloop** architecture, security invariants, Wayland protocol constraints, internationalization (i18n) rules, and staged roadmap. Statements marked **Implemented (`v1.1.2`)** describe code currently in the repository; sections marked **Planned (Stage 4–5)** (plus optional `landlock` sandboxing) specify target designs for upcoming milestones.

---

## Table of Contents

1. [System Overview & Core Philosophy](#1-system-overview--core-philosophy)
2. [Repository & Workspace Structure](#2-repository--workspace-structure)
   - [2.1 Cargo Workspace & Feature Flags](#21-cargo-workspace--feature-flags)
   - [2.2 Module Responsibilities & Key Symbols](#22-module-responsibilities--key-symbols)
3. [Process Architecture & Lifecycles](#3-process-architecture--lifecycles)
   - [3.1 Monolith Multi-Process Model](#31-monolith-multi-process-model)
   - [3.2 Daemon Lifecycle (`flock`, `0600` Socket, `SO_PEERCRED`)](#32-daemon-lifecycle-flock-0600-socket-so_peercred)
   - [3.3 Capture & Overlay Session Lifecycle](#33-capture--overlay-session-lifecycle)
   - [3.4 Dual Watchdog & Screen-Freeze Prevention](#34-dual-watchdog--screen-freeze-prevention)
4. [Wayland Protocol Specifics & Pitfalls](#4-wayland-protocol-specifics--pitfalls)
   - [4.1 Screen Capture & Pixel Normalization](#41-screen-capture--pixel-normalization)
   - [4.2 Wayland Clipboard Ownership & Lifetime](#42-wayland-clipboard-ownership--lifetime)
   - [4.3 Multi-Monitor & Fractional Scaling (HiDPI)](#43-multi-monitor--fractional-scaling-hidpi)
   - [4.4 Freeform Lasso Geometry & Bounding Box](#44-freeform-lasso-geometry--bounding-box)
   - [4.5 Graphical Backends: `layer-shell` vs `xdg-toplevel`](#45-graphical-backends-layer-shell-vs-xdg-toplevel)
5. [Bilingual Model & Internationalization (i18n)](#5-bilingual-model--internationalization-i18n)
6. [Security Invariants & Safety Contracts](#6-security-invariants--safety-contracts)
7. [Staged Development Roadmap & Definition of Done](#7-staged-development-roadmap--definition-of-done)
8. [Extension Playbook](#8-extension-playbook)
9. [Verification Gate & Git Conventions](#9-verification-gate--git-conventions)

---

## 1. System Overview & Core Philosophy

**Wayloop** is a monolithic, fault-tolerant visual search (*Circle to Search*), screenshot, and Wayland clipboard utility written in Rust. It replaces brittle pipelines of `grim` + `slurp` + `wl-copy` + shell scripts with a single native binary (`wayloop`).

### Six Architectural Pillars

1. **Single-Gesture UX (No Post-Capture Menus)**:
   - Capture mode and target action are chosen upfront (via CLI flags or the top floating toolbar capsule). Releasing the mouse button immediately dispatches the action and closes the overlay without confirmation dialogs.
2. **RAM-First (Zero Disk Clutter)**:
   - Screen frames, clipboard buffers, and future network payloads stay strictly in RAM. Disk is touched only on explicit `save` actions, using atomic writes.
3. **0 MB Idle VRAM & Fast Startup**:
   - `wayloop daemon` runs completely headless (no GUI/GPU contexts). The `__overlay` subprocess renders purely on CPU via `smithay-client-toolkit` + `tiny-skia` to avoid GPU driver warmup latency and reclaims 100% of RAM on exit.
4. **Single Binary, Modular Workspace**:
   - Users deploy a single `wayloop` binary, while internal subsystems are isolated in workspace crates (`wayloop-core`, `wayloop-capture`, `wayloop-clipboard`, `wayloop-overlay`, plus planned Stage 4–5 crates).
5. **Least Privilege & Fault Isolation**:
   - Requires no `root`, SUID, or `/dev/input` access. Global hotkeys live in the Wayland compositor. Background crop actions execute inside isolated `tokio::spawn` tasks so a clipboard/provider error cannot crash the daemon.
6. **Strict Staged Delivery (No Feature Creep)**:
   - Work advances strictly across 5 stages. Dependencies and crates from future stages are not pulled in ahead of time.

---

## 2. Repository & Workspace Structure

### 2.1 Cargo Workspace & Feature Flags

```text
wayloop/
├── Cargo.toml                          # Workspace manifest, forbid(unsafe_code), strict Clippy, panic="abort"
├── Cargo.lock
├── src/
│   ├── main.rs                         # CLI entrypoint (daemon, capture, status, stop, config, __overlay)
│   ├── daemon.rs                       # Headless daemon: flock, 0600 socket, SO_PEERCRED, live config reload
│   ├── client.rs                       # Unix socket IPC client (async + sync SubmitCrop frames)
│   ├── notify.rs                       # Localized D-Bus notifications via zbus
│   └── overlay_mgr.rs                  # Overlay child tracking & SIGTERM -> SIGKILL grace toggle
└── crates/
    ├── wayloop-core/                   # Config (TOML), theme (M3/Termonet), geometry, storage, i18n, IPC
    ├── wayloop-capture/                # CaptureBackend, multi-output screencopy, transforms, crop, PNG
    ├── wayloop-clipboard/              # Persistent Wayland clipboard engine (wl-clipboard-rs)
    ├── wayloop-overlay/                # CPU layer-shell overlay (SCTK, tiny-skia, smart, motion, text, toolbar)
    ├── wayloop-providers/              # [Planned — Stage 4] ActionProvider trait, Google Lens, URL allowlist
    └── wayloop-result/                 # [Planned — Stage 5] Floating xdg-toplevel window (LLM/OCR)
```

#### Implemented Cargo Features (`Cargo.toml`)

| Feature | Status | Dependencies | Purpose |
| :--- | :--- | :--- | :--- |
| `default` | Implemented | `["notify"]` | Standard release build with D-Bus desktop notifications |
| `notify` | Implemented | `dep:zbus` (`zbus` 6.x, `tokio`) | Localized `org.freedesktop.Notifications.Notify` delivery |
| `portal-fallback` | Planned (Stage 5) | `ashpd` | XDG Desktop Portal capture fallback for GNOME/KDE |
| `google-lens` | Planned (Stage 4) | `reqwest` (`rustls`), `url`, `open` | Direct Google Lens upload and validated HTTPS browser launch |
| `landlock` | Planned (Stage 3) | `landlock` | Kernel-level sandboxing for `__overlay` without root |
| `ai-window` | Planned (Stage 5) | `wayloop-result`, `iced`/`egui`, `oo7` | Floating result window and Secret Service key storage |
| `local-ocr` | Planned (Stage 5) | `ocrs`, `rten` | Offline pure-Rust OCR engine |

---

### 2.2 Module Responsibilities & Key Symbols

| File Path | Status | Responsibility | Key Types / Functions |
| :--- | :--- | :--- | :--- |
| [src/main.rs](src/main.rs) | Implemented | `clap` CLI, bilingual help (`build_cli_command`), `config init\|path`, `__overlay` entrypoint, direct `full` save/copy routing | `Cli`, `Commands`, `CaptureArgs`, `ConfigCommands`, `build_cli_command()`, `build_submit_crop_message()`, `capture_full_png()` |
| [src/daemon.rs](src/daemon.rs) | Implemented | Daemon loop, `flock`, async `bind_secure_socket()`, `SO_PEERCRED`, bounded semaphores, shutdown drain, live config reload, `OverlaySpawner` | `run_daemon()`, `run_daemon_with_parts()`, `handle_client()`, `handle_submit_crop()`, `execute_crop_action()`, `acquire_daemon_lock()`, `check_peer_credentials()`, `bind_secure_socket()`, `OverlaySpawner` |
| [src/client.rs](src/client.rs) | Implemented | Unix socket IPC client transport (3s control timeout, 10s binary timeout, sync crop helper for `__overlay`) | `send_ipc_request()`, `send_ipc_crop()`, `send_ipc_crop_sync()` |
| [src/notify.rs](src/notify.rs) | Implemented | Gated bilingual D-Bus notifications with cached `zbus::Connection` (reconnect-on-error) and 3s timeout (`DBUS_NOTIFY_TIMEOUT`) | `Notifier` (`notify_saved()`, `notify_copied()`, `notify_error()`) |
| [src/overlay_mgr.rs](src/overlay_mgr.rs) | Implemented | Active overlay child tracking and `SIGTERM` -> grace -> `SIGKILL` cancellation | `OverlayManager`, `OverlayCancelOutcome` |
| [crates/wayloop-core/src/lib.rs](crates/wayloop-core/src/lib.rs) | Implemented | Core crate root and public re-exports | `#![forbid(unsafe_code)]`, re-exports |
| [crates/wayloop-core/src/error.rs](crates/wayloop-core/src/error.rs) | Implemented | Typed core errors (`thiserror`) | `CoreError`, `CoreResult<T>` |
| [crates/wayloop-core/src/config.rs](crates/wayloop-core/src/config.rs) | Implemented | TOML config loader, commented EN/RU templates, atomic `0600` `config init` / live save | `Config::load()`, `Config::load_or_default()`, `Config::save_to_path()`, `write_default_config()`, `ToolbarConfig`, `SelectionConfig`, `ThemeConfig`, `SecurityConfig`, `ResolvedLanguage` |
| [crates/wayloop-core/src/theme.rs](crates/wayloop-core/src/theme.rs) | Implemented | Material You (M3) 19-role palette engine, 9 presets, seed derivation, Termonet `colors.toml` loader | `MaterialPalette`, `ThemePreset`, `MotionScheme`, `ResolvedTheme`, `derive_m3_palette_from_seed()`, `load_termonet_palette()`, `resolve_theme()` |
| [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs) | Implemented | Logical/physical crop geometry, lasso bounding box, toolbar clamping | `Point`, `Dimensions`, `CropRect`, `bounding_box_from_points()`, `compute_toolbar_position()` |
| [crates/wayloop-core/src/storage.rs](crates/wayloop-core/src/storage.rs) | Implemented | Atomic PNG write (`0600` temp + `sync_all` + `renameat_with(..., RenameFlags::NOREPLACE)`), path traversal sanitization, `_1` suffixes | `sanitize_filename()`, `resolve_unique_target_path()`, `SimpleDateTime`, `save_image_atomically()` |
| [crates/wayloop-core/src/ipc.rs](crates/wayloop-core/src/ipc.rs) | Implemented | 4-byte BE length-prefixed JSON frames, zero-copy payload decoding, private runtime dir resolution, PNG magic check | `IpcMessage`, `IpcResponse`, `DaemonStatus`, `PNG_MAGIC`, `is_valid_png_header()`, `encode_ipc_frame()`, `decode_ipc_frame()`, `decode_ipc_payload()` |
| [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs) | Implemented | Static `EN_MESSAGES` / `RU_MESSAGES` tables (CLI, overlay tooltips, 4-tab settings) and Russian `clap` help templates | `Messages`, `get_messages()`, `RU_ROOT_HELP_TEMPLATE`, `RU_SUBCOMMAND_HELP_TEMPLATE` |
| [crates/wayloop-capture/src/lib.rs](crates/wayloop-capture/src/lib.rs) | Implemented | Capture crate root, multi-output frame structs, backend trait | `CapturedFrame`, `CapturedOutput`, `CaptureBackend` |
| [crates/wayloop-capture/src/error.rs](crates/wayloop-capture/src/error.rs) | Implemented | Typed capture errors | `CaptureError`, `CaptureResult<T>` |
| [crates/wayloop-capture/src/pixel.rs](crates/wayloop-capture/src/pixel.rs) | Implemented | `wl_shm` pixel format normalization (`y_invert`, stride), upright transforms, cropping, PNG encoding | `OutputTransform`, `ShmPixelFormat`, `normalize_to_rgba8()`, `apply_output_transform()`, `crop_rgba8()`, `encode_to_png()` |
| [crates/wayloop-capture/src/wlr_screencopy.rs](crates/wayloop-capture/src/wlr_screencopy.rs) | Implemented | `zwlr-screencopy-v1` single & multi-output capture (`overlay_cursor = 0`) | `WlrScreencopyBackend`, `capture_all_outputs()` |
| [crates/wayloop-clipboard/src/lib.rs](crates/wayloop-clipboard/src/lib.rs) | Implemented | Persistent Wayland clipboard via `wl-clipboard-rs` on dedicated OS threads + generation guard | `ClipboardPayload`, `ClipboardBackend`, `WlClipboardBackend`, `ClipboardManager` |
| [crates/wayloop-clipboard/src/error.rs](crates/wayloop-clipboard/src/error.rs) | Implemented | Typed clipboard errors | `ClipboardError`, `ClipboardResult<T>` |
| [crates/wayloop-overlay/src/lib.rs](crates/wayloop-overlay/src/lib.rs) | Implemented | Overlay crate root, options, outcome, and entry point | `OverlayOptions`, `OverlayOutcome`, `run_overlay()` |
| [crates/wayloop-overlay/src/state.rs](crates/wayloop-overlay/src/state.rs) | Implemented | SCTK `calloop` event loop, multi-output layer-shell, `wp_viewporter`, `wp_fractional_scale_v1`, shortcut inhibit, 90s watchdog, partial HUD damage | Wayland handler state & VSync spring tick loop |
| [crates/wayloop-overlay/src/render.rs](crates/wayloop-overlay/src/render.rs) | Implemented | `tiny-skia` dimmed/clean frame baking, selection compositing, fast partial SHM rect blit | `SelectionStyle`, `bake_dimmed_pixmap()`, `compose_selection_frame()`, `copy_pixmap_rect()`, `blit_pixmap_rect_to_shm()` |
| [crates/wayloop-overlay/src/selection.rs](crates/wayloop-overlay/src/selection.rs) | Implemented | Interactive selection gestures, modifiers, Chaikin curve smoothing, alpha mask cropping | `InputModifiers`, `LogicalRect`, `ActiveGesture`, `smooth_curve_points()`, `extract_masked_crop()` |
| [crates/wayloop-overlay/src/smart.rs](crates/wayloop-overlay/src/smart.rs) | Implemented | Pure-CPU Circle-to-Search smart snapping (edge/energy connected-component analysis) | `SmartSelectionResult`, `analyze_smart_selection()` |
| [crates/wayloop-overlay/src/motion.rs](crates/wayloop-overlay/src/motion.rs) | Implemented | Pure-Rust Material 3 Expressive spring physics (`expressive` / `standard` / `off`) | `SpringValue`, `SwitchId`, `UiMotionState` |
| [crates/wayloop-overlay/src/text.rs](crates/wayloop-overlay/src/text.rs) | Implemented | Static `fc-match` + `fontdue` CPU text renderer (variable fonts excluded, kerning, glyph cache) | `TextRenderer` |
| [crates/wayloop-overlay/src/toolbar.rs](crates/wayloop-overlay/src/toolbar.rs) | Implemented | M3E floating toolbar capsule, companion FAB pill, 4-tab live settings sheet, 9 draggable sliders, tooltips | `SettingsTab`, `SliderKind`, `ToolbarLayout`, `compute_toolbar_layout()`, `draw_toolbar_capsule()`, `draw_settings_panel()`, `draw_tooltip()` |
| [crates/wayloop-overlay/src/error.rs](crates/wayloop-overlay/src/error.rs) | Implemented | Typed overlay errors | `OverlayError`, `OverlayResult<T>` |
| `crates/wayloop-providers/src/lib.rs` | Planned (Stage 4) | `ActionProvider` trait, Google Lens client, URL allowlist validator | `ActionProvider`, `ActionOutcome` |
| `crates/wayloop-result/src/lib.rs` | Planned (Stage 5) | Floating `xdg-toplevel` window for LLM streaming & OCR output | `ResultWindow` |

---

## 3. Process Architecture & Lifecycles

### 3.1 Monolith Multi-Process Model

On Wayland, clipboard selections survive only as long as the owning client serves paste requests, while keeping a permanent GPU/GUI context inside a background daemon wastes 50–100 MB of VRAM on discrete GPUs. Wayloop splits responsibilities across processes launched from the single `wayloop` binary:

```mermaid
flowchart TD
    subgraph DProcess ["wayloop daemon (Implemented — Headless Background Process)"]
        D_Lock["flock lock (wayloop.lock)"]
        D_Sock["0600 Unix Socket (wayloop.sock)"]
        D_Auth["UID Check (SO_PEERCRED)"]
        D_Clip["ClipboardManager (wl-clipboard-rs OS threads)"]
        D_Spawn["Isolated Workers (tokio::spawn)"]
        D_Notify["D-Bus Notifications (zbus)"]
        D_OMgr["OverlayManager (SIGTERM -> SIGKILL)"]

        D_Lock --> D_Sock --> D_Auth --> D_Spawn
        D_Spawn --> D_Clip
        D_Spawn --> D_Notify
        D_Auth --> D_OMgr
    end

    subgraph CLIProcess ["wayloop capture [args] (Implemented — CLI Trigger)"]
        C_Args["Parse CLI Flags (--mode, --action, --no-toolbar)"]
        C_Full["Full-Screen Save / SubmitCrop Copy"]
        C_Send["Send TriggerCapture via IPC"]
        C_Args --> C_Full
        C_Args --> C_Send
    end

    subgraph OProcess ["wayloop __overlay (Implemented — Transient CPU Capture Process)"]
        O_Cap["Freeze-Frame All Outputs (zwlr-screencopy-v1)"]
        O_SCTK["Layer-Shell + Viewporter + Shortcut Inhibit"]
        O_HUD["CPU Render M3E Toolbar, Springs & 7 Modes (tiny-skia)"]
        O_Crop["Crop / Mask / Smart Snap in RAM"]
        O_IPC["Send SubmitCrop + Raw PNG (sync)"]
        O_Exit["exit(0) -> 100% RAM Reclaimed"]

        O_Cap --> O_SCTK --> O_HUD --> O_Crop --> O_IPC --> O_Exit
    end

    subgraph RProcess ["wayloop __result (Planned Stage 5 — Result Window)"]
        R_Top["Floating xdg-toplevel (app_id: wayloop-result)"]
        R_Stream["SSE LLM Streaming / Local OCR"]
        R_Top --> R_Stream
    end

    C_Send -- "Unix Socket" --> D_Sock
    C_Full -- "SubmitCrop + PNG (full --action copy)" --> D_Sock
    D_OMgr -- "Spawns via current_exe()" --> OProcess
    O_IPC -- "4-byte len + JSON + PNG" --> D_Sock
    D_Spawn -. "Spawns for LLM / OCR [Stage 5]" .-> RProcess
```

---

### 3.2 Daemon Lifecycle (`flock`, `0600` Socket, `SO_PEERCRED`)

Implemented in [src/daemon.rs](src/daemon.rs):

```mermaid
flowchart TD
    Start["wayloop daemon"] --> LockCheck{"Acquire non-blocking flock on wayloop.lock?"}
    LockCheck -- "WouldBlock (already running)" --> ExitOk["Log & exit(0)"]
    LockCheck -- "Acquired" --> CleanSock["Probe existing wayloop.sock; remove if stale"]

    CleanSock --> BindSock["Bind $XDG_RUNTIME_DIR/wayloop.sock"]
    BindSock --> ChmodSock["Set permissions 0600"]
    ChmodSock --> Loop["Accept loop (UnixListener)"]

    Loop --> Conn["Incoming connection"]
    Conn --> PeerCred{"SO_PEERCRED: client UID == daemon UID?"}

    PeerCred -- "Mismatch" --> Reject["Reject & close connection"]
    PeerCred -- "Match" --> Task["tokio::spawn(handle_client)"]

    Task --> ReadHdr["Read 4-byte u32 BE length (5s CLIENT_IO_TIMEOUT)"]
    ReadHdr --> LimitCheck{"len <= max_ipc_payload_mb (50 MB)?"}

    LimitCheck -- "Exceeded" --> ErrLimit["Return IpcResponse::Error, close socket"]
    LimitCheck -- "Valid" --> Alloc["Allocate buffer & decode IpcMessage"]

    Alloc --> Route["Dispatch: StatusRequest / StopRequest / TriggerCapture / SubmitCrop"]
    Reject --> Loop
    ErrLimit --> Loop
    Route --> Loop
```

---

### 3.3 Capture & Overlay Session Lifecycle

Implemented in `v1.1.2`:
- `wayloop capture --mode full --action save` captures the first `wl_output` directly via `WlrScreencopyBackend` inside `tokio::task::spawn_blocking`, saves atomically without requiring the daemon, and dispatches `Notifier::notify_saved`.
- `wayloop capture --mode full --action copy` captures via `WlrScreencopyBackend` inside `tokio::task::spawn_blocking`, validates dimensions and payload limits (`build_submit_crop_message`), and sends `IpcMessage::SubmitCrop` + raw PNG bytes to the daemon (`send_ipc_crop`).
- Any interactive `wayloop capture` invocation sends `IpcMessage::TriggerCapture` to the daemon: if an overlay child is already active in `OverlayManager`, it toggles/cancels it (`SIGTERM` -> grace -> `SIGKILL`, returning `"overlay_cancelled"`). Otherwise, `OverlaySpawner` spawns `wayloop __overlay` via `std::env::current_exe()`, passing any explicit CLI overrides while letting `__overlay` load fresh `config.toml` defaults.
- Inside `__overlay`, `capture_all_outputs()` freezes all connected outputs, `zwlr-layer-shell-v1` + `wp_viewporter` + `wp_fractional_scale_v1` display upright HiDPI surfaces, `zwp-keyboard-shortcuts-inhibit-v1` captures compositor shortcuts (when enabled), the user selects a region using any of the 7 modes (or adjusts live settings in the 4-tab Material 3 Expressive sheet), the cropped/masked PNG is transmitted via `send_ipc_crop_sync()` (`IpcMessage::SubmitCrop`), and the subprocess exits immediately (`exit(0)`) to reclaim 100% of RAM.
- Actions `lens` and `ai` remain reserved for Stage 4–5.

---

### 3.4 Dual Watchdog & Screen-Freeze Prevention

Because the full-screen overlay uses `KeyboardInteractivity::Exclusive` on the `Overlay` layer, any hang would lock user input. Two independent watchdogs prevent permanent lockups:

1. **Daemon-Side Toggle Watchdog (`OverlayManager`, Implemented in [src/overlay_mgr.rs](src/overlay_mgr.rs))**:
   - On `TriggerCapture` while an overlay child is active (or on daemon shutdown), `OverlayManager::cancel_active(grace_ms)` sends `SIGTERM` via `rustix::process::kill_process`, awaits exit up to `security.overlay_kill_grace_ms` (default `200` ms), and escalates to `SIGKILL` + `wait()` to prevent zombie processes.
2. **Overlay Inactivity Watchdog (Implemented in [crates/wayloop-overlay/src/state.rs](crates/wayloop-overlay/src/state.rs))**:
   - Inside `__overlay`, an idle timer (`security.overlay_idle_timeout_secs`, default `90` s) resets on pointer/keyboard events and forces exit on expiration. Combined with `panic = "abort"` in `[profile.release]`, a crashed overlay cannot linger over the desktop.

---

## 4. Wayland Protocol Specifics & Pitfalls

### 4.1 Screen Capture & Pixel Normalization

Implemented in [crates/wayloop-capture](crates/wayloop-capture/src/lib.rs):
- **`CaptureBackend` trait**: currently implemented by `WlrScreencopyBackend` (`zwlr-screencopy-v1` v1–v3). Support for `ext-image-copy-capture-v1` and XDG Desktop Portal (`ashpd`) is planned for later stages.
- **v3 Negotiation & Safe SHM Fallback**: `WlrScreencopyBackend` waits for `Event::BufferDone` on v3 frames to pick a supported `wl_shm` format (preventing failures on 10-bit/HDR compositors), handles `WEnum::Unknown` without hanging, validates SHM parameters before allocation, and creates fallback SHM files via exclusive `O_EXCL` (`create_new(true)`) + immediate unlink.
- **Cursor exclusion**: `capture_output(0, target_output, ...)` always passes `overlay_cursor = 0` (`false`) so the pointer never pollutes screenshots or OCR/Lens crops.
- **Pixel normalization ([pixel.rs](crates/wayloop-capture/src/pixel.rs))**: normalizes `Argb8888`, `Xrgb8888`, `Abgr8888`, `Xbgr8888`, `Rgba8888`, and `Bgra8888`, handles row `stride` padding, `y_invert`, and rotated/flipped output transforms (`apply_output_transform`) via checked buffer math and chunked row iteration (`as_chunks::<4>()`), provides direct RAM cropping (`crop_rgba8`), and encodes lossless `RGBA8` PNGs via `image`.
- **Multi-monitor capture (`v1.1.2`)**: `capture_all_outputs()` captures every bound `wl_output` with logical geometry and transform metadata for upright per-output freeze frames in `wayloop-overlay`; `capture_screen()` remains available for standalone `--mode full` grabs.

### 4.2 Wayland Clipboard Ownership & Lifetime

Implemented in [crates/wayloop-clipboard](crates/wayloop-clipboard/src/lib.rs):
- Wayland has no central clipboard store; the daemon owns selections via `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`).
- **Threading model**: `WlClipboardBackend::copy` calls `Options::prepare_copy` synchronously (so protocol/connection errors fail fast and return `ClipboardError`), then spawns a dedicated named OS thread (`"wayloop-clipboard"`) running `prepared.serve()`. Using `std::thread` rather than `tokio::task::spawn_blocking` prevents `wayloop stop` from hanging Tokio runtime shutdown while `serve()` waits for another app to overwrite the clipboard.
- **Generation guard & RAII rollback**: `ClipboardManager` serializes concurrent copies with poison-resilient `copy_lock: Mutex<()>` and tracks active selection IDs in `ClipboardState { next_gen, active_gens }`. A `RollbackGuard` cleans up failed or panicked copy attempts, and `ClearGuard` removes only its own generation ID when an older selection thread exits so it cannot falsely clear `has_clipboard_data` for a newer selection.

### 4.3 Multi-Monitor & Fractional Scaling (HiDPI)

- Core coordinate helpers are implemented in [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs): `CropRect::to_physical(scale_factor)` converts logical pointer coordinates into physical buffer pixels, and `compute_toolbar_position()` clamps the capsule within display bounds.
- [crates/wayloop-overlay/src/state.rs](crates/wayloop-overlay/src/state.rs) creates one `zwlr-layer-shell-v1` surface per `wl_output`, tracks active monitor focus via `wl_pointer::enter`, binds `wp_viewporter` + `wp_fractional_scale_v1` for crisp integer/fractional HiDPI scaling, and uses `zwp-keyboard-shortcuts-inhibit-v1` (configurable via `security.inhibit_shortcuts`).
- On QHD/4K displays, HUD updates (`motion.rs` spring ticks, hover tooltips, sliders) restore and blit only `layout.hud_bounds()` via `copy_pixmap_rect()` + `blit_pixmap_rect_to_shm()` + `wl_surface.damage_buffer`, avoiding full-screen SHM copies per animation frame.

### 4.4 Freeform Lasso Geometry, Selection Modes & Smart Snapping

Implemented in [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs), [crates/wayloop-overlay/src/selection.rs](crates/wayloop-overlay/src/selection.rs), and [crates/wayloop-overlay/src/smart.rs](crates/wayloop-overlay/src/smart.rs):
- `bounding_box_from_points(&[Point])` computes the enclosing `CropRect` from freehand cursor samples; `CropRect::is_valid(min_selection_px)` rejects accidental clicks smaller than `selection.min_selection_px` (default `8` px); `CropRect::apply_padding_and_clamp(lasso_padding, screen)` expands by `selection.lasso_padding` (default `4` px) and clamps to display bounds.
- **7 active modes**: `smart` (pure-CPU Circle-to-Search edge/energy connected-component snap), `rect`, `lasso` (bounding-box crop with Chaikin curve smoothing), `cutout` (freeform alpha-masked PNG), `ellipse`, `rounded`, and `full`, plus `Shift` (aspect/square lock), `Ctrl` (center-out), and `Space` (move) modifiers.

### 4.5 Graphical Backends: `layer-shell` vs `xdg-toplevel`

| Subsystem | Wayland Protocol | Stack / Status | Rationale |
| :--- | :--- | :--- | :--- |
| **Overlay & Capsule** (Implemented — `v1.1.2`) | `zwlr-layer-shell-v1` (`Overlay` layer) | `smithay-client-toolkit` + `tiny-skia` + `fontdue` | CPU-only render, fast startup, 0 MB idle VRAM, no GPU warmup, static `fc-match` fonts (excluding variable fonts), partial SHM HUD blitting, exclusive Esc grab |
| **Result Window** (Planned — Stage 5) | `xdg-toplevel` (`app_id = "wayloop-result"`) | `iced` or `egui` | Text selection, scrolling, Markdown rendering, draggable floating window |

---

## 5. Bilingual Model & Internationalization (i18n)

- **English (`ResolvedLanguage::En`)** is the canonical default language; **Russian (`ResolvedLanguage::Ru`)** is a first-class built-in localization.
- Language is configured via `[general].language = "en" | "ru" | "auto"` (resolved from `LC_ALL` -> `LC_MESSAGES` -> `LANG` when `auto`).
- **No hardcoded user-facing strings**: all CLI descriptions, user-level logs, IPC error responses, and D-Bus notifications must be defined in `Messages` (`EN_MESSAGES` and `RU_MESSAGES`) inside [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs).
- Russian CLI `--help` rendering is configured in `build_cli_command()` ([src/main.rs](src/main.rs)) using `RU_ROOT_HELP_TEMPLATE`, `RU_SUBCOMMAND_HELP_TEMPLATE`, and `.hide_possible_values(true)`.
- Source code comments, docstrings (`///`), and Git commit messages are written strictly in English.

---

## 6. Security Invariants & Safety Contracts

1. **Zero-Panic & `#![forbid(unsafe_code)]`**: Every crate enforces `#![forbid(unsafe_code)]`. `[workspace.lints.clippy]` denies `unwrap_used`, `expect_used`, `panic`, `todo`, and `unimplemented` outside `#[cfg(test)]`.
2. **IPC Socket & Runtime Protection (`0600` + `SO_PEERCRED` + `0700`)**: `get_runtime_dir()` verifies `0700` ownership and non-symlink directory invariants on fallback runtime paths. Daemon's `bind_secure_socket()` refuses to overwrite non-socket paths, creates `$XDG_RUNTIME_DIR/wayloop.sock` with mode `0600`, and verifies every client's UID via `rustix::net::sockopt::socket_peercred` (rustix `1.x`).
3. **Pre-Allocation IPC Limits, Semaphores & Strict Config**: `Config::load()` fails fast on an invalid existing `config.toml` so security flags like `offline_only` cannot silently revert. `SecurityConfig::effective_max_ipc_payload_bytes()` enforces a 1 MB minimum floor, `accept_loop` bounds IPC connections (`MAX_CONCURRENT_IPC_CONNECTIONS = 32`), and `handle_submit_crop` acquires a `crop_semaphore` permit (`MAX_INFLIGHT_CROP_TASKS = 4`) and checks `0 < byte_len <= max_ipc_payload_bytes` **strictly before** allocating `Vec<u8>`. Daemon validates PNG magic (`PNG_MAGIC`) via `is_valid_png_header()`, uses `5s` (`CLIENT_IO_TIMEOUT`) / `10s` (`BINARY_READ_TIMEOUT`) timeouts, and drains in-flight crop tasks on shutdown (`SHUTDOWN_DRAIN_TIMEOUT`).
4. **Atomic File Saving & Path Traversal Protection**: [storage.rs](crates/wayloop-core/src/storage.rs) rejects `/`, `\`, `..`, null bytes, and dot-only filenames (`sanitize_filename`), writes to a `0600` temporary file in `save_dir`, calls `sync_all()`, and atomically publishes via `rustix::fs::renameat_with(..., RenameFlags::NOREPLACE)` (falling back to `fs::hard_link`), preventing TOCTOU overwrites via `_1`, `_2` suffixes.
5. **Dual Watchdog**: `OverlayManager` enforces `SIGTERM` -> `overlay_kill_grace_ms` -> `SIGKILL`, paired with the active 90s `__overlay` inactivity timer and `panic = "abort"`.
6. **URL Validation & Allowlist (Stage 4)**: External URLs returned by providers must be parsed via `url`, restricted to `https://`, and matched against `allowed_domains` before launching a browser; `security.offline_only = true` blocks all network providers.
7. **Log Sterility & Secret Hygiene**: Never log raw PNG bytes, clipboard contents, cookies (`SOCS`), or API keys. Stage 5 API keys will load from Secret Service (`oo7`), env vars, or `0600` token files—never plaintext `config.toml`.

---

## 7. Staged Development Roadmap & Definition of Done

```mermaid
flowchart LR
    S1["Stage 1: Core & Capture (Done - v0.5.0)"] --> S2["Stage 2: Clipboard & Binary IPC (Done - v1.0.2)"]
    S2 --> S3["Stage 3: CPU Overlay, Smart & M3E UI (Done - v1.1.2)"]
    S3 --> S4["Stage 4: Google Lens & Network Security (Next)"]
    S4 --> S5["Stage 5: Result Window, Vision LLM & Local OCR"]
```

- **Stage 1 (`v0.5.0`, Complete)**: Workspace, `#![forbid(unsafe_code)]`, `flock`, `0600` socket + `SO_PEERCRED`, `WlrScreencopyBackend`, pixel normalization, atomic storage, bilingual CLI/i18n.
- **Stage 2 (`v1.0.0`–`v1.0.2`, Complete)**: `wayloop-clipboard` (`wl-clipboard-rs` + generation guard + RAII rollback), binary `SubmitCrop` IPC with pre-allocation bounds, semaphores, and PNG magic check, `tokio::spawn` action isolation with shutdown drain, cached `zbus` 6.x D-Bus notifications, `OverlayManager` lock-safe grace-kill lifecycle, `RENAME_NOREPLACE` atomic storage, `zwlr-screencopy-v1` v3 negotiation, and end-to-end `wayloop capture --mode full --action copy|save`.
- **Stage 3 (`v1.1.2`, Complete)**: `wayloop-overlay` (`smithay-client-toolkit` + `tiny-skia` + `fontdue`), multi-output `zwlr-layer-shell-v1` + `wp_viewporter` + `wp_fractional_scale_v1` + `zwp-keyboard-shortcuts-inhibit-v1`, 7 selection modes including pure-CPU Circle-to-Search smart snapping, Material 3 Expressive floating toolbar & spring motion, 4-tab live settings sheet, 9 Material You presets + Termonet 19-role `colors.toml` loader, partial SHM HUD blitting, `wayloop config init|path`, live daemon config reload, and 90s overlay inactivity watchdog *(optional `landlock` remains planned)*.
- **Stage 4 (Next)**: `wayloop-providers`, `ActionProvider` trait, downscale/EXIF-strip JPEG/WebP upload to Google Lens over `rustls`, HTTPS/allowlist URL validation, `offline_only` enforcement.
- **Stage 5**: `wayloop-result` (`xdg-toplevel` on `iced`/`egui`), Vision LLM SSE streaming, `oo7` Secret Service keys, `ocrs` local OCR, `ashpd` XDG Desktop Portal fallback.

---

## 8. Extension Playbook

### Adding a CLI Flag
1. Add localized help strings to `Messages`, `EN_MESSAGES`, and `RU_MESSAGES` in [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs).
2. Add the argument in [src/main.rs](src/main.rs) and wire its Russian description inside `build_cli_command()`.
3. Add or update help tests (`test_cli_english_help`, `test_cli_russian_help`, `test_cli_russian_capture_subcommand_help`).

### Adding a Configuration Field
1. Add the field with `#[serde(default = "...")]` and update `Default` in [crates/wayloop-core/src/config.rs](crates/wayloop-core/src/config.rs).
2. Add TOML deserialization tests verifying both explicit values and missing-field defaults.

### Adding a Capture Backend
1. Implement `CaptureBackend` (`name(&self) -> &'static str`, `capture_screen(&self) -> CaptureResult<CapturedFrame>`) in [crates/wayloop-capture](crates/wayloop-capture/src/lib.rs).
2. Normalize buffers into `RGBA8` via `normalize_to_rgba8()` and keep `overlay_cursor = false`.

---

## 9. Verification Gate & Git Conventions

Before closing any change, verify all checks pass cleanly:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --no-default-features
```

- Stage only intended files (`git add <files>`); never run `git add .` or `git add -A`.
- Use English Conventional Commits (`feat(<scope>): ...`, `fix(<scope>): ...`, `docs: ...`, `ci: ...`).
- Never push without explicit user instruction.
