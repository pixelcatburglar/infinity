//! Automated notification for a personally owned unpiloted ship loss.
//! The existing kill-report link opens the authorized report through the client.

pub const ASSET_LOSS_TITLE: &str = "无人驾驶舰船损失报告";

pub fn asset_loss_body(owner: i64, ship: i64, report: i64) -> String {
    format!("您的无人驾驶舰船已被摧毁。所有者：{owner}，舰船：{ship}。<br><a href=\"killReport:{report}:\">查看损失报告</a>")
}
