//! `usage-helper`: forwards the usage figures that Claude Code and Codex report on this PC. See `docs/providers.md`.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use usage_helper::commands;

/// Forwards usage figures that Claude Code and Codex already report on this computer to your Display Hub.
#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    /// Keep the helper's settings here instead of the user's configuration folder.
    #[arg(long, global = true, hide = true)]
    config_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Connect to the hub. Paste the helper code from the app (Hub, Connect a helper) when asked (it is
    /// read from standard input, never from the command line).
    Login,
    /// Show the hub, what this computer reports, and recent activity.
    Status,
    /// Forget the hub on this computer.
    Logout,
    /// Claude Code status line: set `"statusLine": {"type": "command", "command": "usage-helper claude-statusline"}`
    /// in Claude Code's settings. Prints a short line and forwards the plan limits in the background.
    ClaudeStatusline {
        /// Print nothing; only forward. For piping from a status line script you already have.
        #[arg(long)]
        quiet: bool,
    },
    /// Ask Codex (`codex app-server`) for your ChatGPT plan's limits and send them. For Task Scheduler.
    CodexSync {
        /// The Codex executable, if `codex` isn't on PATH.
        #[arg(long)]
        codex: Option<PathBuf>,
        /// Show what Codex reports without sending it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Send the queued Claude Code figures (started by `claude-statusline`).
    #[command(hide = true)]
    SendPending,
}

fn finish(r: Result<String, String>) -> ExitCode {
    match r {
        Ok(m) => {
            println!("{m}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("usage-helper: {e}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let p = commands::profile(cli.config_dir);
    match cli.command {
        Cmd::Login => {
            if std::io::stdin().is_terminal() {
                eprint!("Paste the helper code from the app (Hub, Connect a helper), then press Enter: ");
                let _ = std::io::stderr().flush();
            }
            let mut line = String::new();
            if std::io::stdin().read_line(&mut line).is_err() || line.trim().is_empty() {
                eprintln!("usage-helper: no helper code given");
                return ExitCode::from(2);
            }
            let r = commands::login(&p, &line);
            zeroize::Zeroize::zeroize(&mut line);
            finish(r)
        }
        Cmd::Status => finish(commands::status(&p)),
        Cmd::Logout => finish(commands::logout(&p)),
        Cmd::ClaudeStatusline { quiet } => {
            // Always exits 0 with a line: Claude Code blanks the status line otherwise.
            commands::claude_statusline(
                &p,
                &mut std::io::stdin().lock(),
                &mut std::io::stdout().lock(),
                quiet,
                true,
            );
            ExitCode::SUCCESS
        }
        Cmd::CodexSync { codex, dry_run } => finish(commands::codex_sync(&p, codex.as_deref(), dry_run)),
        Cmd::SendPending => match commands::send_pending(&p) {
            Ok(_) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        },
    }
}
