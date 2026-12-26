#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// Some helpers are kept for API completeness across platforms.
#![allow(dead_code)]

mod app;
mod batch;
mod color;
mod commands;
mod config;
mod corrections;
mod detail;
mod edit;
mod exec;
mod files;
mod geom;
mod gfx;
mod i18n;
mod icon_art;
mod install;
mod instance;
mod logging;
mod media;
mod photo;
mod platform;
mod tab;
mod ui;
mod update;
mod view;
mod window;

use std::path::PathBuf;

static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Log how long startup has taken so far (`RUST_LOG=lumeo=info`).
pub fn startup_mark(stage: &str) {
    let t0 = *START.get_or_init(std::time::Instant::now);
    log::info!("startup: {stage} at {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
}

pub fn app_icon() -> Option<winit::window::Icon> {
    let s = 64;
    winit::window::Icon::from_rgba(icon_art::icon_rgba(s), s, s).ok()
}

fn main() {
    START.get_or_init(std::time::Instant::now);
    install::home();
    let mut new_window = false;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut after_update = false;
    let mut old_pid: Option<u32> = None;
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
            // the old program, which must end before this one can take over
            "--after-update" => after_update = true,
            pid if after_update && old_pid.is_none() && pid.bytes().all(|b| b.is_ascii_digit()) => old_pid = pid.parse().ok(),
            "--check-update" => std::process::exit(if update::print() { 0 } else { 1 }),
            "--help" | "-h" => {
                println!("Usage: lumeo [--new-window] [--register | --unregister | --check-update] [FILES OR FOLDERS...]");
                return;
            }
            _ => paths.push(PathBuf::from(a)),
        }
    }
    logging::init();
    let paths: Vec<PathBuf> = paths
        .into_iter()
        .map(|p| std::path::absolute(&p).unwrap_or(p))
        .collect();
    if let Some(pid) = old_pid {
        platform::wait_for_exit(pid, std::time::Duration::from_secs(10));
    }
    let single = std::env::var_os("LUMEO_MULTI_INSTANCE").is_none();
    if single && instance::forward(&paths, new_window) {
        return;
    }
    platform::announce_running();
    startup_mark("single-instance check");
    let event_loop = match winit::event_loop::EventLoop::<app::UserEvent>::with_user_event().build() {
        Ok(e) => e,
        Err(e) => {
            log::error!("event loop: {e}");
            return;
        }
    };
    startup_mark("event loop");
    let proxy = event_loop.create_proxy();
    if single {
        instance::serve(proxy.clone());
    }
    let mut app = app::App::new(proxy, paths, new_window);
    app.updates.installed = install::finish();
    if after_update {
        app.session = install::Session::take();
    }
    startup_mark("config");
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| event_loop.run_app(&mut app)));
    // ratings still waiting to be written
    media::marks::flush(|_, _, _| {});
    match run {
        Ok(Ok(())) => {
            if let Some(version) = app.updates.ready() {
                match install::apply(version) {
                    Ok(()) => log::info!("updated to {version}"),
                    Err(e) => log::error!("update: {e}"),
                }
            }
            if app.restart {
                install::restart();
            }
            log::info!("exit")
        }
        Ok(Err(e)) => log::error!("event loop: {e}"),
        Err(_) => {
            // the panic hook has already written the details to the log
            let text = i18n::tf("crash.text", &[&logging::log_path().display().to_string()]);
            if std::env::var_os("LUMEO_TEST_CRASH").is_none() {
                rfd::MessageDialog::new().set_title("Lumeo").set_level(rfd::MessageLevel::Error).set_description(text).show();
            }
            std::process::exit(101);
        }
    }
}
