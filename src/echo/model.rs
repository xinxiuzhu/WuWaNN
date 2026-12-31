use anyhow::{Result, ensure};

use crate::{
    charinfo::{
        model::{
            CharacterDetail, EquippedEcho, NORMALIZATION_RULE_VERSION, SNAPSHOT_SCHEMA_VERSION,
        },
        scoring::{EchoScore, ScoringArchive},
    },
    database::{echoes::EchoCachedRole, panels::canonical_panel_hash},
};

pub const LOGICAL_PAGE_SIZE: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EchoRequest {
    pub uid: Option<String>,
    /// 逻辑页码，每页至多展示 24 件装备声骸（4 列 × 6 行一图输出）。
    pub logical_page: usize,
}

pub use crate::utils::error_reply::UserError as EchoUserError;

#[derive(Debug)]
pub(crate) struct EchoProperty {
    pub source: &'static str,
    pub name: String,
    pub value: String,
}

#[derive(Debug)]
pub(crate) struct EchoItem {
    pub role_id: u32,
    pub role_name: String,
    pub echo_id: u32,
    pub echo_name: String,
    pub level: u32,
    pub cost: u32,
    pub sonata: String,
    pub properties: Vec<EchoProperty>,
    pub score: Option<EchoScore>,
}

#[derive(Debug, Default)]
pub(crate) struct EchoInventory {
    pub ranked: Vec<EchoItem>,
    pub unscored: Vec<EchoItem>,
    pub role_count: usize,
    pub payload_bytes: usize,
}

impl EchoInventory {
    pub fn merge(&mut self, mut batch: Self) -> Result<()> {
        self.payload_bytes = self
            .payload_bytes
            .checked_add(batch.payload_bytes)
            .ok_or_else(|| anyhow::anyhow!("声骸面板读取预算溢出"))?;
        ensure!(
            self.payload_bytes <= 64 * 1024 * 1024,
            "声骸排行所用面板合计超过 64 MiB 预算，无法完整查询"
        );
        self.ranked.append(&mut batch.ranked);
        self.unscored.append(&mut batch.unscored);
        self.role_count += batch.role_count;
        Ok(())
    }

    pub fn sort(&mut self) {
        self.ranked.sort_by(|a, b| {
            // Only scored entries enter this vector, so missing scores never
            // receive a fabricated zero and ties preserve original slot order.
            b.score
                .as_ref()
                .map(|score| score.normalized_score)
                .partial_cmp(&a.score.as_ref().map(|score| score.normalized_score))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.role_id.cmp(&a.role_id))
        });
    }
}

fn item(detail: &CharacterDetail, echo: &EquippedEcho, score: Option<EchoScore>) -> EchoItem {
    let mut properties = Vec::new();
    for (source, props) in [("主词条", &echo.main_props), ("副词条", &echo.sub_props)] {
        for property in props.as_deref().unwrap_or_default() {
            properties.push(EchoProperty {
                source,
                name: property.attribute_name.clone(),
                value: property.attribute_value.clone(),
            });
        }
    }
    EchoItem {
        role_id: detail.role.role_id,
        role_name: detail.role.role_name.clone(),
        echo_id: echo.phantom_prop.phantom_id,
        echo_name: echo.phantom_prop.name.clone(),
        level: echo.level,
        cost: echo.cost,
        sonata: echo.fetter_detail.name.clone(),
        properties,
        score,
    }
}

pub(crate) fn score_batch(
    archive: &ScoringArchive,
    roles: Vec<EchoCachedRole>,
) -> Result<EchoInventory> {
    score_batch_with_configuration(
        archive,
        roles,
        &crate::scoring_config::ScoringConfigSnapshot::default(),
    )
}

pub(crate) fn score_batch_with_configuration(
    archive: &ScoringArchive,
    roles: Vec<EchoCachedRole>,
    configuration: &crate::scoring_config::ScoringConfigSnapshot,
) -> Result<EchoInventory> {
    let mut result = EchoInventory {
        role_count: roles.len(),
        ..Default::default()
    };
    for role in roles {
        let Some(snapshot) = role.snapshot else {
            continue;
        };
        let (hash, payload_len) = canonical_panel_hash(&snapshot.detail)?;
        result.payload_bytes = result
            .payload_bytes
            .checked_add(payload_len)
            .ok_or_else(|| anyhow::anyhow!("声骸面板读取预算溢出"))?;
        ensure!(
            result.payload_bytes <= 32 * 1024 * 1024,
            "本批角色面板超过 32 MiB 读取预算"
        );
        if snapshot.schema_version != SNAPSHOT_SCHEMA_VERSION
            || snapshot.rules_version != NORMALIZATION_RULE_VERSION
            || hash != snapshot.content_hash
            || snapshot.detail.role.role_id != role.role_id
        {
            continue;
        }
        score_detail(&mut result, archive, configuration, &snapshot.detail)?;
    }
    Ok(result)
}

/// 共用的纯内存评分投影（供本地已存面板与官方访客实时详情复用）。
pub(crate) fn score_details(
    archive: &ScoringArchive,
    configuration: &crate::scoring_config::ScoringConfigSnapshot,
    details: Vec<CharacterDetail>,
) -> Result<EchoInventory> {
    ensure!(details.len() <= 64, "访客角色数量超过64项预算");
    let mut result = EchoInventory {
        role_count: details.len(),
        ..Default::default()
    };
    for detail in details {
        let bytes = serde_json::to_vec(&detail)?.len();
        result.payload_bytes = result
            .payload_bytes
            .checked_add(bytes)
            .ok_or_else(|| anyhow::anyhow!("访客声骸读取预算溢出"))?;
        ensure!(
            result.payload_bytes <= 32 * 1024 * 1024,
            "访客声骸资料超过32MiB预算"
        );
        let slots = detail
            .phantom_data
            .as_ref()
            .and_then(|loadout| loadout.equip_phantom_list.as_ref())
            .ok_or_else(|| anyhow::anyhow!("访客角色的声骸装备列表未完整返回，整次排行停止"))?;
        ensure!(
            slots.len() <= 5
                && slots
                    .iter()
                    .flatten()
                    .all(|echo| echo.main_props.is_some() && echo.sub_props.is_some()),
            "访客角色的声骸装备或词条未完整返回，整次排行停止"
        );
        let expected = slots.iter().flatten().count();
        let scored_before = result.ranked.len();
        score_detail(&mut result, archive, configuration, &detail)?;
        ensure!(
            result.unscored.is_empty() && result.ranked.len() - scored_before == expected,
            "访客角色的装备评分无法完整确认，整次排行停止"
        );
    }
    Ok(result)
}

fn score_detail(
    result: &mut EchoInventory,
    archive: &ScoringArchive,
    configuration: &crate::scoring_config::ScoringConfigSnapshot,
    detail: &CharacterDetail,
) -> Result<()> {
    let Some(loadout) = &detail.phantom_data else {
        return Ok(());
    };
    let Some(slots) = &loadout.equip_phantom_list else {
        return Ok(());
    };
    if slots.len() > 5 || slots.is_empty() || slots.iter().all(Option::is_none) {
        return Ok(());
    }
    match archive.calculate_with_configuration(detail, configuration) {
        Ok(projection) => {
            for score in projection.echoes {
                let Some(Some(echo)) = slots.get(score.slot) else {
                    anyhow::bail!("声骸评分槽位与原始装备不一致");
                };
                if echo.sub_props.is_none() {
                    result.unscored.push(item(detail, echo, None));
                    continue;
                }
                result.ranked.push(item(detail, echo, Some(score)));
            }
        }
        Err(_) => {
            for echo in slots.iter().flatten() {
                result.unscored.push(item(detail, echo, None));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod shared_error_tests {
    use super::EchoUserError;
    use crate::utils::error_reply::reply_text;

    #[test]
    fn feature_aliases_share_public_error_recognition_without_leaking_context() {
        let errors: [anyhow::Error; 3] = [
            EchoUserError("声骸页码无效".into()).into(),
            crate::wiki::service::WikiUserError("图鉴页码无效".into()).into(),
            crate::public_visitor::VisitorUserError("访客目录未公开".into()).into(),
        ];
        for (error, expected) in
            errors
                .into_iter()
                .zip(["声骸页码无效", "图鉴页码无效", "访客目录未公开"])
        {
            let error = error.context("transport authorization=private-token");
            assert_eq!(reply_text(&error, "查询未完成"), expected);
        }
        assert_eq!(
            reply_text(&anyhow::anyhow!("SQL password=private-token"), "查询未完成"),
            "查询未完成"
        );
    }
}
