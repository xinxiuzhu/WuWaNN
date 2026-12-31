use nuono_plugin_orm::DatabaseOrmExt;
use nuono_plugin_orm::TransactionOrmExt;
use std::collections::BTreeMap;

use super::{
    Binding, WwRepository,
    aggregate_bindings::{bindings, character_echoes, characters},
    storage_scalars::{application_time, store_time},
};
use crate::charinfo::model::{
    CharacterDetail, CharacterRoster, CharacterSummary, Echo, EchoLoadout, EchoProperty,
    EquippedEcho, LeveledSkill, NORMALIZATION_RULE_VERSION, ResonanceChain,
    SNAPSHOT_SCHEMA_VERSION, Skill, Sonata, Weapon, WeaponLoadout,
};
use crate::identity::ResolvedOwner;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use nuono_plugin_orm::sea_orm::{
    ActiveValue::Set,
    ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect,
    sea_query::{Expr, OnConflict},
};
use sha2::{Digest, Sha256};

/// 五个核心战斗技能类型，与数据库五个技能等级列一一对应。
pub(crate) const CORE_SKILL_KINDS: [&str; 5] =
    ["常态攻击", "共鸣技能", "共鸣回路", "共鸣解放", "变奏技能"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelIdentity {
    pub kuro_account_id: String,
    pub server_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct PanelRefresh {
    owner: ResolvedOwner,
    pub owner_user_id: i64,
    pub binding_id: i64,
    pub game_uid: String,
    pub revision: i64,
    pub identity: PanelIdentity,
    // 每次刷新生成独立随机键，防止解绑再重绑同一账号时的旧任务回写。
    pub refresh_key: String,
}

/// 角色面板数据来源，用于隔离官方库街区接口数据与外部导入数据。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelDataSource {
    /// 国服库街区官方接口拉取。
    KuroApi,
    /// 国际服/客户端抓包（PCAP）解析导入。
    Pcap,
    /// 配装截图 OCR 识别并确认导入。
    CardOcr,
}

impl PanelDataSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::KuroApi => "kuro_api",
            Self::Pcap => "pcap",
            Self::CardOcr => "card_ocr",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "kuro_api" => Ok(Self::KuroApi),
            "pcap" => Ok(Self::Pcap),
            "card_ocr" => Ok(Self::CardOcr),
            other => anyhow::bail!("不支持的面板数据来源：{other}"),
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::KuroApi => "库街区",
            Self::Pcap => "抓包导入",
            Self::CardOcr => "配装识图",
        }
    }
}

/// 外部面板批量/单角色落库结果。
#[derive(Clone, Debug)]
pub struct ImportedPanelsReport {
    pub binding: Binding,
    pub updated: Vec<u32>,
    pub unchanged: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct CharacterSnapshot {
    pub detail: CharacterDetail,
    pub source: PanelDataSource,
    pub revision: i64,
    pub refresh_revision: i64,
    pub resource_version: String,
    pub checked_at: DateTime<Utc>,
    pub changed_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
pub struct RosterEntry {
    pub summary: CharacterSummary,
    pub snapshot: Option<CharacterSnapshot>,
}

#[derive(Clone, Debug)]
pub struct RosterPage {
    pub game_uid: String,
    pub page: u64,
    pub total: u64,
    pub entries: Vec<RosterEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveSnapshotOutcome {
    Changed,
    Unchanged,
    Stale,
}

fn to_i16(value: u32, label: &str) -> Result<i16> {
    i16::try_from(value).with_context(|| format!("{label}超出范围"))
}

fn to_u32_i16(value: i16, label: &str) -> Result<u32> {
    u32::try_from(value).with_context(|| format!("{label}为负数"))
}

fn to_u32_i64(value: i64, label: &str) -> Result<u32> {
    u32::try_from(value).with_context(|| format!("{label}超出范围"))
}

/// 从 `wuwa_characters` 关系列还原角色列表摘要。
pub(crate) fn summary_from_row(row: &characters::Model) -> Result<CharacterSummary> {
    Ok(CharacterSummary {
        role_id: to_u32_i64(row.character_id, "角色 ID")?,
        level: to_u32_i16(
            row.roster_level.context("角色列表等级缺失")?,
            "角色列表等级",
        )?,
        role_name: row.role_name.clone(),
        star_level: to_u32_i16(row.star_level, "角色星级")?,
        attribute_id: to_u32_i64(row.attribute_id, "角色属性 ID")?,
        weapon_type_id: to_u32_i64(row.weapon_type_id, "角色武器类型 ID")?,
        breach: row
            .roster_breach
            .map(|value| to_u32_i16(value, "角色列表突破阶段"))
            .transpose()?,
        chain_unlock_num: row
            .roster_chain_unlocked
            .map(|value| to_u32_i16(value, "角色列表共鸣链"))
            .transpose()?,
        attribute_name: row.attribute_name.clone(),
        weapon_type_name: row.weapon_type_name.clone(),
        extra: BTreeMap::new(),
    })
}

fn collect_props(pairs: [(&Option<String>, &Option<String>); 2]) -> Option<Vec<EchoProperty>> {
    let props: Vec<_> = pairs
        .into_iter()
        .filter_map(|(name, value)| {
            Some(EchoProperty {
                attribute_name: name.clone()?,
                attribute_value: value.clone()?,
                extra: BTreeMap::new(),
            })
        })
        .collect();
    (!props.is_empty()).then_some(props)
}

fn collect_sub_props(pairs: [(&Option<String>, &Option<String>); 5]) -> Option<Vec<EchoProperty>> {
    let props: Vec<_> = pairs
        .into_iter()
        .filter_map(|(name, value)| {
            Some(EchoProperty {
                attribute_name: name.clone()?,
                attribute_value: value.clone()?,
                extra: BTreeMap::new(),
            })
        })
        .collect();
    (!props.is_empty()).then_some(props)
}

/// 从 `wuwa_characters` 与 `wuwa_character_echoes` 关系行重建规范化的 `CharacterDetail`。
pub(crate) fn detail_from_rows(
    row: &characters::Model,
    echoes: &[character_echoes::Model],
) -> Result<CharacterDetail> {
    let role_id = to_u32_i64(row.character_id, "角色 ID")?;
    let level = to_u32_i16(row.panel_level.context("角色面板等级缺失")?, "角色面板等级")?;
    let breach = row
        .panel_breach
        .map(|value| to_u32_i16(value, "角色面板突破阶段"))
        .transpose()?;
    let chain_unlock_num = row
        .chain_unlocked
        .map(|value| to_u32_i16(value, "角色共鸣链"))
        .transpose()?;
    let role = CharacterSummary {
        role_id,
        level,
        role_name: row.role_name.clone(),
        star_level: to_u32_i16(row.star_level, "角色星级")?,
        attribute_id: to_u32_i64(row.attribute_id, "角色属性 ID")?,
        weapon_type_id: to_u32_i64(row.weapon_type_id, "角色武器类型 ID")?,
        breach,
        chain_unlock_num,
        attribute_name: row.attribute_name.clone(),
        weapon_type_name: row.weapon_type_name.clone(),
        extra: BTreeMap::new(),
    };
    let chain_list = match chain_unlock_num {
        Some(count) => (1..=6)
            .map(|order| ResonanceChain {
                order,
                unlocked: order <= count,
                name: None,
                description: None,
                extra: BTreeMap::new(),
            })
            .collect(),
        None => Vec::new(),
    };
    let weapon_data = WeaponLoadout {
        weapon: Weapon {
            weapon_id: to_u32_i64(row.weapon_id.context("角色武器 ID 缺失")?, "武器 ID")?,
            weapon_name: row.weapon_name.clone().context("角色武器名称缺失")?,
            weapon_type: to_u32_i64(row.weapon_type.context("角色武器类型缺失")?, "武器类型")?,
            weapon_star_level: to_u32_i16(
                row.weapon_star_level.context("角色武器星级缺失")?,
                "武器星级",
            )?,
            weapon_effect_name: None,
            extra: BTreeMap::new(),
        },
        level: to_u32_i16(row.weapon_level.context("角色武器等级缺失")?, "武器等级")?,
        breach: row
            .weapon_breach
            .map(|value| to_u32_i16(value, "武器突破阶段"))
            .transpose()?,
        reson_level: row
            .weapon_reson_level
            .map(|value| to_u32_i16(value, "武器谐振等级"))
            .transpose()?,
        extra: BTreeMap::new(),
    };
    let skill_levels = [
        row.skill_normal_lv,
        row.skill_resonance_lv,
        row.skill_circuit_lv,
        row.skill_liberation_lv,
        row.skill_intro_lv,
    ];
    let mut skill_list = Vec::with_capacity(CORE_SKILL_KINDS.len());
    for (index, (kind, lv)) in CORE_SKILL_KINDS.iter().zip(skill_levels).enumerate() {
        let Some(lv) = lv else {
            continue;
        };
        skill_list.push(LeveledSkill {
            skill: Skill {
                id: role_id
                    .checked_mul(100)
                    .and_then(|base| base.checked_add(index as u32 + 1))
                    .context("技能编号溢出")?,
                kind: (*kind).into(),
                name: (*kind).into(),
                description: String::new(),
                extra: BTreeMap::new(),
            },
            level: to_u32_i16(lv, "技能等级")?,
            extra: BTreeMap::new(),
        });
    }
    let phantom_data = match row.echo_cost {
        None => None,
        Some(total_cost) => {
            let cost = to_u32_i16(total_cost, "声骸总 COST")?;
            let equip_phantom_list = if echoes.is_empty() {
                Some(Vec::new())
            } else {
                let mut max_slot = 0usize;
                for echo in echoes {
                    ensure!((0..=4).contains(&echo.slot), "声骸槽位超出范围");
                    max_slot = max_slot.max(echo.slot as usize);
                }
                let mut slots: Vec<Option<EquippedEcho>> = vec![None; max_slot + 1];
                for echo in echoes {
                    let slot = echo.slot as usize;
                    ensure!(slots[slot].is_none(), "声骸槽位重复");
                    let echo_cost = to_u32_i16(echo.echo_cost, "声骸 COST")?;
                    let echo_quality = to_u32_i16(echo.echo_quality, "声骸品质")?;
                    slots[slot] = Some(EquippedEcho {
                        phantom_prop: Echo {
                            phantom_prop_id: to_u32_i64(echo.phantom_prop_id, "声骸实例 ID")?,
                            phantom_id: to_u32_i64(echo.phantom_id, "声骸图鉴 ID")?,
                            name: echo.echo_name.clone(),
                            quality: echo_quality,
                            cost: echo_cost,
                            skill_description: None,
                            extra: BTreeMap::new(),
                        },
                        cost: echo_cost,
                        quality: echo_quality,
                        level: to_u32_i16(echo.echo_level, "声骸等级")?,
                        fetter_detail: Sonata {
                            group_id: to_u32_i64(echo.fetter_group_id, "合鸣套装 ID")?,
                            name: echo.fetter_name.clone(),
                            num: to_u32_i16(echo.fetter_num, "合鸣件数")?,
                            first_description: None,
                            second_description: None,
                            extra: BTreeMap::new(),
                        },
                        main_props: collect_props([
                            (&echo.main1_name, &echo.main1_value),
                            (&echo.main2_name, &echo.main2_value),
                        ]),
                        sub_props: collect_sub_props([
                            (&echo.sub1_name, &echo.sub1_value),
                            (&echo.sub2_name, &echo.sub2_value),
                            (&echo.sub3_name, &echo.sub3_value),
                            (&echo.sub4_name, &echo.sub4_value),
                            (&echo.sub5_name, &echo.sub5_value),
                        ]),
                        extra: BTreeMap::new(),
                    });
                }
                Some(slots)
            };
            Some(EchoLoadout {
                cost,
                equip_phantom_list,
                extra: BTreeMap::new(),
            })
        }
    };
    Ok(CharacterDetail {
        role,
        level,
        chain_list,
        weapon_data,
        phantom_data,
        skill_list,
        extra: BTreeMap::new(),
    })
}

/// 计算规范化面板的稳定 SHA-256 摘要及其规范字节数，供写入比对与只读预算校验共用。
pub(crate) fn canonical_panel_hash(detail: &CharacterDetail) -> Result<(String, usize)> {
    let mut value = serde_json::to_value(detail)?;
    value.sort_all_objects();
    let bytes = serde_json::to_vec(&value)?;
    let len = bytes.len();
    Ok((format!("{:x}", Sha256::digest(&bytes)), len))
}

struct ExtractedPanel {
    panel_level: i16,
    panel_breach: Option<i16>,
    chain_unlocked: Option<i16>,
    weapon_id: i64,
    weapon_name: String,
    weapon_type: i64,
    weapon_star_level: i16,
    weapon_level: i16,
    weapon_breach: Option<i16>,
    weapon_reson_level: Option<i16>,
    skill_levels: [Option<i16>; 5],
    echo_cost: Option<i16>,
}

fn extract_chain_unlocked(detail: &CharacterDetail) -> Result<Option<i16>> {
    if let Some(count) = detail.role.chain_unlock_num {
        ensure!(count <= 6, "共鸣链解锁数量无效");
        return Ok(Some(count as i16));
    }
    if detail.chain_list.len() == 6 {
        let count = detail.chain_list.iter().filter(|c| c.unlocked).count();
        if detail
            .chain_list
            .iter()
            .all(|c| c.unlocked == (c.order <= count as u32))
        {
            return Ok(Some(count as i16));
        }
    }
    Ok(None)
}

fn extract_skill_levels(detail: &CharacterDetail) -> Result<[Option<i16>; 5]> {
    let mut levels = [None; 5];
    for (index, kind) in CORE_SKILL_KINDS.iter().enumerate() {
        let mut matched = detail
            .skill_list
            .iter()
            .filter(|item| item.skill.kind == *kind);
        if let Some(first) = matched.next() {
            ensure!(matched.next().is_none(), "角色技能列表包含重复主技能类型");
            ensure!(first.level <= 20, "角色技能等级超出范围");
            levels[index] = Some(first.level as i16);
        }
    }
    Ok(levels)
}

fn extract_panel(
    binding_id: i64,
    detail: &CharacterDetail,
) -> Result<(ExtractedPanel, Vec<character_echoes::Model>)> {
    let character_id = i64::from(detail.role.role_id);
    let extracted = ExtractedPanel {
        panel_level: to_i16(detail.level, "角色等级")?,
        panel_breach: detail
            .role
            .breach
            .map(|value| to_i16(value, "角色突破阶段"))
            .transpose()?,
        chain_unlocked: extract_chain_unlocked(detail)?,
        weapon_id: i64::from(detail.weapon_data.weapon.weapon_id),
        weapon_name: detail.weapon_data.weapon.weapon_name.clone(),
        weapon_type: i64::from(detail.weapon_data.weapon.weapon_type),
        weapon_star_level: to_i16(detail.weapon_data.weapon.weapon_star_level, "武器星级")?,
        weapon_level: to_i16(detail.weapon_data.level, "武器等级")?,
        weapon_breach: detail
            .weapon_data
            .breach
            .map(|value| to_i16(value, "武器突破阶段"))
            .transpose()?,
        weapon_reson_level: detail
            .weapon_data
            .reson_level
            .map(|value| to_i16(value, "武器谐振等级"))
            .transpose()?,
        skill_levels: extract_skill_levels(detail)?,
        echo_cost: detail
            .phantom_data
            .as_ref()
            .map(|echoes| to_i16(echoes.cost, "声骸总 COST"))
            .transpose()?,
    };

    let mut echo_rows = Vec::new();
    if let Some(loadout) = &detail.phantom_data
        && let Some(slots) = &loadout.equip_phantom_list
    {
        ensure!(slots.len() <= 5, "装备声骸数量超过五个");
        for (slot, echo) in slots.iter().enumerate() {
            let Some(echo) = echo else {
                continue;
            };
            let main_props = echo.main_props.as_deref().unwrap_or(&[]);
            let sub_props = echo.sub_props.as_deref().unwrap_or(&[]);
            ensure!(main_props.len() <= 2, "声骸主词条数量超过两项");
            ensure!(sub_props.len() <= 5, "声骸副词条数量超过五项");
            let prop_pair =
                |slice: &[EchoProperty], idx: usize| -> (Option<String>, Option<String>) {
                    slice
                        .get(idx)
                        .map(|prop| {
                            (
                                Some(prop.attribute_name.clone()),
                                Some(prop.attribute_value.clone()),
                            )
                        })
                        .unwrap_or((None, None))
                };
            let (main1_name, main1_value) = prop_pair(main_props, 0);
            let (main2_name, main2_value) = prop_pair(main_props, 1);
            let (sub1_name, sub1_value) = prop_pair(sub_props, 0);
            let (sub2_name, sub2_value) = prop_pair(sub_props, 1);
            let (sub3_name, sub3_value) = prop_pair(sub_props, 2);
            let (sub4_name, sub4_value) = prop_pair(sub_props, 3);
            let (sub5_name, sub5_value) = prop_pair(sub_props, 4);
            echo_rows.push(character_echoes::Model {
                binding_id,
                character_id,
                slot: slot as i16,
                phantom_prop_id: i64::from(echo.phantom_prop.phantom_prop_id),
                phantom_id: i64::from(echo.phantom_prop.phantom_id),
                echo_name: echo.phantom_prop.name.clone(),
                echo_cost: to_i16(echo.cost, "声骸 COST")?,
                echo_quality: to_i16(echo.quality, "声骸品质")?,
                echo_level: to_i16(echo.level, "声骸等级")?,
                fetter_group_id: i64::from(echo.fetter_detail.group_id),
                fetter_name: echo.fetter_detail.name.clone(),
                fetter_num: to_i16(echo.fetter_detail.num, "合鸣件数")?,
                main1_name,
                main1_value,
                main2_name,
                main2_value,
                sub1_name,
                sub1_value,
                sub2_name,
                sub2_value,
                sub3_name,
                sub3_value,
                sub4_name,
                sub4_value,
                sub5_name,
                sub5_value,
            });
        }
    }
    Ok((extracted, echo_rows))
}

fn echo_active_model(row: character_echoes::Model) -> character_echoes::ActiveModel {
    character_echoes::ActiveModel {
        binding_id: Set(row.binding_id),
        character_id: Set(row.character_id),
        slot: Set(row.slot),
        phantom_prop_id: Set(row.phantom_prop_id),
        phantom_id: Set(row.phantom_id),
        echo_name: Set(row.echo_name),
        echo_cost: Set(row.echo_cost),
        echo_quality: Set(row.echo_quality),
        echo_level: Set(row.echo_level),
        fetter_group_id: Set(row.fetter_group_id),
        fetter_name: Set(row.fetter_name),
        fetter_num: Set(row.fetter_num),
        main1_name: Set(row.main1_name),
        main1_value: Set(row.main1_value),
        main2_name: Set(row.main2_name),
        main2_value: Set(row.main2_value),
        sub1_name: Set(row.sub1_name),
        sub1_value: Set(row.sub1_value),
        sub2_name: Set(row.sub2_name),
        sub2_value: Set(row.sub2_value),
        sub3_name: Set(row.sub3_name),
        sub3_value: Set(row.sub3_value),
        sub4_name: Set(row.sub4_name),
        sub4_value: Set(row.sub4_value),
        sub5_name: Set(row.sub5_name),
        sub5_value: Set(row.sub5_value),
    }
}

/// 批量加载同一绑定下多个角色的装备声骸，按槽位升序分组。
pub(crate) async fn load_echoes_map(
    db: &impl ConnectionTrait,
    binding_id: i64,
    character_ids: &[i64],
) -> Result<BTreeMap<i64, Vec<character_echoes::Model>>> {
    if character_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let rows = character_echoes::Entity::find()
        .filter(character_echoes::Column::BindingId.eq(binding_id))
        .filter(character_echoes::Column::CharacterId.is_in(character_ids.iter().copied()))
        .order_by_asc(character_echoes::Column::CharacterId)
        .order_by_asc(character_echoes::Column::Slot)
        .all(db)
        .await?;
    let mut map: BTreeMap<i64, Vec<character_echoes::Model>> = BTreeMap::new();
    for row in rows {
        map.entry(row.character_id).or_default().push(row);
    }
    Ok(map)
}

impl CharacterSnapshot {
    pub(crate) fn decode(
        row: &characters::Model,
        echoes: &[character_echoes::Model],
    ) -> Result<Self> {
        ensure!(
            row.panel_schema_version == Some(SNAPSHOT_SCHEMA_VERSION),
            "面板数据版本不受支持，请重新刷新"
        );
        Ok(Self {
            detail: detail_from_rows(row, echoes)?,
            source: PanelDataSource::parse(
                row.panel_source.as_deref().context("面板数据来源缺失")?,
            )?,
            revision: row.panel_revision.context("角色面板版本缺失")?,
            refresh_revision: row.panel_refresh_revision.context("面板刷新版本缺失")?,
            resource_version: row
                .panel_resource_version
                .clone()
                .context("面板资源版本缺失")?,
            checked_at: application_time(row.panel_checked_at.context("面板检查时间缺失")?),
            changed_at: application_time(row.panel_changed_at.context("面板更新时间缺失")?),
        })
    }
}

impl WwRepository {
    async fn lock_panel_binding(
        db: &impl ConnectionTrait,
        binding_id: i64,
        owner: i64,
        identity: &PanelIdentity,
    ) -> Result<bool> {
        let server = identity
            .server_id
            .as_deref()
            .filter(|s| !s.is_empty() && *s != "unassigned")
            .context("面板刷新必须明确区服")?;
        Ok(bindings::Entity::update_many()
            .col_expr(
                bindings::Column::PanelRevision,
                Expr::col(bindings::Column::PanelRevision),
            )
            .filter(bindings::Column::Id.eq(binding_id))
            .filter(bindings::Column::OwnerUserId.eq(owner))
            .filter(bindings::Column::IsBound.eq(true))
            .filter(bindings::Column::ServerId.eq(server))
            .filter(bindings::Column::KuroAccountId.eq(&identity.kuro_account_id))
            .filter(bindings::Column::Verified.eq(true))
            .exec(db)
            .await?
            .rows_affected
            == 1)
    }

    pub async fn begin_panel_refresh(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        identity: PanelIdentity,
    ) -> Result<PanelRefresh> {
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        let row = Self::resolve_binding_on(
            &tx.orm(),
            owner.storage_key(),
            uid,
            identity.server_id.as_deref(),
        )
        .await?
        .context("鸣潮 UID 尚未绑定")?;
        ensure!(
            Self::lock_panel_binding(&tx.orm(), row.id, owner.storage_key(), &identity).await?,
            "账号绑定已变化，请重新刷新面板"
        );
        let revision = row
            .panel_revision
            .checked_add(1)
            .context("面板刷新版本已溢出")?;
        let refresh_key = uuid::Uuid::new_v4().to_string();
        let empty = if row.panel_account_id.as_deref() == Some(identity.kuro_account_id.as_str()) {
            row.panel_empty_cached_at
        } else {
            None
        };
        bindings::Entity::update_many()
            .col_expr(bindings::Column::PanelRevision, Expr::value(revision))
            .col_expr(bindings::Column::PanelRefreshKey, Expr::value(&refresh_key))
            .col_expr(
                bindings::Column::PanelAccountId,
                Expr::value(&identity.kuro_account_id),
            )
            .col_expr(bindings::Column::PanelEmptyCachedAt, Expr::value(empty))
            .filter(bindings::Column::Id.eq(row.id))
            .exec(&tx.orm())
            .await?;
        tx.commit().await?;
        Ok(PanelRefresh {
            owner: owner.clone(),
            owner_user_id: owner.storage_key(),
            binding_id: row.id,
            game_uid: row.game_uid,
            revision,
            identity,
            refresh_key,
        })
    }

    async fn lock_panel_refresh(db: &impl ConnectionTrait, refresh: &PanelRefresh) -> Result<bool> {
        if !Self::lock_panel_binding(
            db,
            refresh.binding_id,
            refresh.owner_user_id,
            &refresh.identity,
        )
        .await?
        {
            return Ok(false);
        }
        Ok(bindings::Entity::update_many()
            .col_expr(
                bindings::Column::PanelRevision,
                Expr::value(refresh.revision),
            )
            .filter(bindings::Column::Id.eq(refresh.binding_id))
            .filter(bindings::Column::PanelRevision.eq(refresh.revision))
            .filter(bindings::Column::PanelRefreshKey.eq(&refresh.refresh_key))
            .filter(bindings::Column::PanelAccountId.eq(&refresh.identity.kuro_account_id))
            .exec(db)
            .await?
            .rows_affected
            == 1)
    }

    pub async fn save_panel_roster(
        &self,
        refresh: &PanelRefresh,
        list: &CharacterRoster,
    ) -> Result<bool> {
        ensure!(
            refresh.owner_user_id == refresh.owner.storage_key(),
            "面板刷新所有者不匹配"
        );
        list.validate()?;
        ensure!(
            !list.role_list.is_empty(),
            "库街区返回空角色列表，保留已有面板"
        );
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, &refresh.owner).await?;
        if !Self::lock_panel_refresh(&tx.orm(), refresh).await? {
            return Ok(false);
        }
        let rows = list
            .role_list
            .iter()
            .map(|summary| {
                let chain = summary
                    .chain_unlock_num
                    .map(|count| {
                        ensure!(count <= 6, "共鸣链解锁数量无效");
                        Ok(count as i16)
                    })
                    .transpose()?;
                Ok(characters::ActiveModel {
                    binding_id: Set(refresh.binding_id),
                    character_id: Set(i64::from(summary.role_id)),
                    role_name: Set(summary.role_name.clone()),
                    star_level: Set(to_i16(summary.star_level, "角色星级")?),
                    attribute_id: Set(i64::from(summary.attribute_id)),
                    attribute_name: Set(summary.attribute_name.clone()),
                    weapon_type_id: Set(i64::from(summary.weapon_type_id)),
                    weapon_type_name: Set(summary.weapon_type_name.clone()),
                    roster_revision: Set(Some(refresh.revision)),
                    roster_level: Set(Some(to_i16(summary.level, "角色列表等级")?)),
                    roster_breach: Set(summary
                        .breach
                        .map(|value| to_i16(value, "角色列表突破阶段"))
                        .transpose()?),
                    roster_chain_unlocked: Set(chain),
                    ..Default::default()
                })
            })
            .collect::<Result<Vec<_>>>()?;
        // 冲突更新仅刷新角色列表列，绝不覆盖已缓存的面板、武器、技能与声骸快照。
        characters::Entity::insert_many(rows)
            .on_conflict(
                OnConflict::columns([
                    characters::Column::BindingId,
                    characters::Column::CharacterId,
                ])
                .update_columns([
                    characters::Column::RoleName,
                    characters::Column::StarLevel,
                    characters::Column::AttributeId,
                    characters::Column::AttributeName,
                    characters::Column::WeaponTypeId,
                    characters::Column::WeaponTypeName,
                    characters::Column::RosterRevision,
                    characters::Column::RosterLevel,
                    characters::Column::RosterBreach,
                    characters::Column::RosterChainUnlocked,
                ])
                .to_owned(),
            )
            .exec_without_returning(&tx.orm())
            .await?;
        bindings::Entity::update_many()
            .col_expr(
                bindings::Column::PanelRosterRevision,
                Expr::value(refresh.revision),
            )
            .filter(bindings::Column::Id.eq(refresh.binding_id))
            .exec(&tx.orm())
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn save_character_snapshot(
        &self,
        refresh: &PanelRefresh,
        detail: &CharacterDetail,
        resource_version: &str,
        now: DateTime<Utc>,
    ) -> Result<SaveSnapshotOutcome> {
        ensure!(
            refresh.owner_user_id == refresh.owner.storage_key(),
            "面板刷新所有者不匹配"
        );
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, &refresh.owner).await?;
        if !Self::lock_panel_refresh(&tx.orm(), refresh).await? {
            return Ok(SaveSnapshotOutcome::Stale);
        }
        let row =
            characters::Entity::find_by_id((refresh.binding_id, i64::from(detail.role.role_id)))
                .filter(characters::Column::RosterRevision.eq(refresh.revision))
                .one(&tx.orm())
                .await?
                .context("该角色不属于本次刷新列表")?;
        let summary = summary_from_row(&row)?;
        let mut detail = detail.clone();
        detail.normalize(&summary)?;
        let (extracted, echo_rows) = extract_panel(refresh.binding_id, &detail)?;
        // 基于最终落库的关系列计算规范摘要，确保读写往返哈希严格一致。
        let preview_row = characters::Model {
            panel_level: Some(extracted.panel_level),
            panel_breach: extracted.panel_breach,
            chain_unlocked: extracted.chain_unlocked,
            weapon_id: Some(extracted.weapon_id),
            weapon_name: Some(extracted.weapon_name.clone()),
            weapon_type: Some(extracted.weapon_type),
            weapon_star_level: Some(extracted.weapon_star_level),
            weapon_level: Some(extracted.weapon_level),
            weapon_breach: extracted.weapon_breach,
            weapon_reson_level: extracted.weapon_reson_level,
            skill_normal_lv: extracted.skill_levels[0],
            skill_resonance_lv: extracted.skill_levels[1],
            skill_circuit_lv: extracted.skill_levels[2],
            skill_liberation_lv: extracted.skill_levels[3],
            skill_intro_lv: extracted.skill_levels[4],
            echo_cost: extracted.echo_cost,
            ..row.clone()
        };
        let canonical = detail_from_rows(&preview_row, &echo_rows)?;
        let (hash, _) = canonical_panel_hash(&canonical)?;
        let server = refresh
            .identity
            .server_id
            .as_deref()
            .context("面板区服缺失")?;
        let unchanged = row.panel_revision.is_some()
            && row.panel_hash.as_deref() == Some(hash.as_str())
            && row.panel_schema_version == Some(SNAPSHOT_SCHEMA_VERSION)
            && row.panel_rules_version == Some(NORMALIZATION_RULE_VERSION)
            && row.panel_server_id.as_deref() == Some(server)
            && row.panel_source.as_deref() == Some(PanelDataSource::KuroApi.as_str());
        let mut update = characters::Entity::update_many()
            .col_expr(
                characters::Column::PanelCheckedAt,
                Expr::value(store_time(now)),
            )
            .col_expr(
                characters::Column::PanelRefreshRevision,
                Expr::value(refresh.revision),
            )
            .col_expr(
                characters::Column::PanelResourceVersion,
                Expr::value(resource_version),
            );
        if !unchanged {
            let revision = row
                .panel_revision
                .unwrap_or(0)
                .checked_add(1)
                .context("角色面板版本已溢出")?;
            update = update
                .col_expr(
                    characters::Column::PanelLevel,
                    Expr::value(extracted.panel_level),
                )
                .col_expr(
                    characters::Column::PanelBreach,
                    Expr::value(extracted.panel_breach),
                )
                .col_expr(
                    characters::Column::ChainUnlocked,
                    Expr::value(extracted.chain_unlocked),
                )
                .col_expr(
                    characters::Column::WeaponId,
                    Expr::value(extracted.weapon_id),
                )
                .col_expr(
                    characters::Column::WeaponName,
                    Expr::value(extracted.weapon_name),
                )
                .col_expr(
                    characters::Column::WeaponType,
                    Expr::value(extracted.weapon_type),
                )
                .col_expr(
                    characters::Column::WeaponStarLevel,
                    Expr::value(extracted.weapon_star_level),
                )
                .col_expr(
                    characters::Column::WeaponLevel,
                    Expr::value(extracted.weapon_level),
                )
                .col_expr(
                    characters::Column::WeaponBreach,
                    Expr::value(extracted.weapon_breach),
                )
                .col_expr(
                    characters::Column::WeaponResonLevel,
                    Expr::value(extracted.weapon_reson_level),
                )
                .col_expr(
                    characters::Column::SkillNormalLv,
                    Expr::value(extracted.skill_levels[0]),
                )
                .col_expr(
                    characters::Column::SkillResonanceLv,
                    Expr::value(extracted.skill_levels[1]),
                )
                .col_expr(
                    characters::Column::SkillCircuitLv,
                    Expr::value(extracted.skill_levels[2]),
                )
                .col_expr(
                    characters::Column::SkillLiberationLv,
                    Expr::value(extracted.skill_levels[3]),
                )
                .col_expr(
                    characters::Column::SkillIntroLv,
                    Expr::value(extracted.skill_levels[4]),
                )
                .col_expr(
                    characters::Column::EchoCost,
                    Expr::value(extracted.echo_cost),
                )
                .col_expr(characters::Column::PanelRevision, Expr::value(revision))
                .col_expr(
                    characters::Column::PanelSchemaVersion,
                    Expr::value(SNAPSHOT_SCHEMA_VERSION),
                )
                .col_expr(
                    characters::Column::PanelRulesVersion,
                    Expr::value(NORMALIZATION_RULE_VERSION),
                )
                .col_expr(characters::Column::PanelServerId, Expr::value(server))
                .col_expr(
                    characters::Column::PanelSource,
                    Expr::value(PanelDataSource::KuroApi.as_str()),
                )
                .col_expr(characters::Column::PanelHash, Expr::value(hash))
                .col_expr(
                    characters::Column::PanelChangedAt,
                    Expr::value(store_time(now)),
                );
        }
        let character_id = i64::from(detail.role.role_id);
        update
            .filter(characters::Column::BindingId.eq(refresh.binding_id))
            .filter(characters::Column::CharacterId.eq(character_id))
            .exec(&tx.orm())
            .await?;
        if !unchanged {
            character_echoes::Entity::delete_many()
                .filter(character_echoes::Column::BindingId.eq(refresh.binding_id))
                .filter(character_echoes::Column::CharacterId.eq(character_id))
                .exec(&tx.orm())
                .await?;
            if !echo_rows.is_empty() {
                character_echoes::Entity::insert_many(echo_rows.into_iter().map(echo_active_model))
                    .exec_without_returning(&tx.orm())
                    .await?;
            }
        }
        bindings::Entity::update_many()
            .col_expr(
                bindings::Column::PanelEmptyCachedAt,
                Expr::value(None::<i64>),
            )
            .filter(bindings::Column::Id.eq(refresh.binding_id))
            .exec(&tx.orm())
            .await?;
        tx.commit().await?;
        Ok(if unchanged {
            SaveSnapshotOutcome::Unchanged
        } else {
            SaveSnapshotOutcome::Changed
        })
    }

    /// 将外部解析（抓包 PCAP 或配装卡 OCR）得到的角色面板统一写入主表 `wuwa_characters` 与 `wuwa_character_echoes`。
    ///
    /// - 若目标 `(game_uid, server_id)` 尚未绑定，则自动创建一条归属当前用户的绑定行（不影响已有默认绑定与登录锚点）；
    /// - `replace_roster = true`（如整包 PCAP 导入）时推进 `panel_roster_revision` 成为最新完整列表；
    /// - `replace_roster = false`（如单角色 OCR 或手动改声骸）时复用当前 `panel_roster_revision`，与已有角色列表无缝并存。
    #[allow(clippy::too_many_arguments)]
    pub async fn save_imported_panels(
        &self,
        owner: &ResolvedOwner,
        game_uid: &str,
        server_id: &str,
        details: &[CharacterDetail],
        source: PanelDataSource,
        replace_roster: bool,
        resource_version: &str,
        now: DateTime<Utc>,
    ) -> Result<ImportedPanelsReport> {
        ensure!(
            source != PanelDataSource::KuroApi,
            "导入落库不能伪装为库街区官方接口来源"
        );
        ensure!(!details.is_empty(), "待导入的角色面板列表不能为空");
        ensure!(details.len() <= 1000, "单次导入角色面板数量超出限制");
        let uid = game_uid.trim();
        let server = server_id.trim();
        ensure!(
            (6..=20).contains(&uid.len()) && uid.bytes().all(|b| b.is_ascii_digit()),
            "导入 UID 格式无效"
        );
        ensure!(
            !server.is_empty() && server != "unassigned",
            "导入面板必须明确目标区服"
        );

        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;

        let binding_row = if let Some(row) =
            Self::resolve_binding_on(&tx.orm(), owner.storage_key(), uid, Some(server)).await?
        {
            row
        } else {
            let has_default = bindings::Entity::find()
                .filter(bindings::Column::OwnerUserId.eq(owner.storage_key()))
                .filter(bindings::Column::IsBound.eq(true))
                .filter(bindings::Column::IsDefault.eq(true))
                .one(&tx.orm())
                .await?
                .is_some();
            let created = Binding {
                owner_user_id: owner.storage_key(),
                game_uid: uid.to_owned(),
                server_id: Some(server.to_owned()),
                is_default: !has_default,
            };
            let _ = Self::save_binding(&tx.orm(), &created).await?;
            Self::resolve_binding_on(&tx.orm(), owner.storage_key(), uid, Some(server))
                .await?
                .context("创建导入角色绑定失败")?
        };

        let next_revision = binding_row
            .panel_revision
            .checked_add(1)
            .context("面板版本已溢出")?;
        let target_roster_revision = if replace_roster || binding_row.panel_roster_revision == 0 {
            next_revision
        } else {
            binding_row.panel_roster_revision
        };
        let refresh_key = uuid::Uuid::new_v4().to_string();
        bindings::Entity::update_many()
            .col_expr(bindings::Column::PanelRevision, Expr::value(next_revision))
            .col_expr(
                bindings::Column::PanelRosterRevision,
                Expr::value(target_roster_revision),
            )
            .col_expr(bindings::Column::PanelRefreshKey, Expr::value(&refresh_key))
            .col_expr(
                bindings::Column::PanelEmptyCachedAt,
                Expr::value(None::<i64>),
            )
            .filter(bindings::Column::Id.eq(binding_row.id))
            .exec(&tx.orm())
            .await?;

        let mut updated = Vec::new();
        let mut unchanged = Vec::new();
        let source_str = source.as_str();
        let stored_now = store_time(now);

        for raw_detail in details {
            let mut detail = raw_detail.clone();
            let summary = detail.role.clone();
            detail.normalize(&summary)?;
            let character_id = i64::from(detail.role.role_id);
            let existing = characters::Entity::find_by_id((binding_row.id, character_id))
                .one(&tx.orm())
                .await?;
            let (extracted, echo_rows) = extract_panel(binding_row.id, &detail)?;
            let roster_level = to_i16(detail.level, "角色列表等级")?;
            let roster_breach = extracted.panel_breach;
            let roster_chain = extracted.chain_unlocked;

            let preview_row = characters::Model {
                binding_id: binding_row.id,
                character_id,
                role_name: detail.role.role_name.clone(),
                star_level: to_i16(detail.role.star_level, "角色星级")?,
                attribute_id: i64::from(detail.role.attribute_id),
                attribute_name: detail.role.attribute_name.clone(),
                weapon_type_id: i64::from(detail.role.weapon_type_id),
                weapon_type_name: detail.role.weapon_type_name.clone(),
                roster_revision: Some(target_roster_revision),
                roster_level: Some(roster_level),
                roster_breach,
                roster_chain_unlocked: roster_chain,
                panel_level: Some(extracted.panel_level),
                panel_breach: extracted.panel_breach,
                chain_unlocked: extracted.chain_unlocked,
                weapon_id: Some(extracted.weapon_id),
                weapon_name: Some(extracted.weapon_name.clone()),
                weapon_type: Some(extracted.weapon_type),
                weapon_star_level: Some(extracted.weapon_star_level),
                weapon_level: Some(extracted.weapon_level),
                weapon_breach: extracted.weapon_breach,
                weapon_reson_level: extracted.weapon_reson_level,
                skill_normal_lv: extracted.skill_levels[0],
                skill_resonance_lv: extracted.skill_levels[1],
                skill_circuit_lv: extracted.skill_levels[2],
                skill_liberation_lv: extracted.skill_levels[3],
                skill_intro_lv: extracted.skill_levels[4],
                echo_cost: extracted.echo_cost,
                panel_revision: Some(1),
                panel_refresh_revision: Some(next_revision),
                panel_schema_version: Some(SNAPSHOT_SCHEMA_VERSION),
                panel_rules_version: Some(NORMALIZATION_RULE_VERSION),
                panel_resource_version: Some(resource_version.to_owned()),
                panel_server_id: Some(server.to_owned()),
                panel_source: Some(source_str.to_owned()),
                panel_hash: None,
                panel_checked_at: Some(stored_now),
                panel_changed_at: Some(stored_now),
            };
            let canonical = detail_from_rows(&preview_row, &echo_rows)?;
            let (hash, _) = canonical_panel_hash(&canonical)?;

            let is_unchanged = existing.as_ref().is_some_and(|row| {
                row.panel_revision.is_some()
                    && row.panel_hash.as_deref() == Some(hash.as_str())
                    && row.panel_schema_version == Some(SNAPSHOT_SCHEMA_VERSION)
                    && row.panel_rules_version == Some(NORMALIZATION_RULE_VERSION)
                    && row.panel_server_id.as_deref() == Some(server)
                    && row.panel_source.as_deref() == Some(source_str)
            });

            if let Some(row) = existing {
                let mut update = characters::Entity::update_many()
                    .col_expr(
                        characters::Column::RoleName,
                        Expr::value(detail.role.role_name.clone()),
                    )
                    .col_expr(
                        characters::Column::StarLevel,
                        Expr::value(preview_row.star_level),
                    )
                    .col_expr(
                        characters::Column::AttributeId,
                        Expr::value(preview_row.attribute_id),
                    )
                    .col_expr(
                        characters::Column::AttributeName,
                        Expr::value(preview_row.attribute_name.clone()),
                    )
                    .col_expr(
                        characters::Column::WeaponTypeId,
                        Expr::value(preview_row.weapon_type_id),
                    )
                    .col_expr(
                        characters::Column::WeaponTypeName,
                        Expr::value(preview_row.weapon_type_name.clone()),
                    )
                    .col_expr(
                        characters::Column::RosterRevision,
                        Expr::value(target_roster_revision),
                    )
                    .col_expr(characters::Column::RosterLevel, Expr::value(roster_level))
                    .col_expr(characters::Column::RosterBreach, Expr::value(roster_breach))
                    .col_expr(
                        characters::Column::RosterChainUnlocked,
                        Expr::value(roster_chain),
                    )
                    .col_expr(characters::Column::PanelCheckedAt, Expr::value(stored_now))
                    .col_expr(
                        characters::Column::PanelRefreshRevision,
                        Expr::value(next_revision),
                    )
                    .col_expr(
                        characters::Column::PanelResourceVersion,
                        Expr::value(resource_version),
                    );
                if !is_unchanged {
                    let panel_rev = row
                        .panel_revision
                        .unwrap_or(0)
                        .checked_add(1)
                        .context("角色面板版本已溢出")?;
                    update = update
                        .col_expr(
                            characters::Column::PanelLevel,
                            Expr::value(extracted.panel_level),
                        )
                        .col_expr(
                            characters::Column::PanelBreach,
                            Expr::value(extracted.panel_breach),
                        )
                        .col_expr(
                            characters::Column::ChainUnlocked,
                            Expr::value(extracted.chain_unlocked),
                        )
                        .col_expr(
                            characters::Column::WeaponId,
                            Expr::value(extracted.weapon_id),
                        )
                        .col_expr(
                            characters::Column::WeaponName,
                            Expr::value(extracted.weapon_name),
                        )
                        .col_expr(
                            characters::Column::WeaponType,
                            Expr::value(extracted.weapon_type),
                        )
                        .col_expr(
                            characters::Column::WeaponStarLevel,
                            Expr::value(extracted.weapon_star_level),
                        )
                        .col_expr(
                            characters::Column::WeaponLevel,
                            Expr::value(extracted.weapon_level),
                        )
                        .col_expr(
                            characters::Column::WeaponBreach,
                            Expr::value(extracted.weapon_breach),
                        )
                        .col_expr(
                            characters::Column::WeaponResonLevel,
                            Expr::value(extracted.weapon_reson_level),
                        )
                        .col_expr(
                            characters::Column::SkillNormalLv,
                            Expr::value(extracted.skill_levels[0]),
                        )
                        .col_expr(
                            characters::Column::SkillResonanceLv,
                            Expr::value(extracted.skill_levels[1]),
                        )
                        .col_expr(
                            characters::Column::SkillCircuitLv,
                            Expr::value(extracted.skill_levels[2]),
                        )
                        .col_expr(
                            characters::Column::SkillLiberationLv,
                            Expr::value(extracted.skill_levels[3]),
                        )
                        .col_expr(
                            characters::Column::SkillIntroLv,
                            Expr::value(extracted.skill_levels[4]),
                        )
                        .col_expr(
                            characters::Column::EchoCost,
                            Expr::value(extracted.echo_cost),
                        )
                        .col_expr(characters::Column::PanelRevision, Expr::value(panel_rev))
                        .col_expr(
                            characters::Column::PanelSchemaVersion,
                            Expr::value(SNAPSHOT_SCHEMA_VERSION),
                        )
                        .col_expr(
                            characters::Column::PanelRulesVersion,
                            Expr::value(NORMALIZATION_RULE_VERSION),
                        )
                        .col_expr(characters::Column::PanelServerId, Expr::value(server))
                        .col_expr(characters::Column::PanelSource, Expr::value(source_str))
                        .col_expr(characters::Column::PanelHash, Expr::value(hash))
                        .col_expr(characters::Column::PanelChangedAt, Expr::value(stored_now));
                }
                update
                    .filter(characters::Column::BindingId.eq(binding_row.id))
                    .filter(characters::Column::CharacterId.eq(character_id))
                    .exec(&tx.orm())
                    .await?;
            } else {
                characters::Entity::insert(characters::ActiveModel {
                    binding_id: Set(binding_row.id),
                    character_id: Set(character_id),
                    role_name: Set(preview_row.role_name),
                    star_level: Set(preview_row.star_level),
                    attribute_id: Set(preview_row.attribute_id),
                    attribute_name: Set(preview_row.attribute_name),
                    weapon_type_id: Set(preview_row.weapon_type_id),
                    weapon_type_name: Set(preview_row.weapon_type_name),
                    roster_revision: Set(Some(target_roster_revision)),
                    roster_level: Set(Some(roster_level)),
                    roster_breach: Set(roster_breach),
                    roster_chain_unlocked: Set(roster_chain),
                    panel_level: Set(Some(extracted.panel_level)),
                    panel_breach: Set(extracted.panel_breach),
                    chain_unlocked: Set(extracted.chain_unlocked),
                    weapon_id: Set(Some(extracted.weapon_id)),
                    weapon_name: Set(Some(extracted.weapon_name)),
                    weapon_type: Set(Some(extracted.weapon_type)),
                    weapon_star_level: Set(Some(extracted.weapon_star_level)),
                    weapon_level: Set(Some(extracted.weapon_level)),
                    weapon_breach: Set(extracted.weapon_breach),
                    weapon_reson_level: Set(extracted.weapon_reson_level),
                    skill_normal_lv: Set(extracted.skill_levels[0]),
                    skill_resonance_lv: Set(extracted.skill_levels[1]),
                    skill_circuit_lv: Set(extracted.skill_levels[2]),
                    skill_liberation_lv: Set(extracted.skill_levels[3]),
                    skill_intro_lv: Set(extracted.skill_levels[4]),
                    echo_cost: Set(extracted.echo_cost),
                    panel_revision: Set(Some(1)),
                    panel_refresh_revision: Set(Some(next_revision)),
                    panel_schema_version: Set(Some(SNAPSHOT_SCHEMA_VERSION)),
                    panel_rules_version: Set(Some(NORMALIZATION_RULE_VERSION)),
                    panel_resource_version: Set(Some(resource_version.to_owned())),
                    panel_server_id: Set(Some(server.to_owned())),
                    panel_source: Set(Some(source_str.to_owned())),
                    panel_hash: Set(Some(hash)),
                    panel_checked_at: Set(Some(stored_now)),
                    panel_changed_at: Set(Some(stored_now)),
                })
                .exec_without_returning(&tx.orm())
                .await?;
            }

            if !is_unchanged {
                character_echoes::Entity::delete_many()
                    .filter(character_echoes::Column::BindingId.eq(binding_row.id))
                    .filter(character_echoes::Column::CharacterId.eq(character_id))
                    .exec(&tx.orm())
                    .await?;
                if !echo_rows.is_empty() {
                    character_echoes::Entity::insert_many(
                        echo_rows.into_iter().map(echo_active_model),
                    )
                    .exec_without_returning(&tx.orm())
                    .await?;
                }
                updated.push(detail.role.role_id);
            } else {
                unchanged.push(detail.role.role_id);
            }
        }

        tx.commit().await?;
        updated.sort_unstable();
        unchanged.sort_unstable();
        Ok(ImportedPanelsReport {
            binding: binding_row.into(),
            updated,
            unchanged,
        })
    }

    fn active_roster(
        binding: &bindings::Model,
    ) -> nuono_plugin_orm::sea_orm::Select<characters::Entity> {
        characters::Entity::find()
            .filter(characters::Column::BindingId.eq(binding.id))
            .filter(characters::Column::RosterRevision.eq(binding.panel_roster_revision))
            .filter(characters::Column::RosterRevision.is_not_null())
    }

    fn roster_entry(
        row: characters::Model,
        echoes: &[character_echoes::Model],
        server: &str,
    ) -> Result<RosterEntry> {
        let summary = summary_from_row(&row)?;
        let snapshot =
            if row.panel_revision.is_some() && row.panel_server_id.as_deref() == Some(server) {
                Some(CharacterSnapshot::decode(&row, echoes)?)
            } else {
                None
            };
        Ok(RosterEntry { summary, snapshot })
    }

    /// 仅统计当前绑定在本地最新快照中的已缓存角色数量（供账号总览卡片轻量展示）。
    pub async fn cached_character_count(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
    ) -> Result<u64> {
        self.ensure_owner_current(owner).await?;
        ensure!(
            binding.owner_user_id == owner.storage_key(),
            "面板所有者不匹配"
        );
        let row = Self::require_binding_on(&self.db.orm(), binding).await?;
        Ok(Self::active_roster(&row).count(&self.db.orm()).await?)
    }

    pub async fn cached_roster_page(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        page: u64,
        page_size: u64,
    ) -> Result<RosterPage> {
        self.ensure_owner_current(owner).await?;
        ensure!(
            binding.owner_user_id == owner.storage_key(),
            "面板所有者不匹配"
        );
        ensure!(
            page > 0 && (1..=64).contains(&page_size),
            "面板页码或每页数量无效"
        );
        let row = Self::require_binding_on(&self.db.orm(), binding).await?;
        let offset = (page - 1).checked_mul(page_size).context("面板页码过大")?;
        let total = Self::active_roster(&row).count(&self.db.orm()).await?;
        ensure!(
            page <= total.div_ceil(page_size).max(1),
            crate::utils::error_reply::UserError(format!("没有第 {page} 页面板"))
        );
        let rows = Self::active_roster(&row)
            .order_by_desc(characters::Column::RosterLevel)
            .order_by_asc(characters::Column::CharacterId)
            .offset(offset)
            .limit(page_size)
            .all(&self.db.orm())
            .await?;
        let panel_ids: Vec<i64> = rows
            .iter()
            .filter(|item| {
                item.panel_revision.is_some()
                    && item.panel_server_id.as_deref() == Some(row.server_id.as_str())
            })
            .map(|item| item.character_id)
            .collect();
        let echoes_map = load_echoes_map(&self.db.orm(), row.id, &panel_ids).await?;
        let entries = rows
            .into_iter()
            .map(|item| {
                let echoes = echoes_map
                    .get(&item.character_id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                Self::roster_entry(item, echoes, &row.server_id)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(RosterPage {
            game_uid: binding.game_uid.clone(),
            page,
            total,
            entries,
        })
    }

    pub async fn cached_characters(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        ids: &[u32],
    ) -> Result<Vec<RosterEntry>> {
        self.ensure_owner_current(owner).await?;
        ensure!(
            binding.owner_user_id == owner.storage_key(),
            "面板所有者不匹配"
        );
        let row = Self::require_binding_on(&self.db.orm(), binding).await?;
        let rows = Self::active_roster(&row)
            .filter(characters::Column::CharacterId.is_in(ids.iter().copied().map(i64::from)))
            .order_by_asc(characters::Column::CharacterId)
            .all(&self.db.orm())
            .await?;
        let panel_ids: Vec<i64> = rows
            .iter()
            .filter(|item| {
                item.panel_revision.is_some()
                    && item.panel_server_id.as_deref() == Some(row.server_id.as_str())
            })
            .map(|item| item.character_id)
            .collect();
        let echoes_map = load_echoes_map(&self.db.orm(), row.id, &panel_ids).await?;
        rows.into_iter()
            .map(|item| {
                let echoes = echoes_map
                    .get(&item.character_id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                Self::roster_entry(item, echoes, &row.server_id)
            })
            .collect()
    }

    pub async fn ensure_cached_character_current(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        expected: &CharacterSnapshot,
    ) -> Result<()> {
        self.ensure_cached_character_for_binding_current(owner, binding, expected)
            .await?;
        ensure!(
            self.default_binding(owner).await?.as_ref() == Some(binding),
            "默认 UID 或绑定已变化，请重新查询"
        );
        Ok(())
    }

    pub async fn ensure_cached_character_for_binding_current(
        &self,
        owner: &ResolvedOwner,
        binding: &Binding,
        expected: &CharacterSnapshot,
    ) -> Result<()> {
        self.ensure_owner_current(owner).await?;
        ensure!(
            binding.owner_user_id == owner.storage_key(),
            "面板所有者不匹配"
        );
        let row = Self::require_binding_on(&self.db.orm(), binding).await?;
        let (hash, _) = canonical_panel_hash(&expected.detail)?;
        let count = Self::active_roster(&row)
            .filter(characters::Column::CharacterId.eq(i64::from(expected.detail.role.role_id)))
            .filter(characters::Column::PanelServerId.eq(&row.server_id))
            .filter(characters::Column::PanelSource.eq(expected.source.as_str()))
            .filter(characters::Column::PanelSchemaVersion.eq(SNAPSHOT_SCHEMA_VERSION))
            .filter(characters::Column::PanelRevision.eq(expected.revision))
            .filter(characters::Column::PanelRefreshRevision.eq(expected.refresh_revision))
            .filter(characters::Column::PanelResourceVersion.eq(&expected.resource_version))
            .filter(characters::Column::PanelHash.eq(hash))
            .filter(characters::Column::PanelCheckedAt.eq(store_time(expected.checked_at)))
            .filter(characters::Column::PanelChangedAt.eq(store_time(expected.changed_at)))
            .count(&self.db.orm())
            .await?;
        ensure!(count == 1, "角色面板已刷新、删除或失效，请重新查询");
        ensure!(
            self.binding_for_owner_on_server(
                owner,
                &binding.game_uid,
                binding.server_id.as_deref()
            )
            .await?
            .as_ref()
            .is_some_and(|current| current.owner_user_id == binding.owner_user_id
                && current.game_uid == binding.game_uid
                && current.server_id == binding.server_id),
            "UID 绑定已变化，请重新查询"
        );
        Ok(())
    }

    pub async fn delete_character_snapshots(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        ids: Option<&[u32]>,
    ) -> Result<u64> {
        self.delete_character_snapshots_on_server(owner, uid, None, ids)
            .await
    }

    pub async fn delete_character_snapshots_on_server(
        &self,
        owner: &ResolvedOwner,
        uid: &str,
        server: Option<&str>,
        ids: Option<&[u32]>,
    ) -> Result<u64> {
        let tx = self.db.begin().await?;
        Self::lock_owner_on(&tx, owner).await?;
        let Some(binding) =
            Self::resolve_binding_on(&tx.orm(), owner.storage_key(), uid, server).await?
        else {
            return Ok(0);
        };
        bindings::Entity::update_many()
            .col_expr(
                bindings::Column::PanelRefreshKey,
                Expr::value(uuid::Uuid::new_v4().to_string()),
            )
            .filter(bindings::Column::Id.eq(binding.id))
            .exec(&tx.orm())
            .await?;
        let mut selected = characters::Entity::find()
            .filter(characters::Column::BindingId.eq(binding.id))
            .filter(characters::Column::PanelRevision.is_not_null());
        if let Some(ids) = ids {
            selected = selected
                .filter(characters::Column::CharacterId.is_in(ids.iter().copied().map(i64::from)))
        }
        let rows = selected.all(&tx.orm()).await?;
        let deleted = rows.len() as u64;
        for row in rows {
            character_echoes::Entity::delete_many()
                .filter(character_echoes::Column::BindingId.eq(row.binding_id))
                .filter(character_echoes::Column::CharacterId.eq(row.character_id))
                .exec(&tx.orm())
                .await?;
            if row.roster_revision.is_none() {
                characters::Entity::delete_by_id((row.binding_id, row.character_id))
                    .exec(&tx.orm())
                    .await?;
                continue;
            }
            characters::Entity::update_many()
                .col_expr(characters::Column::PanelLevel, Expr::value(None::<i16>))
                .col_expr(characters::Column::PanelBreach, Expr::value(None::<i16>))
                .col_expr(characters::Column::ChainUnlocked, Expr::value(None::<i16>))
                .col_expr(characters::Column::WeaponId, Expr::value(None::<i64>))
                .col_expr(characters::Column::WeaponName, Expr::value(None::<String>))
                .col_expr(characters::Column::WeaponType, Expr::value(None::<i64>))
                .col_expr(
                    characters::Column::WeaponStarLevel,
                    Expr::value(None::<i16>),
                )
                .col_expr(characters::Column::WeaponLevel, Expr::value(None::<i16>))
                .col_expr(characters::Column::WeaponBreach, Expr::value(None::<i16>))
                .col_expr(
                    characters::Column::WeaponResonLevel,
                    Expr::value(None::<i16>),
                )
                .col_expr(characters::Column::SkillNormalLv, Expr::value(None::<i16>))
                .col_expr(
                    characters::Column::SkillResonanceLv,
                    Expr::value(None::<i16>),
                )
                .col_expr(characters::Column::SkillCircuitLv, Expr::value(None::<i16>))
                .col_expr(
                    characters::Column::SkillLiberationLv,
                    Expr::value(None::<i16>),
                )
                .col_expr(characters::Column::SkillIntroLv, Expr::value(None::<i16>))
                .col_expr(characters::Column::EchoCost, Expr::value(None::<i16>))
                .col_expr(characters::Column::PanelRevision, Expr::value(None::<i64>))
                .col_expr(
                    characters::Column::PanelRefreshRevision,
                    Expr::value(None::<i64>),
                )
                .col_expr(
                    characters::Column::PanelSchemaVersion,
                    Expr::value(None::<i64>),
                )
                .col_expr(
                    characters::Column::PanelRulesVersion,
                    Expr::value(None::<i64>),
                )
                .col_expr(
                    characters::Column::PanelResourceVersion,
                    Expr::value(None::<String>),
                )
                .col_expr(
                    characters::Column::PanelServerId,
                    Expr::value(None::<String>),
                )
                .col_expr(characters::Column::PanelSource, Expr::value(None::<String>))
                .col_expr(characters::Column::PanelHash, Expr::value(None::<String>))
                .col_expr(characters::Column::PanelCheckedAt, Expr::value(None::<i64>))
                .col_expr(characters::Column::PanelChangedAt, Expr::value(None::<i64>))
                .filter(characters::Column::BindingId.eq(row.binding_id))
                .filter(characters::Column::CharacterId.eq(row.character_id))
                .exec(&tx.orm())
                .await?;
        }
        if deleted > 0 {
            let remaining = characters::Entity::find()
                .filter(characters::Column::BindingId.eq(binding.id))
                .filter(characters::Column::PanelRevision.is_not_null())
                .count(&tx.orm())
                .await?;
            bindings::Entity::update_many()
                .col_expr(
                    bindings::Column::PanelEmptyCachedAt,
                    Expr::value((remaining == 0).then(|| store_time(Utc::now()))),
                )
                .filter(bindings::Column::Id.eq(binding.id))
                .exec(&tx.orm())
                .await?;
        }
        tx.commit().await?;
        Ok(deleted)
    }
}

#[cfg(test)]
mod aggregate_tests {
    use super::*;
    #[tokio::test]
    async fn roster_replacement_and_preferences_preserve_panel_component_and_stale_refresh_is_rejected()
     {
        let (_, repo, owner) = super::super::compact_catalog::test_fixture("panel-aggregate").await;
        let binding = Binding {
            owner_user_id: owner.storage_key(),
            game_uid: "100000001".into(),
            server_id: Some("asia".into()),
            is_default: true,
        };
        repo.upsert_binding(&owner, &binding).await.unwrap();
        let account = super::super::Account {
            owner_user_id: owner.storage_key(),
            kuro_account_id: "credential".into(),
            display_name: None,
        };
        repo.bind_account_role(&owner, &account, &binding)
            .await
            .unwrap();
        let identity = PanelIdentity {
            kuro_account_id: account.kuro_account_id.clone(),
            server_id: binding.server_id.clone(),
        };
        let first = repo
            .begin_panel_refresh(&owner, &binding.game_uid, identity.clone())
            .await
            .unwrap();
        let detail: CharacterDetail =
            serde_json::from_str(include_str!("../../tests/fixtures/character_detail.json"))
                .unwrap();
        let list = CharacterRoster {
            role_list: vec![detail.role.clone()],
            show_role_id_list: None,
            show_to_guest: false,
        };
        assert!(repo.save_panel_roster(&first, &list).await.unwrap());
        assert_eq!(
            repo.save_character_snapshot(&first, &detail, "fixture", Utc::now())
                .await
                .unwrap(),
            SaveSnapshotOutcome::Changed
        );
        let proof = repo.echo_roster_proof(&owner, &binding).await.unwrap();
        let proofs = repo
            .echo_snapshot_proofs(&owner, &binding, &proof.role_ids)
            .await
            .unwrap();
        repo.set_presentation_preferences(&owner, "100000001@asia", Some("UTC"), None, Utc::now())
            .await
            .unwrap();
        repo.ensure_echo_read_current(&owner, &binding, &proof, &proofs, true)
            .await
            .unwrap();
        let next = repo
            .begin_panel_refresh(&owner, &binding.game_uid, identity)
            .await
            .unwrap();
        assert!(!repo.save_panel_roster(&first, &list).await.unwrap());
        assert!(repo.save_panel_roster(&next, &list).await.unwrap());
        let cached = repo
            .cached_characters(&owner, &binding, &[detail.role.role_id])
            .await
            .unwrap();
        assert_eq!(cached.len(), 1);
        assert!(cached[0].snapshot.is_some());
        let row = characters::Entity::find_by_id((next.binding_id, i64::from(detail.role.role_id)))
            .one(&repo.db.orm())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.roster_revision, Some(next.revision));
        assert_eq!(row.panel_refresh_revision, Some(first.revision));
        assert_eq!(
            repo.delete_character_snapshots_on_server(
                &owner,
                &binding.game_uid,
                Some("asia"),
                None
            )
            .await
            .unwrap(),
            1
        );
        let row = characters::Entity::find_by_id((next.binding_id, i64::from(detail.role.role_id)))
            .one(&repo.db.orm())
            .await
            .unwrap()
            .unwrap();
        assert!(row.roster_revision.is_some());
        assert!(row.panel_revision.is_none());
    }
}
