//! 二合一版本启动器（单 exe）
//!
//! 同一个 exe 内：
//! - 主线程：GPUI 客户端界面；
//! - 后台线程：创建 Tokio 运行时，直接以默认配置启动服务器（绕过 CLI），
//!   监听 `127.0.0.2:3000`（HTTP/2）。
//!
//! Windows 下使用 `windows_subsystem = "windows"` 隐藏终端；客户端关闭时
//! 默认直接关闭服务器并退出，进程结束即服务器线程终止。
//!
//! 启动前会把当前工作目录切到 exe 所在目录，保证 `account.db`、`certs/`、
//! `__BACKUP` 都落在 exe 同目录。

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

fn main() {
    // 服务器默认路径使用当前工作目录下的 certs/，先切到 exe 所在目录
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let _ = std::env::set_current_dir(dir);
    }

    // 二合一版本忽略命令行参数：服务器直接使用全部默认参数
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .filter_module("gpui::window::a11y", log::LevelFilter::Warn)
        .init();

    // 后台线程运行服务器（与客户端同进程，不额外启动 exe）
    let _server_thread = std::thread::Builder::new()
        .name("account-server".to_string())
        .spawn(|| {
            if let Err(e) = account::server::launch::run_default_blocking() {
                log::error!("二合一版本内置服务器退出: {e:#}");
            }
        });
    if _server_thread.is_err() {
        log::error!("创建内置服务器线程失败");
    }

    // 主线程运行 GPUI 客户端；二合一模式关闭时默认关闭服务器并退出
    account::ui::launch::launch(true);
}
