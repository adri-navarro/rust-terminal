use itsadri_terminal::config::Config;
use itsadri_terminal::panel::{
    MDNS_SERVICE_TYPE, PanelService, QrMatrix, generate_token, install_panel_service,
    start_panel_server, uninstall_panel_service,
};
use itsadri_terminal::telemetry;
use itsadri_terminal::ui::AppOptions;
use std::env;
use std::process;
use std::thread;
use std::time::Duration;

enum CliAction {
    ShowHelp,
    RunShell,
    RunPanelServer {
        bind_override: Option<String>,
        port_override: Option<u16>,
    },
    InstallPanelService,
    UninstallPanelService,
    RunGui(AppOptions),
}

fn parse_args(args: &[String]) -> Result<CliAction, String> {
    let mut shell_mode = false;
    let mut panel_server_mode = false;
    let mut panel_bind_override = None;
    let mut panel_port_override = None;
    let mut shell_override = None;
    let mut theme_override = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--shell" => {
                shell_mode = true;
            }
            "--panel-server" => {
                panel_server_mode = true;
            }
            "--install-panel-service" => {
                return Ok(CliAction::InstallPanelService);
            }
            "--uninstall-panel-service" => {
                return Ok(CliAction::UninstallPanelService);
            }
            "--panel-bind" => {
                let Some(val) = args.get(i + 1) else {
                    return Err("--panel-bind requires an address (e.g. 0.0.0.0)".to_string());
                };
                panel_bind_override = Some(val.clone());
                i += 1;
            }
            "--panel-port" => {
                let Some(val) = args.get(i + 1) else {
                    return Err("--panel-port requires a port number (e.g. 7842)".to_string());
                };
                let port = val
                    .parse::<u16>()
                    .map_err(|_| format!("Invalid --panel-port value: {val}"))?;
                panel_port_override = Some(port);
                i += 1;
            }
            "--exec" | "-e" => {
                if let Some(cmd) = args.get(i + 1) {
                    shell_override = Some(cmd.clone());
                    i += 1;
                }
            }
            "--theme" => {
                if let Some(t) = args.get(i + 1) {
                    theme_override = Some(t.clone());
                    i += 1;
                }
            }
            "-h" | "--help" => {
                return Ok(CliAction::ShowHelp);
            }
            other => {
                return Err(format!("Unknown option: {other}\nRun with --help for usage."));
            }
        }
        i += 1;
    }

    if panel_server_mode {
        Ok(CliAction::RunPanelServer {
            bind_override: panel_bind_override,
            port_override: panel_port_override,
        })
    } else if shell_mode {
        Ok(CliAction::RunShell)
    } else {
        Ok(CliAction::RunGui(AppOptions {
            shell_override,
            theme_override,
        }))
    }
}

fn print_help() {
    let help = String::from(
        "\
itsadri-terminal — lightweight modern terminal emulator & shell in Rust

USAGE:
    itsadri-terminal [OPTIONS]

OPTIONS:
    --shell             Run the built-in interactive Rust shell directly in current TTY
    --panel-server      Run the local Second Panel HTTP/SSE server headless (no GUI window)
    --panel-bind <ADDR> Override bind address for --panel-server (default: 0.0.0.0)
    --panel-port <PORT> Override port for --panel-server (default: 7842)
    --install-panel-service    Install & start user daemon (launchd / systemd --user) for --panel-server
    --uninstall-panel-service  Stop & remove the --panel-server user daemon
    --exec <COMMAND>    Use an external shell/command inside GUI tabs (e.g. /bin/bash, /bin/zsh)
    --theme <NAME>      Start with a theme (catppuccin-mocha, tokyo-night, rose-pine, gruvbox-dark, pure-black)
    -h, --help          Show this help message

KEYBINDINGS:
    Cmd+R / Ctrl+R      Open fuzzy history command palette (Cmd on macOS; configurable in Settings)
    Tab / Shift+Tab     Open & cycle floating autocomplete popup
    Right / End         Accept Fish-style inline history autosuggestion
    Alt+Right           Accept next word of autosuggestion
    Ctrl+T / Ctrl+W     New / close tab
    Ctrl+Tab / Alt+1-9  Switch tabs
    Ctrl+C / Ctrl+V     Copy selection (or SIGINT if none) / paste clipboard
    Ctrl+Shift+C / V    Copy / paste clipboard
    Ctrl+= / - / 0      Zoom font in / out / reset
    F2                  Cycle color theme live
    Ctrl+U / F3         Toggle Agent & Model Usage tab (customizable in Settings)
    Ctrl+M / F4         Toggle System Monitor tab (customizable in Settings)
                        In it: type to filter processes; Alt+C/M/P/N sort, Alt+R refresh, Del / Alt+K terminate, Alt+Shift+K kill
    Ctrl+P / F5         Toggle Commands tab (customizable in Settings)
    Ctrl+D / F7         Toggle Docker tab (compose directories, running containers)
    Ctrl+, / F6         Toggle Settings tab (font sizes, theme, shortcuts)
    Ctrl+Shift+R        Reload ~/.config/itsadri-terminal/config.toml"
    );
    // On macOS the app shortcuts use Cmd; Ctrl+C stays SIGINT and Ctrl+R goes to the shell (Cmd+R opens the history palette).
    #[cfg(target_os = "macos")]
    let help = help
        .replace("Ctrl+T / Ctrl+W     New", "Cmd+T / Cmd+W       New")
        .replace("Ctrl+Tab / Alt+1-9  Switch", "Ctrl+Tab / Cmd+1-9  Switch")
        .replace("Ctrl+C / Ctrl+V     Copy selection (or SIGINT if none) / paste clipboard", "Cmd+C / Cmd+V       Copy selection / paste clipboard (Ctrl+C = SIGINT)")
        .replace("Ctrl+Shift+C / V    Copy", "Cmd+Shift+C / V     Copy")
        .replace("Ctrl+= / - / 0      Zoom", "Cmd+= / - / 0       Zoom")
        .replace("Ctrl+U / F3         Toggle", "Cmd+U / F3          Toggle")
        .replace("Ctrl+M / F4         Toggle", "Cmd+M / F4          Toggle")
        .replace("Ctrl+P / F5         Toggle", "Cmd+P / F5          Toggle")
        .replace("Ctrl+D / F7         Toggle", "Cmd+D / F7          Toggle")
        .replace("Ctrl+, / F6         Toggle", "Cmd+, / F6          Toggle")
        .replace("Ctrl+Shift+R        Reload", "Cmd+Shift+R         Reload");
    println!("{help}");
}

fn main() {
    telemetry::init_subscriber();

    let args: Vec<String> = env::args().skip(1).collect();
    match parse_args(&args) {
        Ok(CliAction::ShowHelp) => print_help(),
        Ok(CliAction::RunShell) => {
            let code = itsadri_terminal::shell::run_interactive_shell();
            process::exit(code);
        }
        Ok(CliAction::RunPanelServer {
            bind_override,
            port_override,
        }) => {
            let mut cfg = Config::load();
            if cfg.panel.token.trim().is_empty() {
                cfg.panel.token = generate_token();
                if let Err(err) = cfg.save() {
                    tracing::warn!(error = %err, "Failed to persist generated panel token");
                }
            }
            let bind = bind_override.unwrap_or_else(|| cfg.panel.bind.clone());
            let port = port_override.unwrap_or(cfg.panel.port);
            let service = PanelService::new_headless();
            match start_panel_server(&bind, port, cfg.panel.token.clone(), service, true) {
                Ok(handle) => {
                    let pairing = handle.pairing_payload();
                    let pairing_json = serde_json::to_string(&pairing).unwrap_or_default();
                    println!("itsadri-terminal Second Panel server (headless)");
                    println!("  Listening : {}", handle.local_addr());
                    println!("  LAN URL   : {}", pairing.url);
                    println!("  mDNS      : {MDNS_SERVICE_TYPE}");
                    println!("  Token     : {}", pairing.token);
                    println!("  Pairing   : {pairing_json}");
                    if let Ok(qr) = QrMatrix::encode(&pairing_json) {
                        println!("\nScan with second-panel-android:\n{}", qr.render_unicode());
                    }
                    println!("Press Ctrl+C to stop.");
                    loop {
                        thread::sleep(Duration::from_secs(3600));
                    }
                }
                Err(err) => {
                    eprintln!("itsadri-terminal panel-server error: {err}");
                    process::exit(1);
                }
            }
        }
        Ok(CliAction::InstallPanelService) => match install_panel_service() {
            Ok(msg) => println!("{msg}"),
            Err(err) => {
                eprintln!("itsadri-terminal error: {err}");
                process::exit(1);
            }
        },
        Ok(CliAction::UninstallPanelService) => match uninstall_panel_service() {
            Ok(msg) => println!("{msg}"),
            Err(err) => {
                eprintln!("itsadri-terminal error: {err}");
                process::exit(1);
            }
        },
        Ok(CliAction::RunGui(opts)) => {
            if let Err(e) = itsadri_terminal::ui::run_gui(opts) {
                tracing::error!(error = %e, "GUI exited with error");
                eprintln!("itsadri-terminal error: {e}");
                process::exit(1);
            }
        }
        Err(msg) => {
            eprintln!("{msg}");
            process::exit(2);
        }
    }
}
