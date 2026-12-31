//! Fixed-source visitor reads. The BAT/DID belong to the requesting user;
//! the body identifies the visited UID. No visited account token is accepted.
use std::collections::BTreeSet;
use std::io::{self, Write};

use anyhow::{Result, anyhow, ensure};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{
    KuroCalabashInfo, KuroClient, KuroCompanionAccountInfo, KuroExploreInfo, KuroHologramRecord,
    KuroMatrixRecord, KuroMoreActivity, KuroSkinInfo, KuroSlashRecord, KuroTowerRecord,
    KuroTransport, account_overview::decode_overview_envelope,
};
use crate::charinfo::{CharacterDetail, CharacterRoster};

impl<T: KuroTransport> KuroClient<T> {
    async fn visitor_read(
        &self,
        path: &'static str,
        uid: &str,
        server: Option<&str>,
    ) -> Result<Value> {
        self.visitor_read_with_character(path, uid, server, None)
            .await
    }

    async fn visitor_read_with_character(
        &self,
        path: &'static str,
        uid: &str,
        server: Option<&str>,
        character: Option<u32>,
    ) -> Result<Value> {
        ensure!(
            !uid.is_empty() && uid.len() <= 20 && uid.bytes().all(|b| b.is_ascii_digit()),
            "访客UID格式无效"
        );
        if let Some(server) = server {
            ensure!(
                server.len() <= 128 && !server.chars().any(char::is_control),
                "访客区服格式无效"
            );
        }
        let mut body = vec![
            ("gameId".into(), "3".into()),
            ("serverId".into(), visitor_server(uid, server).into()),
            ("roleId".into(), uid.into()),
        ];
        if path == "/aki/roleBox/akiBox/exploreIndex" {
            body.push(("countryCode".into(), "1".into()));
        }
        if let Some(id) = character {
            ensure!(id > 0, "公开装备角色ID无效");
            body.extend([
                ("channelId".into(), "19".into()),
                ("countryCode".into(), "1".into()),
                ("id".into(), id.to_string()),
            ]);
        }
        // 访客接口仅需发起方本人的角色访问凭据（由 kurohead 托管注入，不附带账号 token）。
        let response = self
            .transport
            .post_form(path, super::client::role_access_headers(), body)
            .await?;
        let data = if character.is_some() {
            decode_equipment_envelope(response)
        } else if matches!(
            path,
            "/aki/roleBox/akiBox/towerIndex"
                | "/aki/roleBox/akiBox/slashIndex"
                | "/aki/roleBox/akiBox/newTowerIndex"
                | "/aki/roleBox/akiBox/challengeDetails"
        ) {
            super::challenges::decode_challenge_envelope(response)
        } else {
            decode_overview_envelope(response)
        };
        data.map_err(|_| anyhow!("公开访客接口未返回可用数据"))
    }

    pub(crate) fn visitor_equipment_server(&self, uid: &str, server: Option<&str>) -> String {
        visitor_server(uid, server).to_owned()
    }

    /// 公开装备查询严格限定在对方开启公开展示且当次声明的角色范围内。
    pub(crate) async fn visitor_equipment_roster(
        &self,
        uid: &str,
        server: Option<&str>,
    ) -> Result<(CharacterRoster, usize)> {
        let data = self
            .visitor_read("/aki/roleBox/akiBox/roleData", uid, server)
            .await?;
        let bytes = equipment_content_size(&data)?;
        let mut roster: CharacterRoster =
            serde_json::from_value(data).map_err(|_| anyhow!("公开角色目录格式无效"))?;
        roster.validate()?;
        ensure!(roster.show_to_guest, "当前未开启公开角色展示");
        ensure!(
            roster
                .role_list
                .iter()
                .all(|role| role.chain_unlock_num.is_none_or(|count| count <= 6)),
            "公开角色链数无效"
        );
        if let Some(selected) = roster
            .show_role_id_list
            .as_ref()
            .filter(|ids| !ids.is_empty())
        {
            let ids: BTreeSet<_> = selected.iter().copied().collect();
            let returned: BTreeSet<_> = roster.role_list.iter().map(|role| role.role_id).collect();
            ensure!(
                selected.len() <= 1000
                    && ids.len() == selected.len()
                    && ids.iter().all(|id| *id > 0)
                    && ids.is_subset(&returned),
                "公开展示声明与本次角色目录不一致"
            );
            roster.role_list.retain(|role| ids.contains(&role.role_id));
        }
        roster.role_list.sort_by_key(|role| role.role_id);
        Ok((roster, bytes))
    }

    pub(crate) async fn visitor_equipment_character(
        &self,
        uid: &str,
        server: Option<&str>,
        character: u32,
    ) -> Result<(CharacterDetail, usize)> {
        let data = self
            .visitor_read_with_character(
                "/aki/roleBox/akiBox/getRoleDetail",
                uid,
                server,
                Some(character),
            )
            .await?;
        let bytes = equipment_content_size(&data)?;
        let detail =
            serde_json::from_value(data).map_err(|_| anyhow!("公开装备角色详情格式无效"))?;
        Ok((detail, bytes))
    }

    async fn visitor_model<R: DeserializeOwned>(
        &self,
        path: &'static str,
        uid: &str,
        server: Option<&str>,
    ) -> Result<R> {
        let data = self.visitor_read(path, uid, server).await?;
        serde_json::from_value(data).map_err(|_| anyhow!("公开访客数据格式无效"))
    }

    pub(crate) async fn visitor_account(
        &self,
        uid: &str,
        server: Option<&str>,
    ) -> Result<KuroCompanionAccountInfo> {
        let account: KuroCompanionAccountInfo = self
            .visitor_model("/aki/roleBox/akiBox/baseData", uid, server)
            .await?;
        ensure!(
            account.id.is_some_and(|id| id.to_string() == uid),
            "公开账号返回的UID与目标不一致"
        );
        for count in [
            account.box_list.as_ref().map_or(0, Vec::len),
            account.treasure_box_list.as_ref().map_or(0, Vec::len),
            account.phantom_box_list.as_ref().map_or(0, Vec::len),
        ] {
            ensure!(count <= 2048, "公开账号宝箱数量超过预算");
        }
        // 仅在返回创号时间时认定为完整公开资料，避免异常响应泄露未公开统计项。
        Ok(if account.creat_time.is_some() {
            account
        } else {
            KuroCompanionAccountInfo {
                name: account.name,
                id: account.id,
                ..Default::default()
            }
        })
    }

    pub(crate) async fn visitor_roster(
        &self,
        uid: &str,
        server: Option<&str>,
    ) -> Result<CharacterRoster> {
        let mut roster: CharacterRoster = self
            .visitor_model("/aki/roleBox/akiBox/roleData", uid, server)
            .await?;
        roster.validate()?;
        ensure!(
            roster
                .role_list
                .iter()
                .all(|role| role.chain_unlock_num.is_none_or(|count| count <= 6)),
            "公开展柜角色链数无效"
        );
        if !roster.show_to_guest {
            roster.role_list.clear();
            roster.show_role_id_list = None;
        } else if let Some(selected) = &roster.show_role_id_list {
            let ids: BTreeSet<_> = selected.iter().copied().collect();
            ensure!(
                selected.len() <= 1000
                    && ids.len() == selected.len()
                    && ids.iter().all(|id| *id > 0),
                "公开展柜角色声明无效"
            );
            roster.role_list.retain(|role| ids.contains(&role.role_id));
        }
        Ok(roster)
    }

    pub(crate) async fn visitor_calabash(
        &self,
        uid: &str,
        server: Option<&str>,
    ) -> Result<KuroCalabashInfo> {
        self.visitor_model("/aki/roleBox/akiBox/calabashData", uid, server)
            .await
    }

    pub(crate) async fn visitor_explore(
        &self,
        uid: &str,
        server: Option<&str>,
    ) -> Result<KuroExploreInfo> {
        KuroExploreInfo::from_value(
            self.visitor_read("/aki/roleBox/akiBox/exploreIndex", uid, server)
                .await?,
        )
    }

    pub(crate) async fn visitor_skins(
        &self,
        uid: &str,
        server: Option<&str>,
    ) -> Result<KuroSkinInfo> {
        KuroSkinInfo::from_value(
            self.visitor_read("/aki/roleBox/akiBox/skinData", uid, server)
                .await?,
        )
    }

    pub(crate) async fn visitor_more(
        &self,
        uid: &str,
        server: Option<&str>,
    ) -> Result<KuroMoreActivity> {
        let info: KuroMoreActivity = self
            .visitor_model("/aki/roleBox/akiBox/moreActivity", uid, server)
            .await?;
        ensure!(
            info.phantom_battle
                .as_ref()
                .and_then(|battle| battle.badge_list.as_ref())
                .is_none_or(|badges| badges.len() <= 2048),
            "公开牌局徽章数量超过预算"
        );
        Ok(info)
    }

    pub(crate) async fn visitor_tower_index(
        &self,
        uid: &str,
        server: Option<&str>,
    ) -> Result<KuroTowerRecord> {
        self.visitor_model("/aki/roleBox/akiBox/towerIndex", uid, server)
            .await
    }

    pub(crate) async fn visitor_slash_index(
        &self,
        uid: &str,
        server: Option<&str>,
    ) -> Result<KuroSlashRecord> {
        self.visitor_model("/aki/roleBox/akiBox/slashIndex", uid, server)
            .await
    }

    pub(crate) async fn visitor_matrix_index(
        &self,
        uid: &str,
        server: Option<&str>,
    ) -> Result<KuroMatrixRecord> {
        self.visitor_model("/aki/roleBox/akiBox/newTowerIndex", uid, server)
            .await
    }

    pub(crate) async fn visitor_hologram(
        &self,
        uid: &str,
        server: Option<&str>,
    ) -> Result<KuroHologramRecord> {
        self.visitor_model("/aki/roleBox/akiBox/challengeDetails", uid, server)
            .await
    }
}

fn equipment_content_size<T: Serialize>(value: &T) -> Result<usize> {
    struct ContentBudget(usize);
    impl Write for ContentBudget {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let added = self
                .0
                .checked_add(bytes.len())
                .ok_or_else(|| io::Error::other("guest equipment budget"))?;
            if added > crate::public_visitor::equipment::MAX_GUEST_EQUIPMENT_BYTES {
                return Err(io::Error::other("guest equipment budget"));
            }
            self.0 = added;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut budget = ContentBudget(0);
    serde_json::to_writer(&mut budget, value)
        .map_err(|_| anyhow!("公开装备返回内容超过32MiB预算"))?;
    Ok(budget.0)
}

fn decode_equipment_envelope(response: Value) -> Result<Value> {
    equipment_content_size(&response)?;
    let object = response
        .as_object()
        .ok_or_else(|| anyhow!("公开装备响应格式无效"))?;
    let code = object
        .get("code")
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str()?.parse::<i64>().ok())
        })
        .ok_or_else(|| anyhow!("公开装备响应缺少状态码"))?;
    ensure!(matches!(code, 0 | 200), "公开装备接口未返回成功结果");
    let data = object
        .get("data")
        .ok_or_else(|| anyhow!("公开装备内容未返回"))?;
    let data = match data {
        Value::String(text) => {
            serde_json::from_str(text).map_err(|_| anyhow!("公开装备内容格式无效"))?
        }
        value => value.clone(),
    };
    ensure!(data.is_object(), "公开装备内容为空或不可公开读取");
    equipment_content_size(&data)?;
    Ok(data)
}

/// Exact fixed-source get_server_id fallback; an explicit persisted server wins.
fn visitor_server<'a>(uid: &str, server: Option<&'a str>) -> &'a str {
    if let Some(server) = server.filter(|server| !server.is_empty()) {
        return server;
    }
    match uid.parse::<u64>().ok() {
        Some(value) if value < 200_000_000 => "76402e5b20be2c39f095a152090afddc",
        Some(value) => match value / 100_000_000 {
            5 => "591d6af3a3090d8ea00d8f86cf6d7501",
            6 => "6eb2a235b30d05efd77bedb5cf60999e",
            7 => "86d52186155b148b5c138ceb41be9650",
            8 => "919752ae5ea09c1ced910dd668a63ffb",
            9 => "10cd7254d57e58ae560b15d51e34b4c8",
            _ => "919752ae5ea09c1ced910dd668a63ffb",
        },
        None => "919752ae5ea09c1ced910dd668a63ffb",
    }
}
