use std::path::PathBuf;
use std::process::ExitCode;

use legato_client::DaemonClient;
use legato_daemon::{DaemonConfig, start_server};

mod code_worker;

#[global_allocator]
static ALLOCATOR: monty_alloc::LimitedAllocator = monty_alloc::LimitedAllocator;

fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.first().is_some_and(|arg| arg == "--code-worker") {
        if raw_args.len() != 1 {
            return ExitCode::FAILURE;
        }
        return code_worker::run();
    }
    run_daemon(raw_args)
}

#[tokio::main]
async fn run_daemon(raw_args: Vec<String>) -> ExitCode {
    // Subcommand mode: `legatod mcp [--socket PATH] [--run TOKEN]`
    // Lightweight stdio MCP Hub bridge injected into each Harness subprocess.
    if raw_args.first().map(String::as_str) == Some("mcp") {
        let mut socket_path = DaemonConfig::default_home().socket_path;
        let mut run_token: Option<String> = None;
        let mut idx = 1;
        while idx < raw_args.len() {
            match raw_args[idx].as_str() {
                "--socket" => {
                    if let Some(val) = raw_args.get(idx + 1) {
                        socket_path = PathBuf::from(val);
                        idx += 2;
                        continue;
                    }
                    eprintln!("--socket requires a path");
                    return ExitCode::FAILURE;
                }
                "--run" => {
                    if let Some(val) = raw_args.get(idx + 1) {
                        run_token = Some(val.clone());
                        idx += 2;
                        continue;
                    }
                    eprintln!("--run requires a token");
                    return ExitCode::FAILURE;
                }
                "--help" | "-h" => {
                    println!(
                        "legatod mcp — Legato MCP Hub stdio relay\n\n\
                         USAGE:\n  legatod mcp [--socket PATH] [--run TOKEN]\n"
                    );
                    return ExitCode::SUCCESS;
                }
                other => {
                    eprintln!("unknown argument for legatod mcp: {other}");
                    return ExitCode::FAILURE;
                }
            }
        }
        let client = match DaemonClient::connect(&socket_path).await {
            Ok(c) => c,
            Err(err) => {
                eprintln!(
                    "legatod mcp failed to connect to {}: {err}",
                    socket_path.display()
                );
                return ExitCode::FAILURE;
            }
        };
        return match legato_client::mcp_stdio::serve_mcp_stdio_with_run(client, run_token).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("legatod mcp error: {err}");
                ExitCode::FAILURE
            }
        };
    }

    let mut config = DaemonConfig::default_home();
    let mut args = raw_args.into_iter();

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
                     USAGE:\n  legatod [--home DIR] [--socket PATH] [--ws-port PORT] [--strict-agents] [--demo-only]\n  legatod mcp [--socket PATH] [--run TOKEN]\n",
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

    // Wire OS termination signals (SIGINT + Unix SIGTERM) directly into graceful daemon teardown
    // so `.sock`, child MCP servers, PTYs, and the loopback gateway always clean up cleanly.
    let shutdown_tx = handle.shutdown_handle();
    let signal_task = tokio::spawn(async move {
        wait_for_shutdown_signal().await;
        let _ = shutdown_tx.send(true);
    });

    handle.wait().await;
    signal_task.abort();
    eprintln!("legatod exited cleanly");
    ExitCode::SUCCESS
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    let _ = s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
