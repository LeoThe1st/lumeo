#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// Some helpers are kept for API completeness across platforms.
#![allow(dead_code)]

mod app;
mod commands;
mod config;
mod edit;
mod exec;
mod geom;
mod gfx;
mod i18n;
mod icon_art;
mod instance;
mod media;
mod platform;
mod tab;
mod ui;
mod view;
mod window;

use std::path::PathBuf;

pub fn app_icon() -> Option<winit::window::Icon> {
    let s = 64;
    winit::window::Icon::from_rgba(icon_art::icon_rgba(s), s, s).ok()
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let mut new_window = false;
    let mut paths: Vec<PathBuf> = Vec::new();
    for a in std::env::args_os().skip(1) {
        let s = a.to_string_lossy();
        match s.as_ref() {
            "--new-window" | "-n" => new_window = true,
            "--register" => {
                match platform::register_file_associations() {
                    Ok(()) => println!("File associations registered."),
                    Err(e) => eprintln!("{e}"),
                }
                return;
            }
            "--unregister" => {
                match platform::unregister_file_associations() {
                    Ok(()) => println!("File associations removed."),
                    Err(e) => eprintln!("{e}"),
                }
                return;
            }
            "--version" | "-V" => {
                println!("lumeo {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                println!("Usage: lumeo [--new-window] [--register | --unregister] [FILES OR FOLDERS...]");
                return;
            }
            _ => paths.push(PathBuf::from(a)),
        }
    }
    let paths: Vec<PathBuf> = paths
        .into_iter()
        .map(|p| std::path::absolute(&p).unwrap_or(p))
        .collect();
    let single = std::env::var_os("LUMEO_MULTI_INSTANCE").is_none();
    if single && instance::forward(&paths, new_window) {
        return;
    }
    let event_loop = match winit::event_loop::EventLoop::<app::UserEvent>::with_user_event().build() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("event loop: {e}");
            return;
        }
    };
    let proxy = event_loop.create_proxy();
    if single {
        instance::serve(proxy.clone());
    }
    let mut app = app::App::new(proxy, paths, new_window);
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("{e}");
    }
}
