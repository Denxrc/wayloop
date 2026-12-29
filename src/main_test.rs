//! Unit tests for `wayloop::main`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use wayloop_core::{CaptureAction as CoreAction, IpcMessage, ResolvedLanguage};

#[test]
fn test_cli_english_help() {
    let mut cmd = build_cli_command(ResolvedLanguage::En);
    let help_output = cmd.render_help().to_string();
    // Verify English strings are present and Russian strings are absent
    assert!(help_output.contains("Monolithic visual search"));
    assert!(help_output.contains("Run background daemon"));
    assert!(help_output.contains("Usage:"));
    assert!(help_output.contains("Commands:"));
    assert!(!help_output.contains("Запуск фонового демона"));
}

#[test]
fn test_cli_russian_help() {
    let mut cmd = build_cli_command(ResolvedLanguage::Ru);
    let help_output = cmd.render_help().to_string();
    assert!(help_output.contains("Монолитная утилита визуального поиска"));
}

#[test]
fn test_cli_russian_capture_subcommand_help() {
    let mut cmd = build_cli_command(ResolvedLanguage::Ru);
    let capture_sub = cmd
        .find_subcommand_mut("capture")
        .expect("capture subcommand exists");
    let help_output = capture_sub.render_help().to_string();
    assert!(help_output.contains("Вызов захвата экрана и оверлея"));
    assert!(help_output.contains("Использование:"));
    assert!(help_output.contains("Опции:"));
    assert!(help_output.contains("Режим выделения области"));
    assert!(!help_output.contains("Possible values"));
    assert!(!help_output.contains("Rectangular selection"));
    assert!(!help_output.contains("Target action"));
}

#[test]
fn test_build_submit_crop_message_valid() {
    let en = get_messages(ResolvedLanguage::En);
    let msg = build_submit_crop_message(CoreAction::Copy, 1920, 1080, 4096, 50 * 1024 * 1024, en)
        .expect("Valid crop message must succeed");
    assert_eq!(
        msg,
        IpcMessage::SubmitCrop {
            action: CoreAction::Copy,
            width: 1920,
            height: 1080,
            byte_len: 4096,
        }
    );
}

#[test]
fn test_build_submit_crop_message_rejects_oversized() {
    let ru = get_messages(ResolvedLanguage::Ru);
    let err = build_submit_crop_message(CoreAction::Copy, 1920, 1080, 2048, 1024, ru)
        .expect_err("Oversized payload must fail");
    assert!(err.to_string().contains(ru.cli_payload_exceeds_limit));

    let zero_err = build_submit_crop_message(CoreAction::Copy, 1920, 1080, 0, 1024, ru)
        .expect_err("Zero payload must fail");
    assert!(zero_err.to_string().contains(ru.cli_invalid_crop_dims));
}

#[test]
fn test_build_submit_crop_message_lens_action() {
    let en = get_messages(ResolvedLanguage::En);
    let msg = build_submit_crop_message(CoreAction::Lens, 800, 600, 2048, 50 * 1024 * 1024, en)
        .expect("Lens crop message must succeed");
    assert_eq!(
        msg,
        IpcMessage::SubmitCrop {
            action: CoreAction::Lens,
            width: 800,
            height: 600,
            byte_len: 2048,
        }
    );
}

#[test]
fn test_hidden_overlay_subcommand_omitted_from_help_and_parses() {
    let mut en_cmd = build_cli_command(ResolvedLanguage::En);
    assert!(!en_cmd.render_help().to_string().contains("__overlay"));

    let mut ru_cmd = build_cli_command(ResolvedLanguage::Ru);
    assert!(!ru_cmd.render_help().to_string().contains("__overlay"));

    let matches = build_cli_command(ResolvedLanguage::En)
        .try_get_matches_from([
            "wayloop",
            "__overlay",
            "--mode",
            "lasso",
            "--action",
            "copy",
            "--no-toolbar",
        ])
        .expect("__overlay args must parse");
    let parsed = Cli::from_arg_matches(&matches).expect("Cli conversion succeeds");
    match parsed.command {
        Commands::Overlay(args) => {
            assert_eq!(args.mode, Some(CliCaptureMode::Lasso));
            assert_eq!(args.action, Some(CliCaptureAction::Copy));
            assert!(args.no_toolbar);
        }
        other => panic!("Expected Commands::Overlay, got {:?}", other),
    }
}

#[test]
fn test_config_subcommand_help_and_parsing() {
    let mut en_cmd = build_cli_command(ResolvedLanguage::En);
    let en_cfg = en_cmd
        .find_subcommand_mut("config")
        .expect("config subcommand exists");
    let en_help = en_cfg.render_help().to_string();
    assert!(en_help.contains("Manage Wayloop configuration file"));
    assert!(en_help.contains("init"));
    assert!(en_help.contains("path"));

    let mut ru_cmd = build_cli_command(ResolvedLanguage::Ru);
    let ru_cfg = ru_cmd
        .find_subcommand_mut("config")
        .expect("config subcommand exists");
    let ru_help = ru_cfg.render_help().to_string();
    assert!(ru_help.contains("Управление файлом конфигурации Wayloop"));
    assert!(ru_help.contains("Команды:"));
    assert!(ru_help.contains("Создать config.toml по умолчанию"));
    assert!(ru_help.contains("Показать путь к файлу конфигурации"));
    assert!(!ru_help.contains("Create default"));
    assert!(!ru_help.contains("Print configuration"));

    let init_matches = build_cli_command(ResolvedLanguage::En)
        .try_get_matches_from(["wayloop", "config", "init", "--force"])
        .expect("config init --force parses");
    match Cli::from_arg_matches(&init_matches).expect("Cli conversion") {
        Cli {
            command:
                Commands::Config(ConfigArgs {
                    action: ConfigCommands::Init { force },
                }),
        } => assert!(force),
        other => panic!("Unexpected command: {:?}", other),
    }

    let path_matches = build_cli_command(ResolvedLanguage::En)
        .try_get_matches_from(["wayloop", "config", "path"])
        .expect("config path parses");
    assert!(matches!(
        Cli::from_arg_matches(&path_matches).expect("Cli conversion"),
        Cli {
            command: Commands::Config(ConfigArgs {
                action: ConfigCommands::Path,
            }),
        }
    ));
}

#[test]
fn test_extended_capture_modes_parse() {
    let cap_both = build_cli_command(ResolvedLanguage::En)
        .try_get_matches_from(["wayloop", "capture", "--action", "both"])
        .expect("capture --action both parses");
    match Cli::from_arg_matches(&cap_both).expect("Cli conversion") {
        Cli {
            command: Commands::Capture(args),
        } => assert_eq!(args.action, Some(CliCaptureAction::Both)),
        other => panic!("Expected Commands::Capture, got {other:?}"),
    }

    let ov_both = build_cli_command(ResolvedLanguage::En)
        .try_get_matches_from(["wayloop", "__overlay", "--action", "both"])
        .expect("__overlay --action both parses");
    match Cli::from_arg_matches(&ov_both).expect("Cli conversion") {
        Cli {
            command: Commands::Overlay(args),
        } => assert_eq!(args.action, Some(CliCaptureAction::Both)),
        other => panic!("Expected Commands::Overlay, got {other:?}"),
    }
    for (raw, expected) in [
        ("smart", CliCaptureMode::Smart),
        ("cutout", CliCaptureMode::Cutout),
        ("ellipse", CliCaptureMode::Ellipse),
        ("rounded", CliCaptureMode::Rounded),
    ] {
        let matches = build_cli_command(ResolvedLanguage::En)
            .try_get_matches_from(["wayloop", "capture", "--mode", raw, "--action", "copy"])
            .expect("mode must parse");
        match Cli::from_arg_matches(&matches).expect("Cli conversion") {
            Cli {
                command: Commands::Capture(args),
            } => assert_eq!(args.mode, Some(expected)),
            other => panic!("Unexpected command: {:?}", other),
        }
    }
}

#[test]
fn test_clip_subcommand_parsing_and_defaults() {
    let parse = |args: &[&str]| {
        let matches = build_cli_command(ResolvedLanguage::En)
            .try_get_matches_from(args)
            .expect("clip args parse");
        Cli::from_arg_matches(&matches).expect("Cli conversion")
    };

    assert!(matches!(
        parse(&["wayloop", "clip"]).command,
        Commands::Clip(ClipArgs { action: None })
    ));
    assert!(matches!(
        parse(&["wayloop", "clip", "open"]).command,
        Commands::Clip(ClipArgs {
            action: Some(ClipCommands::Open)
        })
    ));
    assert!(matches!(
        parse(&["wayloop", "clip", "list", "-l", "10", "--json"]).command,
        Commands::Clip(ClipArgs {
            action: Some(ClipCommands::List {
                limit: Some(10),
                json: true
            })
        })
    ));
    assert!(matches!(
        parse(&["wayloop", "clip", "select", "5"]).command,
        Commands::Clip(ClipArgs {
            action: Some(ClipCommands::Select { id: 5 })
        })
    ));
    assert!(matches!(
        parse(&["wayloop", "clip", "delete", "5"]).command,
        Commands::Clip(ClipArgs {
            action: Some(ClipCommands::Delete { id: 5 })
        })
    ));
    assert!(matches!(
        parse(&["wayloop", "clip", "pin", "5"]).command,
        Commands::Clip(ClipArgs {
            action: Some(ClipCommands::Pin { id: 5 })
        })
    ));
    assert!(matches!(
        parse(&["wayloop", "clip", "unpin", "5"]).command,
        Commands::Clip(ClipArgs {
            action: Some(ClipCommands::Unpin { id: 5 })
        })
    ));
    assert!(matches!(
        parse(&["wayloop", "clip", "clear", "--all"]).command,
        Commands::Clip(ClipArgs {
            action: Some(ClipCommands::Clear { all: true })
        })
    ));
    assert!(matches!(
        parse(&["wayloop", "__clip"]).command,
        Commands::ClipPicker
    ));
}

#[test]
fn test_clip_help_english_and_russian_and_hidden_clip_picker() {
    let mut en_root = build_cli_command(ResolvedLanguage::En);
    let en_root_help = en_root.render_help().to_string();
    assert!(!en_root_help.contains("__clip"));
    assert!(en_root_help.contains("Manage clipboard history"));

    let mut ru_root = build_cli_command(ResolvedLanguage::Ru);
    let ru_root_help = ru_root.render_help().to_string();
    assert!(!ru_root_help.contains("__clip"));
    assert!(ru_root_help.contains("Управление историей буфера обмена"));

    let mut ru_clip = build_cli_command(ResolvedLanguage::Ru);
    let clip_sub = ru_clip
        .find_subcommand_mut("clip")
        .expect("clip subcommand exists");
    let clip_help = clip_sub.render_help().to_string();
    assert!(clip_help.contains("Команды:"));
    assert!(clip_help.contains("Показать список записей"));
    assert!(clip_help.contains("Очистить историю буфера обмена"));

    let list_sub = clip_sub
        .find_subcommand_mut("list")
        .expect("clip list exists");
    let list_help = list_sub.render_help().to_string();
    assert!(list_help.contains("Максимальное количество"));
    assert!(list_help.contains("JSON"));

    let clear_sub = clip_sub
        .find_subcommand_mut("clear")
        .expect("clip clear exists");
    let clear_help = clear_sub.render_help().to_string();
    assert!(clear_help.contains("закреплённые записи"));
}

#[test]
fn test_parse_log_targets_handles_valid_and_invalid_specs() {
    let default_t = parse_log_targets(None);
    assert!(default_t.would_enable("wayloop", &tracing::Level::INFO));
    assert!(!default_t.would_enable("wayloop", &tracing::Level::DEBUG));

    let debug_t = parse_log_targets(Some("debug"));
    assert!(debug_t.would_enable("wayloop", &tracing::Level::DEBUG));
    assert!(!debug_t.would_enable("wayloop", &tracing::Level::TRACE));

    let scoped_t = parse_log_targets(Some(" wayloop=trace,zbus=warn "));
    assert!(scoped_t.would_enable("wayloop", &tracing::Level::TRACE));
    assert!(scoped_t.would_enable("zbus", &tracing::Level::WARN));
    assert!(!scoped_t.would_enable("zbus", &tracing::Level::INFO));

    // Malformed spec falls back cleanly to INFO default without panicking.
    let bad_t = parse_log_targets(Some("not-a-valid=level=spec"));
    assert!(bad_t.would_enable("wayloop", &tracing::Level::INFO));
    assert!(!bad_t.would_enable("wayloop", &tracing::Level::DEBUG));
}

#[test]
fn test_is_ocr_worker_invocation_matches_exact_subcommand() {
    let args = |xs: &[&str]| xs.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    assert!(ocr_cli::is_ocr_worker_invocation(&args(&[
        "wayloop", "__ocr"
    ])));
    assert!(ocr_cli::is_ocr_worker_invocation(&args(&[
        "/usr/local/bin/wayloop",
        "__ocr",
        "--models-dir",
        "/tmp/m"
    ])));
    assert!(!ocr_cli::is_ocr_worker_invocation(&args(&[])));
    assert!(!ocr_cli::is_ocr_worker_invocation(&args(&["wayloop"])));
    assert!(!ocr_cli::is_ocr_worker_invocation(&args(&[
        "wayloop", "ocr"
    ])));
    assert!(!ocr_cli::is_ocr_worker_invocation(&args(&[
        "wayloop",
        "__overlay"
    ])));
    assert!(!ocr_cli::is_ocr_worker_invocation(&args(&[
        "wayloop",
        "__ocr-worker"
    ])));
    assert!(!ocr_cli::is_ocr_worker_invocation(&args(&[
        "wayloop", "capture", "__ocr"
    ])));
}

#[test]
fn test_cli_english_and_russian_help_include_ocr() {
    let mut en_root = build_cli_command(ResolvedLanguage::En);
    let en_root_help = en_root.render_help().to_string();
    assert!(en_root_help.contains("ocr"));
    assert!(en_root_help.contains("PP-OCRv5"));
    assert!(!en_root_help.contains("__ocr"));

    let en_capture_help = en_root
        .find_subcommand_mut("capture")
        .expect("capture subcommand exists")
        .render_help()
        .to_string();
    assert!(en_capture_help.contains("ocr"));

    let en_ocr_help = en_root
        .find_subcommand_mut("ocr")
        .expect("ocr subcommand exists")
        .render_help()
        .to_string();
    for sub in ["download", "install", "status", "path", "remove"] {
        assert!(
            en_ocr_help.contains(sub),
            "EN ocr help missing '{sub}': {en_ocr_help}"
        );
    }

    let mut ru_root = build_cli_command(ResolvedLanguage::Ru);
    let ru_root_help = ru_root.render_help().to_string();
    let ru_msgs = get_messages(ResolvedLanguage::Ru);
    assert!(ru_root_help.contains("ocr"));
    assert!(ru_root_help.contains("PP-OCRv5"));
    assert!(!ru_root_help.contains("__ocr"));

    let ru_capture_help = ru_root
        .find_subcommand_mut("capture")
        .expect("capture subcommand exists")
        .render_help()
        .to_string();
    assert!(ru_capture_help.contains("ocr"));

    let ru_ocr = ru_root
        .find_subcommand_mut("ocr")
        .expect("ocr subcommand exists");
    let ru_ocr_help = ru_ocr.render_help().to_string();
    assert!(ru_ocr_help.contains("Команды:"));
    assert!(ru_ocr_help.contains(ru_msgs.cmd_ocr));
    assert!(ru_ocr_help.contains(ru_msgs.cmd_ocr_download));
    assert!(ru_ocr_help.contains(ru_msgs.cmd_ocr_status));
    assert!(ru_ocr_help.contains(ru_msgs.cmd_ocr_install));
    assert!(ru_ocr_help.contains(ru_msgs.cmd_ocr_path));
    assert!(ru_ocr_help.contains(ru_msgs.cmd_ocr_remove));

    // Verify `wayloop capture --action ocr` and `wayloop __ocr` parse accurately.
    let cap_matches = build_cli_command(ResolvedLanguage::En)
        .try_get_matches_from(["wayloop", "capture", "--action", "ocr"])
        .expect("capture --action ocr parses");
    match Cli::from_arg_matches(&cap_matches).expect("Cli conversion") {
        Cli {
            command: Commands::Capture(args),
        } => {
            assert_eq!(args.action, Some(CliCaptureAction::Ocr));
            assert_eq!(CoreAction::from(CliCaptureAction::Ocr), CoreAction::Ocr);
        }
        other => panic!("Expected Commands::Capture, got {other:?}"),
    }

    let worker_matches = build_cli_command(ResolvedLanguage::En)
        .try_get_matches_from([
            "wayloop",
            "__ocr",
            "--models-dir",
            "/tmp/models",
            "--max-side-len",
            "1280",
            "--min-confidence",
            "0.6",
            "--fix-homoglyphs",
            "false",
            "--max-input-bytes",
            "4096",
        ])
        .expect("__ocr args parse");
    match Cli::from_arg_matches(&worker_matches).expect("Cli conversion") {
        Cli {
            command: Commands::OcrWorker(args),
        } => {
            assert_eq!(
                args.models_dir.as_deref(),
                Some(std::path::Path::new("/tmp/models"))
            );
            assert_eq!(args.max_side_len, Some(1280));
            assert_eq!(args.min_confidence, Some(0.6));
            assert_eq!(args.fix_homoglyphs, Some(false));
            assert_eq!(args.max_input_bytes, Some(4096));
        }
        other => panic!("Expected Commands::OcrWorker, got {other:?}"),
    }
}

#[test]
fn test_ocr_install_accepts_from_dir_flag() {
    let matches = build_cli_command(ResolvedLanguage::En)
        .try_get_matches_from([
            "wayloop",
            "ocr",
            "install",
            "--from-dir",
            "/tmp/models",
            "--skip-verify",
        ])
        .expect("ocr install --from-dir parses");
    match Cli::from_arg_matches(&matches).expect("Cli conversion") {
        Cli {
            command:
                Commands::Ocr(crate::cli::OcrArgs {
                    action:
                        crate::cli::OcrCommands::Install {
                            from_dir,
                            skip_verify,
                        },
                }),
        } => {
            assert_eq!(from_dir, std::path::PathBuf::from("/tmp/models"));
            assert!(skip_verify);
        }
        other => panic!("Expected Commands::Ocr(Install), got {other:?}"),
    }
}
