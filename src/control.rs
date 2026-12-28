//! Local control channel between the running player and other processes (the MCP server,
//! or a second `rustyamp <files>` invocation). Newline-delimited JSON over 127.0.0.1 TCP,
//! authenticated with a random token stored in a user-only file.

use crate::core::Core;
use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Serialize, Deserialize)]
struct ControlFile {
    port: u16,
    token: String,
    pid: u32,
}

fn control_path() -> PathBuf {
    crate::util::data_dir().join("control.json")
}

fn write_control_file(cf: &ControlFile) -> Result<()> {
    let text = serde_json::to_string(cf)?;
    let path = control_path();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?;
        f.write_all(text.as_bytes())?;
    }
    #[cfg(not(unix))]
    std::fs::write(&path, text)?;
    Ok(())
}

/// Start the control server for this player instance.
pub fn start_server(core: Arc<Mutex<Core>>, on_change: Arc<dyn Fn() + Send + Sync>) -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let token = crate::util::random_token();
    write_control_file(&ControlFile { port, token: token.clone(), pid: std::process::id() })?;
    std::thread::Builder::new().name("control".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let core = core.clone();
            let token = token.clone();
            let on_change = on_change.clone();
            std::thread::spawn(move || {
                let _ = handle_conn(stream, core, &token, on_change);
            });
        }
    })?;
    Ok(())
}

pub fn remove_control_file() {
    if let Ok(text) = std::fs::read_to_string(control_path()) {
        if let Ok(cf) = serde_json::from_str::<ControlFile>(&text) {
            if cf.pid == std::process::id() {
                let _ = std::fs::remove_file(control_path());
            }
        }
    }
}

fn handle_conn(stream: TcpStream, core: Arc<Mutex<Core>>, token: &str, on_change: Arc<dyn Fn() + Send + Sync>) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(300)))?;
    let mut writer = stream.try_clone()?;
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(&line) {
            Ok(req) => {
                if req.get("token").and_then(|t| t.as_str()) != Some(token) {
                    json!({"ok": false, "error": "unauthorized"})
                } else {
                    let cmd = req.get("cmd").and_then(|c| c.as_str()).unwrap_or("status").to_string();
                    let args = req.get("args").cloned().unwrap_or(json!({}));
                    let result = core.lock().execute(&cmd, &args);
                    on_change();
                    match result {
                        Ok(v) => json!({"ok": true, "result": v}),
                        Err(e) => json!({"ok": false, "error": e.to_string()}),
                    }
                }
            }
            Err(e) => json!({"ok": false, "error": format!("bad request: {e}")}),
        };
        writer.write_all(resp.to_string().as_bytes())?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    Ok(())
}

/// Client side: send one command to the running player.
pub fn call(cmd: &str, args: Value) -> Result<Value> {
    let text = std::fs::read_to_string(control_path()).context("player is not running")?;
    let cf: ControlFile = serde_json::from_str(&text)?;
    let addr = format!("127.0.0.1:{}", cf.port);
    let stream = TcpStream::connect_timeout(&addr.parse()?, Duration::from_millis(800))
        .context("player is not running")?;
    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
    let mut w = stream.try_clone()?;
    let req = json!({"token": cf.token, "cmd": cmd, "args": args});
    w.write_all(req.to_string().as_bytes())?;
    w.write_all(b"\n")?;
    w.flush()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    let resp: Value = serde_json::from_str(&line).context("bad response from player")?;
    if resp["ok"].as_bool() == Some(true) {
        Ok(resp["result"].clone())
    } else {
        Err(anyhow!("{}", resp["error"].as_str().unwrap_or("player error")))
    }
}

pub fn is_running() -> bool {
    call("status", json!({})).is_ok()
}

/// Launch the GUI player in the background and wait for it to accept commands.
pub fn launch_player() -> Result<()> {
    if is_running() {
        return Ok(());
    }
    let exe = std::env::current_exe()?;
    std::process::Command::new(exe)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("could not launch the player")?;
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(250));
        if is_running() {
            return Ok(());
        }
    }
    Err(anyhow!("player did not start within 15 seconds"))
}
