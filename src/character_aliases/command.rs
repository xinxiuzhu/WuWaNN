//! Global character alias writes require a verified framework administrator.
use super::{AliasTarget, CharacterNameResolver};
use crate::{
    database::{AliasDeleteOutcome, WwRepository},
    identity::NativeOwner,
    native_delivery::NativeNotificationTarget,
};
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use chrono::Utc;
use nuono_plugin::{
    Bot, Command, CommandHandler, Event, MatchData, PermissionLevel, PluginTaskScope, TriggerType,
    permission::PermissionManager,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::oneshot;

pub type AliasCommandHandle = Arc<Mutex<Option<Arc<AliasCommandService>>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AliasAction {
    Add,
    Delete,
    List,
}

#[derive(Clone)]
pub struct AliasCommandService {
    repository: WwRepository,
    names: Arc<CharacterNameResolver>,
    tasks: Arc<PluginTaskScope>,
}

impl AliasCommandService {
    pub fn new(
        repository: WwRepository,
        names: Arc<CharacterNameResolver>,
        _permissions: Arc<PermissionManager>,
        tasks: Arc<PluginTaskScope>,
    ) -> Self {
        Self {
            repository,
            names,
            tasks,
        }
    }

    pub async fn execute(
        &self,
        event: &Event<'_>,
        action: AliasAction,
        data: MatchData,
    ) -> Result<String> {
        let native = NativeOwner::from_event(event)?;
        let service = self.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(self.tasks.try_spawn("character-alias-command", async move {
            let result = tokio::select! {
                biased;
                _ = send.closed() => return,
                result = tokio::time::timeout(Duration::from_secs(30), service.run(native, action, data)) => {
                    result.unwrap_or_else(|_| Err(anyhow!("角色别名操作超时，请核对当前列表后重试")))
                }
            };
            let _ = send.send(result);
        }), "鸣潮插件已停用");
        receive.await.map_err(|_| anyhow!("角色别名操作已取消"))?
    }

    async fn run(
        &self,
        native: NativeOwner,
        action: AliasAction,
        data: MatchData,
    ) -> Result<String> {
        if action != AliasAction::List {
            let owner = self.repository.resolve_owner(&native).await?;
            self.repository.ensure_administrator(&owner).await?;
        }
        if action == AliasAction::List {
            let character = captured(&data, "character")?;
            let target = self.names.target(character).await?;
            let page = data
                .named("page")
                .filter(|s| !s.is_empty())
                .map(|s| s.parse::<usize>())
                .transpose()
                .map_err(|_| anyhow!("页码无效"))?
                .unwrap_or(1);
            ensure!(page > 0 && page <= 1000, "页码必须在 1–1000 之间");
            let snapshot = self.repository.character_alias_snapshot().await?;
            let catalog = self.names.catalog();
            let ids = catalog.resolve_alias_target(&target)?;
            let mut rows: Vec<(String, &'static str)> = catalog
                .builtin_aliases(&target)?
                .into_iter()
                .map(|name| (name, "内置"))
                .collect();
            for row in snapshot.aliases {
                if catalog.resolve_alias_target(&row.target)? == ids {
                    rows.push((row.display_alias, "自定义"));
                }
            }
            rows.sort_by(|a, b| {
                super::normalize_alias(&a.0)
                    .cmp(&super::normalize_alias(&b.0))
                    .then(a.0.cmp(&b.0))
            });
            let pages = rows.len().max(1).div_ceil(20);
            ensure!(page <= pages, "页码超出别名列表范围");
            let mut reply = format!(
                "角色 {} 别名列表：第 {page}/{pages} 页，共 {} 项",
                target_label(&target),
                rows.len()
            );
            for (name, source) in rows.into_iter().skip((page - 1) * 20).take(20) {
                reply.push_str(&format!("\n{name}（{source}）"));
            }
            if page < pages {
                reply.push_str(&format!(
                    "\n下一页：ww{}别名列表 {}",
                    character.trim(),
                    page + 1
                ));
            }
            return Ok(reply);
        }
        let owner = self.repository.resolve_owner(&native).await?;
        match action {
            AliasAction::Add | AliasAction::Delete => {
                let target = self.names.target(captured(&data, "character")?).await?;
                let alias = captured(&data, "alias")?;
                let catalog = self.names.catalog();
                if action == AliasAction::Add {
                    let row = self
                        .repository
                        .add_character_alias(&owner, &catalog, target, alias, Utc::now())
                        .await?;
                    Ok(format!(
                        "已为角色 {} 添加全局别名：{}",
                        target_label(&row.target),
                        row.display_alias
                    ))
                } else {
                    let Some(row) = self
                        .repository
                        .character_alias(&super::normalize_alias(alias))
                        .await?
                    else {
                        return Ok("该自定义别名不存在或已删除".into());
                    };
                    match self
                        .repository
                        .delete_character_alias(
                            &owner,
                            &catalog,
                            target,
                            alias,
                            Some(row.revision),
                            Utc::now(),
                        )
                        .await?
                    {
                        AliasDeleteOutcome::Deleted(row) => Ok(format!(
                            "已删除角色 {} 的全局别名：{}",
                            target_label(&row.target),
                            row.display_alias
                        )),
                        AliasDeleteOutcome::NotFound => Ok("该自定义别名不存在或已删除".into()),
                    }
                }
            }
            AliasAction::List => unreachable!(),
        }
    }
}

fn captured<'a>(data: &'a MatchData, key: &str) -> Result<&'a str> {
    data.named(key)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow!("请提供角色名称和别名"))
}
fn target_label(target: &AliasTarget) -> String {
    match target {
        AliasTarget::CanonicalName(name) => name.clone(),
        AliasTarget::CharacterId(id) => id.to_string(),
    }
}

struct AliasHandler {
    service: AliasCommandHandle,
    action: AliasAction,
}
#[async_trait]
impl CommandHandler for AliasHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let target = NativeNotificationTarget::from_event(event)?;
        let service = self
            .service
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let reply = match service {
            Some(service) => match service.execute(event, self.action, data).await {
                Ok(reply) => reply,
                Err(error) => {
                    tracing::warn!(%error, "角色别名命令未确认完成");
                    crate::utils::error_reply::reply_text_with_prefix(
                        &error,
                        event.command_prefix(),
                        "别名操作未完成，请检查角色、别名与权限，核对当前列表后重试。",
                    )
                }
            },
            None => "鸣潮插件尚未就绪".into(),
        };
        bot.send_native_routed_notify(&target.route, &target.target, reply)
            .await?;
        Ok(())
    }
}

pub fn commands(service: AliasCommandHandle) -> Vec<Command> {
    let handler = |action| {
        Arc::new(AliasHandler {
            service: service.clone(),
            action,
        })
    };
    vec![
        Command::new(
            "^添加(?P<character>.+?)别名(?P<alias>.+)$",
            handler(AliasAction::Add),
        )
        .match_type(TriggerType::Regex)
        .permission(PermissionLevel::BotAdmin)
        .usage("ww添加今汐别名汐宝")
        .description("管理员添加全局角色别名")
        .priority(25),
        Command::new(
            "^删除(?P<character>.+?)别名(?P<alias>.+)$",
            handler(AliasAction::Delete),
        )
        .match_type(TriggerType::Regex)
        .permission(PermissionLevel::BotAdmin)
        .usage("ww删除今汐别名汐宝")
        .description("管理员删除自定义角色别名")
        .priority(25),
        Command::new(
            "^(?P<character>.+?)别名(?:列表)?(?:\\s+(?P<page>[0-9]+))?$",
            handler(AliasAction::List),
        )
        .match_type(TriggerType::Regex)
        .display_name("角色别名查询")
        .usage("ww今汐别名列表")
        .description("查看角色的内置与自定义别名")
        .priority(20),
    ]
}
