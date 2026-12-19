use std::path::PathBuf;
use std::process::ExitCode;

use legato_daemon::{DaemonConfig, start_server};

#[tokio::main]
async fn main() -> ExitCode {
    let mut config = DaemonConfig::default_home();
    let mut args = std::env::args().skip(1);

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--home" => {
                if let Some(val) = args.next() {
                    let home = PathBuf::from(val);
                    config.socket_path = home.join("legatod.sock");
                    config.db_path = home.join("legato.sqlite3");
                    config.home_dir = home;
                }
            }
            "--socket" => {
                if let Some(val) = args.next() {
                    config.socket_path = PathBuf::from(val);
                }
            }
            "--ws-port" => {
                if let Some(val) = args.next() {
                    match val.parse::<u16>() {
                        Ok(port) => config.ws_port = Some(port),
                        Err(_) => {
                            eprintln!("invalid --ws-port value: {val}");
                            return ExitCode::FAILURE;
                        }
                    }
                }
            }
            "--strict-agents" => {
                config.allow_mock_fallback = false;
            }
            "--demo-only" => {
                config.live_cli_execution = false;
            }
            "--help" | "-h" => {
                println!(
                    "legatod {} — Legato v2 Daemon\n\n\
                     USAGE:\n  legatod [--home DIR] [--socket PATH] [--ws-port PORT] [--strict-agents] [--demo-only]\n",
                    env!("CARGO_PKG_VERSION")
                );
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown argument: {other}");
                return ExitCode::FAILURE;
            }
        }
    }

    let handle = match start_server(config).await {
        Ok(h) => h,
        Err(err) => {
            eprintln!("legatod failed to start: {err}");
            return ExitCode::FAILURE;
        }
    };

    eprintln!(
        "legatod {} listening on uds://{}",
        env!("CARGO_PKG_VERSION"),
        handle.socket_path.display()
    );
    if let Some(ws) = &handle.ws_url {
        eprintln!("legatod loopback websocket enabled on {ws}");
    }

    handle.wait().await;
    eprintln!("legatod exited cleanly");
    ExitCode::SUCCESS
}
