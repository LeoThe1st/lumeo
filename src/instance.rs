//! Single-instance support: a second launch forwards its paths to the running
//! instance over a local socket and exits.

use crate::app::UserEvent;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, Stream, prelude::*};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use winit::event_loop::EventLoopProxy;

#[derive(serde::Serialize, serde::Deserialize)]
struct Request {
    paths: Vec<PathBuf>,
    new_window: bool,
}

fn socket_name() -> String {
    // per-user name so different users don't collide
    let user = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default();
    let user: String = user.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!("lumeo-{user}.sock")
}

/// Try to hand the request to a running instance. Returns true on success.
pub fn forward(paths: &[PathBuf], new_window: bool) -> bool {
    let Ok(name) = socket_name().to_ns_name::<GenericNamespaced>() else { return false };
    let Ok(mut conn) = Stream::connect(name) else { return false };
    let req = Request { paths: paths.to_vec(), new_window };
    let Ok(mut line) = serde_json::to_string(&req) else { return false };
    line.push('\n');
    crate::platform::allow_foreground_switch();
    if conn.write_all(line.as_bytes()).is_err() {
        return false;
    }
    let _ = conn.flush();
    // wait for the ack so the other side has the data before we exit
    let mut ack = String::new();
    let _ = BufReader::new(&conn).read_line(&mut ack);
    true
}

/// Start listening for other instances. Returns false if another instance owns the socket.
pub fn serve(proxy: EventLoopProxy<UserEvent>) -> bool {
    let Ok(name) = socket_name().to_ns_name::<GenericNamespaced>() else { return false };
    let listener = match ListenerOptions::new().name(name).create_sync() {
        Ok(l) => l,
        Err(e) => {
            log::warn!("single-instance listener: {e}");
            return false;
        }
    };
    std::thread::Builder::new()
        .name("ipc".into())
        .spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { continue };
                let mut reader = BufReader::new(&conn);
                let mut line = String::new();
                if reader.read_line(&mut line).is_ok() {
                    if let Ok(req) = serde_json::from_str::<Request>(&line) {
                        let _ = proxy.send_event(UserEvent::Ipc { paths: req.paths, new_window: req.new_window });
                    }
                }
                let mut w = &conn;
                let _ = w.write_all(b"ok\n");
            }
        })
        .ok();
    true
}
