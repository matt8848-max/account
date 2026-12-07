//! 单条记录的行内编辑
//!
//! 交易记录页里点「✎ 编辑」后，该行换成编辑控件（与新建组草稿行同款）：
//! 转出 / 转入（弹窗选择）、金额、货币、时间、备注、预授权开关。
//!
//! 保存调用 `POST /api/records/update`：
//! - 同月编辑：后端原地更新（记录 ID 不变）；
//! - 跨月编辑：后端把记录迁移到目标月表（记录 ID 会变，组归属不变）。
//!
//! 编辑态只允许一行：打开新记录会放弃上一条未保存的编辑。

use super::app::{AccountApp, RecordEditDraft};
use super::app_state::{CpTarget, DraftCurrencyCheck, RecordView, check_draft_currency};
use super::auth;
use super::date;
use crate::server::models::Money;
use gpui_kit::AppContext as _;
use gpui_kit::component::{
    Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    Context, Entity, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div, px,
};
use serde_json::json;

impl AccountApp {
    /// 打开某条记录的编辑态（为该记录创建输入框实体）。
    pub fn open_record_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        rec: RecordView,
    ) {
        // 同时只编辑一行：打开新记录即放弃上一条未保存的编辑
        self.record_edit = None;
        let amount = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(rec.amount.to_string())
                .placeholder("金额（正数）")
        });
        let remark = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(rec.remark.clone().unwrap_or_default())
                .placeholder("备注（≤256）")
        });
        let traded_at =
            date::new_datetime_picker(window, cx, date::from_api_datetime(&rec.traded_at));
        for input in [&amount, &remark] {
            self._subscriptions.push(cx.subscribe_in(
                input,
                window,
                |_: &mut Self, _: &Entity<InputState>, _: &InputEvent, _: &mut Window, cx| {
                    cx.notify();
                },
            ));
        }
        self._subscriptions.push(cx.subscribe_in(
            &traded_at,
            window,
            |_: &mut Self, _: &Entity<DatePickerState>, _: &DatePickerEvent, _: &mut Window, cx| {
                cx.notify();
            },
        ));
        self.record_edit = Some(RecordEditDraft {
            id: rec.id,
            old_traded_at: rec.traded_at,
            from_id: rec.from_id,
            to_id: rec.to_id,
            currency_id: rec.currency_id,
            amount,
            remark,
            traded_at,
            preauth: rec.preauth,
        });
        cx.notify();
    }

    /// 取消编辑（不保存）。
    pub fn cancel_record_edit(&mut self, cx: &mut Context<Self>) {
        self.record_edit = None;
        cx.notify();
    }

    /// 编辑行渲染（记录处于编辑态时由 `records_page` 调用）。
    pub fn record_edit_row(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let (id, from_id, to_id, currency_id, preauth, amount, remark, traded_at) = {
            let Some(draft) = self.record_edit.as_ref() else {
                return div().into_any_element();
            };
            (
                draft.id,
                draft.from_id,
                draft.to_id,
                draft.currency_id,
                draft.preauth,
                draft.amount.clone(),
                draft.remark.clone(),
                draft.traded_at.clone(),
            )
        };
        let cps = self.counterparties.clone();
        let currencies = self.currencies.clone();
        let entity = cx.entity();
        let from_label = cps
            .iter()
            .find(|c| c.id == from_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "转出".to_string());
        let to_label = cps
            .iter()
            .find(|c| c.id == to_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "转入".to_string());
        let currency_label = currencies
            .iter()
            .find(|c| c.id == currency_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "货币".to_string());

        let from_button = {
            let entity = entity.clone();
            Button::new(SharedString::from(format!("edit-from-{id}")))
                .small()
                .label(format!("转出：{from_label}"))
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| {
                        this.pick_counterparty(window, cx, CpTarget::RecordFrom);
                    });
                })
        };
        let to_button = {
            let entity = entity.clone();
            Button::new(SharedString::from(format!("edit-to-{id}")))
                .small()
                .label(format!("转入：{to_label}"))
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| {
                        this.pick_counterparty(window, cx, CpTarget::RecordTo);
                    });
                })
        };
        let currency_button = {
            let entity = entity.clone();
            Button::new(SharedString::from(format!("edit-cur-{id}")))
                .small()
                .label(currency_label)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| this.pick_record_currency(window, cx));
                })
        };
        let preauth_button = {
            let entity = entity.clone();
            Button::new(SharedString::from(format!("edit-preauth-{id}")))
                .small()
                .selected(preauth)
                .label(if preauth {
                    "预授权：开"
                } else {
                    "预授权：关"
                })
                .on_click(move |_, _, cx| {
                    entity.update(cx, |this, cx| this.toggle_record_preauth(cx));
                })
        };
        let save_button = {
            let entity = entity.clone();
            Button::new(SharedString::from(format!("edit-save-{id}")))
                .primary()
                .small()
                .label("💾 保存")
                .on_click(move |_, _, cx| {
                    entity.update(cx, |this, cx| this.save_record_edit(cx));
                })
        };
        let cancel_button = {
            let entity = entity.clone();
            Button::new(SharedString::from(format!("edit-cancel-{id}")))
                .small()
                .label("取消")
                .on_click(move |_, _, cx| {
                    entity.update(cx, |this, cx| this.cancel_record_edit(cx));
                })
        };

        h_flex()
            .gap_2()
            .items_center()
            .child(from_button)
            .child(to_button)
            .child(div().w(px(130.)).child(Input::new(&amount)))
            .child(currency_button)
            .child(div().w(px(200.)).child(DatePicker::new(&traded_at)))
            .child(div().w(px(200.)).child(Input::new(&remark)))
            .child(preauth_button)
            .child(save_button)
            .child(cancel_button)
            .into_any_element()
    }

    /// 切换编辑行的预授权标记。
    pub fn toggle_record_preauth(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.record_edit.as_mut() {
            draft.preauth = !draft.preauth;
        }
        cx.notify();
    }

    /// 编辑态里选中转出/转入：两侧都选中后自动校验货币一致性
    /// （与新建组草稿行保持同一套规则）。
    pub fn apply_record_edit_cp(&mut self, target: CpTarget, id: i64, cx: &mut Context<Self>) {
        let Some(draft) = self.record_edit.as_mut() else {
            return;
        };
        match target {
            CpTarget::RecordFrom => draft.from_id = id,
            CpTarget::RecordTo => draft.to_id = id,
            _ => return,
        }
        let from_cur = self
            .counterparties
            .iter()
            .find(|c| c.id == draft.from_id)
            .map(|c| c.currency_id);
        let to_cur = self
            .counterparties
            .iter()
            .find(|c| c.id == draft.to_id)
            .map(|c| c.currency_id);
        let check = check_draft_currency(from_cur, to_cur);
        let mut mismatch = false;
        match check {
            DraftCurrencyCheck::Matched(currency_id) => draft.currency_id = currency_id,
            DraftCurrencyCheck::Mismatch => {
                draft.to_id = 0;
                mismatch = true;
            }
            DraftCurrencyCheck::Pending => {}
        }
        if mismatch {
            self.push_toast(cx, "转入/转出对象的货币类型不一致，已清空转入方");
        }
        cx.notify();
    }

    /// 编辑态里选择货币（弹窗，与草稿行一致）。
    pub fn pick_record_currency(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let currencies = self.currencies.clone();
        let entity = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let mut list = v_flex().gap_1();
            for currency in currencies.clone() {
                let entity = entity.clone();
                list = list.child(
                    Button::new(SharedString::from(format!("rec-cur-{}", currency.id)))
                        .label(currency.name)
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            entity.update(cx, |this, cx| {
                                if let Some(draft) = this.record_edit.as_mut() {
                                    draft.currency_id = currency.id;
                                }
                                cx.notify();
                            });
                        }),
                );
            }
            dialog.title("选择货币").child(list)
        });
    }

    /// 保存编辑：调用 `POST /api/records/update`，成功后刷新列表与余额。
    pub fn save_record_edit(&mut self, cx: &mut Context<Self>) {
        let base = self.base(cx);
        let version = self.http_version;
        // 先把草稿里的值取出来，避免后续可变借用冲突
        let Some((id, old_traded_at, from_id, to_id, currency_id, preauth)) =
            self.record_edit.as_ref().map(|d| {
                (
                    d.id,
                    d.old_traded_at.clone(),
                    d.from_id,
                    d.to_id,
                    d.currency_id,
                    d.preauth,
                )
            })
        else {
            return;
        };
        let Some((amount_text, remark_text, traded_at)) = self.record_edit.as_ref().map(|d| {
            (
                d.amount.read(cx).value().trim().to_string(),
                d.remark.read(cx).value().trim().to_string(),
                date::picker_datetime(d.traded_at.read(cx)),
            )
        }) else {
            return;
        };
        if from_id == 0 || to_id == 0 || currency_id == 0 {
            self.push_toast(cx, "请选择转出/转入对象与货币");
            return;
        }
        if from_id == to_id {
            self.push_toast(cx, "转出与转入不能是同一对象");
            return;
        }
        let amount = match Money::from_string(&amount_text) {
            Ok(m) if m.value > 0 => m,
            _ => {
                self.push_toast(cx, "金额格式不正确");
                return;
            }
        };
        let Some(traded_at) = traded_at else {
            self.push_toast(cx, "请选择交易时间");
            return;
        };
        let body = json!({
            "id": id,
            "traded_at": old_traded_at,
            "record": {
                "from_id": from_id,
                "to_id": to_id,
                "amount": amount,
                "currency_id": currency_id,
                "remark": if remark_text.is_empty() { None } else { Some(remark_text) },
                "traded_at": date::to_api_datetime(traded_at),
                "preauth": preauth,
            }
        });
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    auth::post(&base, "/api/records/update", Some(body), version)
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        this.record_edit = None;
                        this.push_toast(cx, "记录已保存");
                        this.refresh_counterparties(cx);
                        this.refresh_records(cx);
                    }
                    Err(e) => this.report(cx, "保存失败", e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
