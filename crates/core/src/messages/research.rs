//! Research-agent dialogue and refusals for agentDialogueWindow.py.
//! Runtime supplies SDE names and the business layer supplies point balances.
//! No client localization catalogue is copied here.
pub const GREETING: &str = "欢迎。你可以选择我提供的科研领域开展研究。";
pub const STARTED: &str = "研究项目已开始。研究点数会持续累积，无需保持在线。";
pub const CANCELLED: &str = "研究项目已取消，未兑换的研究点数已作废。";
pub const CANCEL_CONFIRM: &str = "确定取消研究吗？所有尚未兑换的研究点数将永久作废。";
pub const INSUFFICIENT_RP: &str = "研究点数不足，无法兑换所选数量的数据核心。";
pub const INVALID_ACTION: &str = "无效的研究操作，请重新打开代理人对话。";
pub const NOT_RESEARCH_AGENT: &str = "该代理人不提供此研究领域。";
pub const NO_PROJECT: &str = "你尚未与这位代理人签订研究项目。";
pub const DUPLICATE: &str = "你已与这位代理人签订研究项目。";
pub const SLOTS_FULL: &str = "研发项目数量已达上限。训练研发项目管理技能可以增加项目名额。";
pub const SKILL_REQUIRED: &str = "你必须实际训练此科研领域技能，且技能等级不得低于代理人等级。";
pub const STANDING_REQUIRED: &str = "你的有效声望不符合研发代理人的要求：任一声望必须高于 -2，最高声望达到等级门槛，军团声望至少达到门槛减 2。";
pub const BUY_ONE: &str = "购买 1 个数据核心";
pub fn current(field: &str, points: f64, rate: f64, count: i64) -> String {
    format!("研究领域：{field}<br>当前研究点数：{points:.2}<br>每日研究点数：{rate:.2}<br>可兑换数据核心：{count}")
}
pub fn select_field(name: &str, level: i64, rate: f64) -> String {
    format!("{name}（所需技能等级 {level}，预计每日研究点数 {rate:.2}）")
}
pub fn buy_all(count: i64) -> String { format!("购买全部 {count} 个数据核心") }
pub fn bought(count: i64, points: f64) -> String {
    format!("已购买 {count} 个数据核心，存放于代理人所在空间站的个人机库。剩余研究点数：{points:.2}。")
}
