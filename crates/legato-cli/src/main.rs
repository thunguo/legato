use std::path::{Path, PathBuf};
use std::process::ExitCode;

use legato_client::{DaemonClient, default_socket_path, mcp_stdio};
use legato_protocol::{
    AgentListResult, DaemonStatus, ThreadListParams, ThreadListResult, generate_typescript,
};

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print_help();
        return ExitCode::SUCCESS;
    }

    let mut socket_override: Option<PathBuf> = None;
    let mut positional: Vec<&str> = Vec::new();
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--socket" => {
                if let Some(val) = args.get(idx + 1) {
                    socket_override = Some(PathBuf::from(val));
                    idx += 2;
                    continue;
                }
                eprintln!("--socket requires a path");
                return ExitCode::FAILURE;
            }
            "--help" | "-h" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            other => {
                positional.push(other);
                idx += 1;
            }
        }
    }

    let Some(&cmd) = positional.first() else {
        print_help();
        return ExitCode::SUCCESS;
    };

    let socket_path = socket_override.clone().unwrap_or_else(default_socket_path);

    match cmd {
        "export-types" => handle_export_types(&positional[1..]),
        "daemon" => handle_daemon(socket_override.as_deref(), &positional[1..]).await,
        "status" => handle_status(&socket_path).await,
        "ping" => handle_ping(&socket_path).await,
        "agents" => handle_agents(&socket_path).await,
        "threads" => handle_threads(&socket_path).await,
        "mcp" => handle_mcp(&socket_path, &positional[1..]).await,
        "upgrade-stop" => handle_upgrade_stop(&socket_path).await,
        other => {
            eprintln!("unknown subcommand: {other}");
            print_help();
            ExitCode::FAILURE
        }
    }
}

fn print_help() {
    println!(
        "legato {} — Legato v2 CLI\n\n\
         USAGE:\n  legato [--socket PATH] <COMMAND>\n\n\
         COMMANDS:\n\
           daemon [--ws-port PORT]          Run legatod in the foreground\n\
           status                           Print daemon status JSON\n\
           ping                             Verify protocol handshake with legatod\n\
           agents                           List discovered agent adapters\n\
           threads                          List active threads\n\
           mcp                              Run Legato MCP Hub stdio relay\n\
           upgrade-stop                     Gracefully drain and stop daemon for upgrade\n\
           export-types [--check] [--out P] Generate or verify ui/generated/protocol.ts\n",
        env!("CARGO_PKG_VERSION")
    );
}

fn handle_export_types(args: &[&str]) -> ExitCode {
    let mut check_only = false;
    let mut out_path = PathBuf::from("ui/generated/protocol.ts");
    let mut idx = 0;
    while idx < args.len() {
        match args[idx] {
            "--check" => {
                check_only = true;
                idx += 1;
            }
            "--out" => {
                if let Some(&p) = args.get(idx + 1) {
                    out_path = PathBuf::from(p);
                    idx += 2;
                    continue;
                }
                eprintln!("--out requires a file path");
                return ExitCode::FAILURE;
            }
            other => {
                eprintln!("unknown flag for export-types: {other}");
                return ExitCode::FAILURE;
            }
        }
    }

    let generated = generate_typescript();
    if check_only {
        match std::fs::read_to_string(&out_path) {
            Ok(existing) if existing == generated => {
                println!("OK: {} is up to date", out_path.display());
                ExitCode::SUCCESS
            }
            Ok(_) => {
                eprintln!(
                    "DRIFT: {} is out of date. Run `cargo run -p legato-cli -- export-types`.",
                    out_path.display()
                );
                ExitCode::FAILURE
            }
            Err(err) => {
                eprintln!("MISSING: cannot read {}: {err}", out_path.display());
                ExitCode::FAILURE
            }
        }
    } else {
        if let Some(parent) = out_path.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            eprintln!("failed to create directory {}: {err}", parent.display());
            return ExitCode::FAILURE;
        }
        match std::fs::write(&out_path, generated) {
            Ok(()) => {
                println!("Wrote {}", out_path.display());
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("failed to write {}: {err}", out_path.display());
                ExitCode::FAILURE
            }
        }
    }
}

/// Locate the sibling `legatod` binary next to `legato` (falling back to `legatod` on `PATH`).
fn resolve_legatod_binary() -> PathBuf {
    let bin_name = if cfg!(windows) {
        "legatod.exe"
    } else {
        "legatod"
    };
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(bin_name);
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from(bin_name)
}

async fn handle_daemon(socket_override: Option<&Path>, args: &[&str]) -> ExitCode {
    let legatod = resolve_legatod_binary();
    let mut cmd = tokio::process::Command::new(&legatod);
    if let Some(sock) = socket_override {
        cmd.arg("--socket").arg(sock);
    }
    cmd.args(args);
    match cmd.status().await {
        Ok(status) => match status.code() {
            Some(0) => ExitCode::SUCCESS,
            Some(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
            None => ExitCode::FAILURE,
        },
        Err(err) => {
            eprintln!(
                "failed to launch {} (ensure `legatod` is built next to `legato` or on PATH): {err}",
                legatod.display()
            );
            ExitCode::FAILURE
        }
    }
}

async fn handle_status(socket_path: &Path) -> ExitCode {
    let client = match DaemonClient::connect(socket_path).await {
        Ok(c) => c,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    match client
        .call::<_, DaemonStatus>("daemon.status", &serde_json::json!({}))
        .await
    {
        Ok(status) => {
            if let Ok(pretty) = serde_json::to_string_pretty(&status) {
                println!("{pretty}");
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

async fn handle_ping(socket_path: &Path) -> ExitCode {
    let client = match DaemonClient::connect(socket_path).await {
        Ok(c) => c,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    match client.hello("legato-cli", env!("CARGO_PKG_VERSION")).await {
        Ok(res) => {
            println!(
                "pong: legatod {} (protocol v{}, pid {})",
                res.daemon_version, res.protocol_version, res.status.pid
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

async fn handle_agents(socket_path: &Path) -> ExitCode {
    let client = match DaemonClient::connect(socket_path).await {
        Ok(c) => c,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    match client
        .call::<_, AgentListResult>("agent.list", &serde_json::json!({}))
        .await
    {
        Ok(list) => {
            if let Ok(pretty) = serde_json::to_string_pretty(&list.agents) {
                println!("{pretty}");
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

async fn handle_threads(socket_path: &Path) -> ExitCode {
    let client = match DaemonClient::connect(socket_path).await {
        Ok(c) => c,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    match client
        .call::<_, ThreadListResult>("thread.list", &ThreadListParams::default())
        .await
    {
        Ok(list) => {
            if let Ok(pretty) = serde_json::to_string_pretty(&list.threads) {
                println!("{pretty}");
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

async fn handle_mcp(socket_path: &Path, args: &[&str]) -> ExitCode {
    let mut run_token: Option<String> = None;
    let mut idx = 0;
    while idx < args.len() {
        if args[idx] == "--run"
            && let Some(&val) = args.get(idx + 1)
        {
            run_token = Some(val.to_owned());
            idx += 2;
            continue;
        }
        idx += 1;
    }
    let client = match DaemonClient::connect(socket_path).await {
        Ok(c) => c,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(err) = mcp_stdio::serve_mcp_stdio_with_run(client, run_token).await {
        eprintln!("mcp server error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn handle_upgrade_stop(socket_path: &Path) -> ExitCode {
    let client = match DaemonClient::connect(socket_path).await {
        Ok(c) => c,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    match client
        .shutdown_for_upgrade(Some("cli upgrade-stop".to_owned()), Some(3_000))
        .await
    {
        Ok(res) => {
            println!(
                "accepted={} drained_runs={}",
                res.accepted, res.drained_runs
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
