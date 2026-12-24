#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod autostart;
mod core;
mod dns;
mod envtools;
mod http;
mod nodes;
mod pac;
mod palette;
mod pass;
mod proxy;
mod settings;
mod single;
mod tray;
mod winutil;

use std::sync::Arc;

fn has_arg(args: &[String], name: &str) -> bool {
    args.iter().any(|arg| arg.eq_ignore_ascii_case(name))
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
    ] {
        std::env::remove_var(name);
    }
    settings::cleanup_legacy_logs();
    if has_arg(&args, "--uninstall") {
        core::uninstall_cleanup();
        return Ok(());
    }
    let background = has_arg(&args, "--background");
    let quit_requested = has_arg(&args, "--quit");
    if !single::try_acquire(background, quit_requested) {
        return Ok(());
    }
    if quit_requested {
        single::shutdown();
        return Ok(());
    }

    if cfg!(not(debug_assertions)) {
        autostart::cleanup_old_autostart();
        std::thread::spawn(|| {
            if settings::default_autostart() {
                if !autostart::is_current() {
                    let _ = autostart::install();
                }
            } else {
                autostart::remove();
            }
        });
    }
    core::start_startup_async();

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("DeraDNS")
        .with_app_id("DeraDNS")
        .with_inner_size([500.0, 440.0])
        .with_decorations(false)
        .with_resizable(false)
        .with_visible(!background);
    if let Some(icon) = app::load_icon_data() {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        centered: true,
        vsync: true,
        ..Default::default()
    };
    let result = eframe::run_native(
        "DeraDNS",
        options,
        Box::new(move |cc| Ok(Box::new(app::DeraApp::new(cc, background)))),
    );
    if result.is_err() {
        core::exit_cleanup("ошибка запуска окна");
    }
    tray::destroy();
    single::shutdown();
    result
}
