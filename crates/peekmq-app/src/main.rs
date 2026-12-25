//! PeekMQ desktop app.

// Release builds on Windows are GUI apps: no console window behind them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod client_tables;
mod exchange_table;
mod format;
mod i18n;
mod live_plot;
mod metrics;
mod queue_table;
mod routing_layout;
mod settings;
mod store;

use std::sync::OnceLock;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

pub use i18n::error_text;

rust_i18n::i18n!("locales", fallback = "en");

/// Broker I/O runs on tokio; GPUI has its own executor and awaits the handles.
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("peekmq-io")
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

/// The window icon, for X11. Windows takes it from the exe's icon resource
/// (see build.rs), macOS from the app bundle, Wayland from the .desktop file.
#[cfg(target_os = "linux")]
fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    let png = include_bytes!("../resources/peekmq.png");
    image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .ok()
        .map(|icon| std::sync::Arc::new(icon.into_rgba8()))
}

#[cfg(not(target_os = "linux"))]
fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    None
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            app::init(cx);
            let bounds = Bounds::centered(None, size(px(1240.), px(780.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(900.), px(560.))),
                    // Wayland matches it to peekmq.desktop for the icon.
                    app_id: Some("peekmq".into()),
                    icon: window_icon(),
                    // Custom title bar, but keep a window title for the taskbar
                    // and accessibility tools.
                    titlebar: Some(TitlebarOptions {
                        title: Some("PeekMQ".into()),
                        ..TitleBar::title_bar_options()
                    }),
                    ..TitleBar::window_options()
                },
                cx,
                |window, cx| cx.new(|cx| app::PeekMq::new(window, cx)),
            )
            .detach_and_log_err(cx);
        });
}
