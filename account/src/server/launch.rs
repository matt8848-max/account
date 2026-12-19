//! 服务器启动逻辑（CLI / 默认配置 / HTTP/2 与 HTTP/3 服务）
//!
//! 独立计算端 `account_server` 与二合一版本 `account_combined` 共用本模块：
//! - 独立计算端：`run_from_args(args)` 解析 CLI 参数后启动；
//! - 二合一版本：`run_default_blocking()` 绕过 CLI，直接使用全部默认参数启动。
//!
//! 启动顺序：创建 `__BACKUP` → 打开数据库前备份 → 打开/迁移数据库 →
//! 到期则回收空闲页（回收前备份）→ 准备证书 → 监听 HTTP/2 或 HTTP/3。

use super::api::{self, AppState};
use super::backup;
use super::db;
use anyhow::{Context, Result};
use axum_server::tls_rustls::RustlsConfig;
use rcgen::{CertificateParams, KeyPair};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// 默认监听 IP
pub const DEFAULT_IP: &str = "127.0.0.2";
/// 默认端口
pub const DEFAULT_PORT: u16 = 3000;
/// 支持的 HTTP 版本：2 = TCP + TLS（axum-server），3 = UDP + QUIC（h3）
pub const HTTP_VERSIONS: [u8; 2] = [2, 3];
/// HTTP/3 的 TLS ALPN 标识
pub const H3_ALPN: &[u8] = b"h3";
/// 证书文件路径
pub const CERT_PEM: &str = "certs/cert.pem";
pub const KEY_PEM: &str = "certs/key.pem";
/// 数据库文件名（默认与程序同目录）
pub const DB_FILE_NAME: &str = "account.db";
/// 自动备份默认数量
pub const DEFAULT_BACKUP_COUNT: usize = 10;

/// 服务器启动配置（CLI 解析结果或默认配置）。
#[derive(Debug, Clone)]
pub struct Cli {
    /// 监听 IP
    pub ip: String,
    /// 监听端口
    pub port: u16,
    /// 数据库文件路径
    pub db: PathBuf,
    /// HTTP 版本（2 或 3）
    pub http_version: u8,
    /// 自动备份最多保留数量
    pub backup_count: usize,
}

impl Default for Cli {
    fn default() -> Self {
        Self {
            ip: DEFAULT_IP.to_string(),
            port: DEFAULT_PORT,
            db: default_db_path(),
            http_version: 2,
            backup_count: DEFAULT_BACKUP_COUNT,
        }
    }
}

/// 解析命令行参数（从进程参数读取）
pub fn parse_args() -> Result<Option<Cli>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    parse_args_from(&args)
}

/// 解析命令行参数（与进程参数解耦，便于单元测试直接传入参数列表）
///
/// 支持 `--ip` / `--port` / `--db` / `--http-version` / `--backup-count`
/// 的 `<值>` 与 `=<值>` 两种写法，以及 `-h/--help`。参数缺失或不合法时返回错误；
/// `--help` 打印帮助后返回 `Ok(None)` 表示正常退出。
pub fn parse_args_from(args: &[String]) -> Result<Option<Cli>> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print_help();
        return Ok(None);
    }

    let mut cli = Cli::default();

    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let (key, inline_val) = match arg.split_once('=') {
            Some((k, v)) => (k, Some(v.to_string())),
            None => (arg.as_str(), None),
        };
        let mut take_value = |name: &str| -> Result<String> {
            if let Some(v) = &inline_val {
                Ok(v.clone())
            } else {
                it.next()
                    .cloned()
                    .with_context(|| format!("参数 {name} 缺少值"))
            }
        };
        match key {
            "--ip" => {
                let v = take_value("--ip")?;
                if v.trim().is_empty() {
                    return Err(anyhow::anyhow!("--ip 不能为空"));
                }
                cli.ip = v;
            }
            "--port" => {
                let v = take_value("--port")?;
                // 端口 0 会让系统随机分配，客户端无法预知，故与解析失败同视为非法
                cli.port = v
                    .trim()
                    .parse::<u16>()
                    .with_context(|| format!("--port 应为 1~65535 的整数: {v}"))?;
                if cli.port == 0 {
                    return Err(anyhow::anyhow!("--port 不能为 0"));
                }
            }
            "--db" => {
                let v = take_value("--db")?;
                if v.trim().is_empty() {
                    return Err(anyhow::anyhow!("--db 不能为空"));
                }
                cli.db = PathBuf::from(v);
            }
            "--http-version" => {
                let v = take_value("--http-version")?;
                let parsed = v
                    .trim()
                    .parse::<u8>()
                    .with_context(|| format!("--http-version 应为 2 或 3: {v}"))?;
                if !HTTP_VERSIONS.contains(&parsed) {
                    return Err(anyhow::anyhow!("--http-version 仅支持 2 或 3: {v}"));
                }
                cli.http_version = parsed;
            }
            "--backup-count" => {
                let v = take_value("--backup-count")?;
                let parsed = v
                    .trim()
                    .parse::<usize>()
                    .with_context(|| format!("--backup-count 应为正整数: {v}"))?;
                if parsed == 0 {
                    return Err(anyhow::anyhow!("--backup-count 必须大于 0"));
                }
                cli.backup_count = parsed;
            }
            other => {
                return Err(anyhow::anyhow!("未知参数: {other}（使用 --help 查看帮助）"));
            }
        }
    }

    Ok(Some(cli))
}

/// 打印 CLI 帮助
pub fn print_help() {
    println!("记账软件计算端（account_server）");
    println!();
    println!("用法: account_server [选项]");
    println!();
    println!("选项:");
    println!("    --ip <地址>             监听 IP 地址（默认 {DEFAULT_IP}）");
    println!("    --port <端口>           监听端口（默认 {DEFAULT_PORT}）");
    println!("    --db <路径>             数据库文件路径（默认与程序同目录下的 {DB_FILE_NAME}）");
    println!("    --http-version <2|3>    HTTP 版本（2=HTTPS/HTTP2，3=QUIC/HTTP3，默认 2）");
    println!(
        "    --backup-count <数量>   自动备份最多保留数量（默认 {DEFAULT_BACKUP_COUNT}，至少 1）"
    );
    println!("    -h, --help              显示帮助");
}

/// 默认数据库路径：与可执行文件同目录下的 account.db
pub fn default_db_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(DB_FILE_NAME)))
        .unwrap_or_else(|| PathBuf::from(DB_FILE_NAME))
}

/// 当前本地时间，形如 `UTC+8 2026-10-31 12:34:56`。
///
/// 时区取自**系统时区**而非固定东八区：server 只编译为 native 目标，
/// 因此可以直接使用 `chrono::Local`（wasm 无系统时区概念，不在此列）。
pub fn now_local() -> String {
    use chrono::Offset;

    let now = chrono::Local::now();
    // local_minus_utc() 给出相对 UTC 的秒数（含夏令时），据此拼出 UTC±H[:MM] 标签
    let offset_secs = now.offset().fix().local_minus_utc();
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let abs = offset_secs.unsigned_abs();
    let hours = abs / 3600;
    let minutes = (abs % 3600) / 60;
    // 整点时区省略分钟（UTC+8），半小时/45 分钟时区保留两位分钟（UTC+5:30）
    let zone = if minutes == 0 {
        format!("UTC{sign}{hours}")
    } else {
        format!("UTC{sign}{hours}:{minutes:02}")
    };
    format!("{zone} {}", now.format("%Y-%m-%d %H:%M:%S"))
}

/// 从命令行参数启动服务器（独立计算端使用）。
pub async fn run_from_args(args: Vec<String>) -> Result<()> {
    let Some(cli) = parse_args_from(&args)? else {
        return Ok(());
    };
    run_cli(cli).await
}

/// 使用全部默认配置启动服务器（二合一版本使用，绕过 CLI）。
pub async fn run_default() -> Result<()> {
    run_cli(Cli::default()).await
}

/// 在独立线程 / 同步上下文中用默认配置启动服务器。
///
/// 内部创建 Tokio 多线程运行时；用于二合一版本的后台服务器线程。
pub fn run_default_blocking() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("创建服务器 Tokio 运行时失败")?;
    runtime.block_on(run_default())
}

/// 按给定配置执行服务器启动流程。
pub async fn run_cli(cli: Cli) -> Result<()> {
    // 统一 rustls 加密提供者（aws-lc-rs）：HTTP/2（axum-server）与 HTTP/3（quinn）
    // 必须使用同一个进程级默认提供者，否则 `ServerConfig::builder()` 会 panic。
    // 已安装过时返回 Err，忽略即可。
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    // 后端启动时自动创建 __BACKUP 目录（即使首次尚无数据库）
    let backup_dir = backup::backup_dir(&cli.db);
    if let Err(e) = std::fs::create_dir_all(&backup_dir) {
        log::warn!("创建备份目录失败 {}: {e:#}", backup_dir.display());
    }

    // 打开数据库之前备份：避免迁移等操作改动原始数据库
    let db_existed = cli.db.exists();
    if db_existed {
        match backup::startup_backup(&cli.db, cli.backup_count) {
            Ok(Some(path)) => log::info!("启动自动备份完成: {}", path.display()),
            Ok(None) => {}
            Err(e) => log::error!("启动自动备份失败: {e:#}"),
        }
    }

    // 打开数据库（默认与 server 同目录）
    let conn =
        db::open(&cli.db).with_context(|| format!("初始化数据库失败: {}", cli.db.display()))?;
    let db_ver = db::db_version(&conn)?;
    log::info!("数据库已就绪: {}", cli.db.display());

    // 距离上次空闲页回收超过 45 天（或从未执行过）时：先备份再 VACUUM
    if db_existed {
        match backup::maybe_reclaim_free_pages(&conn, &cli.db, cli.backup_count) {
            Ok(true) => log::info!("已回收数据库空闲页"),
            Ok(false) => {}
            Err(e) => log::warn!("空闲页回收失败（下次启动重试）: {e:#}"),
        }
    }

    // 准备 TLS 证书（不存在则自动生成自签名证书），返回 PEM 字节：
    // HTTP/2 交给 axum-server，HTTP/3 交给 quinn/rustls。
    let (cert_pem, key_pem) = ensure_cert_files().await.context("准备 TLS 证书失败")?;

    let addr: SocketAddr = format!("{}:{}", cli.ip, cli.port)
        .parse()
        .with_context(|| format!("无效监听地址: {}:{}", cli.ip, cli.port))?;

    log::info!("记账计算端启动: {} (HTTP/{})", addr, cli.http_version);
    log::info!("API 版本: {}", api::API_VERSION);
    log::info!(
        "客户端令牌: 单客户端，有效期 {}s（滑动续期）",
        super::auth::TOKEN_TTL.as_secs()
    );
    log::info!("数据库版本: {db_ver}");
    log::info!("自动备份保留数量: {}", cli.backup_count);
    log::info!("当前时间: {}", now_local());

    match cli.http_version {
        3 => serve_http3(conn, addr, &cert_pem, &key_pem).await,
        _ => serve_http2(conn, addr, &cert_pem, &key_pem).await,
    }
}

/// HTTP/2（TLS + axum-server）
async fn serve_http2(
    conn: rusqlite::Connection,
    addr: SocketAddr,
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<()> {
    let tls_config = RustlsConfig::from_pem(cert_pem.to_vec(), key_pem.to_vec())
        .await
        .context("构建 HTTP/2 TLS 配置失败")?;

    let shutdown_handle = axum_server::Handle::new();
    let state = AppState {
        conn: Arc::new(Mutex::new(conn)),
        shutdown: api::Shutdown::for_http2(shutdown_handle.clone()),
        tokens: super::auth::TokenStore::new(),
    };
    let app = api::router(state);

    log::info!("监听 https://{addr}（HTTP/2）");
    axum_server::bind_rustls(addr, tls_config)
        .handle(shutdown_handle)
        .serve(app.into_make_service())
        .await
        .context("HTTP/2 服务器运行失败")?;
    log::info!("服务器已关闭");
    Ok(())
}

/// HTTP/3（QUIC + h3 + h3-axum）
async fn serve_http3(
    conn: rusqlite::Connection,
    addr: SocketAddr,
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<()> {
    let state = AppState {
        conn: Arc::new(Mutex::new(conn)),
        shutdown: api::Shutdown::for_http3(),
        tokens: super::auth::TokenStore::new(),
    };
    let shutdown = state.shutdown.clone();
    let app = api::router(state);

    let server_config = build_quic_server_config(cert_pem, key_pem)?;
    let endpoint = quinn::Endpoint::server(server_config, addr)
        .with_context(|| format!("QUIC 监听失败: {addr}"))?;

    log::info!("监听 udp://{addr}（HTTP/3 / QUIC）");
    loop {
        tokio::select! {
            _ = shutdown.wait() => {
                log::info!("收到关闭请求，停止 QUIC 监听");
                endpoint.close(0u32.into(), b"shutdown");
                break;
            }
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { break };
                let app = app.clone();
                tokio::spawn(async move {
                    if let Err(e) = handle_h3_connection(incoming, app).await {
                        log::warn!("HTTP/3 连接异常: {e:#}");
                    }
                });
            }
        }
    }
    log::info!("服务器已关闭");
    Ok(())
}

/// 处理一条 QUIC 连接：逐条接受 H3 请求并交给 axum Router。
async fn handle_h3_connection(incoming: quinn::Incoming, app: axum::Router) -> Result<()> {
    let conn = incoming.await.context("QUIC 握手失败")?;
    let h3_conn = h3_quinn::Connection::new(conn);
    let mut h3 = h3::server::builder()
        .build::<_, bytes::Bytes>(h3_conn)
        .await
        .context("建立 H3 连接失败")?;

    loop {
        match h3.accept().await {
            Ok(Some(resolver)) => {
                if let Err(e) = h3_axum::serve_h3_with_axum(app.clone(), resolver).await {
                    log::warn!("H3 请求处理失败: {e}");
                }
            }
            Ok(None) => break,
            Err(e) => {
                if h3_axum::is_graceful_h3_close(&e) {
                    break;
                }
                return Err(anyhow::anyhow!("H3 连接错误: {e}"));
            }
        }
    }
    Ok(())
}

/// 构建 QUIC 的 rustls 配置（ALPN 固定为 `h3`）。
fn build_quic_server_config(cert_pem: &[u8], key_pem: &[u8]) -> Result<quinn::ServerConfig> {
    use std::io::Cursor;

    let certs = rustls_pemfile::certs(&mut Cursor::new(cert_pem))
        .collect::<std::result::Result<Vec<_>, _>>()
        .context("解析证书失败")?;
    let key = rustls_pemfile::private_key(&mut Cursor::new(key_pem))
        .context("解析私钥失败")?
        .ok_or_else(|| anyhow::anyhow!("证书文件缺少私钥"))?;

    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .context("构建 H3 TLS 配置失败")?
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .context("构建 H3 TLS 配置失败")?;
    tls.alpn_protocols = vec![H3_ALPN.to_vec()];

    let quic =
        quinn::crypto::rustls::QuicServerConfig::try_from(tls).context("构建 QUIC 加密配置失败")?;
    Ok(quinn::ServerConfig::with_crypto(Arc::new(quic)))
}

/// 准备 TLS 证书文件：存在则读取，否则生成自签名证书并写盘。
///
/// 返回 `(cert_pem, key_pem)` 字节，供 HTTP/2 与 HTTP/3 共用。
async fn ensure_cert_files() -> Result<(Vec<u8>, Vec<u8>)> {
    if Path::new(CERT_PEM).exists() && Path::new(KEY_PEM).exists() {
        log::info!("加载已有证书: {CERT_PEM}");
        let cert = std::fs::read(CERT_PEM).context("读取证书失败")?;
        let key = std::fs::read(KEY_PEM).context("读取私钥失败")?;
        return Ok((cert, key));
    }
    log::info!("生成自签名证书（HTTPS / QUIC 共用）...");

    let key_pair = KeyPair::generate().context("生成密钥失败")?;
    let mut params = CertificateParams::new(vec!["127.0.0.2".to_string(), "localhost".to_string()])
        .context("创建证书参数失败")?;
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let cert = params.self_signed(&key_pair).context("生成自签证书失败")?;

    let cert_pem = cert.pem().into_bytes();
    let key_pem = key_pair.serialize_pem().into_bytes();
    std::fs::create_dir_all("certs").context("创建 certs 目录失败")?;
    std::fs::write(CERT_PEM, &cert_pem).context("写入证书文件失败")?;
    std::fs::write(KEY_PEM, &key_pem).context("写入密钥文件失败")?;
    log::info!("自签名证书生成: {CERT_PEM}（客户端需信任该证书）");
    Ok((cert_pem, key_pem))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证默认数据库路径：应为程序可执行文件同目录的绝对路径 account.db
    #[test]
    fn default_db_path_is_exe_dir() {
        let p = default_db_path();
        assert!(p.is_absolute(), "默认 db 应为绝对路径（exe 同目录）");
        assert_eq!(
            p.file_name().unwrap().to_str().unwrap(),
            DB_FILE_NAME,
            "默认 db 文件名应为 account.db"
        );
    }

    /// 把 `&[&str]` 参数列表转成 `parse_args_from` 需要的 `Vec<String>`
    fn argv(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// 验证默认参数：未指定时使用默认 IP / 端口 3000 / HTTP 版本 2 /
    /// 备份数量 10，且数据库默认落在程序同目录
    #[test]
    fn parse_args_should_use_defaults() {
        let cli = parse_args_from(&argv(&[]))
            .expect("空参数应解析成功")
            .expect("非 --help 应返回 Some");
        assert_eq!(cli.ip, DEFAULT_IP);
        assert_eq!(cli.port, DEFAULT_PORT);
        assert_eq!(cli.http_version, 2);
        assert_eq!(cli.backup_count, DEFAULT_BACKUP_COUNT);
        assert_eq!(cli.backup_count, 10);
        assert_eq!(
            cli.db.file_name().and_then(|n| n.to_str()),
            Some(DB_FILE_NAME)
        );
        // 不相等断言：端口不能被解析成 0（0 会让系统随机分配端口）
        assert_ne!(cli.port, 0);
    }

    /// 验证 `Cli::default()` 与 CLI 默认值一致（二合一版本绕过 CLI 使用它）
    #[test]
    fn cli_default_should_match_cli_defaults() {
        let cli = Cli::default();
        assert_eq!(cli.ip, DEFAULT_IP);
        assert_eq!(cli.port, DEFAULT_PORT);
        assert_eq!(cli.http_version, 2);
        assert_eq!(cli.backup_count, DEFAULT_BACKUP_COUNT);
        assert_eq!(
            cli.db.file_name().and_then(|n| n.to_str()),
            Some(DB_FILE_NAME)
        );
        // 不相等断言：默认配置不能使用 HTTP/3
        assert_ne!(cli.http_version, 3);
    }

    /// 验证 `--port` 与 `--http-version` 的两种写法（空格分隔 / `=` 内联）都能解析
    #[test]
    fn parse_args_should_accept_port_and_http_version() {
        let cli = parse_args_from(&argv(&["--port", "8080", "--http-version", "3"]))
            .expect("解析应成功")
            .expect("非 --help 应返回 Some");
        assert_eq!(cli.port, 8080);
        assert_eq!(cli.http_version, 3);

        let cli = parse_args_from(&argv(&["--port=65535", "--http-version=2"]))
            .expect("解析应成功")
            .expect("非 --help 应返回 Some");
        assert_eq!(cli.port, 65535);
        assert_eq!(cli.http_version, 2);
        // 不相等断言：端口参数不能被忽略而回退到默认值
        assert_ne!(cli.port, DEFAULT_PORT);
    }

    /// 验证 `--backup-count` 的两种写法都能解析，默认值为 10
    #[test]
    fn parse_args_should_accept_backup_count() {
        let cli = parse_args_from(&argv(&["--backup-count", "5"]))
            .expect("解析应成功")
            .expect("非 --help 应返回 Some");
        assert_eq!(cli.backup_count, 5);

        let cli = parse_args_from(&argv(&["--backup-count=20"]))
            .expect("解析应成功")
            .expect("非 --help 应返回 Some");
        assert_eq!(cli.backup_count, 20);
        // 不相等断言：不能忽略参数回退到默认 10
        assert_ne!(cli.backup_count, DEFAULT_BACKUP_COUNT);
    }

    /// 验证非法取值一律报错（不静默回退默认值），合法取值不误判
    #[test]
    fn parse_args_should_reject_invalid_values() {
        // 端口：0、越界、非数字、缺值
        for bad in [
            vec!["--port", "0"],
            vec!["--port", "65536"],
            vec!["--port", "abc"],
            vec!["--port"],
        ] {
            assert!(parse_args_from(&argv(&bad)).is_err(), "应拒绝: {bad:?}");
        }
        // HTTP 版本：只允许 2 或 3
        for bad in [
            vec!["--http-version", "1"],
            vec!["--http-version", "4"],
            vec!["--http-version", "http2"],
        ] {
            assert!(parse_args_from(&argv(&bad)).is_err(), "应拒绝: {bad:?}");
        }
        // 备份数量：0、负数、非数字、缺值
        for bad in [
            vec!["--backup-count", "0"],
            vec!["--backup-count", "-1"],
            vec!["--backup-count", "abc"],
            vec!["--backup-count"],
        ] {
            assert!(parse_args_from(&argv(&bad)).is_err(), "应拒绝: {bad:?}");
        }
        // 未知参数
        assert!(parse_args_from(&argv(&["--unknown", "1"])).is_err());
        // 空 IP / 空 db
        assert!(parse_args_from(&argv(&["--ip", "  "])).is_err());
        assert!(parse_args_from(&argv(&["--db", ""])).is_err());

        // 不相等断言：合法端口必须被判为合法（防止校验过严把正常参数也拒了）
        assert!(parse_args_from(&argv(&["--port", "3000"])).is_ok());
    }

    /// 验证本地时间格式：`UTC±H[:MM] YYYY-MM-DD HH:MM:SS`。
    #[test]
    fn now_local_format() {
        let s = now_local();
        let (zone, time) = s.split_once(' ').expect("应包含时区标签与时间两部分");
        assert!(
            zone.starts_with("UTC+") || zone.starts_with("UTC-"),
            "时区标签应以 UTC± 开头，实际 {zone}"
        );
        let rest = &zone[3..];
        let digits = &rest[1..];
        let (hours, minutes) = match digits.split_once(':') {
            Some((h, m)) => (h, m),
            None => (digits, "00"),
        };
        assert!(
            !hours.is_empty() && hours.chars().all(|c| c.is_ascii_digit()),
            "小时部分非法: {zone}"
        );
        assert_eq!(minutes.len(), 2, "分钟部分应为两位: {zone}");
        assert!(
            minutes.chars().all(|c| c.is_ascii_digit()),
            "分钟部分非法: {zone}"
        );
        assert_eq!(time.len(), 19, "时间字符串长度应为 19，实际 {time}");
        assert_eq!(&time[4..5], "-");
        assert_eq!(&time[7..8], "-");
        assert_eq!(&time[10..11], " ");
        assert_eq!(&time[13..14], ":");
        assert_eq!(&time[16..17], ":");
    }
}
