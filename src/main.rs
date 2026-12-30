//! RustyAmp — a classic-style media player with a music library, visualizations,
//! video playback and a Model Context Protocol server for local AI assistants.

mod audio;
mod control;
mod dlna;
mod core;
mod library;
mod mcp;
mod playlist;
mod probe;
mod remote;
mod skin;
mod tv;
mod ui;
mod update;
mod util;
mod video;
mod viz;

use std::path::PathBuf;

const HELP: &str = "\
RustyAmp — classic-style media player

USAGE:
    rustyamp [FILES/FOLDERS...]     Open the player (files are queued and played;
                                  if a player is already open they're sent to it)
    rustyamp mcp                    Run the MCP server on stdio (for AI assistants)
    rustyamp scan [FOLDER...]       Add folders to the library and scan them
    rustyamp status                 Print the running player's status as JSON
    rustyamp <play|pause|toggle|stop|next|previous>
                                  Control the running player
    rustyamp update [--check]       Check for a new version and install it
    rustyamp --help                 Show this help
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("rustyamp: {e:#}");
            1
        }
    };
    std::process::exit(code);
}

fn run(args: Vec<String>) -> anyhow::Result<()> {
    match args.first().map(|s| s.as_str()) {
        Some("-h") | Some("--help") | Some("help") => {
            print!("{HELP}");
            Ok(())
        }
        Some("-V") | Some("--version") => {
            println!("rustyamp {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("mcp") => mcp::run(),
        Some("update") => {
            match update::check()? {
                None => println!("rustyamp {} is up to date", env!("CARGO_PKG_VERSION")),
                Some(a) => {
                    println!("rustyamp {} is available (installed: {})", a.version, env!("CARGO_PKG_VERSION"));
                    if args.iter().any(|a| a == "--check") {
                        return Ok(());
                    }
                    println!("downloading {} …", a.asset.url);
                    match update::install(&a)? {
                        update::Outcome::Quit => println!("installer started"),
                        update::Outcome::Restart => println!("updated; restart RustyAmp"),
                        update::Outcome::Message(m) => println!("{m}"),
                    }
                }
            }
            Ok(())
        }
        Some("scan") => {
            let mut lib = library::Library::open_default()?;
            for f in &args[1..] {
                let added = lib.add_folder(&PathBuf::from(f))?;
                println!("watching {added}");
            }
            let report = lib.scan_all(&mut |n, p| {
                if n % 100 == 0 {
                    eprintln!("  {n} files… {}", p.display());
                }
            })?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            let _ = control::call("library_changed", serde_json::json!({}));
            Ok(())
        }
        Some(cmd @ ("status" | "play" | "pause" | "toggle" | "stop" | "next" | "previous")) => {
            let v = control::call(cmd, serde_json::json!({}))?;
            println!("{}", serde_json::to_string_pretty(&v)?);
            Ok(())
        }
        _ => {
            let files: Vec<PathBuf> = args.iter().filter(|a| !a.starts_with('-')).map(PathBuf::from).collect();
            // Hand files to an already-running player instead of opening a second window.
            if !files.is_empty() && control::is_running() {
                let abs: Vec<String> = files
                    .iter()
                    .map(|f| std::fs::canonicalize(f).unwrap_or(f.clone()).to_string_lossy().to_string())
                    .collect();
                control::call("queue_add", serde_json::json!({"paths": abs, "play_now": true}))?;
                return Ok(());
            }
            ui::run(files)
        }
    }
}
