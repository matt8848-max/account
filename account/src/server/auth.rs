//! 单客户端令牌层
//!
//! 后端只保留**一个**令牌，只与持正确令牌的客户端通信，避免第二个客户端
//! 悄悄接入同一个数据库（隐式 bug：以前谁都能读写同一份数据）。
//!
//! 规则：
//! - 客户端首次连接（或令牌过期后）调用 `PUT /api/token` 申请；
//! - 已有未过期令牌时拒绝申请（`TokenError::AlreadyTaken`），防止抢占；
//! - 令牌有效期 5.5 分钟：前端每 5 分钟探测一次存活，多留 30 秒余量，
//!   避免探测与失效正好撞上；
//! - 每次通过校验都会**滑动续期**（再看 5.5 分钟）；
//! - 令牌只存在内存里，进程重启即失效，客户端会重新申请。
//!
//! 本模块是纯状态机（不依赖 axum），HTTP 层在 [`crate::server::api`] 里
//! 负责把错误映射成状态码与 JSON。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 令牌有效期：5.5 分钟。
pub const TOKEN_TTL: Duration = Duration::from_secs(330);

/// 客户端携带令牌的请求头名称。
pub const TOKEN_HEADER: &str = "x-auth-token";

/// 令牌相关的拒绝原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenError {
    /// 已有客户端占用（存在未过期令牌）。
    AlreadyTaken,
    /// 没有有效令牌（从未申请，或已过期）。
    Missing,
}

impl TokenError {
    /// 面向用户的错误说明。
    pub fn message(self) -> &'static str {
        match self {
            Self::AlreadyTaken => "已有其他客户端连接，请先断开该客户端",
            Self::Missing => "令牌失效，请重新申请",
        }
    }

    /// 机器可读错误码（前端据此判断能否自动恢复）。
    pub fn code(self) -> &'static str {
        match self {
            Self::AlreadyTaken => "token_taken",
            Self::Missing => "token_invalid",
        }
    }
}

/// 一条令牌记录：值 + 过期时刻。
#[derive(Debug, Clone)]
struct Token {
    value: String,
    expires_at: Instant,
}

/// 令牌仓库（多线程共享；HTTP/2 与 HTTP/3 共用同一实例）。
#[derive(Debug, Clone)]
pub struct TokenStore {
    inner: Arc<Mutex<Option<Token>>>,
}

impl TokenStore {
    /// 新建空仓库（还没有客户端连接）。
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(None)),
        }
    }

    /// 申请令牌。
    ///
    /// - 没有未过期令牌：签发新令牌并返回；
    /// - 已有未过期令牌：返回 [`TokenError::AlreadyTaken`]。
    pub fn issue(&self) -> Result<String, TokenError> {
        self.issue_at(Instant::now())
    }

    /// 校验令牌；通过时滑动续期，返回是否通过。
    pub fn validate(&self, token: &str) -> bool {
        self.validate_at(token, Instant::now())
    }

    /// 主动作废当前令牌（测试与调试用）。
    pub fn clear(&self) {
        *self.lock() = None;
    }

    /// 当前令牌剩余有效期；无有效令牌时为 `None`。
    pub fn expires_in(&self) -> Option<Duration> {
        let guard = self.lock();
        let token = guard.as_ref()?;
        token.expires_at.checked_duration_since(Instant::now())
    }

    /// `issue` 的可注入时钟版本（测试用，便于模拟过期）。
    fn issue_at(&self, now: Instant) -> Result<String, TokenError> {
        let mut guard = self.lock();
        if guard.as_ref().is_some_and(|token| token.expires_at > now) {
            return Err(TokenError::AlreadyTaken);
        }
        let value = random_token();
        *guard = Some(Token {
            value: value.clone(),
            expires_at: now + TOKEN_TTL,
        });
        Ok(value)
    }

    /// `validate` 的可注入时钟版本（测试用）。
    fn validate_at(&self, token: &str, now: Instant) -> bool {
        let mut guard = self.lock();
        match guard.as_mut() {
            // 令牌必须完全一致且未过期；命中后滑动续期。
            Some(current) if current.expires_at > now && current.value == token => {
                current.expires_at = now + TOKEN_TTL;
                true
            }
            _ => false,
        }
    }

    /// 取锁；持有者 panic 时仍可继续使用（单客户端场景不会带脏数据）。
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Token>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Default for TokenStore {
    fn default() -> Self {
        Self::new()
    }
}

/// 生成 32 位十六进制随机令牌。
///
/// 不引入 `rand`：`RandomState` 的密钥由标准库从操作系统熵源播种，
/// 每新建一个实例即重新取随机密钥；再混入当前纳秒时间戳，
/// 两次 `finish()` 拼起来即 128 位随机值，足够本地单用户场景使用。
fn random_token() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    fn draw(seed: u64) -> u64 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(seed);
        hasher.finish()
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    format!("{:016x}{:016x}", draw(nanos), draw(!nanos))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证首次申请成功、令牌为 32 位十六进制，且第二个客户端被拒绝。
    #[test]
    fn issue_should_reject_second_client_while_token_alive() {
        let store = TokenStore::new();
        let token = store.issue().expect("首次申请应成功");
        assert_eq!(token.len(), 32);
        assert!(
            token.chars().all(|c| c.is_ascii_hexdigit()),
            "令牌应为十六进制: {token}"
        );
        // 未过期时再次申请被拒绝（不能抢占已连接客户端）
        assert_eq!(store.issue(), Err(TokenError::AlreadyTaken));
        // 不相等断言：被拒绝时不能把原令牌换掉
        assert!(store.validate(&token));
    }

    /// 验证校验通过后会滑动续期：原本 330 秒的令牌在 300 秒被续期后，
    /// 到 600 秒仍然有效（未续期则早已过期）。
    #[test]
    fn validate_should_extend_expiry() {
        let store = TokenStore::new();
        let t0 = Instant::now();
        let token = store.issue_at(t0).unwrap();

        // 300 秒时校验通过 → 过期时间被推到 t0+630
        assert!(store.validate_at(&token, t0 + Duration::from_secs(300)));
        // 600 秒：若不续期已过期（t0+330），续期后仍有效
        assert!(store.validate_at(&token, t0 + Duration::from_secs(600)));
        // t0+1000 已超过最后一次续期的有效期（t0+930）
        assert!(!store.validate_at(&token, t0 + Duration::from_secs(1000)));
    }

    /// 验证过期后可重新申请，旧令牌失效，且新令牌与旧的不同。
    #[test]
    fn expired_token_should_be_replaced() {
        let store = TokenStore::new();
        let t0 = Instant::now();
        let old = store.issue_at(t0).unwrap();
        // 超过有效期后再申请：视为首次连接，签发新令牌
        let fresh = t0 + TOKEN_TTL + Duration::from_secs(1);
        let new = store.issue_at(fresh).expect("过期后应可重新申请");
        assert_ne!(old, new, "过期重签必须换新令牌");
        assert!(!store.validate_at(&old, fresh));
        assert!(store.validate_at(&new, fresh));
    }

    /// 验证错误令牌、空令牌、以及无令牌状态一律拒绝。
    #[test]
    fn wrong_or_missing_token_should_be_rejected() {
        let store = TokenStore::new();
        let now = Instant::now();
        // 从未申请：任何令牌都不通过
        assert!(!store.validate_at("any", now));
        assert!(!store.validate(""));
        assert_eq!(store.expires_in(), None);

        let token = store.issue_at(now).unwrap();
        assert!(store.validate_at(&token, now));
        // 错误令牌 / 前缀相同的令牌都不能通过
        assert!(!store.validate_at("deadbeef", now));
        assert!(!store.validate_at(&token[..31], now));
        // 不相等断言：正确令牌与错误令牌结果必须不同
        assert_ne!(
            store.validate_at(&token, now),
            store.validate_at(&token[..31], now)
        );

        // clear 后一律拒绝
        store.clear();
        assert!(!store.validate_at(&token, now));
        assert_eq!(store.expires_in(), None);
    }
}
