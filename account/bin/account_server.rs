//! 计算端（后端服务器）启动器
//!
//! 启动 HTTP/2.0 TLS 服务器，默认监听 `127.0.0.2:3000`。
//! 启动逻辑（CLI 解析、证书、HTTP/2 与 HTTP/3、备份与回收）已抽到
//! `account::server::launch`，供独立计算端与二合一版本共用。
//!
//! 该 bin 仅用于 native 目标；wasm 目标下编译为空壳（由客户端 bin 承担）。
//!
//! 启动参数：
//! - `--ip <IP>`              监听 IP 地址（默认 `127.0.0.2`）
//! - `--port <端口>`           监听端口（默认 `3000`）
//! - `--db <路径>`             数据库文件路径（默认与程序同目录的 `account.db`）
//! - `--http-version <2|3>`   HTTP 版本（默认 2）
//! - `--backup-count <数量>`  自动备份最多保留数量（默认 10，至少 1）
//! - `-h/--help`              显示帮助

#[cfg(not(target_arch = "wasm32"))]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // 日志级别：debug 构建默认 debug 级；release 构建默认 info 级。
    // 仍可通过 RUST_LOG 覆盖。确保 release 至少能看到 info，debug 至少能看到 debug。
    #[cfg(debug_assertions)]
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("debug")).init();
    #[cfg(not(debug_assertions))]
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    account::server::launch::run_from_args(args).await
}

#[cfg(target_arch = "wasm32")]
fn main() {
    // wasm 目标下 server bin 为空壳
}
