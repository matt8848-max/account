//! 桌面端启动逻辑（account_client 与 account_combined 共用）
//!
//! - 安装 rustls 加密提供者；
//! - 初始化客户端日志；
//! - 创建初始窗口（主显示器可用区域的 80%×80%，居中）；
//! - 打开 `AccountApp` 根视图。
//!
//! `combined = true` 时进入二合一模式：关闭窗口默认直接关闭服务器并退出，
//! 不弹「是否关闭服务器」询问。

use super::app::AccountApp;
use gpui_kit::{AppContext as _, TaskExt as _};

/// 启动桌面客户端事件循环。
///
/// 该函数会阻塞直到应用退出；二合一版本在调用返回后进程结束（后台服务器线程随之终止）。
pub fn launch(combined: bool) {
    // 统一 rustls 加密提供者（aws-lc-rs；HTTP/3 客户端与 GPUI / reqwest 共用）
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    // 客户端日志：RUST_LOG 可覆盖。
    // 过滤 `gpui::window::a11y` 的 info 噪声（输入框外框 Presentational +
    // track_focus 导致的误报），warn/error 级 a11y 问题仍会显示。
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .filter_module("gpui::window::a11y", log::LevelFilter::Warn)
        .init();

    gpui_kit::application()
        .with_assets(super::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let mut options = gpui_kit::WindowOptions {
                icon: super::assets::window_icon(),
                ..Default::default()
            };
            // 初始窗口取主显示器可用区域的 80%，并居中显示
            if let Some(display) = cx.primary_display() {
                let bounds = display.visible_bounds();
                let width = bounds.size.width * 0.8;
                let height = bounds.size.height * 0.8;
                let origin = gpui_kit::point(
                    bounds.origin.x + (bounds.size.width - width) / 2.0,
                    bounds.origin.y + (bounds.size.height - height) / 2.0,
                );
                options.window_bounds = Some(gpui_kit::WindowBounds::Windowed(
                    gpui_kit::Bounds::new(origin, gpui_kit::size(width, height)),
                ));
            }
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(move |cx| AccountApp::new_with_options(window, cx, combined))
            })
            .detach_and_log_err(cx);
        });
}
