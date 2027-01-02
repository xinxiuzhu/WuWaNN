//! Native mentions select registered owners' saved panels, never their credentials.
use anyhow::{Result, anyhow, ensure};
use nuono_plugin::{Event, MatchData, PluginConfigHandle};

use crate::{
    database::{Binding, WwRepository},
    identity::{NativeOwner, ResolvedOwner},
};

#[derive(Debug)]
pub(crate) struct CachedTargetError(pub &'static str);
impl std::fmt::Display for CachedTargetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for CachedTargetError {}

pub(crate) fn mentions_enabled(config: Option<&PluginConfigHandle>) -> bool {
    config
        .and_then(|config| {
            config
                .snapshot()
                .get("at_check")
                .and_then(serde_json::Value::as_bool)
        })
        .unwrap_or(true)
}

pub(crate) fn mentioned_owner(event: &Event<'_>) -> Result<Option<NativeOwner>> {
    let caller = NativeOwner::from_event(event)?;
    let mentions = event.native_user_mentions()?;
    ensure!(
        mentions.len() <= 1,
        CachedTargetError("缓存查询只能指定一个原生用户")
    );
    mentions
        .into_iter()
        .next()
        .map(|identity| NativeOwner::new(caller.route().clone(), identity))
        .transpose()
        .map(|target| target.filter(|target| target != &caller))
}

/// Rebuild numeric captures from the cleaned original match. Telegram mention labels can
/// themselves be digits, so captures from the uncleaned match are not authoritative.
pub(crate) fn clean_match(event: &Event<'_>, mut data: MatchData) -> Result<MatchData> {
    let clean = event.text_without_native_mentions_fragment(&data.full_match)?;
    let view = data
        .named("view")
        .ok_or_else(|| anyhow!("缓存查询缺少命令视图"))?;
    let start = clean
        .find(view)
        .ok_or_else(|| anyhow!("原生命令提及位置无效"))?;
    let uid = &clean[..start];
    ensure!(
        uid.bytes().all(|byte| byte.is_ascii_digit()),
        CachedTargetError("不能通过 @对方 覆盖查询指令")
    );
    let rest = &clean[start + view.len()..];
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let logical = &rest[..digits];
    let params = &rest[digits..];
    data.regex_named_groups.insert("uid".into(), uid.into());
    data.regex_named_groups
        .insert("logical".into(), logical.into());
    data.regex_named_groups
        .insert("params".into(), params.into());
    data.args = params.into();
    Ok(data)
}

pub(crate) struct CachedTargetProof {
    pub caller: ResolvedOwner,
    pub owner: ResolvedOwner,
    pub binding: Binding,
    pub default_selected: bool,
    pub native_mention: bool,
}

impl CachedTargetProof {
    pub(crate) async fn resolve(
        repository: &WwRepository,
        caller: ResolvedOwner,
        mentioned: Option<NativeOwner>,
        uid: Option<&str>,
        at_enabled: bool,
    ) -> Result<Self> {
        ensure!(
            uid.is_none() || mentioned.is_none(),
            CachedTargetError("@对方 和 UID 不能同时使用")
        );
        let native_mention = mentioned.is_some();
        let owner = match mentioned {
            Some(native) => {
                ensure!(at_enabled, CachedTargetError("管理员已关闭 @他人 查询功能"));
                ensure!(
                    native.route() == caller.native().route(),
                    CachedTargetError("当前聊天渠道不匹配，请重试")
                );
                let owner = repository
                    .owner_for_native(&native)
                    .await?
                    .ok_or(CachedTargetError("对方还没有绑定鸣潮账号"))?;
                ensure!(
                    owner.native() == &native,
                    CachedTargetError("对方账号信息校验失败，请重试")
                );
                ensure!(
                    repository.peer_lookup_preference(&owner).await? != Some(false),
                    CachedTargetError("对方已开启防被查（ww禁止被查），无法通过 @ 查看对方资料")
                );
                owner
            }
            None => caller.clone(),
        };
        let binding = match uid {
            Some(uid) => repository.binding_for_owner(&owner, uid).await?,
            None => repository.default_binding_for_owner(&owner).await?,
        }
        .ok_or(CachedTargetError(if native_mention {
            "对方还没有设置默认的鸣潮账号"
        } else {
            "你还没有绑定这个 UID，请先发送 ww登录"
        }))?;
        let proof = Self {
            caller,
            owner,
            binding,
            default_selected: uid.is_none(),
            native_mention,
        };
        proof.ensure_current(repository, at_enabled).await?;
        Ok(proof)
    }

    pub(crate) async fn ensure_current(
        &self,
        repository: &WwRepository,
        at_enabled: bool,
    ) -> Result<()> {
        ensure!(
            !self.native_mention || at_enabled,
            CachedTargetError("@他人 查询功能已关闭，请重新查询")
        );
        if self.native_mention {
            ensure!(
                repository.peer_lookup_preference(&self.owner).await? != Some(false),
                CachedTargetError("对方已开启防被查（ww禁止被查），无法通过 @ 查看对方资料")
            );
        }
        repository.ensure_owner_current(&self.caller).await?;
        repository.ensure_owner_current(&self.owner).await?;
        ensure!(
            self.owner.native().route() == self.caller.native().route(),
            CachedTargetError("当前聊天渠道已变化，请重新查询")
        );
        let binding = if self.default_selected {
            repository.default_binding_for_owner(&self.owner).await?
        } else {
            repository
                .binding_for_owner(&self.owner, &self.binding.game_uid)
                .await?
        };
        ensure!(
            binding.as_ref() == Some(&self.binding),
            CachedTargetError("对方的账号绑定信息已变更，请重新查询")
        );
        repository.ensure_owner_current(&self.owner).await?;
        repository.ensure_owner_current(&self.caller).await
    }
}
