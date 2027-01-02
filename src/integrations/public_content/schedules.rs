//! Public encounter schedules. No player credentials or account data enter this client.
use std::sync::Arc;

use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::Asia::Shanghai;
use serde_json::Value;

use super::PublicContentTransport;
pub use super::schedule_items::ScheduleItems;

const BASE: &str = "https://api-v2.encore.moe/api/zh-Hans";
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_SEASONS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleKind {
    Tower,
    Slash,
    Matrix,
}

impl ScheduleKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Tower => "逆境深塔",
            Self::Slash => "冥歌海墟",
            Self::Matrix => "终焉矩阵",
        }
    }

    pub fn command(self) -> &'static str {
        match self {
            Self::Tower => "深塔信息",
            Self::Slash => "海墟信息",
            Self::Matrix => "矩阵信息",
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Tower => "toa",
            Self::Slash => "whiwa",
            Self::Matrix => "dpmatrix",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeasonSelection {
    Current,
    Relative(i8),
    Explicit(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduleQuery {
    pub kind: ScheduleKind,
    pub season: SeasonSelection,
}

#[derive(Clone, Debug)]
pub struct PublicSeason {
    pub id: u32,
    pub name: Option<String>,
    pub start: Option<String>,
    pub finish: Option<String>,
    pub declared_current: Option<bool>,
}

pub struct ScheduleSnapshot {
    pub kind: ScheduleKind,
    pub season: PublicSeason,
    pub selection_note: String,
    /// Bounded original data. Projection retains every encounter instead of
    /// the old tower loop overwriting earlier instances on the same floor.
    pub detail: Value,
    pub items: ScheduleItems,
}

#[derive(Clone)]
pub struct ScheduleClient {
    transport: Arc<dyn PublicContentTransport>,
}

impl ScheduleClient {
    pub fn new(transport: Arc<dyn PublicContentTransport>) -> Self {
        Self { transport }
    }

    pub async fn schedule(
        &self,
        query: ScheduleQuery,
        now: DateTime<Utc>,
    ) -> Result<ScheduleSnapshot> {
        if let SeasonSelection::Relative(offset) = query.season {
            ensure!((-2..=2).contains(&offset), "排期相对期次超出范围");
        }
        let list_url = if query.kind == ScheduleKind::Matrix {
            format!("{BASE}/{}", query.kind.path())
        } else {
            format!("{BASE}/{}?v=Beta", query.kind.path())
        };
        let list = self.transport.get_json(&list_url).await?;
        bounded_data(&list)?;
        let seasons = parse_seasons(query.kind, &list)?;
        drop(list);
        let (season, selection_note) = select_season(query, &seasons, now)?;
        // 终焉矩阵的正式上线期次不可附带 `?v=Beta`，否则上游会缺失助力角色（Roles）与正式赛季名；
        // 仅当查询列表尚未收录的前瞻/测试期次时才回落 `?v=Beta`。
        let use_beta =
            query.kind != ScheduleKind::Matrix || !seasons.iter().any(|item| item.id == season.id);
        let detail_url = if use_beta {
            format!("{BASE}/{}/{}?v=Beta", query.kind.path(), season.id)
        } else {
            format!("{BASE}/{}/{}", query.kind.path(), season.id)
        };
        let mut detail = self.transport.get_json(&detail_url).await?;
        bounded_data(&detail)?;
        ensure!(detail.is_object(), "公共关卡详情不是对象");
        let detail = if query.kind == ScheduleKind::Tower {
            let key = season.id.to_string();
            let selected = detail
                .as_object_mut()
                .and_then(|root| root.remove(&key))
                .ok_or_else(|| anyhow!("公共深塔详情未返回指定期次"))?;
            ensure!(selected.is_object(), "公共深塔期次详情不是对象");
            selected
        } else {
            let returned =
                field(&detail, "Season").ok_or_else(|| anyhow!("公共关卡详情未返回期次"))?;
            ensure!(id(returned)? == season.id, "公共关卡详情期次不匹配");
            ensure!(
                field(&detail, "Levels")
                    .is_some_and(|levels| levels.is_array() || levels.is_null()),
                "公共关卡详情未返回有效关卡结构"
            );
            detail
        };
        let items = if query.kind == ScheduleKind::Slash {
            let ids: std::collections::BTreeSet<_> = field(&detail, "BuffItems")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|item| {
                    field(item, "Item")
                        .and_then(|item| field(item, "QualityId"))
                        .and_then(|value| value.as_u64().or_else(|| value.as_str()?.parse().ok()))
                        .is_some_and(|quality| quality >= 5)
                })
                .filter_map(|item| field(item, "ItemId").and_then(|value| id(value).ok()))
                .collect();
            let ids: Vec<_> = ids.into_iter().collect();
            // A secondary description failure leaves the selected encounters
            // available and identifies every item whose detail is unavailable.
            super::schedule_items::item_details(self.transport.clone(), &ids)
                .await
                .unwrap_or_else(|_| ScheduleItems {
                    entries: Default::default(),
                    failed_ids: ids,
                })
        } else {
            ScheduleItems::default()
        };
        Ok(ScheduleSnapshot {
            kind: query.kind,
            season,
            selection_note,
            detail,
            items,
        })
    }
}

pub(crate) fn field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value.get(name).or_else(|| {
        let mut chars = name.chars();
        let first = chars.next()?;
        let alternative = format!("{}{}", first.to_ascii_lowercase(), chars.as_str());
        value.get(&alternative)
    })
}

fn non_negative_id(value: &Value) -> Result<u32> {
    let number = value.as_u64().or_else(|| {
        let value = value.as_str()?;
        (!value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
            .then(|| value.parse::<u64>().ok())
            .flatten()
    });
    number
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| anyhow!("公共排期期次格式无效"))
}

fn id(value: &Value) -> Result<u32> {
    let number = non_negative_id(value)?;
    ensure!(number > 0, "公共排期期次格式无效");
    Ok(number)
}

fn optional_text(value: Option<&Value>) -> Result<Option<String>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        _ => Err(anyhow!("公共排期文本格式无效")),
    }
}

fn parse_seasons(kind: ScheduleKind, value: &Value) -> Result<Vec<PublicSeason>> {
    let rows = if kind == ScheduleKind::Tower {
        value.get("seasons").and_then(Value::as_array)
    } else {
        value.as_array()
    }
    .ok_or_else(|| anyhow!("公共排期不是列表"))?;
    ensure!(rows.len() <= MAX_SEASONS, "公共排期数量超过限制");
    let mut seasons = Vec::with_capacity(rows.len());
    let mut seen = std::collections::BTreeSet::new();
    for row in rows {
        ensure!(row.is_object(), "公共排期条目不是对象");
        let number = non_negative_id(
            if kind == ScheduleKind::Tower {
                row.get("id")
            } else {
                field(row, "Season")
            }
            .ok_or_else(|| anyhow!("公共排期未返回期次"))?,
        )?;
        // 上游会在深塔与海墟列表首条附带 0 期常驻/标准区条目（无起止日期），直接跳过以免阻断周期排期解析。
        if number == 0 {
            continue;
        }
        ensure!(seen.insert(number), "公共排期包含重复期次");
        let declared_current = match row.get("current") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(value)) => Some(*value),
            _ => return Err(anyhow!("公共排期当前标记格式无效")),
        };
        seasons.push(PublicSeason {
            id: number,
            name: optional_text(field(row, "Name"))?,
            start: optional_text(row.get("start"))?,
            finish: optional_text(row.get("finish"))?,
            declared_current,
        });
    }
    seasons.sort_by_key(|season| season.id);
    Ok(seasons)
}

fn original_date(text: Option<&str>) -> Option<DateTime<Utc>> {
    let date = NaiveDate::parse_from_str(text?, "%Y-%m-%d").ok()?;
    Shanghai
        .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
        .single()
        .map(|value| value.with_timezone(&Utc))
}

fn select_season(
    query: ScheduleQuery,
    seasons: &[PublicSeason],
    now: DateTime<Utc>,
) -> Result<(PublicSeason, String)> {
    use crate::public_content::ContentUserError;
    if let SeasonSelection::Explicit(number) = query.season {
        ensure!(number > 0, ContentUserError("期次必须大于0".into()));
        if let Some(season) = seasons.iter().find(|season| season.id == number) {
            return Ok((season.clone(), "已指定服务期次".into()));
        }
        ensure!(
            query.kind == ScheduleKind::Matrix,
            ContentUserError("公共排期未收录指定期次".into())
        );
        return Ok((
            PublicSeason {
                id: number,
                name: None,
                start: None,
                finish: None,
                declared_current: None,
            },
            "已指定矩阵期次；排期列表未收录，尝试获取该期详情".into(),
        ));
    }
    ensure!(
        !seasons.is_empty(),
        ContentUserError("来源明确返回空排期列表".into())
    );
    let (current_index, basis) = if query.kind == ScheduleKind::Matrix {
        (
            seasons.len() - 1,
            "沿原矩阵规则按列表最大期次选择；不据此确认该期正在开放",
        )
    } else if let Some(index) = seasons.iter().position(|season| {
        original_date(season.start.as_deref())
            .zip(original_date(season.finish.as_deref()))
            .is_some_and(|(start, finish)| start <= now && now <= finish)
    }) {
        (
            index,
            "按来源日期与北京时间选择当前期；结束日期沿原规则按当日零点解释",
        )
    } else if let Some(index) = seasons
        .iter()
        .position(|season| original_date(season.start.as_deref()).is_some_and(|start| start > now))
    {
        (
            index,
            "无日期覆盖当前时刻的期次，沿原规则选择最近列出的未来期",
        )
    } else {
        (
            seasons.len() - 1,
            "无可识别的当前日期，沿原规则选择列表最大期次；开放状态未确认",
        )
    };
    let offset = match query.season {
        SeasonSelection::Current => 0,
        SeasonSelection::Relative(offset) => offset,
        SeasonSelection::Explicit(_) => unreachable!(),
    };
    if query.kind == ScheduleKind::Matrix {
        let current = i64::from(seasons[current_index].id);
        let number = u32::try_from(current + i64::from(offset))
            .ok()
            .filter(|id| *id > 0)
            .ok_or_else(|| ContentUserError("该相对期次不存在".into()))?;
        let selected = seasons
            .iter()
            .find(|season| season.id == number)
            .cloned()
            .unwrap_or(PublicSeason {
                id: number,
                name: None,
                start: None,
                finish: None,
                declared_current: None,
            });
        Ok((selected, basis.into()))
    } else {
        let index = current_index
            .checked_add_signed(isize::from(offset))
            .and_then(|index| seasons.get(index))
            .ok_or_else(|| ContentUserError("来源未列出该相对期次".into()))?;
        Ok((index.clone(), basis.into()))
    }
}

fn bounded_data(value: &Value) -> Result<()> {
    ensure!(
        serde_json::to_vec(value)?.len() <= MAX_BYTES,
        "公共关卡资料超过内容限制"
    );
    fn walk(value: &Value, depth: usize, budget: &mut usize) -> Result<()> {
        ensure!(depth <= 24 && *budget > 0, "公共关卡资料结构超过限制");
        *budget -= 1;
        match value {
            Value::String(text) => ensure!(
                text.len() <= 64 * 1024
                    && !text
                        .chars()
                        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')),
                "公共关卡文本超过限制或含无效字符"
            ),
            Value::Array(values) => {
                ensure!(values.len() <= 4096, "公共关卡列表超过限制");
                for value in values {
                    walk(value, depth + 1, budget)?;
                }
            }
            Value::Object(values) => {
                ensure!(values.len() <= 4096, "公共关卡字段超过限制");
                for (key, value) in values {
                    ensure!(
                        key.len() <= 256 && !key.chars().any(char::is_control),
                        "公共关卡字段名无效"
                    );
                    walk(value, depth + 1, budget)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    walk(value, 0, &mut 120_000)
}
