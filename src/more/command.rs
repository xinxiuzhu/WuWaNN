use std::sync::Arc;

use nuono_plugin::{Command, TriggerType};

use crate::overview::{command::OverviewHandler, service::OverviewServiceHandle};

pub fn commands(service: OverviewServiceHandle) -> Vec<Command> {
    vec![
        Command::new(
            r"^(?P<view>(?i:poker)|牌局|扑克|激斗|打牌)(?P<params>[\s\S]*)$",
            Arc::new(OverviewHandler { service }),
        )
        .match_type(TriggerType::Regex)
        .display_name("牌局战绩")
        .usage("ww牌局")
        .description("默认查询本人账号；可用UID或原生@查询访客接口返回的牌局、徽章与段位信息")
        .priority(24),
    ]
}
