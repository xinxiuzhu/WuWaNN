use super::StaminaSource;
use crate::{
    database::WwRepository,
    identity::NativeOwner,
    native_delivery::NativeNotificationTarget,
    utils::error_reply::{DEFAULT_PREFIX, ErrorCode, reply_text_with_prefix, user_error},
};
use anyhow::{Result, ensure};
use async_trait::async_trait;
use chrono::Utc;
use nuono_plugin::{
    Bot, CommandHandler, Event, MatchData, PluginTaskScope, config::PluginConfigHandle,
};
use std::sync::{Arc, Mutex};

pub type StaminaSettingsHandle = Arc<Mutex<Option<Arc<StaminaSettings>>>>;

#[derive(Clone, Copy, Debug)]
pub enum StaminaAction {
    Enable,
    Disable,
    Threshold,
    Repeat,
    RepeatOn,
    RepeatOff,
    Status,
    Timezone,
    Background,
    BackgroundReset,
}

pub struct StaminaSettings {
    repository: WwRepository,
    names: Option<Arc<crate::character_aliases::CharacterNameResolver>>,
    source: Arc<dyn StaminaSource>,
    config: Option<PluginConfigHandle>,
    traveler_background: Option<super::background::TravelerBackground>,
}

impl StaminaSettings {
    pub fn new(
        repository: WwRepository,
        source: Arc<dyn StaminaSource>,
        config: Option<PluginConfigHandle>,
    ) -> Self {
        Self {
            repository,
            names: None,
            source,
            config,
            traveler_background: None,
        }
    }

    pub fn with_name_resolver(
        mut self,
        names: Arc<crate::character_aliases::CharacterNameResolver>,
    ) -> Self {
        self.names = Some(names);
        self
    }

    pub fn with_panel_source(
        mut self,
        source: Arc<dyn crate::charinfo::PanelSource>,
        tasks: Arc<PluginTaskScope>,
    ) -> Self {
        self.traveler_background = Some(super::background::TravelerBackground::new(
            self.repository.clone(),
            source,
            tasks,
        ));
        self
    }

    pub async fn execute(
        &self,
        event: &Event<'_>,
        action: StaminaAction,
        args: &str,
    ) -> Result<String> {
        let prefix = if event.command_prefix().trim().is_empty() {
            DEFAULT_PREFIX
        } else {
            event.command_prefix()
        };
        let target = NativeNotificationTarget::from_event(event)?;
        let owner = self
            .repository
            .resolve_owner(&NativeOwner::from_event(event)?)
            .await?;
        let binding = self
            .repository
            .default_binding(&owner)
            .await?
            .ok_or_else(|| ErrorCode::BindingRequired.error())?;
        let selector = format!(
            "{}@{}",
            binding.game_uid,
            binding
                .server_id
                .as_deref()
                .ok_or_else(|| user_error("请明确绑定区服"))?
        );
        let uid = &selector;
        let now = Utc::now();
        match action {
            StaminaAction::Timezone => {
                let timezone = super::presentation::validate_timezone(args).map_err(|_| {
                    user_error(
                        "IANA 时区无效，可使用 Asia/Shanghai、Europe/London、America/New_York",
                    )
                })?;
                self.repository
                    .set_presentation_preferences(&owner, uid, Some(&timezone), None, now)
                    .await?;
                Ok(format!(
                    "已将时区设为 {timezone}\n当地时间：{}",
                    super::presentation::local_time(now, &timezone)?
                ))
            }
            StaminaAction::Background => {
                if let Some(pool_id) = crate::artwork::parse_traveler_pool_query(args) {
                    self.repository
                        .set_presentation_preferences(
                            &owner,
                            uid,
                            None,
                            Some(Some(i64::from(pool_id))),
                            now,
                        )
                        .await?;
                    let label = crate::artwork::traveler_pool_label(pool_id).unwrap_or("漂泊者");
                    return Ok(format!("已将体力背景设为 {label}"));
                }
                let catalog = crate::catalog::Catalog::bundled()?;
                let ids = if crate::character_aliases::normalize_alias(args)
                    == crate::character_aliases::normalize_alias("漂泊者")
                {
                    let mut ids = Vec::new();
                    for name in ["漂泊者·衍射", "漂泊者·湮灭", "漂泊者·气动", "漂泊者·导电"]
                    {
                        ids.extend(catalog.resolve_character(name)?);
                    }
                    ids.sort_unstable();
                    ids.dedup();
                    ids
                } else {
                    match &self.names {
                        Some(names) => names.resolve(args).await?,
                        None => {
                            crate::character_aliases::CharacterNameResolver::new(
                                self.repository.clone(),
                                catalog.clone(),
                            )
                            .resolve(args)
                            .await?
                        }
                    }
                };
                ensure!(
                    !ids.is_empty(),
                    user_error("未找到体力背景角色，请核对角色名称")
                );
                let automatic = ids.len() > 1;
                let id = if automatic {
                    ensure!(
                        ids.iter().all(|id| catalog.is_traveler(*id)),
                        user_error("角色名称不明确，请使用更完整的角色名")
                    );
                    let resolver = self.traveler_background.as_ref().ok_or_else(|| {
                        user_error(
                            "漂泊者角色查询尚未初始化，请直接指定「女漂 / 男漂」或具体元素（如光主、暗主）",
                        )
                    })?;
                    let revision = self
                        .repository
                        .user_preferences(&owner, uid)
                        .await?
                        .presentation_revision;
                    resolver.set(&owner, &binding, ids, revision).await?
                } else {
                    ids[0]
                };
                let display_name = crate::artwork::traveler_pool_label(id)
                    .map(str::to_owned)
                    .or_else(|| {
                        catalog
                            .entry("characters", &id.to_string())
                            .map(|entry| entry.name.clone())
                    })
                    .ok_or_else(|| user_error("未找到背景角色"))?;
                if !automatic {
                    self.repository
                        .set_presentation_preferences(
                            &owner,
                            uid,
                            None,
                            Some(Some(i64::from(id))),
                            now,
                        )
                        .await?;
                }
                Ok(format!("已将体力背景设为 {display_name}"))
            }
            StaminaAction::BackgroundReset => {
                ensure!(
                    args.trim().is_empty(),
                    user_error(format!("用法：{prefix}重置体力背景"))
                );
                self.repository
                    .set_presentation_preferences(&owner, uid, None, Some(None), now)
                    .await?;
                Ok("已恢复默认体力背景".into())
            }
            StaminaAction::Enable => {
                ensure!(
                    !self.config.as_ref().is_some_and(|config| config
                        .snapshot()
                        .get("stamina_push_enabled")
                        .and_then(serde_json::Value::as_bool)
                        == Some(false)),
                    user_error("管理员已暂停体力推送")
                );
                // A stale or another user's credential must not create an apparently working subscription.
                let daily = self.source.daily(&owner, uid).await?;
                ensure!(
                    daily.energy_current.is_some() && daily.energy_total.is_some(),
                    user_error("每日数据未返回体力，请稍后重试")
                );
                self.repository
                    .set_stamina_target(&owner, uid, &target, true, now)
                    .await?;
                let threshold = self
                    .repository
                    .stamina_job(&owner, uid)
                    .await?
                    .map_or(235, |job| job.preferences.stamina_threshold);
                Ok(format!(
                    "已开启体力推送，发送到当前会话。当前阈值 {threshold}，可用 {prefix}设置体力阈值 <0–240> 修改。"
                ))
            }
            StaminaAction::Disable => {
                self.repository
                    .set_stamina_target(&owner, uid, &target, false, now)
                    .await?;
                Ok("已关闭当前会话的体力推送".into())
            }
            StaminaAction::Threshold => {
                let threshold = args
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| user_error(format!("用法：{prefix}设置体力阈值 <0–240>")))?;
                ensure!(
                    (0..=240).contains(&threshold),
                    user_error("体力阈值必须在 0–240 之间")
                );
                self.repository
                    .set_stamina_preferences(&owner, uid, Some(threshold), None, now)
                    .await?;
                Ok(format!("已将体力阈值设为 {threshold}"))
            }
            StaminaAction::Repeat | StaminaAction::RepeatOn | StaminaAction::RepeatOff => {
                let minutes = match action {
                    StaminaAction::RepeatOn => 60,
                    StaminaAction::RepeatOff => 0,
                    _ => args.trim().parse::<i64>().map_err(|_| {
                        user_error(format!(
                            "用法：{prefix}设置催命间隔 <0–1440 分钟>，0 为关闭"
                        ))
                    })?,
                };
                ensure!(
                    (0..=1440).contains(&minutes),
                    user_error("催命间隔必须在 0–1440 分钟之间，0 为关闭")
                );
                self.repository
                    .set_stamina_preferences(&owner, uid, None, Some(minutes), now)
                    .await?;
                Ok(if minutes == 0 {
                    "已关闭体力催命提醒".into()
                } else {
                    format!("已设为每 {minutes} 分钟重复提醒超阈值体力")
                })
            }
            StaminaAction::Status => {
                let preferences = self.repository.user_preferences(&owner, uid).await?;
                let threshold = preferences.stamina_threshold;
                let repeat = preferences.stamina_repeat_minutes;
                let background = preferences
                    .stamina_background_id
                    .and_then(|id| {
                        u32::try_from(id)
                            .ok()
                            .and_then(crate::artwork::traveler_pool_label)
                            .map(str::to_owned)
                            .or_else(|| {
                                crate::catalog::Catalog::bundled()
                                    .ok()?
                                    .entry("characters", &id.to_string())
                                    .map(|entry| entry.name.clone())
                            })
                    })
                    .unwrap_or_else(|| "默认".into());
                let enabled = self
                    .repository
                    .stamina_target_enabled(&owner, uid, &target)
                    .await?;
                Ok(format!(
                    "当前会话推送：{}\n体力阈值：{threshold}\n催命提醒：{}\n时区：{}\n体力背景：{background}",
                    if enabled { "开启" } else { "关闭" },
                    if repeat == 0 {
                        "关闭".into()
                    } else {
                        format!("每 {repeat} 分钟")
                    },
                    preferences.timezone
                ))
            }
        }
    }
}

pub struct StaminaCommandHandler {
    settings: StaminaSettingsHandle,
    action: StaminaAction,
}
impl StaminaCommandHandler {
    pub fn new(settings: StaminaSettingsHandle, action: StaminaAction) -> Self {
        Self { settings, action }
    }
}

#[async_trait]
impl CommandHandler for StaminaCommandHandler {
    async fn handle(&self, bot: &Bot, event: &Event<'_>, data: MatchData) -> Result<()> {
        let settings = self
            .settings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let reply = match settings {
            Some(settings) => {
                let owner = settings
                    .repository
                    .resolve_owner(&NativeOwner::from_event(event)?)
                    .await?;
                let reply = match settings.execute(event, self.action, &data.args).await {
                    Ok(reply) => reply,
                    Err(error) => {
                        tracing::warn!(%error,"鸣潮体力设置失败");
                        reply_text_with_prefix(
                            &error,
                            event.command_prefix(),
                            "体力设置失败，请检查参数和登录状态后重试。",
                        )
                    }
                };
                settings.repository.ensure_owner_current(&owner).await?;
                reply
            }
            None => "鸣潮体力服务尚未初始化".into(),
        };
        bot.send(reply).await?;
        Ok(())
    }
}
