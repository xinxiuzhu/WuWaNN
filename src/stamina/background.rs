use anyhow::{Result, anyhow, ensure};
use nuono_plugin::PluginTaskScope;
use std::{sync::Arc, time::Duration};
use tokio::sync::oneshot;

use crate::{
    charinfo::{PanelIdentity, PanelSource},
    database::{Binding, BoundAccount, WwRepository},
    identity::ResolvedOwner,
};

#[derive(Clone)]
pub(super) struct TravelerBackground {
    repository: WwRepository,
    source: Arc<dyn PanelSource>,
    tasks: Arc<PluginTaskScope>,
}

impl TravelerBackground {
    pub(super) fn new(
        repository: WwRepository,
        source: Arc<dyn PanelSource>,
        tasks: Arc<PluginTaskScope>,
    ) -> Self {
        Self {
            repository,
            source,
            tasks,
        }
    }

    pub(super) async fn set(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        candidates: Vec<u32>,
        presentation_revision: i64,
    ) -> Result<u32> {
        let service = self.clone();
        let owner = owner.clone();
        let binding = binding.clone();
        let (mut send, receive) = oneshot::channel();
        ensure!(
            self.tasks.try_spawn("traveler-background", async move {
                let result = tokio::select! {
                    biased;
                    _ = send.closed() => return,
                    result = tokio::time::timeout(
                        Duration::from_secs(30),
                        service.run(&owner, &binding, &candidates, presentation_revision),
                    ) => result.unwrap_or_else(|_| Err(anyhow!("漂泊者背景查询超时，原背景保留"))),
                };
                let _ = send.send(result);
            }),
            "鸣潮插件已停用，原背景保留"
        );
        receive
            .await
            .map_err(|_| anyhow!("漂泊者背景查询已取消，原背景保留"))?
    }

    async fn ensure_binding_current(
        &self,
        owner: &ResolvedOwner,
        expected: &BoundAccount,
    ) -> Result<()> {
        self.repository.ensure_owner_current(owner).await?;
        ensure!(
            self.repository
                .bound_account(owner, &expected.binding.game_uid)
                .await?
                .as_ref()
                .is_some_and(|current| current.verified
                    && current.binding == expected.binding
                    && current.account.kuro_account_id == expected.account.kuro_account_id),
            "账号状态已变化，原背景已保留，请重新设置"
        );
        Ok(())
    }

    async fn run(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        candidates: &[u32],
        presentation_revision: i64,
    ) -> Result<u32> {
        self.repository.ensure_owner_current(owner).await?;
        let bound = self
            .repository
            .bound_account(owner, &binding.game_uid)
            .await?
            .ok_or_else(|| anyhow!("当前 UID 尚未关联登录账号，请先使用 ww登录"))?;
        ensure!(
            bound.verified && bound.binding == *binding && binding.is_default,
            "当前 UID 的登录归属待确认，请重新登录后设置漂泊者背景"
        );
        let api = self
            .source
            .open(owner, &binding.game_uid)
            .await
            .map_err(|_| anyhow!("无法读取漂泊者角色，请确认登录状态后重试；原背景保留"))?;
        self.ensure_binding_current(owner, &bound).await?;
        ensure!(
            api.identity()
                == &PanelIdentity {
                    kuro_account_id: bound.account.kuro_account_id.clone(),
                    server_id: binding.server_id.clone(),
                },
            "角色查询账号与当前 UID 不一致，原背景保留"
        );
        let roster = api
            .roster()
            .await
            .map_err(|_| anyhow!("漂泊者角色查询失败，请稍后重试；原背景保留"))?;
        self.ensure_binding_current(owner, &bound).await?;
        roster
            .validate()
            .map_err(|_| anyhow!("漂泊者角色数据无效，原背景保留"))?;
        let owned: Vec<u32> = roster
            .role_list
            .iter()
            .filter(|role| role.level > 0 && candidates.contains(&role.role_id))
            .map(|role| role.role_id)
            .collect();
        let id = match owned.as_slice() {
            [] => {
                return Err(anyhow!(
                    "当前账号未拥有所选漂泊者形态，原背景保留；可直接指定「女漂 / 男漂」或具体元素（如光主、暗主）"
                ));
            }
            [single] => *single,
            many => {
                // 玩家发送 `ww设置体力背景 漂泊者` 时，账号通常同时拥有光/暗/风/雷多个同性别形态，
                // 自动归入该性别对应的全属性通用背景池，不再报错要求手选元素。
                let mut genders = many
                    .iter()
                    .filter_map(|&rid| crate::artwork::traveler_gender_for_role(rid));
                let first = genders.next();
                if let Some(gender) = first
                    && genders.all(|g| g == gender)
                {
                    crate::artwork::traveler_pool_id(gender)
                } else {
                    return Err(anyhow!(
                        "当前账号拥有多个候选漂泊者形态，原背景保留；请指定「女漂 / 男漂」或具体元素（如光主、暗主）"
                    ));
                }
            }
        };
        self.repository
            .set_traveler_background(owner, &bound, presentation_revision, id, chrono::Utc::now())
            .await?;
        Ok(id)
    }
}
