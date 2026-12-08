mod config;
mod desktop;
mod render;
mod search;
mod sqlite_db;
mod svg_icon;
mod wayland;

use crate::config::socket_path;
use std::env;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

fn send_ipc(cmd: &str) -> Result<(), std::io::Error> {
    let mut stream = UnixStream::connect(socket_path())?;
    stream.write_all(cmd.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()
}

fn ensure_daemon_and_send(cmd: &str) -> Result<(), Box<dyn std::error::Error>> {
    if send_ipc(cmd).is_ok() {
        return Ok(());
    }
    if matches!(cmd, "toggle" | "open") {
        let exe = env::current_exe()?;
        let _ = Command::new(exe)
            .arg("daemon")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        for _ in 0..50 {
            thread::sleep(Duration::from_millis(10));
            if send_ipc(cmd).is_ok() {
                return Ok(());
            }
        }
    }
    Err(format!("maple-launcher daemon is not running (command: {cmd})").into())
}

fn main() {
    let arg = env::args().nth(1).unwrap_or_else(|| "daemon".to_string());
    match arg.as_str() {
        "daemon" => {
            if let Err(err) = wayland::run_daemon() {
                eprintln!("maple-launcher daemon error: {err}");
                std::process::exit(1);
            }
        }
        "toggle" | "open" | "close" | "reload" | "quit" => {
            if let Err(err) = ensure_daemon_and_send(&arg) {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
        "-h" | "--help" | "help" => {
            println!("Usage: maple-launcher [daemon|toggle|open|close|reload|quit]");
        }
        other => {
            eprintln!("Unknown command: {other}");
            std::process::exit(2);
        }
    }
}
