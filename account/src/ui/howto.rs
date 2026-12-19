//! 使用说明页
//!
//! 顶部四个换页按钮（介绍 / 服务器 / 客户端 / 二合一版本特色），
//! 内容读取 `assets/howtouse/*.md` 并渲染为 Markdown。
//! 文本由项目资产嵌入（`ui/assets.rs::embedded_text`）；文件缺失时显示兜底提示。

use super::app::AccountApp;
use super::app_state::{HowToPage, PAGE_MIN_WIDTH};
use super::assets;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, button::Button, h_flex, text::TextView, v_flex,
};
use gpui_kit::{Context, IntoElement, ParentElement as _, Styled as _, Window, div, px};

/// 文件缺失时的兜底 Markdown。
const FALLBACK_MARKDOWN: &str = "# 说明待补充\n\n该页说明暂未提供。";

impl AccountApp {
    /// 使用说明页。
    pub fn howto_page(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.howto_tab;
        let entity = cx.entity();
        let tabs = HowToPage::all().into_iter().map(|page| {
            let entity = entity.clone();
            let id = match page {
                HowToPage::Intro => "howto-tab-intro",
                HowToPage::Server => "howto-tab-server",
                HowToPage::Client => "howto-tab-client",
                HowToPage::Combined => "howto-tab-combined",
            };
            Button::new(id)
                .small()
                .selected(active == page)
                .label(page.label())
                .on_click(move |_, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.howto_tab = page;
                        cx.notify();
                    });
                })
        });

        let markdown = assets::embedded_text(active.asset_path())
            .unwrap_or_else(|| FALLBACK_MARKDOWN.to_string());

        v_flex()
            .w_full()
            .min_w(px(PAGE_MIN_WIDTH))
            .items_start()
            .justify_start()
            .gap_3()
            .child(div().text_xl().child("使用说明"))
            .child(h_flex().gap_2().items_center().children(tabs))
            .child(
                div()
                    .w_full()
                    .p_3()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(px(6.))
                    .bg(cx.theme().background)
                    .text_color(cx.theme().foreground)
                    .child(TextView::markdown("howto-content", markdown)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::super::app_state::HowToPage;
    use super::*;

    /// 验证四个说明页资产均能加载且内容非空（缺失文件显示兜底文本）。
    #[test]
    fn howto_assets_should_all_load() {
        for page in HowToPage::all() {
            let text = assets::embedded_text(page.asset_path()).unwrap_or_else(|| {
                panic!("缺少说明文件: {}", page.asset_path());
            });
            assert!(
                !text.trim().is_empty(),
                "说明文件为空: {}",
                page.asset_path()
            );
        }
        // 不相等断言：缺失路径必须返回 None（不会误读成其他页面）
        assert!(assets::embedded_text("howtouse/不存在.md").is_none());
    }
}
