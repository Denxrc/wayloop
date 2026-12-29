# Wayloop — Architecture, Security Invariants & Development Guide

[English](ARCHITECTURE.md) | [Русский](ARCHITECTURE.ru.md) · [README](README.md)

> **Notice for contributors and AI agents**: This document is the canonical reference for the **Wayloop** architecture, security invariants, Wayland protocol constraints, internationalization (i18n) rules, and staged roadmap. Statements marked **Implemented (Stage 4 + Local OCR / `v1.3.1`)** describe code currently in the repository; sections marked **Planned (Stage 5)** (plus optional `landlock` sandboxing) specify target designs for upcoming milestones.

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

**Wayloop** is a monolithic, fault-tolerant visual search (*Circle to Search*), screenshot, and Wayland clipboard utility written in Rust. It replaces brittle pipelines of `grim` + `slurp` + `wl-copy` + `cliphist` + `rofi` scripts with a single native binary (`wayloop`).

### Six Architectural Pillars

1. **Single-Gesture UX (No Post-Capture Menus)**:
   - Capture mode and target action (`copy`, `save`, `both`, `ocr`, `lens`) are chosen upfront (via CLI flags, the top floating toolbar capsule, or one-handed mouse wheel controls). Releasing the mouse button immediately dispatches the action and closes the overlay without confirmation dialogs.
2. **RAM-First (Zero Disk Clutter)**:
   - Screen frames, clipboard history (`persist = false` by default), and future network payloads stay strictly in RAM. Disk is touched only on explicit `save` / `both` actions, opt-in `[clipboard].persist = true`, or explicit `wayloop ocr download|install` model storage, always using atomic `0600` writes.
3. **0 MB Idle VRAM & Fast Startup**:
   - `wayloop daemon` runs completely headless (no GUI/GPU contexts). Transient subprocesses (`__overlay`, `__clip`, and `__ocr`) run purely on CPU via `smithay-client-toolkit` + `tiny-skia` / `rten` to avoid GPU driver warmup latency and reclaim 100% of RAM on exit.
4. **Single Binary, Modular Workspace**:
   - Users deploy a single `wayloop` binary, while internal subsystems are isolated in workspace crates (`wayloop-core`, `wayloop-capture`, `wayloop-clipboard`, `wayloop-overlay`, `wayloop-providers`, `wayloop-ocr`, plus planned Stage 5 `wayloop-result`).
5. **Least Privilege & Fault Isolation**:
   - Requires no `root`, SUID, or `/dev/input` access. Global hotkeys live in the Wayland compositor. Background crop actions execute inside isolated `tokio::spawn` tasks so a clipboard/provider error cannot crash the daemon.
6. **Strict Staged Delivery (No Feature Creep)**:
   - Work advances strictly across 5 stages. Dependencies and crates from future stages are not pulled in ahead of time.

---

## 2. Repository & Workspace Structure

### 2.1 Cargo Workspace & Feature Flags

```text
wayloop/
├── Cargo.toml                          # Workspace manifest: rust-version="1.94", edition="2024", resolver="3", forbid(unsafe_code), strict Clippy, trimmed tokio features
├── Cargo.lock
├── .github/workflows/ci.yml            # Multi-arch (x86_64/aarch64) CI + dynamic MSRV job
├── src/
│   ├── main.rs                         # Thin entrypoint: tikv-jemallocator (background_threads), tracing (__ocr stderr route), sync vs Tokio new_current_thread()
│   ├── cli.rs                          # clap definitions and bilingual help builder (build_cli_command)
│   ├── commands.rs                     # Sync/async CLI handlers and fast IPC PNG encoding path
│   ├── ocr_cli.rs                      # `wayloop ocr` model management CLI & `wayloop __ocr` JSON worker
│   ├── daemon.rs                       # Headless daemon facade: DaemonState, flock/socket startup, graceful shutdown & lens/crop/ocr drain
│   ├── daemon/                         # socket.rs, spawner.rs, dispatch.rs, actions.rs, ocr_runner.rs (+ *_test.rs)
│   ├── client.rs                       # Async Unix IPC client (with EPIPE error recovery; sync helpers in wayloop-core::ipc::client)
│   ├── notify.rs                       # Localized D-Bus notifications via zbus (copy, save, both, ocr, error)
│   └── overlay_mgr.rs                  # Unified UiProcessManager, transition lock & background zombie reaper (__overlay & __clip)
└── crates/
    ├── wayloop-core/                   # config/{io,templates/{en,ru}.toml}, i18n/{en,ru}, ipc/client, theme, geometry, storage
    ├── wayloop-capture/                # CaptureBackend, multi-output screencopy, 16x16 tiled transforms, crop, fast/default PNG
    ├── wayloop-clipboard/              # ClipboardHistory (Arc<[u8]>, BufWriter off-mutex persist), eventfd watcher, wl-clipboard-rs
    ├── wayloop-overlay/                # primitives, toolbar/*, state/*, clip_ui/*, smart, motion, text, render
    ├── wayloop-providers/              # Visual search providers, loopback browser trampoline, RGB8 fast-path preprocess
    ├── wayloop-ocr/                    # Pure-Rust PP-OCRv5 engine (rten 0.26, rten-tensor 0.26), DBNet/CTC, homoglyph fix, hardened ureq/rustls downloader
    └── wayloop-result/                 # [Planned — Stage 5] Floating xdg-toplevel window (Vision LLM)
```

*Unit tests for every production module live in a sibling `<name>_test.rs` file (linked via `#[cfg(test)] #[path = "<name>_test.rs"] mod tests;`).*

#### Implemented Cargo Features (`Cargo.toml`)

| Feature | Status | Dependencies | Purpose |
| :--- | :--- | :--- | :--- |
| `default` | Implemented | `["notify", "google-lens", "local-ocr"]` | Standard release build with D-Bus notifications, visual search, and offline local OCR |
| `notify` | Implemented | `dep:zbus` (`zbus` 6.x, `tokio`) | Localized `org.freedesktop.Notifications.Notify` delivery |
| `portal-fallback` | Planned (Stage 5) | `ashpd` | XDG Desktop Portal capture fallback for GNOME/KDE |
| `google-lens` | Implemented | `dep:wayloop-providers` (`url`, `image/jpeg`) | Circle to Search via ephemeral loopback HTTP/1.1 browser trampoline (`Google`, `GoogleLensV3`, `Bing`) |
| `landlock` | Planned (Optional) | `landlock` | Kernel-level sandboxing for `__overlay` without root |
| `ai-window` | Planned (Stage 5) | `wayloop-result`, `iced`/`egui`, `oo7` | Floating result window and Secret Service key storage |
| `local-ocr` | Implemented | `dep:wayloop-ocr` (`rten` 0.26, `rten-tensor` 0.26, `ureq` 3.6, `rustls-rustcrypto`, `sha2`, `serde_yaml_ng`) | Offline pure-Rust OCR (`PP-OCRv5` det/rec, `wayloop __ocr` transient worker, hardened HTTPS model downloader; no `ring` on Linux) |

---

### 2.2 Module Responsibilities & Key Symbols

| File Path | Status | Responsibility | Key Types / Functions |
| :--- | :--- | :--- | :--- |
| [src/main.rs](src/main.rs) | Implemented | Thin binary entrypoint (`tikv-jemallocator`, `tracing` routed to `stderr` for `__ocr`, lenient config load, sync overlay/picker/`__ocr` vs Tokio dispatch) | `main()`, `parse_log_targets()` |
| [src/cli.rs](src/cli.rs) | Implemented | `clap` CLI definitions and bilingual help (`build_cli_command`), `config init\|path`, `clip` & `ocr` subcommands, hidden `__overlay`/`__clip`/`__ocr` entrypoints | `Cli`, `Commands`, `CaptureArgs`, `ClipCommands`, `ConfigCommands`, `OcrCommands`, `OcrWorkerArgs`, `build_cli_command()` |
| [src/commands.rs](src/commands.rs) | Implemented | Sync/async CLI command handlers, standalone `full --action save`, fast IPC PNG path for `copy`/`ocr`/`lens` | `run_command()`, `run_overlay_command()`, `build_submit_crop_message()`, `capture_full_png()` |
| [src/ocr_cli.rs](src/ocr_cli.rs) | Implemented | `wayloop ocr download\|install\|status\|path\|remove` handlers and `wayloop __ocr` bounded `stdin` PNG → `stdout` JSON worker | `is_ocr_worker_invocation()`, `run_ocr_command()`, `run_ocr_worker()`, `run_ocr_worker_from_reader()`, `OcrWorkerResponse`, `OcrWorkerErrorKind` |
| [src/daemon.rs](src/daemon.rs) | Implemented | Daemon facade (`DaemonState`), startup, shutdown drain (`crop_semaphore` + `lens_semaphore` + `ocr_semaphore`), config reload lock | `DaemonState`, `run_daemon()`, `read_config_meta()` |
| `src/daemon/{socket,spawner,dispatch,actions,ocr_runner}.rs` | Implemented | `flock`, `bind_secure_socket()`, `SO_PEERCRED`, subprocess spawning, IPC dispatch (`ReloadConfig` TOCTOU-safe meta), isolated crop/lens/OCR execution, `wayloop __ocr` pipe watchdog (`4 MiB` stdout / `64 KiB` stderr) | `acquire_daemon_lock()`, `check_peer_credentials()`, `bind_secure_socket()`, `OverlaySpawner`, `handle_client()`, `execute_crop_action()`, `SubprocessOcrRunner`, `OcrRunner`, `MAX_INFLIGHT_OCR_TASKS` |
| [src/client.rs](src/client.rs) | Implemented | Async Unix socket IPC client transport (sync helpers delegated to `wayloop-core`) | `send_ipc_request()`, `send_ipc_crop()` |
| [src/notify.rs](src/notify.rs) | Implemented | Gated bilingual D-Bus notifications with cached `zbus::Connection` (reconnect-on-error) and 3s timeout (`DBUS_NOTIFY_TIMEOUT`) | `Notifier` (`notify_saved()`, `notify_copied()`, `notify_both()`, `notify_ocr_copied()`, `notify_ocr_empty()`, `notify_error()`, `format_ocr_preview()`, `format_both_body()`) |
| [src/overlay_mgr.rs](src/overlay_mgr.rs) | Implemented | Unified `UiProcessManager` coordinating `__overlay`/`__clip` slots, transition lock, shutdown guard, background zombie reaper, and `SIGTERM` -> grace -> `SIGKILL` | `UiProcessManager`, `ActiveUiKind`, `UiToggleOutcome`, `OverlayManager`, `OverlayCancelOutcome` |
| [crates/wayloop-core/src/lib.rs](crates/wayloop-core/src/lib.rs) | Implemented | Core crate root and public re-exports | `#![forbid(unsafe_code)]`, re-exports |
| [crates/wayloop-core/src/error.rs](crates/wayloop-core/src/error.rs) | Implemented | Typed core errors (`thiserror`) | `CoreError`, `CoreResult<T>` |
| [crates/wayloop-core/src/config.rs](crates/wayloop-core/src/config.rs) | Implemented | TOML config loader, `WheelMode` + legacy `scroll_switches_action` migration, `ClipboardConfig`, `OcrConfig`, `CaptureAction::{Both,Ocr}`, `NotificationsConfig::on_ocr`, EN/RU templates, atomic `0600` save | `Config::load()`, `Config::save_to_path()`, `write_default_config()`, `WheelMode`, `ClipboardConfig`, `OcrConfig`, `CaptureAction`, `ToolbarConfig`, `SelectionConfig`, `ThemeConfig`, `SecurityConfig`, `ResolvedLanguage` |
| [crates/wayloop-core/src/theme.rs](crates/wayloop-core/src/theme.rs) | Implemented | Material You (M3) 19-role palette engine, 9 presets, seed derivation, Termonet `colors.toml` loader | `MaterialPalette`, `ThemePreset`, `MotionScheme`, `ResolvedTheme`, `derive_m3_palette_from_seed()`, `load_termonet_palette()`, `resolve_theme()` |
| [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs) | Implemented | Logical/physical crop geometry (non-finite/non-positive scale guard), lasso bounding box, toolbar clamping | `Point`, `Dimensions`, `CropRect`, `CropRect::to_physical()`, `bounding_box_from_points()`, `compute_toolbar_position()` |
| [crates/wayloop-core/src/storage.rs](crates/wayloop-core/src/storage.rs) | Implemented | Atomic PNG write (`0600` temp with 64-attempt collision retry + `sync_all` + `renameat_with(..., RenameFlags::NOREPLACE)`), O(1) Gregorian date formatting, path traversal sanitization, `_1` suffixes | `sanitize_filename()`, `SimpleDateTime::from_unix_secs()`, `save_image_atomically()` |
| [crates/wayloop-core/src/ipc.rs](crates/wayloop-core/src/ipc.rs) | Implemented | 4-byte BE length-prefixed JSON frames, shared sync Unix IPC client (`ipc/client.rs` with `EPIPE` error recovery), clipboard/reload messages, private runtime dir, PNG magic check | `IpcMessage`, `IpcResponse`, `DaemonStatus`, `ClipEntryMeta`, `ClipEntryKind`, `exchange_ipc_sync()`, `send_ipc_request_sync()`, `send_ipc_crop_sync()`, `fetch_clip_preview_sync()` |
| [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs) | Implemented | Static `EN_MESSAGES` / `RU_MESSAGES` tables (CLI including `clip`, overlay tooltips, 5-tab settings, picker UI) and Russian `clap` help templates | `Messages`, `get_messages()`, `RU_ROOT_HELP_TEMPLATE`, `RU_SUBCOMMAND_HELP_TEMPLATE` |
| [crates/wayloop-capture/src/lib.rs](crates/wayloop-capture/src/lib.rs) | Implemented | Capture crate root, multi-output frame structs, backend trait | `CapturedFrame`, `CapturedOutput`, `CaptureBackend` |
| [crates/wayloop-capture/src/error.rs](crates/wayloop-capture/src/error.rs) | Implemented | Typed capture errors | `CaptureError`, `CaptureResult<T>` |
| [crates/wayloop-capture/src/pixel.rs](crates/wayloop-capture/src/pixel.rs) | Implemented | `wl_shm` pixel format normalization (`y_invert`, stride), upright transforms, cropping, PNG encoding | `OutputTransform`, `ShmPixelFormat`, `normalize_to_rgba8()`, `apply_output_transform()`, `crop_rgba8()`, `encode_to_png()` |
| [crates/wayloop-capture/src/wlr_screencopy.rs](crates/wayloop-capture/src/wlr_screencopy.rs) | Implemented | `zwlr-screencopy-v1` single & multi-output capture (`overlay_cursor = 0`) | `WlrScreencopyBackend`, `capture_all_outputs()` |
| [crates/wayloop-clipboard/src/lib.rs](crates/wayloop-clipboard/src/lib.rs) | Implemented | Persistent Wayland clipboard via `wl-clipboard-rs` on dedicated OS threads, generation guard, history integration, loopback suppression | `ClipboardPayload`, `ClipboardBackend`, `WlClipboardBackend`, `ClipboardManager` (`history()`, `select_from_history()`, `clear_clipboard()`) |
| [crates/wayloop-clipboard/src/history.rs](crates/wayloop-clipboard/src/history.rs) | Implemented | Thread-safe RAM-first clipboard history (`Arc<[u8]>` payloads), off-mutex `BufWriter` persistence guarded by monotonic `persist_seq` (`0600` `WLCH\x01`, 64-attempt temp retry), lock-free `entry_count`, FNV-1a dedup, pin protection, PNG IHDR/thumbnails | `ClipboardHistory`, `HistoryEntry`, `ClipListSnapshot` |
| [crates/wayloop-clipboard/src/watcher.rs](crates/wayloop-clipboard/src/watcher.rs) | Implemented | Native Wayland watcher (`ext-data-control-v1` → `zwlr-data-control-v1`), zero-idle-wakeup `eventfd` + `poll`, bounded fd read, `OfferProxy::destroy()`, `PrimarySelection` clear isolation, internal marker + password-manager filter | `spawn_clipboard_watcher()`, `INTERNAL_MARKER_MIME`, `should_ignore_offer()`, `select_best_mime()` |
| [crates/wayloop-clipboard/src/error.rs](crates/wayloop-clipboard/src/error.rs) | Implemented | Typed clipboard errors | `ClipboardError`, `ClipboardResult<T>` |
| [crates/wayloop-overlay/src/lib.rs](crates/wayloop-overlay/src/lib.rs) | Implemented | Overlay crate root, options, outcomes, and entry points for overlay and clipboard picker | `OverlayOptions`, `OverlayOutcome`, `ClipPickerOptions`, `run_overlay()`, `run_clip_picker()` |
| [crates/wayloop-overlay/src/state.rs](crates/wayloop-overlay/src/state.rs) | Implemented | SCTK `calloop` event loop (`state/{render_loop,settings,input,wayland}.rs`), multi-output layer-shell, `wp_viewporter`, `wp_fractional_scale_v1`, shortcut inhibit, dynamic `WatchdogStatus` (`0` = disabled), `AccentHex` `Esc` rollback, cached `ToolbarLayout` & `smart_rect` | `OverlayState`, `WatchdogStatus`, `request_animated_cancel()`, `CLOSE_ANIM_MAX_DURATION` |
| [crates/wayloop-overlay/src/render.rs](crates/wayloop-overlay/src/render.rs) | Implemented | `tiny-skia` single-pass fused dimmed/clean frame baking, selection compositing, partial SHM rect blit with independent `src`/`dst` strides | `SelectionStyle`, `bake_dimmed_pixmap()`, `compose_selection_frame_mut()`, `copy_pixmap_rect_mut()`, `blit_pixmap_rect_to_shm()` |
| [crates/wayloop-overlay/src/selection.rs](crates/wayloop-overlay/src/selection.rs) | Implemented | Interactive selection gestures, modifiers, Chaikin curve smoothing, alpha mask cropping (`Cutout` `len < 3` guard) | `InputModifiers`, `LogicalRect`, `ActiveGesture`, `smooth_curve_points()`, `extract_masked_crop()` |
| [crates/wayloop-overlay/src/smart.rs](crates/wayloop-overlay/src/smart.rs) | Implemented | Pure-CPU Circle-to-Search smart snapping (median background + p75 MAD + L1 threshold on downsampled grid with outward expansion) | `SmartSelectionResult`, `analyze_smart_selection()` |
| [crates/wayloop-overlay/src/motion.rs](crates/wayloop-overlay/src/motion.rs) | Implemented | Pure-Rust Material 3 Expressive spring physics (`expressive` / `standard` / `off`), critically damped dismiss springs | `SpringValue`, `SwitchId` (`COUNT = 10`), `dismiss_params()`, `UiMotionState` |
| [crates/wayloop-overlay/src/text.rs](crates/wayloop-overlay/src/text.rs) | Implemented | Static `fc-match` + `fontdue` CPU text renderer (variable fonts excluded, kerning, glyph cache) | `TextRenderer` |
| [crates/wayloop-overlay/src/primitives.rs](crates/wayloop-overlay/src/primitives.rs) | Implemented | Shared `tiny-skia` rounded-rect/rect/stroke drawing primitives reused by `toolbar` and `clip_ui` | `UiRect`, `fill_rounded_rect()`, `stroke_rounded_rect()` |
| [crates/wayloop-overlay/src/toolbar.rs](crates/wayloop-overlay/src/toolbar.rs) | Implemented | Facade (`toolbar/{types,layout,draw_capsule,draw_settings,icons}.rs`): M3E floating toolbar capsule, off-screen slide offsets, 5-tab live settings sheet, `WheelMode`, `Both` icon, sliders, tooltips | `SettingsTab`, `SliderKind`, `WheelTarget`, `ToolbarLayout`, `resolve_wheel_target()`, `draw_toolbar_capsule_mut()`, `draw_settings_panel_mut()` |
| [crates/wayloop-overlay/src/clip_ui.rs](crates/wayloop-overlay/src/clip_ui.rs) | Implemented | Facade (`clip_ui/{ipc,controller,layout,render,wayland}.rs`): opaque CPU M3E `layer-shell` picker, cached filtered indices, O(1) `entry_index`, auto-expiring clear-confirm timer, PNG thumbnails, reused SHM `Buffer` | `ClipPickerController`, `render_clip_picker_mut()`, `run_clip_picker()` |
| [crates/wayloop-overlay/src/error.rs](crates/wayloop-overlay/src/error.rs) | Implemented | Typed overlay errors | `OverlayError`, `OverlayResult<T>` |
| `crates/wayloop-providers/src/lib.rs` | Implemented | Visual search orchestration, RAM PNG→JPEG/PNG preprocessing (`64 MP` cap, `#FFFFFF` flatten), strict HTTPS/bare-host allowlist + `AllowlistHint`, `/dev/urandom` token, concurrent `xdg-open` launcher, hardened loopback HTTP/1.1 trampoline (`Connection: close`, `form-action https:`, `2s` `/ack/` & `/fail/` grace) | `VisualSearchProvider`, `BrowserLauncher`, `XdgOpenLauncher`, `ProviderError`, `AllowlistHint`, `PreparedImage`, `start_trampoline` |
| `crates/wayloop-ocr/src/{lib,manifest,download,preprocess,detect,recognize,postprocess,engine,error}.rs` | Implemented | Pure-Rust PP-OCRv5 engine on `rten 0.26` (`rten-tensor 0.26`), pinned commit SHAs & SHA-256 manifest, `ureq 3.6` + `rustls-rustcrypto` + `platform-verifier` + `webpki-roots` HTTPS downloader (`flock`, `0700`/`0600`), DBNet detection + CTC greedy decode, mixed-script homoglyph normalization | `OcrEngine`, `OcrOutput`, `PPOCR_V5_CYRILLIC`, `HttpModelTransport`, `download_models()`, `install_from_dir()`, `inspect_models()`, `remove_models()`, `detect_text_boxes()`, `recognize_line()`, `normalize_mixed_script_homoglyphs()`, `OcrError` |
| `crates/wayloop-result/src/lib.rs` | Planned (Stage 5) | Floating `xdg-toplevel` window for Vision LLM streaming | `ResultWindow` |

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
        D_Clip["ClipboardManager + History + Watcher"]
        D_Spawn["Isolated Workers (tokio::spawn / spawn_blocking)"]
        D_Notify["D-Bus Notifications (zbus)"]
        D_OMgr["UiProcessManager (mutual excl. / SIGTERM -> SIGKILL)"]

        D_Lock --> D_Sock --> D_Auth --> D_Spawn
        D_Spawn --> D_Clip
        D_Spawn --> D_Notify
        D_Auth --> D_OMgr
    end

    subgraph CLIProcess ["wayloop capture / wayloop clip (Implemented — CLI Triggers)"]
        C_Args["Parse CLI Flags (--mode, --action, --no-toolbar, clip *)"]
        C_Full["Full-Screen Save / Copy / Both"]
        C_Send["Send TriggerCapture / OpenClipboardPicker / Clip*"]
        C_Args --> C_Full
        C_Args --> C_Send
    end

    subgraph OProcess ["wayloop __overlay (Implemented — Transient CPU Capture Process)"]
        O_Cap["Freeze-Frame All Outputs (zwlr-screencopy-v1)"]
        O_SCTK["Layer-Shell + Viewporter + Shortcut Inhibit"]
        O_HUD["CPU Render M3E Toolbar, Off-Screen Motion, 5-Tab Settings & 7 Modes"]
        O_Crop["Crop / Mask / Smart Snap in RAM"]
        O_IPC["Send SubmitCrop + Raw PNG / ReloadConfig (sync)"]
        O_Exit["exit(0) -> 100% RAM Reclaimed"]

        O_Cap --> O_SCTK --> O_HUD --> O_Crop --> O_IPC --> O_Exit
    end

    subgraph ClipProcess ["wayloop __clip (Implemented — Transient CPU Picker Process)"]
        P_SCTK["Layer-Shell Opaque M3E Card (transparent backdrop)"]
        P_UI["UTF-8 Search, Filters, PNG Thumbnails, Pin/Delete/Clear"]
        P_IPC["ClipList / ClipGetPreview / ClipSelect / Clip*"]
        P_Exit["exit(0) -> 100% RAM Reclaimed"]

        P_SCTK --> P_UI --> P_IPC --> P_Exit
    end

    subgraph OcrProcess ["wayloop __ocr (Implemented — Transient CPU OCR Worker)"]
        W_In["Read bounded PNG from stdin"]
        W_Run["OcrEngine::load + rten 0.26 PP-OCRv5 Det/Rec"]
        W_Out["Write single-line JSON OcrWorkerResponse on stdout (logs on stderr)"]
        W_Exit["exit(0) -> 0 MB Idle RAM / VRAM"]

        W_In --> W_Run --> W_Out --> W_Exit
    end

    subgraph RProcess ["wayloop __result (Planned Stage 5 — Result Window)"]
        R_Top["Floating xdg-toplevel (app_id: wayloop-result)"]
        R_Stream["SSE LLM Streaming"]
        R_Top --> R_Stream
    end

    C_Send -- "Unix Socket" --> D_Sock
    C_Full -- "SubmitCrop + PNG (copy / both / ocr / lens)" --> D_Sock
    D_OMgr -- "Spawns via current_exe()" --> OProcess
    D_OMgr -- "Spawns via current_exe()" --> ClipProcess
    D_Spawn -- "Spawns via current_exe() + stdin PNG" --> OcrProcess
    O_IPC -- "4-byte len + JSON + PNG" --> D_Sock
    P_IPC -- "Unix Socket IPC" --> D_Sock
    D_Spawn -. "Spawns for LLM [Stage 5]" .-> RProcess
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

    Alloc --> Route["Dispatch: Status/Stop, TriggerCapture, SubmitCrop, OpenClipboardPicker, Clip*, ReloadConfig (disk IO via spawn_blocking)"]
    Reject --> Loop
    ErrLimit --> Loop
    Route --> Loop
```

---

### 3.3 Capture, Overlay & Clipboard Picker Lifecycles

Implemented in `v1.3.1` (allocator: `tikv-jemallocator` with `background_threads`; async runtime: single-threaded Tokio `new_current_thread()` with blocking disk/clipboard IO offloaded via `spawn_blocking`):
- `wayloop capture --mode full --action save` captures the first `wl_output` directly via `WlrScreencopyBackend` inside `tokio::task::spawn_blocking`, saves atomically without requiring the daemon, and dispatches `Notifier::notify_saved`.
- `wayloop capture --mode full --action copy|both|ocr|lens` captures via `WlrScreencopyBackend` inside `tokio::task::spawn_blocking`, validates dimensions and payload limits (`build_submit_crop_message`), and sends `IpcMessage::SubmitCrop` + raw PNG bytes to the daemon (`send_ipc_crop`). For `CaptureAction::Both`, a single `spawn_blocking` worker saves by slice and moves the PNG buffer into `ClipboardManager::copy_png()` with independent partial-failure handling and a combined `Notifier::notify_both` notification.
- Any interactive `wayloop capture` invocation sends `IpcMessage::TriggerCapture` to the daemon: `UiProcessManager::toggle_or_spawn(ActiveUiKind::Overlay, ...)` atomically toggles/cancels an active overlay (`SIGTERM` -> grace -> `SIGKILL`, returning `"overlay_cancelled"`), or closes any active clipboard picker and spawns `wayloop __overlay` via `std::env::current_exe()` (skipping spawn once shutting down).
- Inside `__overlay`, `capture_all_outputs()` freezes all connected outputs, `zwlr-layer-shell-v1` + `wp_viewporter` + `wp_fractional_scale_v1` display upright HiDPI surfaces, `zwp-keyboard-shortcuts-inhibit-v1` captures compositor shortcuts (when enabled), the floating toolbar slides fully off-screen on open, selection drag, and animated cancel (`Esc` / `✕` / plain `RMB`), one-handed mouse wheel controls switch primary/secondary capsule groups (`wheel_mode`, `RMB+wheel`, `BTN_MIDDLE`, `Shift+wheel`), and saving in the **5-tab live settings sheet** writes `config.toml` atomically (`0600`) and sends `IpcMessage::ReloadConfig`.
- `wayloop clip [open]` sends `IpcMessage::OpenClipboardPicker`: `UiProcessManager::toggle_or_spawn(ActiveUiKind::ClipPicker, ...)` toggles off an active picker or cancels any active `__overlay` before spawning `wayloop __clip` via `std::env::current_exe()`. The picker fetches history (`ClipList`) and PNG thumbnails (`ClipGetPreview`), renders an opaque M3E card over a transparent backdrop with reused SHM `Buffer`, and exits immediately on selection (`ClipSelect`) or dismiss.
- Action `ocr` (`local-ocr` feature) acquires an `ocr_semaphore` permit (`MAX_INFLIGHT_OCR_TASKS = 2`) and drops `crop_permit` immediately so slow inference cannot starve `copy`/`save`/`both`. `SubprocessOcrRunner` spawns `wayloop __ocr` with an explicit CLI config snapshot (`--models-dir`, `--max-side-len`, `--min-confidence`, `--fix-homoglyphs`, `--max-input-bytes`), pipes raw PNG bytes to `stdin`, concurrently reads bounded `stdout` (`4 MiB`) and drains `stderr` (`64 KiB` retained) under `[ocr].timeout_secs` + `SIGTERM -> SIGKILL` watchdog, copies recognized UTF-8 text via `ClipboardManager::copy_text` (`spawn_blocking`), and dispatches `Notifier::notify_ocr_copied` / `notify_ocr_empty` (in live smoke testing across 4 fixtures, `wayloop __ocr` completed in `46–184 ms` cold start with `69.5 MB` peak RSS in spike and clean JSON output even under `RUST_LOG=debug` and malformed `config.toml`).
- Action `lens` is routed through `wayloop-providers` (`google-lens` feature) using an isolated `lens_semaphore` (`4` concurrent sessions; `crop_permit` is released after preprocessing). Action `ai` remains reserved for Stage 5.

---

### 3.4 Dual Watchdog & Screen-Freeze Prevention

Because full-screen surfaces use `KeyboardInteractivity::Exclusive` on the `Overlay` layer, any hang would lock user input. Two independent watchdogs prevent permanent lockups:

1. **Daemon-Side Toggle Watchdog (`UiProcessManager`, Implemented in [src/overlay_mgr.rs](src/overlay_mgr.rs))**:
   - `UiProcessManager` coordinates both `__overlay` and `__clip` slots under a single `transition_lock` with a `shutting_down` guard and background zombie reaper. On toggle, mutual exclusion, or daemon shutdown, `OverlayManager::cancel_active(grace_ms)` sends `SIGTERM` via `rustix::process::kill_process`, awaits exit up to `security.overlay_kill_grace_ms` (default `200` ms), and escalates to `SIGKILL` + `wait()` to prevent zombie processes.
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
- **Multi-monitor capture (`v1.3.1`)**: `capture_all_outputs()` captures every bound `wl_output` with logical geometry and transform metadata for upright per-output freeze frames in `wayloop-overlay`; `pixel.rs` applies 16×16 tiled 90°/270° transforms and provides `encode_to_png_fast()` for transient IPC `copy`/`lens` payloads while `capture_screen()` remains available for standalone `--mode full` grabs.

### 4.2 Wayland Clipboard Ownership, History & Native Watcher

Implemented in [crates/wayloop-clipboard](crates/wayloop-clipboard/src/lib.rs):
- Wayland has no central clipboard store; the daemon owns selections via `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`).
- **Threading model**: `WlClipboardBackend::copy` calls `Options::prepare_copy_multi` synchronously (attaching `INTERNAL_MARKER_MIME` alongside the primary MIME so protocol/connection errors fail fast and return `ClipboardError`), then spawns a dedicated named OS thread (`"wayloop-clipboard"`) running `prepared.serve()`. Using `std::thread` rather than `tokio::task::spawn_blocking` prevents `wayloop stop` from hanging Tokio runtime shutdown while `serve()` waits for another app to overwrite the clipboard.
- **Generation guard & RAII rollback**: `ClipboardManager` serializes concurrent copies with poison-resilient `copy_lock: Mutex<()>` and tracks active selection IDs in `ClipboardState { next_gen, active_gens }`. A `RollbackGuard` cleans up failed or panicked copy attempts, and `ClearGuard` removes only its own generation ID when an older selection thread exits so it cannot falsely clear `has_clipboard_data` for a newer selection.
- **Native watcher ([watcher.rs](crates/wayloop-clipboard/src/watcher.rs))**: runs on a dedicated OS thread preferring `ext-data-control-v1` with automatic `zwlr-data-control-v1` fallback, non-blocking `poll`, bounded pipe reads (`read_fd_bounded`), MIME priority selection, and password-manager filtering (`x-kde-passwordManagerHint` plus configured `ignore_mime_types`).
- **History store ([history.rs](crates/wayloop-clipboard/src/history.rs))**: `ClipboardHistory` keeps entries **in RAM by default** (`persist = false`), suppresses self-originated watcher loopbacks (`WATCHER_SUPPRESS_TTL`), deduplicates via FNV-1a hash, protects pinned entries during count/memory eviction, parses PNG IHDR dimensions and generates downscaled thumbnails outside the mutex, and optionally persists atomically with mode `0600` (`WLCH\x01`).

### 4.3 Multi-Monitor & Fractional Scaling (HiDPI)

- Core coordinate helpers are implemented in [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs): `CropRect::to_physical(scale_factor)` converts logical pointer coordinates into physical buffer pixels (falling back to `1.0` for non-positive or non-finite values), and `compute_toolbar_position()` clamps the capsule within display bounds.
- [crates/wayloop-overlay/src/state.rs](crates/wayloop-overlay/src/state.rs) creates one `zwlr-layer-shell-v1` surface per `wl_output`, tracks active monitor focus via `wl_pointer::enter`, binds `wp_viewporter` + `wp_fractional_scale_v1` for crisp integer/fractional HiDPI scaling, and uses `zwp-keyboard-shortcuts-inhibit-v1` (configurable via `security.inhibit_shortcuts`).
- `bake_dimmed_pixmap()` fuses straight-to-premultiplied conversion and black `SourceOver` dimming into a single CPU pass (`−15.5%` 4K release frame time). On QHD/4K displays, HUD updates (off-screen slide animations, hover tooltips, sliders) restore and blit only the edge-to-edge `layout.hud_bounds()` via `copy_pixmap_rect_mut()` (with independent `src`/`dst` row strides) + `blit_pixmap_rect_to_shm()` + `wl_surface.damage_buffer`.

### 4.4 Freeform Lasso Geometry, Selection Modes & Smart Snapping

Implemented in [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs), [crates/wayloop-overlay/src/selection.rs](crates/wayloop-overlay/src/selection.rs), and [crates/wayloop-overlay/src/smart.rs](crates/wayloop-overlay/src/smart.rs):
- `bounding_box_from_points(&[Point])` computes the enclosing `CropRect` from freehand cursor samples; `CropRect::is_valid(min_selection_px)` rejects accidental clicks smaller than `selection.min_selection_px` (default `8` px); `CropRect::apply_padding_and_clamp(lasso_padding, screen)` expands by `selection.lasso_padding` (default `4` px) and clamps to display bounds.
- **7 active modes**: `smart` (pure-CPU Circle-to-Search edge/energy connected-component snap), `rect`, `lasso` (bounding-box crop with Chaikin curve smoothing), `cutout` (freeform alpha-masked PNG; rejects degenerate gestures with `< 3` points), `ellipse`, `rounded`, and `full`, plus `Shift` (aspect/square lock), `Ctrl` (center-out), and `Space` (move) modifiers.

### 4.5 Graphical Backends: `layer-shell` vs `xdg-toplevel`

| Subsystem | Wayland Protocol | Stack / Status | Rationale |
| :--- | :--- | :--- | :--- |
| **Overlay & Capsule** (Implemented — `v1.3.1`) | `zwlr-layer-shell-v1` (`Overlay` layer) | `smithay-client-toolkit` + `tiny-skia` + `fontdue` | CPU-only render, fast startup, 0 MB idle VRAM, fused dimming, off-screen slide animation, partial SHM HUD blitting, exclusive Esc grab |
| **Clipboard Picker (`__clip`)** (Implemented — `v1.3.1`) | `zwlr-layer-shell-v1` (`Overlay` layer) | `smithay-client-toolkit` + `tiny-skia` + `fontdue` | Opaque M3E card with transparent backdrop, reused SHM `Buffer`, UTF-8 search, filters, PNG thumbnails, zero idle VRAM |
| **Result Window** (Planned — Stage 5) | `xdg-toplevel` (`app_id = "wayloop-result"`) | `iced` or `egui` | Text selection, scrolling, Markdown rendering, draggable floating window |

---

## 5. Bilingual Model & Internationalization (i18n)

- **English (`ResolvedLanguage::En`)** is the canonical default language; **Russian (`ResolvedLanguage::Ru`)** is a first-class built-in localization.
- Language is configured via `[general].language = "en" | "ru" | "auto"` (resolved from `LC_ALL` -> `LC_MESSAGES` -> `LANG` when `auto`).
- **No hardcoded user-facing strings**: all CLI descriptions, user-level logs, IPC error responses, and D-Bus notifications must be defined in `Messages` (`EN_MESSAGES` and `RU_MESSAGES`) inside [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs).
- Russian CLI `--help` rendering is configured in `build_cli_command()` ([src/cli.rs](src/cli.rs)) using `RU_ROOT_HELP_TEMPLATE`, `RU_SUBCOMMAND_HELP_TEMPLATE`, and `.hide_possible_values(true)`.
- Source code comments, docstrings (`///`), and Git commit messages are written strictly in English.

---

## 6. Security Invariants & Safety Contracts

1. **Zero-Panic, `#![forbid(unsafe_code)]` & Isolated Tests**: Every crate enforces `#![forbid(unsafe_code)]`. `[workspace.lints.clippy]` denies `unwrap_used`, `expect_used`, `panic`, `todo`, and `unimplemented` outside sibling `*_test.rs` files (`#![allow(...)]` is restricted strictly to `*_test.rs`).
2. **IPC Socket & Runtime Protection (`0600` + `SO_PEERCRED` + `0700`)**: `get_runtime_dir()` verifies `0700` ownership and non-symlink directory invariants on fallback runtime paths. Daemon's `bind_secure_socket()` refuses to overwrite non-socket paths, creates `$XDG_RUNTIME_DIR/wayloop.sock` with mode `0600`, and verifies every client's UID via `rustix::net::sockopt::socket_peercred` (rustix `1.x`).
3. **Pre-Allocation IPC Limits, Semaphores, Async Offload & Strict Config**: `Config::load()` (via `load_from_path_or_default()` using `Path::try_exists()`) fails fast on invalid or unreadable `config.toml` at startup; during live crop execution, `execute_crop_action()` checks `(mtime, len)` under `config_reload_lock` and retains the last-known-good `state.current_config()` on parse or permission errors (never reverting to `Config::default()` or disabling `offline_only`). `SecurityConfig::effective_max_ipc_payload_bytes()` enforces a 1 MB minimum floor, `accept_loop` bounds IPC connections (`MAX_CONCURRENT_IPC_CONNECTIONS = 32`), `UiProcessManager` serializes `__overlay`/`__clip` transitions with a `shutting_down` guard and background zombie reaper, and `handle_submit_crop` acquires a `crop_semaphore` permit (`MAX_INFLIGHT_CROP_TASKS = 4`) and checks `0 < byte_len <= max_ipc_payload_bytes` **strictly before** allocating `Vec<u8>`. All blocking disk IO / `fsync` in `ClipList`, `ClipDelete`, `ClipSetPin`, `ClipClear`, and `ReloadConfig` executes inside `tokio::task::spawn_blocking` (with `ClipboardHistory` flushing via `BufWriter` under a monotonic `persist_seq` sequence guard). On shutdown, the daemon drains `crop_semaphore`, `lens_semaphore`, and `ocr_semaphore` within `SHUTDOWN_DRAIN_TIMEOUT`.
4. **Atomic File Saving & Path Traversal Protection**: [storage.rs](crates/wayloop-core/src/storage.rs) rejects `/`, `\`, `..`, null bytes, and dot-only filenames (`sanitize_filename`), uses O(1) Howard Hinnant Gregorian date conversion (`SimpleDateTime::from_unix_secs`, preventing hangs on extreme timestamps), writes to a `0600` temporary file in `save_dir`, calls `sync_all()`, and atomically publishes via `rustix::fs::renameat_with(..., RenameFlags::NOREPLACE)` (falling back to `fs::hard_link`), preventing TOCTOU overwrites via `_1`, `_2` suffixes.
5. **Clipboard Privacy & Bounded Persistence**: `ClipboardHistory` defaults to **RAM-only** (`persist = false`). Opt-in persistence writes atomically with mode `0600` (`WLCH\x01`) and enforces magic, kind, UTF-8, PNG header, and size bounds on load. The native watcher filters password-manager hints (`x-kde-passwordManagerHint` and `ignore_mime_types`).
6. **Dual Watchdog**: `OverlayManager` enforces mutual exclusion and `SIGTERM` -> `overlay_kill_grace_ms` -> `SIGKILL` for both `__overlay` and `__clip`, paired with the active 90s `__overlay` inactivity timer and `panic = "abort"`.
7. **URL Validation & Loopback Trampoline Security (Implemented — Stage 4)**: Visual search targets are parsed via `url`, restricted to `https://` with no embedded userinfo, and matched strictly against normalized bare hostnames in `[providers.google_lens].allowed_domains` (`www.` is mandatory for `www.google.com` and `www.bing.com`), emitting localized `AllowlistHint` diagnostics for common manual config errors. The ephemeral trampoline binds strictly to `127.0.0.1:0` with a 128-bit `/dev/urandom` token (constant-time compare), `Connection: close` on every response, `Referrer-Policy: no-referrer`, `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`, `Content-Security-Policy: ... form-action https:`, a `64 MP` pre-decode cap, and immediate RAM buffer drop after serving `/i/<token>`. `security.offline_only = true` blocks visual search before binding or launching the browser.
8. **Local OCR Model Integrity, Downloader & Worker Isolation (Implemented)**: `wayloop-ocr` pins upstream Hugging Face commit SHAs and SHA-256 digests in `PPOCR_V5_CYRILLIC` (`PP-OCRv5_mobile_det_onnx` 4.83 MB + `cyrillic_PP-OCRv5_mobile_rec_onnx` 8.05 MB, ~12.9 MB total, Apache-2.0). `resolve_file_url()` enforces `https://` mirrors without whitespace, query strings, fragments, or embedded userinfo. `HttpModelTransport` uses pure-Rust `ureq 3.6` + `rustls-rustcrypto` + `platform-verifier` + `webpki-roots` fallback (no `ring` linked on Linux), respects `security.offline_only`, acquires an exclusive `flock` lockfile, creates directories with `0700` and artifacts atomically with `0600`, caps `--skip-verify` custom ONNX files at `64 MiB` (`1 MiB` YAML), and isolates inference inside `wayloop __ocr` with `tracing` routed to `stderr` before `init()`, `stdin` capped at `max_ipc_payload_mb`, `4 MiB` stdout / `64 KiB` stderr bounds, and `SIGTERM -> SIGKILL` cancellation on timeout or shutdown.
9. **Log Sterility & Secret Hygiene**: Never log raw PNG bytes, recognized OCR text, clipboard contents, cookies (`SOCS`), presigned/mirror URL query/userinfo tokens (`sanitize_url_for_error`), or API keys. Stage 5 API keys will load from Secret Service (`oo7`), env vars, or `0600` token files—never plaintext `config.toml`.

---

## 7. Staged Development Roadmap & Definition of Done

```mermaid
flowchart LR
    S1["Stage 1: Core & Capture (v0.5.0)"] --> S2["Stage 2: Clipboard & IPC (v1.0.2)"]
    S2 --> S3["Stage 3: CPU Overlay & M3E UI (v1.1.2)"]
    S3 --> S35["v1.2.0: Clip Manager, Motion, Both"]
    S35 --> S4["Stage 4: Circle to Search (Complete)"]
    S4 --> S45["Local OCR: rten 0.26 + PP-OCRv5 (Complete)"]
    S45 --> S5["Stage 5: Result Window, Vision LLM & Portal (Next)"]
```

- **Stage 1 (`v0.5.0`, Complete)**: Workspace, `#![forbid(unsafe_code)]`, `flock`, `0600` socket + `SO_PEERCRED`, `WlrScreencopyBackend`, pixel normalization, atomic storage, bilingual CLI/i18n.
- **Stage 2 (`v1.0.0`–`v1.0.2`, Complete)**: `wayloop-clipboard` (`wl-clipboard-rs` + generation guard + RAII rollback), binary `SubmitCrop` IPC with pre-allocation bounds, semaphores, and PNG magic check, `tokio::spawn` action isolation with shutdown drain, cached `zbus` 6.x D-Bus notifications, `OverlayManager` lock-safe grace-kill lifecycle, `RENAME_NOREPLACE` atomic storage, `zwlr-screencopy-v1` v3 negotiation, and end-to-end `wayloop capture --mode full --action copy|save`.
- **Stage 3 (`v1.1.2`, Complete)**: `wayloop-overlay` (`smithay-client-toolkit` + `tiny-skia` + `fontdue`), multi-output `zwlr-layer-shell-v1` + `wp_viewporter` + `wp_fractional_scale_v1` + `zwp-keyboard-shortcuts-inhibit-v1`, 7 selection modes including pure-CPU Circle-to-Search smart snapping, Material 3 Expressive floating toolbar & spring motion, 4-tab live settings sheet, 9 Material You presets + Termonet 19-role `colors.toml` loader, partial SHM HUD blitting, `wayloop config init|path`, live daemon config reload, and 90s overlay inactivity watchdog *(optional `landlock` remains planned)*.
- **Clipboard Manager, Controls & Hardening (`v1.2.0`, Complete)**: `ClipboardHistory` (RAM-only default + opt-in `0600` `WLCH\x01`), native `ext/wlr-data-control` watcher, opaque CPU M3E picker (`wayloop __clip` / `wayloop clip`), 5-tab settings sheet, full off-screen toolbar animations, combined `both` action, configurable one-handed `WheelMode`, single-pass fused `bake_dimmed_pixmap`, O(1) `SimpleDateTime::from_unix_secs`, `spawn_blocking` daemon IO offload, trimmed `tokio` features, sibling `*_test.rs` test separation (`187` tests), dynamic CI `msrv` job, and `Terminal-Clean` documentation.
- **Stage 4 (Complete)**: `wayloop-providers` (optional `google-lens` feature, default on), zero-API-key loopback HTTP/1.1 browser trampoline (`127.0.0.1:0`, `/dev/urandom` token, `Connection: close`, `form-action https:`, `2s` `/ack/` & `/fail/` grace window), `VisualSearchEngine` (`google` / `google-lens-v3` / `bing` via `FileReader.readAsDataURL`), RAM PNG→JPEG/PNG preprocessing (`64 MP` cap, `#FFFFFF` alpha flatten, EXIF stripped), strict HTTPS bare-host `allowed_domains` validation with actionable EN/RU `AllowlistHint` diagnostics, concurrent `xdg-open` monitoring inside `tokio::select!`, isolated `lens_semaphore` (`4` slots) in `daemon.rs`, `wayloop capture --mode full --action lens`, and overlay `System` tab engine selector with engine-aware tooltips.
- **Local Pure-Rust OCR (Complete)**: `crates/wayloop-ocr` (optional `local-ocr` feature, default on), `rten 0.26` (`rten-tensor 0.26`) running pinned PaddleOCR **PP-OCRv5** mobile detection (`4.83 MB`) + Cyrillic/Latin recognition (`8.05 MB`, ~12.9 MB total, Apache-2.0, mixed RU+EN incl. `ё`/`й`), DBNet box unclipping + line grouping + greedy CTC decoding + homoglyph normalization, pure-Rust HTTPS downloader (`ureq 3.6`, `rustls-rustcrypto`, `platform-verifier`, `webpki-roots`, `sha2`, `flock`, `0700`/`0600`, no `ring` on Linux), `wayloop ocr download|install|status|path|remove` CLI, transient `wayloop __ocr` worker (`stdin` PNG, `stdout` JSON `OcrWorkerResponse`, `stderr` tracing, `MAX_INFLIGHT_OCR_TASKS = 2`, `4 MiB`/`64 KiB` pipe bounds, `SIGTERM -> SIGKILL` watchdog), `wayloop capture --action ocr` (interactive & `--mode full`), `[ocr]` config table, `notifications.on_ocr`, default `toolbar.actions` with `"ocr"`, and MSRV bumped to **`Rust 1.94`** (`358` unit tests across workspace).
- **Stage 5 (Next)**: `wayloop-result` (`xdg-toplevel` on `iced`/`egui`), Vision LLM SSE streaming, `oo7` Secret Service keys, `ashpd` XDG Desktop Portal fallback.

---

## 8. Extension Playbook

### Adding a CLI Flag
1. Add localized help strings to `Messages`, `EN_MESSAGES`, and `RU_MESSAGES` in [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs).
2. Add the argument in [src/cli.rs](src/cli.rs) and wire its Russian description inside `build_cli_command()`.
3. Add or update help tests (`test_cli_english_help`, `test_cli_russian_help`, `test_cli_russian_capture_subcommand_help`).

### Adding a Configuration Field
1. Add the field with `#[serde(default = "...")]` and update `Default` in [crates/wayloop-core/src/config.rs](crates/wayloop-core/src/config.rs).
2. Add TOML deserialization tests verifying both explicit values and missing-field defaults.

### Adding a Capture Backend
1. Implement `CaptureBackend` (`name(&self) -> &'static str`, `capture_screen(&self) -> CaptureResult<CapturedFrame>`, `capture_all_outputs(&self) -> CaptureResult<Vec<CapturedOutput>>`) in [crates/wayloop-capture](crates/wayloop-capture/src/lib.rs).
2. Normalize buffers into `RGBA8` via `normalize_to_rgba8()` and keep `overlay_cursor = false`.

### Test Placement Standard
- Never write inline `mod tests { ... }` bodies inside production `.rs` files. Place unit tests in a sibling `<name>_test.rs` file (with `#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]` at the top) and link it at the end of `<name>.rs` using only:
  ```rust
  #[cfg(test)]
  #[path = "<name>_test.rs"]
  mod tests;
  ```

---

## 9. Verification Gate & Git Conventions

Before closing any change, verify all checks pass cleanly (matching `.github/workflows/ci.yml`, including `Rust 1.94` MSRV enforcement):

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings -D clippy::incompatible_msrv
cargo test --workspace --locked
cargo check --workspace --no-default-features --locked
cargo clippy --workspace --all-targets --no-default-features --locked -- -D warnings
# Dependency MSRV floor check (matching .github/workflows/ci.yml `msrv` job)
cargo metadata --format-version 1 --filter-platform x86_64-unknown-linux-gnu --locked --offline
```

- Stage only intended files (`git add <files>`); never run `git add .` or `git add -A`.
- Use English Conventional Commits (`feat(<scope>): ...`, `fix(<scope>): ...`, `docs: ...`, `ci: ...`).
- Never push without explicit user instruction.
