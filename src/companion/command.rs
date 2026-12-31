use std::sync::Arc;

use nuono_plugin::{Command, TriggerType};

use crate::overview::{command::OverviewHandler, service::OverviewServiceHandle};

pub fn commands(service: OverviewServiceHandle) -> Vec<Command> {
    vec![
        Command::new(
            r"^(?P<view>伴行积分|长迹伴行|伴行|积分)(?P<params>[\s\S]*)$",
            Arc::new(OverviewHandler { service }),
        )
        .match_type(TriggerType::Regex)
        .display_name("长迹伴行积分")
        .usage("ww伴行")
        .description("一图展示本人长迹伴行总积分、五维拆解与角色武器明细")
        .priority(24),
    ]
}
