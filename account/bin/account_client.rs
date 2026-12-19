//! 桌面客户端启动器（GPUI）
//!
//! 所有界面与业务逻辑在 `account::ui` 中；启动逻辑由
//! `account::ui::launch::launch(false)` 提供（与二合一版本共用）。

fn main() {
    account::ui::launch::launch(false);
}
