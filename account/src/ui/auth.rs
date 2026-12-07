//! 客户端令牌层
//!
//! 位于传输层 [`super::http`] 之上，专门处理令牌交互：
//! - 首次连接 / 令牌过期后自动 `PUT /api/token` 申请；
//! - 每个请求自动带 `x-auth-token` 头；
//! - 收到 401 `token_invalid` 时清缓存、重新申请并重试一次（避免并发请求
//!   同时过期导致的假失败）；
//! - 申请不到令牌（被其他客户端占用 / 后端不可达）返回
//!   [`HttpError::AuthLost`]，界面层据此「返回连接页」。
//!
//! 令牌与「地址 + 协议」绑定：切换后端地址或 HTTP 版本时缓存自动失效，
//! 必须重新申请（不同后端各自持有自己的令牌）。

use super::http::{self, HttpError, HttpVersion};
use serde_json::Value;
use std::sync::Mutex;

/// 缓存的令牌（只保留最近一次成功申请的）。
#[derive(Debug, Clone)]
struct Cached {
    token: String,
    base: String,
    version: HttpVersion,
}

/// 全局令牌缓存；`None` 表示尚未申请或已作废。
static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

/// 取缓存的令牌（地址或协议不匹配时视为没有）。
pub fn cached(base: &str, version: HttpVersion) -> Option<String> {
    lock()
        .as_ref()
        .filter(|c| c.base == base && c.version == version)
        .map(|c| c.token.clone())
}

/// 清除缓存（断开连接 / 关闭服务器 / 退出）。
pub fn clear() {
    *lock() = None;
}

/// 申请令牌（`PUT /api/token`）。
///
/// 成功即写入缓存；失败统一转成 [`HttpError::AuthLost`]——对界面来说
/// 「拿不到令牌」都意味着无法继续通信（需要回连接页）。
pub fn acquire(base: &str, version: HttpVersion) -> Result<String, HttpError> {
    let value = http::send(
        "PUT",
        base,
        "/api/token",
        Some(serde_json::json!({})),
        version,
        None,
    )
    .map_err(|e| HttpError::AuthLost(format!("无法获取令牌：{}", e.message())))?;
    let token = value["token"].as_str().unwrap_or_default().to_string();
    if token.is_empty() {
        return Err(HttpError::AuthLost("后端未返回令牌".to_string()));
    }
    log::info!("已获取客户端令牌（{} 位）", token.len());
    *lock() = Some(Cached {
        token: token.clone(),
        base: base.to_string(),
        version,
    });
    Ok(token)
}

/// PUT 请求（读类操作），自动带令牌。
pub fn put(
    base: &str,
    path: &str,
    body: Option<Value>,
    version: HttpVersion,
) -> Result<Value, HttpError> {
    send_with_token("PUT", base, path, body, version)
}

/// POST 请求（写类操作），自动带令牌。
pub fn post(
    base: &str,
    path: &str,
    body: Option<Value>,
    version: HttpVersion,
) -> Result<Value, HttpError> {
    send_with_token("POST", base, path, body, version)
}

/// 存活探测：能拿到令牌且 `/api/live` 返回 ok 才算存活。
///
/// 令牌问题会以 [`HttpError::AuthLost`] 返回，让调用方回到连接页。
pub fn ping(base: &str, version: HttpVersion) -> Result<bool, HttpError> {
    let value = put(base, "/api/live", Some(serde_json::json!({})), version)?;
    Ok(value["status"].as_str() == Some("ok"))
}

/// 带令牌发送请求；令牌失效时重新申请并重试一次。
fn send_with_token(
    method: &str,
    base: &str,
    path: &str,
    body: Option<Value>,
    version: HttpVersion,
) -> Result<Value, HttpError> {
    let token = match cached(base, version) {
        Some(token) => token,
        None => acquire(base, version)?,
    };
    match http::send(method, base, path, body.clone(), version, Some(&token)) {
        Err(HttpError::AuthLost(err)) => {
            log::warn!("令牌失效（{err}），重新申请后重试 {method} {path}");
            clear();
            let token = acquire(base, version)?;
            http::send(method, base, path, body, version, Some(&token))
        }
        other => other,
    }
}

/// 取锁；持有者 panic 时仍可继续使用（缓存只是一枚字符串）。
fn lock() -> std::sync::MutexGuard<'static, Option<Cached>> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证缓存与「地址 + 协议」绑定：换地址或换协议都取不到旧令牌，
    /// `clear` 后一律为空。
    #[test]
    fn cache_should_be_bound_to_base_and_version() {
        clear();
        assert_eq!(cached("https://127.0.0.2:3000", HttpVersion::Http2), None);

        // 直接写入缓存（不发起网络请求）
        *lock() = Some(Cached {
            token: "abc123".into(),
            base: "https://127.0.0.2:3000".into(),
            version: HttpVersion::Http2,
        });
        assert_eq!(
            cached("https://127.0.0.2:3000", HttpVersion::Http2).as_deref(),
            Some("abc123")
        );
        // 地址不同 / 协议不同都视为没有令牌
        assert_eq!(cached("https://127.0.0.2:3001", HttpVersion::Http2), None);
        assert_eq!(cached("https://127.0.0.2:3000", HttpVersion::Http3), None);
        // 不相等断言：不能返回别的地址的令牌
        assert_ne!(
            cached("https://127.0.0.2:3001", HttpVersion::Http2).as_deref(),
            Some("abc123")
        );

        clear();
        assert_eq!(cached("https://127.0.0.2:3000", HttpVersion::Http2), None);
    }

    /// 验证旧令牌在地址变化后不会被复用：申请失败时不能悄悄用别的后端令牌。
    #[test]
    fn changing_base_should_require_new_token() {
        clear();
        *lock() = Some(Cached {
            token: "old".into(),
            base: "https://a:3000".into(),
            version: HttpVersion::Http2,
        });
        assert_eq!(cached("https://b:3000", HttpVersion::Http2), None);
        assert!(cached("https://a:3000", HttpVersion::Http2).is_some());
        clear();
    }
}
