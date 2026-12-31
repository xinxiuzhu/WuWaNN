//! 管理员运行期热重载与数据状态诊断指令（`ww重载数据` / `ww数据状态`）。

use std::sync::Arc;

use anyhow::{Result, ensure};
use async_trait::async_trait;
use nuono_plugin::{Bot, Command, CommandHandler, Event, MatchData, PermissionLevel, TriggerType};

use crate::graphics::{CardRendererHandle, current_renderer};

#[derive(Clone, Copy)]
enum DataAdminAction {
    Reload,
    Status,
}

struct DataAdminHandler {
    renderer: CardRendererHandle,
    action: DataAdminAction,
}

#[async_trait]
impl CommandHandler for DataAdminHandler {
    async fn handle(&self, bot: &Bot, _event: &Event<'_>, data: MatchData) -> Result<()> {
        ensure!(data.args.trim().is_empty(), "该管理指令不接受额外参数");
        let renderer = current_renderer(&self.renderer)?;
        let reply = match self.action {
            DataAdminAction::Reload => match renderer.reload_runtime_data().await {
                Ok(report) => report.format_reply(),
                Err(error) => format!(
                    "热重载失败（线上数据保持原样，未受影响）：\n{error:#}\n请检查 data/wuwann/{{catalog,scoring,damage}}/ 下的覆盖 JSON 后重试。"
                ),
            },
            DataAdminAction::Status => renderer.runtime_data_status().format_reply(),
        };
        bot.send(reply).await?;
        Ok(())
    }
}

/// 构建管理员数据热重载与状态查询指令（外层由 `build_commands` 包装为框架管理员校验）。
pub fn commands(renderer: CardRendererHandle) -> Vec<Command> {
    vec![
        Command::new(
            "重载数据",
            Arc::new(DataAdminHandler {
                renderer: renderer.clone(),
                action: DataAdminAction::Reload,
            }),
        )
        .aliases(["热重载数据", "重载规则"])
        .permission(PermissionLevel::BotAdmin)
        .match_type(TriggerType::FullMatch)
        .priority(25)
        .block(true)
        .usage("ww重载数据")
        .description("免重启原子热重载本地目录、评分权重与伤害/队友规则覆盖文件"),
        Command::new(
            "数据状态",
            Arc::new(DataAdminHandler {
                renderer,
                action: DataAdminAction::Status,
            }),
        )
        .aliases(["规则状态"])
        .permission(PermissionLevel::BotAdmin)
        .match_type(TriggerType::FullMatch)
        .priority(25)
        .block(true)
        .usage("ww数据状态")
        .description("查看当前生效的静态目录、评分模板、伤害规则数量及本地覆盖文件清单"),
    ]
}
