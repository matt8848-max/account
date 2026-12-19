//! 客户端根视图
//!
//! `AccountApp` 持有全部页面状态与输入框实体；具体页面渲染拆分到：
//! - `connect.rs` / `records.rs` / `master.rs` / `stats_page.rs`
//! - `main_layout.rs` 负责侧栏 + 内容 + 状态栏布局
//!
//! 网络请求统一通过 `http` 模块在后台线程执行，结果回到 UI 线程后
//! `cx.notify()` 触发重绘。

use super::app_state::{
    FlowView, HowToPage, ObjectStatView, Page, RecordView, SortOrder, TaskProgress, build_flows,
    is_acceptable_amount_input, now_str, recent_year_range, shift_month,
};
use super::auth;
use super::confirm::ConfirmAction;
use super::date;
use super::http::{self, HttpError, HttpVersion};
use super::update::{self, UpdateState};
use crate::server::export::month_bounds;
use crate::server::models::{Counterparty, Currency};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::date_picker::{DatePickerEvent, DatePickerState};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AppContext as _, Context, Entity, IntoElement, Render, Subscription, Window};
use serde_json::json;
use std::time::Duration;

pub(crate) const DEFAULT_BASE: &str = "https://127.0.0.2:3000";
/// 自动探测间隔：5 分钟
const LIVE_INTERVAL: Duration = Duration::from_secs(300);

/// 新建组草稿行（每条记录的可编辑状态）
pub struct GroupDraftRow {
    pub from_id: i64,
    pub to_id: i64,
    pub currency_id: i64,
    pub amount: Entity<InputState>,
    pub remark: Entity<InputState>,
    pub traded_at: Entity<DatePickerState>,
    /// 是否为预授权记录（默认 false，行内按钮切换）
    pub preauth: bool,
}

/// 重命名目标（内联编辑）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameTarget {
    Currency(i64),
    Counterparty(i64),
}

/// 单条记录编辑草稿（交易记录页的行内编辑态）
///
/// 与新建组的草稿行结构一致，只是编辑的是已存在的记录：
/// `old_traded_at` 用于定位月表（跨月编辑会迁移记录）。
pub struct RecordEditDraft {
    pub id: i64,
    /// 编辑前的交易时间（定位月表用）
    pub old_traded_at: String,
    pub from_id: i64,
    pub to_id: i64,
    pub currency_id: i64,
    pub amount: Entity<InputState>,
    pub remark: Entity<InputState>,
    pub traded_at: Entity<DatePickerState>,
    pub preauth: bool,
}

/// 客户端根视图。
pub struct AccountApp {
    pub(crate) address: Entity<InputState>,
    pub(crate) http_version: HttpVersion,
    pub(crate) connected: bool,
    pub(crate) connecting: bool,
    pub(crate) show_connect: bool,
    pub(crate) status_msg: String,
    pub(crate) live_ok: bool,
    pub(crate) live_at: String,
    pub(crate) api_version: String,

    pub(crate) page: Page,
    /// 使用说明页当前分页
    pub(crate) howto_tab: HowToPage,
    /// 二合一模式：关闭窗口时默认直接关闭服务器并退出（不弹询问）
    pub(crate) combined: bool,
    /// 已确认退出，避免窗口关闭回调重复弹窗
    pub(crate) exiting: bool,
    pub(crate) counterparties: Vec<Counterparty>,
    pub(crate) currencies: Vec<Currency>,

    pub(crate) query_from: Entity<DatePickerState>,
    pub(crate) query_to: Entity<DatePickerState>,
    pub(crate) query_cp: i64,
    pub(crate) records: Vec<RecordView>,
    pub(crate) records_order: SortOrder,
    pub(crate) new_group_name: Entity<InputState>,
    pub(crate) group_drafts: Vec<GroupDraftRow>,
    /// 正在编辑的单条记录（`None` 表示没有记录处于编辑态）
    pub(crate) record_edit: Option<RecordEditDraft>,

    pub(crate) new_currency_name: Entity<InputState>,
    pub(crate) new_cp_name: Entity<InputState>,
    pub(crate) new_cp_currency: i64,
    pub(crate) new_cp_balance: Entity<InputState>,
    pub(crate) cur_search: Entity<InputState>,
    pub(crate) cp_search: Entity<InputState>,
    pub(crate) renaming: Option<RenameTarget>,
    pub(crate) rename_input: Option<Entity<InputState>>,

    pub(crate) stats: Vec<ObjectStatView>,
    pub(crate) stats_from: Entity<DatePickerState>,
    pub(crate) stats_to: Entity<DatePickerState>,
    pub(crate) stats_cp: Vec<i64>,
    pub(crate) stats_search: Entity<InputState>,
    /// 桑基图/流向图数据（「画图」后填充）
    pub(crate) flows: Vec<FlowView>,
    /// 是否展示桑基图（查询/断开后重置）
    pub(crate) show_sankey: bool,

    /// 导出选项：是否附带「交易对象卡片」sheet
    pub(crate) export_cards: bool,
    /// 导出选项：是否附带「桑基图/流向图」sheet
    pub(crate) export_sankey: bool,

    pub(crate) toast: Option<String>,
    pub(crate) update_state: UpdateState,
    pub(crate) task: Option<TaskProgress>,
    pub(crate) detail_open: bool,

    /// 内容区（三个操作页共用）的滚动句柄：同时驱动横/竖滚动条。
    pub(crate) content_scroll: gpui_kit::ScrollHandle,

    pub(crate) _subscriptions: Vec<Subscription>,
}

impl AccountApp {
    /// 构造根视图并创建所有输入框实体（普通分离版客户端）。
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_options(window, cx, false)
    }

    /// 构造根视图；`combined = true` 表示二合一版本（关闭默认连带关闭服务器）。
    pub fn new_with_options(window: &mut Window, cx: &mut Context<Self>, combined: bool) -> Self {
        let address = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(DEFAULT_BASE)
                .placeholder("后端地址")
        });
        let query_from = date::new_datetime_picker(window, cx, Some(date::now_minus_days(7)));
        let query_to = date::new_datetime_picker(window, cx, Some(date::now_local()));
        let new_group_name =
            cx.new(|cx| InputState::new(window, cx).placeholder("组名称（≤64 字符）"));
        let new_currency_name =
            cx.new(|cx| InputState::new(window, cx).placeholder("货币名称，如 RMB"));
        let new_cp_name = cx.new(|cx| InputState::new(window, cx).placeholder("交易对象名称"));
        let new_cp_balance =
            cx.new(|cx| InputState::new(window, cx).placeholder("初始余额（可空）"));
        let cur_search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索货币"));
        let cp_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索交易对象（名称或货币）"));
        // 统计页默认近一年（当前月往前 11 个月 ~ 当前月）
        let stats_range = recent_year_range(&date::now_month());
        let stats_from = date::new_month_picker(
            window,
            cx,
            stats_range
                .as_ref()
                .and_then(|(from, _)| date::month_start_date(from)),
        );
        let stats_to = date::new_month_picker(
            window,
            cx,
            stats_range
                .as_ref()
                .and_then(|(_, to)| date::month_start_date(to)),
        );
        let stats_search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索交易对象"));

        let mut subscriptions = Vec::new();
        for input in [
            &address,
            &new_group_name,
            &new_currency_name,
            &new_cp_name,
            &new_cp_balance,
            &cur_search,
            &cp_search,
            &stats_search,
        ] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                |_: &mut Self, _: &Entity<InputState>, _: &InputEvent, _: &mut Window, cx| {
                    cx.notify();
                },
            ));
        }
        for picker in [&query_from, &query_to, &stats_from, &stats_to] {
            subscriptions.push(cx.subscribe_in(
                picker,
                window,
                |_: &mut Self,
                 _: &Entity<DatePickerState>,
                 _: &DatePickerEvent,
                 _: &mut Window,
                 cx| {
                    cx.notify();
                },
            ));
        }

        let mut app = Self {
            address,
            http_version: HttpVersion::Http2,
            connected: false,
            connecting: false,
            show_connect: true,
            status_msg: String::new(),
            live_ok: false,
            live_at: "未探测".to_string(),
            api_version: "未知".to_string(),
            page: Page::Records,
            howto_tab: HowToPage::default(),
            combined,
            exiting: false,
            counterparties: Vec::new(),
            currencies: Vec::new(),
            query_from,
            query_to,
            query_cp: 0,
            records: Vec::new(),
            records_order: SortOrder::NewestFirst,
            new_group_name,
            group_drafts: Vec::new(),
            record_edit: None,
            new_currency_name,
            new_cp_name,
            new_cp_currency: 0,
            new_cp_balance,
            cur_search,
            cp_search,
            renaming: None,
            rename_input: None,
            stats: Vec::new(),
            stats_from,
            stats_to,
            stats_cp: Vec::new(),
            stats_search,
            flows: Vec::new(),
            show_sankey: false,
            export_cards: false,
            export_sankey: false,
            toast: None,
            update_state: UpdateState::Idle,
            task: None,
            detail_open: false,
            content_scroll: gpui_kit::ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        app.spawn_live_loop(cx);
        app.spawn_update_check(cx);

        // 关窗处理：
        // - 未连接：直接退出；
        // - 二合一模式：默认直接关闭服务器并退出（不询问）；
        // - 普通分离版：弹出确认框询问是否关闭服务器。
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let Some(entity) = weak.upgrade() else {
                cx.quit();
                return false;
            };
            let (exiting, connected, combined) = {
                let app = entity.read(cx);
                (app.exiting, app.connected, app.combined)
            };
            if exiting {
                cx.quit();
                return false;
            }
            if !connected || http::session::active().is_none() {
                entity.update(cx, |this, _| {
                    this.exiting = true;
                });
                http::session::clear();
                auth::clear();
                cx.quit();
                return false;
            }
            if combined {
                entity.update(cx, |this, _| {
                    this.exiting = true;
                });
                close_server_blocking();
                http::session::clear();
                auth::clear();
                cx.quit();
                return false;
            }
            // 已弹出确认框时重复点关闭不再叠加弹窗
            if window.has_active_dialog(cx) {
                return false;
            }
            super::confirm::confirm_close_client(window, cx, entity);
            // 不让 DefWindowProc 再销毁一次窗口；由 GPUI 退出流程统一释放
            false
        });
        app
    }

    /// 退出前订阅金额输入框失焦校验：非法输入清空，合法保留。
    pub(crate) fn subscribe_amount_validation(
        &mut self,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sub = cx.subscribe_in(
            input,
            window,
            |_this: &mut Self,
             state: &Entity<InputState>,
             event: &InputEvent,
             window: &mut Window,
             cx: &mut Context<Self>| {
                if matches!(event, InputEvent::Blur) {
                    let text = state.read(cx).value().to_string();
                    if !is_acceptable_amount_input(&text) {
                        log::debug!("金额输入非法，已清空: {:?}", text.trim());
                        state.update(cx, |state, cx| {
                            state.set_value("", window, cx);
                        });
                    }
                }
                cx.notify();
            },
        );
        self._subscriptions.push(sub);
    }

    /// 关闭服务器并退出（普通客户端确认框「关闭服务器并退出」）。
    pub fn close_server_and_quit(&mut self, cx: &mut Context<Self>) {
        self.exiting = true;
        close_server_blocking();
        http::session::clear();
        auth::clear();
        cx.quit();
    }

    /// 仅退出客户端（普通客户端确认框「仅退出客户端」）。
    pub fn quit_client_only(&mut self, cx: &mut Context<Self>) {
        self.exiting = true;
        http::session::clear();
        auth::clear();
        cx.quit();
    }

    /// 当前地址（输入框值）。
    pub fn base(&self, cx: &gpui_kit::App) -> String {
        self.address.read(cx).value().trim().to_string()
    }

    /// 当前协议。
    pub fn version(&self) -> HttpVersion {
        self.http_version
    }

    /// 是否已连接。
    pub fn is_connected(&self) -> bool {
        self.connected
    }

    /// 统一提示：写入状态栏，3 秒后清除。
    pub fn push_toast(&mut self, cx: &mut Context<Self>, msg: impl Into<String>) {
        let msg = msg.into();
        log::debug!("提示: {msg}");
        self.toast = Some(msg);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            this.update(cx, |this, cx| {
                this.toast = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 断开连接：清空所有缓存，保留地址。
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.connected = false;
        self.counterparties.clear();
        self.currencies.clear();
        self.records.clear();
        self.stats.clear();
        self.live_ok = false;
        self.live_at = "未探测".to_string();
        self.api_version = "未知".to_string();
        self.group_drafts.clear();
        self.record_edit = None;
        self.stats_cp.clear();
        self.flows.clear();
        self.show_sankey = false;
        http::session::clear();
        // 令牌与本次连接绑定：断开即作废，重连时重新申请
        auth::clear();
        cx.notify();
    }

    /// 统一处理请求失败。
    ///
    /// - 业务错误：`前缀: 详情` 写入提示；
    /// - 令牌问题（[`HttpError::AuthLost`]）：说明「无法继续通信」，
    ///   断开并**返回连接页**，让用户重新连接（重新申请令牌）。
    pub fn report(&mut self, cx: &mut Context<Self>, prefix: &str, err: HttpError) {
        match err {
            HttpError::Message(msg) => self.push_toast(cx, format!("{prefix}: {msg}")),
            HttpError::AuthLost(msg) => {
                log::warn!("{prefix}失败（令牌层）: {msg}");
                self.disconnect(cx);
                self.show_connect = true;
                self.status_msg = format!("{msg}（已返回连接页）");
                self.push_toast(cx, "令牌失效，已返回连接页，请重新连接");
            }
        }
    }

    /// 启动后台更新检测（阻塞请求放在后台线程）。
    pub fn spawn_update_check(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update_state, UpdateState::Checking) {
            return;
        }
        self.update_state = UpdateState::Checking;
        cx.spawn(async move |this, cx| {
            let current = env!("CARGO_PKG_VERSION").to_string();
            let state = cx
                .background_spawn(async move { update::check_now(&current) })
                .await;
            this.update(cx, |this, cx| {
                this.update_state = state;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 5 分钟存活探测循环。
    fn spawn_live_loop(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LIVE_INTERVAL).await;
                let info = this
                    .update(cx, |this, cx| {
                        (this.connected, this.base(cx), this.http_version)
                    })
                    .ok();
                let Some((connected, base, version)) = info else {
                    break;
                };
                if !connected || base.is_empty() {
                    continue;
                }
                let result = cx
                    .background_spawn(async move { auth::ping(&base, version) })
                    .await;
                this.update(cx, |this, cx| {
                    match result {
                        Ok(ok) => {
                            this.live_ok = ok;
                            this.live_at = now_str();
                        }
                        // 令牌无法恢复：说明无法继续通信，回到连接页
                        Err(e) if e.is_auth_lost() => this.report(cx, "存活探测", e),
                        Err(e) => {
                            // 普通网络错误只标记失联，不打断当前编辑（避免 5 分钟一次弹提示）
                            log::warn!("存活探测失败: {}", e.message());
                            this.live_ok = false;
                            this.live_at = now_str();
                        }
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// 执行确认弹窗中的操作。
    pub fn perform_confirm(&mut self, action: ConfirmAction, cx: &mut Context<Self>) {
        let base = self.base(cx);
        let version = self.http_version;
        match action {
            ConfirmAction::CloseServer => {
                if base.is_empty() {
                    return;
                }
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_spawn(async move {
                            auth::post(&base, "/api/close", Some(json!({})), version)
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        match result {
                            Ok(_) => {
                                this.disconnect(cx);
                                this.status_msg = "服务器已关闭".to_string();
                                this.push_toast(cx, "服务器已关闭");
                            }
                            Err(e) => this.report(cx, "关闭服务器失败", e),
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            ConfirmAction::DeleteCurrency { id } => {
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_spawn(async move {
                            auth::post(
                                &base,
                                "/api/currencies/delete",
                                Some(json!({ "id": id })),
                                version,
                            )
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        match result {
                            Ok(_) => this.currencies.retain(|c| c.id != id),
                            Err(e) => this.report(cx, "删除失败", e),
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            ConfirmAction::DeleteCounterparty { id } => {
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_spawn(async move {
                            auth::post(
                                &base,
                                "/api/counterparties/delete",
                                Some(json!({ "id": id })),
                                version,
                            )
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        match result {
                            Ok(_) => this.counterparties.retain(|c| c.id != id),
                            Err(e) => this.report(cx, "删除失败", e),
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            ConfirmAction::DeleteRecord { id, traded_at } => {
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_spawn(async move {
                            auth::post(
                                &base,
                                "/api/records/delete",
                                Some(json!({ "id": id, "traded_at": traded_at })),
                                version,
                            )
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        match result {
                            Ok(_) => {
                                this.records.retain(|r| r.id != id);
                                this.refresh_counterparties(cx);
                            }
                            Err(e) => this.report(cx, "删除失败", e),
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            ConfirmAction::DeleteGroup { id, group_months } => {
                let filter_months = group_months.clone();
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_spawn(async move {
                            auth::post(
                                &base,
                                "/api/groups/delete",
                                Some(json!({ "id": id, "group_months": group_months })),
                                version,
                            )
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        match result {
                            Ok(_) => {
                                this.records.retain(|r| {
                                    r.group_id != id
                                        || r.group_months.as_deref() != filter_months.as_deref()
                                });
                                this.refresh_counterparties(cx);
                            }
                            Err(e) => this.report(cx, "删除组失败", e),
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            ConfirmAction::Export => {
                self.start_export(cx);
            }
        }
    }

    /// 连接后端：探测 + 拉取对象/货币/版本，成功后进入主界面。
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        let base = self.base(cx);
        if base.is_empty() {
            self.status_msg = "请输入后端地址".to_string();
            self.push_toast(cx, "请输入后端地址（如 https://127.0.0.2:3000）");
            return;
        }
        if self.connected {
            if http::session::active()
                .map(|(b, v)| b == base && v == self.http_version)
                .unwrap_or(false)
            {
                self.show_connect = false;
                self.status_msg = "已连接，已返回主页面".to_string();
                cx.notify();
                return;
            }
            self.disconnect(cx);
        }

        self.status_msg = "正在连接...".to_string();
        self.connecting = true;
        let version = self.http_version;
        let session_base = base.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    // 令牌层：先申请令牌；拿不到说明已有客户端占用或后端不可达
                    auth::acquire(&base, version)?;
                    if !auth::ping(&base, version)? {
                        return Err(HttpError::Message(
                            "连接失败：后端不可达，或需先信任自签名证书".to_string(),
                        ));
                    }
                    let cps = auth::put(&base, "/api/counterparties", None, version)?;
                    let curs = auth::put(&base, "/api/currencies", None, version)?;
                    let ver = auth::put(&base, "/api/version", None, version)?;
                    Ok::<_, HttpError>((cps, curs, ver))
                })
                .await;

            this.update(cx, |this, cx| {
                this.connecting = false;
                match result {
                    Ok((cps, curs, ver)) => {
                        this.counterparties = serde_json::from_value(cps).unwrap_or_default();
                        this.currencies = serde_json::from_value(curs).unwrap_or_default();
                        let api = ver["api"].as_i64().unwrap_or(0);
                        let dbv = ver["db"].as_i64().unwrap_or(0);
                        this.api_version =
                            format!("v{} API={api} DB={dbv}", env!("CARGO_PKG_VERSION"));
                        this.connected = true;
                        this.show_connect = false;
                        this.live_ok = true;
                        this.live_at = now_str();
                        this.status_msg = "已连接".to_string();
                        http::session::set(&session_base, version);
                        // 进入主界面时默认在记录页：立即按默认筛选拉取一次。
                        this.refresh_records(cx);
                    }
                    Err(e) => {
                        // 连接失败（含「已有其他客户端连接」）：留在连接页并说明原因
                        let msg = e.message().to_string();
                        this.status_msg = msg.clone();
                        this.push_toast(cx, msg);
                        this.show_connect = true;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 重新拉取交易对象（余额可能随记账联动变化）。
    pub fn refresh_counterparties(&mut self, cx: &mut Context<Self>) {
        let base = self.base(cx);
        let version = self.http_version;
        if base.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { auth::put(&base, "/api/counterparties", None, version) },
                )
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(v) => {
                        this.counterparties = serde_json::from_value(v).unwrap_or_default();
                    }
                    Err(e) => this.report(cx, "刷新交易对象失败", e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 重新拉取货币。
    pub fn refresh_currencies(&mut self, cx: &mut Context<Self>) {
        let base = self.base(cx);
        let version = self.http_version;
        if base.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { auth::put(&base, "/api/currencies", None, version) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(v) => this.currencies = serde_json::from_value(v).unwrap_or_default(),
                    Err(e) => this.report(cx, "刷新货币失败", e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 按当前筛选条件重新拉取记录。
    pub fn refresh_records(&mut self, cx: &mut Context<Self>) {
        let base = self.base(cx);
        let version = self.http_version;
        if base.is_empty() {
            return;
        }
        let from = date::picker_datetime(self.query_from.read(cx)).map(date::to_api_datetime);
        let to = date::picker_datetime(self.query_to.read(cx)).map(date::to_api_datetime);
        let cp = self.query_cp;
        let body = json!({
            "from": from,
            "to": to,
            "counterparty_id": if cp == 0 { None } else { Some(cp) },
        });
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { auth::put(&base, "/api/records", Some(body), version) },
                )
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(v) => this.records = serde_json::from_value(v).unwrap_or_default(),
                    Err(e) => this.report(cx, "查询失败", e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 按当前月份范围与已选对象刷新统计。
    pub fn refresh_stats(&mut self, cx: &mut Context<Self>) {
        let base = self.base(cx);
        let version = self.http_version;
        if base.is_empty() {
            return;
        }
        if self.stats_cp.is_empty() {
            self.push_toast(cx, "请至少选择一个交易对象");
            return;
        }
        let from = date::picker_month(self.stats_from.read(cx));
        let to = date::picker_month(self.stats_to.read(cx));
        // 多取一年数据：卡片里的环比/同比需要上月/去年同月作为基准，
        // 展示时仍按用户选择的起始月份过滤（见 build_groups 的 display_from）。
        let query_from = from.as_deref().and_then(|m| shift_month(m, -12));
        let ids = self.stats_cp.clone();
        let body = json!({
            "counterparty_ids": ids,
            "from": query_from,
            "to": to,
        });
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    auth::put(&base, "/api/stats/objects", Some(body), version)
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(v) => {
                        this.stats = serde_json::from_value(v).unwrap_or_default();
                        // 统计范围变化后旧流向图失效
                        this.flows.clear();
                        this.show_sankey = false;
                    }
                    Err(e) => this.report(cx, "统计失败", e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 按当前月份范围拉取全部记录并构建桑基图/流向图。
    pub fn refresh_flows(&mut self, cx: &mut Context<Self>) {
        let base = self.base(cx);
        let version = self.http_version;
        if base.is_empty() {
            return;
        }
        if self.stats_cp.is_empty() {
            self.push_toast(cx, "请至少选择一个交易对象");
            return;
        }
        let ids = self.stats_cp.clone();
        let from = date::picker_month(self.stats_from.read(cx));
        let to = date::picker_month(self.stats_to.read(cx));
        let (iso_from, iso_to) = month_bounds(from.as_deref(), to.as_deref());
        let body = json!({ "from": iso_from, "to": iso_to });
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { auth::put(&base, "/api/records", Some(body), version) },
                )
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(v) => {
                        let records: Vec<RecordView> =
                            serde_json::from_value(v).unwrap_or_default();
                        this.flows = build_flows(&records, &ids);
                        this.show_sankey = true;
                        if this.flows.is_empty() {
                            this.push_toast(cx, "所选范围内没有可绘制的流向");
                        }
                    }
                    Err(e) => this.report(cx, "画图失败", e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// 退出前同步通知服务器关闭（最多等待 1.5s）。
///
/// 关窗确认、二合一默认关闭、连接页关闭服务器共用。
pub(crate) fn close_server_blocking() {
    if let Some((base, version)) = http::session::active() {
        log::info!("退出前关闭后端服务器: {base}");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = auth::post(&base, "/api/close", Some(json!({})), version);
            let _ = tx.send(());
        });
        if rx.recv_timeout(Duration::from_millis(1500)).is_err() {
            log::warn!("关闭后端超时，直接退出");
        }
        http::session::clear();
    }
}

impl Render for AccountApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.show_connect || !self.connected {
            self.connect_page(window, cx).into_any_element()
        } else {
            self.main_layout(window, cx).into_any_element()
        }
    }
}
