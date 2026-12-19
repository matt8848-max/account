//! 数据库自动备份与空闲页回收
//!
//! 职责：
//! - 在打开数据库前生成一次快照备份，保存到数据库同目录的 `__BACKUP/`；
//! - 控制备份数量上限（超出时删除最旧的备份）；
//! - 每 45 天执行一次 `VACUUM` 回收空闲页（回收前先备份），并在 `__BACKUP/`
//!   写入标识文件记录执行时间。
//!
//! 与 [`super::db`] 的关系：本模块只负责文件级快照、清理与 `VACUUM`，
//! 不参与任何 schema 迁移或业务读写。备份使用 SQLite 在线备份 API，
//! 能读到 WAL 中尚未 checkpoint 的数据。

use anyhow::{Context, Result};
use chrono::{DateTime, Local, NaiveDateTime, Utc};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 备份目录名（位于数据库文件所在目录下）。
pub const BACKUP_DIR_NAME: &str = "__BACKUP";
/// 空闲页回收标识文件名。
pub const VACUUM_MARKER_FILE: &str = "vacuum.marker";
/// 两次空闲页回收之间的最小间隔（天）：距离标识时间「超过」该值才再次回收。
pub const VACUUM_INTERVAL_DAYS: i64 = 45;

/// 返回数据库对应的备份目录：`<db 所在目录>/__BACKUP`。
pub fn backup_dir(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join(BACKUP_DIR_NAME)
}

/// 备份文件名：`{数据库名}_{时间戳}.db`（时间戳精确到毫秒，保证同秒多次备份也不重名）。
pub fn backup_file_name(db_stem: &str, now: NaiveDateTime) -> String {
    format!("{db_stem}_{}.db", now.format("%Y%m%d_%H%M%S_%3f"))
}

/// 读取数据库文件名（不含扩展名）作为备份名前缀；空名回退为 `account`。
fn db_stem_of(db_path: &Path) -> String {
    db_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "account".to_string())
}

/// 使用 SQLite 在线备份 API 把 `source` 完整复制到 `dest`。
///
/// 备份完成后 `dest` 是独立单文件数据库（不依赖源库的 `-wal` / `-shm`）。
fn snapshot_database(source: &Path, dest: &Path) -> Result<()> {
    let src = Connection::open(source)
        .with_context(|| format!("打开待备份数据库失败: {}", source.display()))?;
    let mut dst = Connection::open(dest)
        .with_context(|| format!("创建备份数据库失败: {}", dest.display()))?;
    {
        let backup = rusqlite::backup::Backup::new(&src, &mut dst).context("初始化在线备份失败")?;
        backup
            .run_to_completion(256, Duration::from_millis(5), None)
            .context("执行在线备份失败")?;
    }
    Ok(())
}

/// 生成一份备份并清理超出上限的旧备份。
///
/// - 数据库文件不存在时返回 `Ok(None)`（首次运行没有可备份内容）；
/// - 备份失败会删除不完整的备份文件并返回错误；
/// - `max_count` 是保留的最大备份数量。
pub fn create_backup(
    db_path: &Path,
    max_count: usize,
    now: NaiveDateTime,
) -> Result<Option<PathBuf>> {
    if !db_path.exists() {
        return Ok(None);
    }
    let dir = backup_dir(db_path);
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("创建备份目录失败: {}", dir.display()))?;

    let stem = db_stem_of(db_path);
    let base_name = backup_file_name(&stem, now);
    let mut dest = dir.join(&base_name);
    // 同一毫秒内重复备份（理论上少见）时追加序号，避免覆盖已有备份。
    if dest.exists() {
        let stem_part = base_name.trim_end_matches(".db");
        for n in 1..=1000 {
            let candidate = dir.join(format!("{stem_part}_{n}.db"));
            if !candidate.exists() {
                dest = candidate;
                break;
            }
        }
    }

    if let Err(e) = snapshot_database(db_path, &dest) {
        let _ = std::fs::remove_file(&dest);
        return Err(e);
    }
    log::info!("数据库备份已创建: {}", dest.display());
    let removed = prune_backups(&dir, max_count)?;
    if !removed.is_empty() {
        log::info!("清理旧备份 {} 个", removed.len());
    }
    Ok(Some(dest))
}

/// 列出备份目录中的 `.db` 备份文件，按文件名升序（即时间从旧到新）。
pub fn list_backups(dir: &Path) -> Result<Vec<PathBuf>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in
        std::fs::read_dir(dir).with_context(|| format!("读取备份目录失败: {}", dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        let is_db = path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("db"));
        if path.is_file() && is_db {
            files.push(path);
        }
    }
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    Ok(files)
}

/// 把备份数量裁剪到 `max_count` 以内，删除最旧的备份，返回被删除的文件列表。
pub fn prune_backups(dir: &Path, max_count: usize) -> Result<Vec<PathBuf>> {
    let mut files = list_backups(dir)?;
    let mut removed = Vec::new();
    while files.len() > max_count {
        let oldest = files.remove(0);
        std::fs::remove_file(&oldest)
            .with_context(|| format!("删除旧备份失败: {}", oldest.display()))?;
        removed.push(oldest);
    }
    Ok(removed)
}

/// 后端启动时的自动备份（在打开数据库之前调用）。
pub fn startup_backup(db_path: &Path, max_count: usize) -> Result<Option<PathBuf>> {
    create_backup(db_path, max_count, Local::now().naive_local())
}

/// 空闲页回收标识文件路径：`<备份目录>/vacuum.marker`。
pub fn vacuum_marker_path(db_path: &Path) -> PathBuf {
    backup_dir(db_path).join(VACUUM_MARKER_FILE)
}

/// 判断当前是否需要执行空闲页回收。
///
/// 规则：标识文件不存在、内容无法解析，或距离标识记录的时间
/// **超过** [`VACUUM_INTERVAL_DAYS`] 天 → 需要回收。
pub fn vacuum_due(marker_path: &Path, now: DateTime<Utc>) -> bool {
    let Ok(content) = std::fs::read_to_string(marker_path) else {
        return true;
    };
    let Ok(recorded) = DateTime::parse_from_rfc3339(content.trim()) else {
        return true;
    };
    now.signed_duration_since(recorded.with_timezone(&Utc))
        > chrono::Duration::days(VACUUM_INTERVAL_DAYS)
}

/// 写入空闲页回收标识文件（UTC RFC3339 时间）。
pub fn write_vacuum_marker(marker_path: &Path, now: DateTime<Utc>) -> Result<()> {
    if let Some(parent) = marker_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("创建备份目录失败: {}", parent.display()))?;
    }
    std::fs::write(marker_path, format!("{}\n", now.to_rfc3339()))
        .with_context(|| format!("写入回收标识失败: {}", marker_path.display()))?;
    Ok(())
}

/// 若满足回收条件：先备份数据库，再执行 `VACUUM`，成功后写入标识文件。
///
/// 返回 `Ok(true)` 表示本次执行了回收；`Ok(false)` 表示未到期跳过。
/// 备份失败时不会执行 `VACUUM`；`VACUUM` 失败时不会写标识文件。
pub fn reclaim_free_pages_if_due(
    conn: &Connection,
    db_path: &Path,
    max_count: usize,
    now: DateTime<Utc>,
) -> Result<bool> {
    let marker = vacuum_marker_path(db_path);
    if !vacuum_due(&marker, now) {
        return Ok(false);
    }
    let backup = create_backup(db_path, max_count, Local::now().naive_local())?;
    if let Some(path) = &backup {
        log::info!("空闲页回收前已备份: {}", path.display());
    }
    conn.execute_batch("VACUUM;")
        .context("VACUUM 回收空闲页失败")?;
    write_vacuum_marker(&marker, now)?;
    log::info!("空闲页回收完成，写入标识: {}", marker.display());
    Ok(true)
}

/// 运行时入口：使用当前 UTC 时间判断并执行空闲页回收。
pub fn maybe_reclaim_free_pages(
    conn: &Connection,
    db_path: &Path,
    max_count: usize,
) -> Result<bool> {
    reclaim_free_pages_if_due(conn, db_path, max_count, Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// 测试用临时目录：放在系统 temp 目录下，测试结束自动清理，
    /// 不在项目目录产生临时 db 文件。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "account_backup_test_{name}_{}_{}_{seq}",
                std::process::id(),
                nanos
            ));
            std::fs::create_dir_all(&path).expect("创建临时目录");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fixed_time() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 19)
            .unwrap()
            .and_hms_milli_opt(12, 34, 56, 789)
            .unwrap()
    }

    /// 验证备份文件名格式：包含数据库名前缀与毫秒时间戳，并以 .db 结尾。
    #[test]
    fn backup_file_name_should_include_stem_and_timestamp() {
        let name = backup_file_name("account", fixed_time());
        assert_eq!(name, "account_20261219_123456_789.db");
        // 不相等断言：不同时间必须生成不同文件名（避免互相覆盖）
        assert_ne!(
            name,
            backup_file_name("account", fixed_time() - chrono::Duration::days(1))
        );
    }

    /// 验证备份目录应位于数据库文件同级的 __BACKUP 下。
    #[test]
    fn backup_dir_should_sit_next_to_database() {
        let dir = backup_dir(Path::new("/tmp/data/account.db"));
        assert_eq!(dir, PathBuf::from("/tmp/data/__BACKUP"));
        assert_ne!(dir, PathBuf::from("/tmp/__BACKUP"));
    }

    /// 验证在线备份可完整复制数据，且备份文件可独立打开读取。
    #[test]
    fn create_backup_should_copy_database_data() {
        let tmp = TempDir::new("copy");
        let db_path = tmp.path().join("account.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT);
                 INSERT INTO t (name) VALUES ('a'), ('b');",
            )
            .unwrap();
        }

        let backup = create_backup(&db_path, 10, fixed_time())
            .unwrap()
            .expect("应生成备份");
        assert!(backup.exists());
        let conn = Connection::open(&backup).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2);
        // 不相等断言：备份不能是空库
        assert_ne!(count, 0);
    }

    /// 验证数据库不存在时不生成备份。
    #[test]
    fn create_backup_should_skip_when_database_missing() {
        let tmp = TempDir::new("missing");
        let db_path = tmp.path().join("account.db");
        let result = create_backup(&db_path, 10, fixed_time()).unwrap();
        assert!(result.is_none());
        assert!(!backup_dir(&db_path).exists());
    }

    /// 验证备份数量裁剪：超过上限时删除最旧的备份，保留最新的 N 个。
    #[test]
    fn prune_backups_should_remove_oldest_files() {
        let tmp = TempDir::new("prune");
        let dir = tmp.path().join("__BACKUP");
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..12 {
            let name = format!("account_202601{:02}_000000_000.db", i + 1);
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        // 标识类非 .db 文件不应参与裁剪
        std::fs::write(dir.join(VACUUM_MARKER_FILE), b"marker").unwrap();

        let removed = prune_backups(&dir, 10).unwrap();
        assert_eq!(removed.len(), 2);
        let remaining = list_backups(&dir).unwrap();
        assert_eq!(remaining.len(), 10);
        assert!(
            !remaining
                .iter()
                .any(|p| p.ends_with("account_20260101_000000_000.db"))
        );
        assert!(
            remaining
                .iter()
                .any(|p| p.ends_with("account_20260112_000000_000.db"))
        );
        // 不相等断言：裁剪后数量不能仍为 11
        assert_ne!(remaining.len(), 11);
    }

    /// 验证空闲页回收判定：无标识/损坏标识需要回收；
    /// 未超过 45 天跳过，超过 45 天执行。
    #[test]
    fn vacuum_due_should_check_marker_and_45_days() {
        let tmp = TempDir::new("due");
        let marker = tmp.path().join(VACUUM_MARKER_FILE);
        let now = DateTime::parse_from_rfc3339("2026-12-19T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        // 无标识
        assert!(vacuum_due(&marker, now));

        // 损坏标识 → 视为需要回收
        std::fs::write(&marker, "not-a-time").unwrap();
        assert!(vacuum_due(&marker, now));

        // 44 天前：未超过 45 天 → 不回收
        write_vacuum_marker(&marker, now - chrono::Duration::days(44)).unwrap();
        assert!(!vacuum_due(&marker, now));

        // 恰好 45 天：未「超过」→ 不回收
        write_vacuum_marker(&marker, now - chrono::Duration::days(45)).unwrap();
        assert!(!vacuum_due(&marker, now));

        // 46 天前：超过 45 天 → 回收
        write_vacuum_marker(&marker, now - chrono::Duration::days(46)).unwrap();
        assert!(vacuum_due(&marker, now));
        // 不相等断言：44 天与 46 天的判定结果必须不同
        let due_46 = vacuum_due(&marker, now);
        write_vacuum_marker(&marker, now - chrono::Duration::days(44)).unwrap();
        assert_ne!(due_46, vacuum_due(&marker, now));
    }

    /// 验证回收流程：到期时先备份、执行 VACUUM 并写入标识；再次调用不重复回收。
    #[test]
    fn reclaim_should_backup_vacuum_and_write_marker() {
        let tmp = TempDir::new("reclaim");
        let db_path = tmp.path().join("account.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE t (id INTEGER PRIMARY KEY, data TEXT);
                 INSERT INTO t (data) VALUES ('payload');",
            )
            .unwrap();
        }
        let conn = Connection::open(&db_path).unwrap();
        let now = DateTime::parse_from_rfc3339("2026-12-19T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let did = reclaim_free_pages_if_due(&conn, &db_path, 10, now).unwrap();
        assert!(did);
        let marker = vacuum_marker_path(&db_path);
        assert!(marker.exists());
        let backups = list_backups(&backup_dir(&db_path)).unwrap();
        assert_eq!(backups.len(), 1);
        // 不相等断言：回收后不能立刻再次触发
        let again = reclaim_free_pages_if_due(&conn, &db_path, 10, now).unwrap();
        assert!(!again);
        assert_ne!(again, did);

        // 备份文件仍然可读
        let backup_conn = Connection::open(&backups[0]).unwrap();
        let payload: String = backup_conn
            .query_row("SELECT data FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(payload, "payload");
    }
}
