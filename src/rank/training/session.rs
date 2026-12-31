//! 角色练度统计所需的账号基础信息拉取编排。

use anyhow::{Result, anyhow, ensure};

use crate::bind::session::RoleSession;

use super::TrainingAccount;

/// 拉取练度卡顶栏所需的漂泊者昵称、联觉等级与索拉等级（兼容国服与国际服）。
pub(crate) async fn fetch_training_account(session: &RoleSession) -> Result<TrainingAccount> {
    session.ensure_current().await?;
    let uid = session.uid();
    if session.is_overseas() {
        let snapshot = session.overseas_snapshot().await?;
        ensure!(snapshot.role_id == uid, "练度账号资料与当前绑定不匹配");
        return Ok(TrainingAccount {
            name: Some(snapshot.name),
            level: Some(snapshot.level),
            world_level: Some(snapshot.world_level),
            proof: session.overview_proof(),
        });
    }
    let client = session.kuro_client();
    let data = client
        .role_base_info_payload(uid, session.server_id())
        .await?;
    ensure!(data.is_object(), "练度账号资料格式不完整");
    if let Some(id) = data.get("id").filter(|value| !value.is_null()) {
        let returned_uid = id
            .as_str()
            .map(str::to_owned)
            .or_else(|| id.as_u64().map(|value| value.to_string()))
            .ok_or_else(|| anyhow!("练度账号 UID 格式无效"))?;
        ensure!(returned_uid == uid, "练度账号资料与当前绑定不匹配");
    }
    let number = |key: &str| -> Result<Option<u32>> {
        let Some(value) = data.get(key).filter(|value| !value.is_null()) else {
            return Ok(None);
        };
        let value = value
            .as_u64()
            .or_else(|| value.as_str()?.parse().ok())
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| anyhow!("练度账号等级格式无效"))?;
        Ok(Some(value))
    };
    let name = data
        .get("name")
        .filter(|value| !value.is_null())
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("练度账号名称格式无效"))
        })
        .transpose()?;
    Ok(TrainingAccount {
        name,
        level: number("level")?,
        world_level: number("worldLevel")?,
        proof: session.overview_proof(),
    })
}
