mod remote;
mod ssh;

use std::env;
use std::process::{Command, ExitCode};

use remote::{
    SessionAction, build_ensure_script, build_kill_script, build_list_script, parse_ensure_output,
    parse_list_output, validate_session_id,
};
use ssh::{DEFAULT_STATIC_PORT, SshMaster, pick_local_port, run_remote_oneshot};

#[derive(Debug)]
enum Action {
    Connect {
        host: String,
        session_id: Option<String>,
        remote_dir: Option<String>,
        port: u16,
        explicit_port: bool,
        compress: bool,
        gui: bool,
    },
    List {
        host: String,
        compress: bool,
    },
    Kill {
        host: String,
        session_id: String,
        compress: bool,
    },
    Help,
}

fn print_help() {
    println!(
        r#"nvssh - SSH headless Neovim session manager (tmux/shpool-style)

USAGE:
    nvssh <HOST> [SESSION_ID] [OPTIONS]
    nvssh <HOST> --list
    nvssh <HOST> --kill <SESSION_ID>
    nvssh ls <HOST>
    nvssh kill <HOST> <SESSION_ID>

BEHAVIOR:
    - No SESSION_ID: automatically picks the lowest free numeric id (0, 1, 2, ...).
    - With SESSION_ID (e.g. `0` or `api`): attaches if alive, otherwise creates it.
    - Inside Neovim:
        :q / :qa      closes the headless Neovim session on the server
        :detach       disconnects the client, keeping the headless server alive
        Ctrl-z        suspends client (SSH tunnel stays alive; `fg` resumes)
        <M-m>         toggles embedded termmouse.nvim in :terminal buffers
                      (<C-Up>/<C-Down> scrolls Claude Code / Codex TUIs)

OPTIONS:
    -p, --port <PORT>   Local static TCP port (default: {DEFAULT_STATIC_PORT}, or NVSSH_PORT)
    -d, --dir <PATH>    Remote working directory for new sessions
    -l, --list          List active headless sessions on HOST
    -k, --kill <ID>     Kill a headless session on HOST
    -C, --compress      Enable SSH compression (-C)
        --gui           Connect with `neovide --server` instead of `nvim --remote-ui`
    -h, --help          Show this help"#
    );
}

fn default_port() -> u16 {
    env::var("NVSSH_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(DEFAULT_STATIC_PORT)
}

fn parse_args() -> Result<Action, String> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        return Ok(Action::Help);
    }

    // Convenience subcommands: `nvssh ls <host>` and `nvssh kill <host> <id>`
    if args[0] == "ls" || args[0] == "list" {
        let mut compress = false;
        let mut host = None;
        for a in &args[1..] {
            match a.as_str() {
                "-C" | "--compress" => compress = true,
                "-h" | "--help" => return Ok(Action::Help),
                s if s.starts_with('-') => return Err(format!("Unknown option: {s}")),
                s => {
                    if host.is_none() {
                        host = Some(s.to_string());
                    } else {
                        return Err(format!("Unexpected argument: {s}"));
                    }
                }
            }
        }
        let host = host.ok_or_else(|| "Missing HOST for `nvssh ls <HOST>`".to_string())?;
        return Ok(Action::List { host, compress });
    }

    if args[0] == "kill" {
        let mut compress = false;
        let mut pos = Vec::new();
        for a in &args[1..] {
            match a.as_str() {
                "-C" | "--compress" => compress = true,
                "-h" | "--help" => return Ok(Action::Help),
                s if s.starts_with('-') => return Err(format!("Unknown option: {s}")),
                s => pos.push(s.to_string()),
            }
        }
        if pos.len() != 2 {
            return Err("Usage: nvssh kill <HOST> <SESSION_ID>".to_string());
        }
        validate_session_id(&pos[1])?;
        return Ok(Action::Kill {
            host: pos[0].clone(),
            session_id: pos[1].clone(),
            compress,
        });
    }

    let mut host: Option<String> = None;
    let mut session_id: Option<String> = None;
    let mut remote_dir: Option<String> = None;
    let mut port = default_port();
    let mut explicit_port = false;
    let mut compress = false;
    let mut gui = false;
    let mut list_mode = false;
    let mut kill_id: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(Action::Help),
            "-l" | "--list" => list_mode = true,
            "-C" | "--compress" => compress = true,
            "--gui" => gui = true,
            "-p" | "--port" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "Missing value for --port".to_string())?;
                port = val
                    .parse::<u16>()
                    .map_err(|_| format!("Invalid port: {val}"))?;
                explicit_port = true;
            }
            "-d" | "--dir" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "Missing value for --dir".to_string())?;
                remote_dir = Some(val.clone());
            }
            "-k" | "--kill" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "Missing value for --kill".to_string())?;
                validate_session_id(val)?;
                kill_id = Some(val.clone());
            }
            s if s.starts_with('-') => return Err(format!("Unknown option: {s}")),
            s => {
                if host.is_none() {
                    host = Some(s.to_string());
                } else if session_id.is_none() {
                    validate_session_id(s)?;
                    session_id = Some(s.to_string());
                } else {
                    return Err(format!("Unexpected argument: {s}"));
                }
            }
        }
        i += 1;
    }

    let host = host.ok_or_else(|| "Missing HOST (e.g. `nvssh efeserver`)".to_string())?;

    if list_mode {
        return Ok(Action::List { host, compress });
    }
    if let Some(id) = kill_id {
        return Ok(Action::Kill {
            host,
            session_id: id,
            compress,
        });
    }

    Ok(Action::Connect {
        host,
        session_id,
        remote_dir,
        port,
        explicit_port,
        compress,
        gui,
    })
}

fn run(action: Action) -> Result<(), String> {
    match action {
        Action::Help => {
            print_help();
            Ok(())
        }
        Action::List { host, compress } => {
            let script = build_list_script();
            let out = run_remote_oneshot(&host, compress, &script)?;
            let sessions = parse_list_output(&out);
            if sessions.is_empty() {
                println!("No active nvssh sessions on {host}.");
                return Ok(());
            }
            println!("{:<12} {:<8} {}", "SESSION", "PID", "CWD");
            for s in sessions {
                println!("{:<12} {:<8} {}", s.id, s.pid, s.cwd);
            }
            Ok(())
        }
        Action::Kill {
            host,
            session_id,
            compress,
        } => {
            let script = build_kill_script(&session_id);
            let out = run_remote_oneshot(&host, compress, &script)?;
            if out.contains("KILLED\t") {
                println!("Killed session '{session_id}' on {host}.");
                Ok(())
            } else {
                Err(format!("Failed to kill session '{session_id}': {}", out.trim()))
            }
        }
        Action::Connect {
            host,
            session_id,
            remote_dir,
            port,
            explicit_port,
            compress,
            gui,
        } => {
            let (local_port, fell_back) = pick_local_port(port, explicit_port)?;
            if fell_back {
                eprintln!("[nvssh] static port {port} is busy, using {local_port}");
            }

            let script = build_ensure_script(session_id.as_deref(), remote_dir.as_deref());
            let (mut master, out) = SshMaster::connect_and_run(&host, compress, &script)?;
            let ensured = parse_ensure_output(&out)?;

            let verb = match ensured.action {
                SessionAction::Attached => "attaching to",
                SessionAction::Created => "created",
            };
            eprintln!(
                "[nvssh] {verb} session '{}' on {host} (local 127.0.0.1:{local_port})",
                ensured.id
            );

            master.forward_unix_socket(local_port, &ensured.socket_path)?;

            let server_addr = format!("127.0.0.1:{local_port}");
            let status = if gui {
                Command::new("neovide")
                    .args(["--server", &server_addr])
                    .status()
                    .map_err(|e| format!("Failed to launch neovide: {e}"))?
            } else {
                Command::new("nvim")
                    .args(["--server", &server_addr, "--remote-ui"])
                    .status()
                    .map_err(|e| format!("Failed to launch nvim: {e}"))?
            };

            master.close();

            if !status.success() {
                // Non-zero exit from nvim can still happen on forced close; report only signal/error cleanly
                eprintln!("[nvssh] client exited ({status})");
            }
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    match parse_args().and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("nvssh: {e}");
            ExitCode::FAILURE
        }
    }
}
