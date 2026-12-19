//! 日期/月份选择封装
//!
//! 使用 gpui-kit `DatePicker`，避免手输日期：
//! - 交易时间 / 查询起止：日期 + 时间（分钟精度），显示 `%Y-%m-%d %H:%M`
//! - 统计月份：显示 `%Y-%m`（选择任意日期后取年月）
//!
//! gpui-kit 0.12 的 `DatePicker` 改用 `jiff` 的时间类型，
//! 而项目其余部分（数据库字符串、`chrono::Local` 等）仍用 chrono，
//! 因此这里集中做 **chrono ↔ jiff** 转换：页面只看到 `NaiveDateTime`，
//! jiff 细节不外泄。本模块只做状态创建、读取与格式转换；渲染由各页面直接使用 `DatePicker`。

use super::app::AccountApp;
use chrono::{Datelike as _, NaiveDate, NaiveDateTime, Timelike as _};
use gpui_kit::AppContext as _;
use gpui_kit::component::date_picker::{DatePickerState, DateTime as PickerDate};
use gpui_kit::component::time_field::TimePrecision;
use gpui_kit::{Context, Entity, Window};
use jiff::civil::DateTime as JiffDateTime;

/// 日期时间显示格式（DatePicker 输入框）。
pub const DATETIME_FORMAT: &str = "%Y-%m-%d %H:%M";
/// 月份显示格式。
pub const MONTH_FORMAT: &str = "%Y-%m";
/// 提交给后端的 ISO 时间格式。
pub const API_DATETIME_FORMAT: &str = "%Y-%m-%dT%H:%M:%S";

/// chrono 时间 → jiff 时间（越界返回 `None`，不会 panic）。
fn to_jiff(dt: NaiveDateTime) -> Option<JiffDateTime> {
    JiffDateTime::new(
        dt.year() as i16,
        dt.month() as i8,
        dt.day() as i8,
        dt.hour() as i8,
        dt.minute() as i8,
        dt.second() as i8,
        dt.nanosecond() as i32,
    )
    .ok()
}

/// jiff 时间 → chrono 时间（越界返回 `None`）。
fn from_jiff(dt: JiffDateTime) -> Option<NaiveDateTime> {
    let date = dt.date();
    let time = dt.time();
    NaiveDate::from_ymd_opt(date.year() as i32, date.month() as u32, date.day() as u32)?
        .and_hms_nano_opt(
            time.hour() as u32,
            time.minute() as u32,
            time.second() as u32,
            time.subsec_nanosecond() as u32,
        )
}

/// 创建日期时间选择器（分钟精度）。
pub fn new_datetime_picker(
    window: &mut Window,
    cx: &mut Context<AccountApp>,
    default: Option<NaiveDateTime>,
) -> Entity<DatePickerState> {
    cx.new(|cx| {
        let mut state = DatePickerState::new(window, cx)
            .time_precision(TimePrecision::Minute)
            .date_format(DATETIME_FORMAT)
            .default_time(jiff::civil::time(0, 0, 0, 0));
        if let Some(dt) = default.and_then(to_jiff) {
            state.set_date_time(dt, window, cx);
        }
        state
    })
}

/// 创建月份选择器（显示 `YYYY-MM`）。
pub fn new_month_picker(
    window: &mut Window,
    cx: &mut Context<AccountApp>,
    default: Option<NaiveDate>,
) -> Entity<DatePickerState> {
    cx.new(|cx| {
        let mut state = DatePickerState::new(window, cx).date_format(MONTH_FORMAT);
        if let Some(date) = default {
            let jiff_date =
                jiff::civil::date(date.year() as i16, date.month() as i8, date.day() as i8);
            state.set_date(jiff_date, window, cx);
        }
        state
    })
}

/// 读取选择器中的日期时间；未选择返回 None。
pub fn picker_datetime(state: &DatePickerState) -> Option<NaiveDateTime> {
    match state.date_time() {
        PickerDate::Single(Some(dt)) => from_jiff(dt),
        _ => None,
    }
}

/// 把 chrono 时间写回选择器（越界时忽略，保持原值）。
///
/// 页面不直接接触 jiff：需要回填时间时统一走这里。
pub fn set_picker_datetime(
    state: &mut DatePickerState,
    dt: NaiveDateTime,
    window: &mut Window,
    cx: &mut Context<DatePickerState>,
) {
    if let Some(jiff_dt) = to_jiff(dt) {
        state.set_date_time(jiff_dt, window, cx);
    }
}

/// 读取选择器中的月份（`YYYY-MM`）；未选择返回 None。
pub fn picker_month(state: &DatePickerState) -> Option<String> {
    picker_datetime(state).map(|dt| dt.format(MONTH_FORMAT).to_string())
}

/// 当前本地日期时间（精确到分钟）。
pub fn now_local() -> NaiveDateTime {
    let now = chrono::Local::now().naive_local();
    now.with_second(0)
        .unwrap_or(now)
        .with_nanosecond(0)
        .unwrap_or(now)
}

/// 当前时间往前 N 天。
pub fn now_minus_days(days: i64) -> NaiveDateTime {
    now_local() - chrono::Duration::days(days)
}

/// 当前本地月份 `YYYY-MM`。
pub fn now_month() -> String {
    chrono::Local::now().format(MONTH_FORMAT).to_string()
}

/// `YYYY-MM` 月份 → 该月 1 日的日期；格式非法返回 `None`。
pub fn month_start_date(month: &str) -> Option<NaiveDate> {
    let (year, month) = month.trim().split_once('-')?;
    let year = year.parse::<i32>().ok()?;
    let month = month.parse::<u32>().ok()?;
    NaiveDate::from_ymd_opt(year, month, 1)
}

/// 日期时间 → 后端 ISO 字符串（补秒）。
pub fn to_api_datetime(dt: NaiveDateTime) -> String {
    dt.format(API_DATETIME_FORMAT).to_string()
}

/// 后端 ISO 字符串 → 日期时间；兼容不带秒的旧格式。
pub fn from_api_datetime(text: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text, API_DATETIME_FORMAT)
        .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M"))
        .ok()
}

/// 后端 ISO 时间 → 界面显示（`YYYY-MM-DD HH:MM`）；解析失败原样返回。
pub fn display_api_datetime(text: &str) -> String {
    from_api_datetime(text)
        .map(|dt| dt.format(DATETIME_FORMAT).to_string())
        .unwrap_or_else(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证后端时间格式补秒与解析可互相还原。
    #[test]
    fn api_datetime_should_roundtrip() {
        let dt = NaiveDate::from_ymd_opt(2026, 11, 17)
            .unwrap()
            .and_hms_opt(20, 5, 0)
            .unwrap();
        let text = to_api_datetime(dt);
        assert_eq!(text, "2026-11-17T20:05:00");
        assert_eq!(from_api_datetime(&text), Some(dt));
        assert_eq!(from_api_datetime("2026-11-17T20:05"), Some(dt));
        assert_eq!(from_api_datetime("abc"), None);
        assert_eq!(
            display_api_datetime("2026-11-17T20:05:00"),
            "2026-11-17 20:05"
        );
        // 不相等断言：不能把不带秒的字符串原样当带秒格式
        assert_ne!(text, "2026-11-17T20:05");
    }

    /// 验证月份格式。
    #[test]
    fn month_format_should_be_year_month() {
        let dt = NaiveDate::from_ymd_opt(2026, 1, 31)
            .unwrap()
            .and_hms_opt(23, 59, 0)
            .unwrap();
        assert_eq!(dt.format(MONTH_FORMAT).to_string(), "2026-01");
        // 不相等断言：不能包含日
        assert_ne!(dt.format(MONTH_FORMAT).to_string(), "2026-01-31");
    }

    /// 验证 chrono ↔ jiff 转换可往返（DatePicker 用 jiff，项目其余用 chrono）。
    #[test]
    fn jiff_chrono_conversion_should_roundtrip() {
        let dt = NaiveDate::from_ymd_opt(2026, 11, 17)
            .unwrap()
            .and_hms_opt(20, 5, 0)
            .unwrap();
        let jiff_dt = to_jiff(dt).expect("合法时间应可转换为 jiff");
        assert_eq!(from_jiff(jiff_dt), Some(dt));
        // 不相等断言：转换不能丢分钟，也不能变成相邻分钟
        assert_ne!(from_jiff(jiff_dt), Some(dt - chrono::Duration::minutes(1)));
        assert_ne!(from_jiff(jiff_dt), Some(dt + chrono::Duration::minutes(1)));
    }

    /// 验证月份 → 月初日期转换：合法月份得到 1 日，非法月份返回 None。
    #[test]
    fn month_start_date_should_parse_month() {
        let d = month_start_date("2026-12").expect("合法月份");
        assert_eq!(d, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
        assert_eq!(month_start_date("2026-13"), None);
        assert_eq!(month_start_date("bad"), None);
        // 不相等断言：不能取到月末或其他月份
        assert_ne!(d, NaiveDate::from_ymd_opt(2026, 12, 2).unwrap());
        assert_ne!(d, NaiveDate::from_ymd_opt(2026, 11, 1).unwrap());
    }
}
