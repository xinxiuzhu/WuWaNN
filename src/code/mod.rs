pub mod command;

pub use crate::integrations::public_content::codes::RedemptionCode;

use chrono::{DateTime, Utc};
use chrono_tz::Asia::Shanghai;

/// 将可用兑换码格式化为简洁易复制的纯文本消息（不渲染图片）。
pub fn format_codes_text(codes: &[RedemptionCode], now: DateTime<Utc>) -> String {
    let valid: Vec<&RedemptionCode> = codes
        .iter()
        .filter(|item| {
            !item.code.trim().is_empty()
                && !item.code.eq_ignore_ascii_case("MINGCHAO")
                && !item.expires_at.is_some_and(|expiry| now > expiry)
        })
        .collect();

    if valid.is_empty() {
        return "【鸣潮兑换码】当前暂无可用的公开兑换码。".to_owned();
    }

    let mut lines = Vec::with_capacity(valid.len() + 2);
    lines.push(format!("【鸣潮当前可用兑换码】（共 {} 个）", valid.len()));
    for item in valid {
        let mut block = format!("\n{}", item.code);
        if let Some(reward) = item.reward.as_deref().filter(|s| !s.is_empty()) {
            block.push_str(&format!("\n奖励：{reward}"));
        }
        let exp = item
            .expiration_text
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                item.expires_at.map(|ts| {
                    format!(
                        "有效期截止至 {}（北京时间）",
                        ts.with_timezone(&Shanghai).format("%Y-%m-%d %H:%M")
                    )
                })
            })
            .unwrap_or_else(|| "长期 / 未标注截止时间".to_owned());
        block.push_str(&format!("\n说明：{exp}"));
        lines.push(block);
    }
    lines.push("\n提示：兑换码可直接复制使用，是否成功以游戏内实际提示为准。".to_owned());
    lines.join("\n")
}
