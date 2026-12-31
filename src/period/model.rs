use anyhow::Result;

use crate::integrations::kuro::{KuroPeriod, KuroPeriodDetail, KuroPeriodKind, KuroPeriodList};

pub use crate::utils::error_reply::UserError as PeriodUserError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeriodSelector {
    LatestVersion,
    Relative { kind: KuroPeriodKind, offset: usize },
    Name(String),
    Index(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedPeriod {
    pub kind: KuroPeriodKind,
    pub index: i64,
    pub title: String,
}

#[derive(Debug, Clone)]
pub struct PeriodRequest {
    pub selector: PeriodSelector,
    pub page: usize,
    pub uid: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PeriodSnapshot {
    pub uid: String,
    pub selected: SelectedPeriod,
    pub detail: KuroPeriodDetail,
    pub available_periods: KuroPeriodList,
    pub player_name: Option<String>,
    pub union_level: Option<u32>,
    pub world_level: Option<u32>,
}

impl PeriodSelector {
    pub fn parse(value: &str) -> Result<Self> {
        let value = value.trim();
        if value.len() > 1024 || value.chars().any(char::is_control) {
            return Err(PeriodUserError("期次参数无效或过长".into()).into());
        }
        if value.is_empty() {
            return Ok(Self::LatestVersion);
        }
        if matches!(value, "本月" | "本周" | "本版本") {
            return Ok(Self::Relative {
                kind: match value {
                    "本月" => KuroPeriodKind::Month,
                    "本周" => KuroPeriodKind::Week,
                    _ => KuroPeriodKind::Version,
                },
                offset: 0,
            });
        }
        let offset = value.chars().take_while(|&ch| ch == '上').count();
        if offset > 0 {
            let suffix = value.strip_prefix(&"上".repeat(offset)).unwrap_or_default();
            let (kind, maximum) = match suffix {
                "月" => (KuroPeriodKind::Month, 3),
                "周" => (KuroPeriodKind::Week, 12),
                "版本" => (KuroPeriodKind::Version, 6),
                _ => return Ok(Self::Name(value.into())),
            };
            if offset > maximum {
                return Err(PeriodUserError(format!("相对期次最多支持 {maximum} 个“上”")).into());
            }
            return Ok(Self::Relative { kind, offset });
        }
        let digits = value
            .strip_prefix('-')
            .or_else(|| value.strip_prefix('+'))
            .unwrap_or(value);
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return value
                .parse::<i64>()
                .map(Self::Index)
                .map_err(|_| PeriodUserError("期次索引超出整数范围".into()).into());
        }
        Ok(Self::Name(value.into()))
    }

    pub fn select(&self, list: &KuroPeriodList) -> Result<SelectedPeriod> {
        match self {
            Self::LatestVersion => select_relative(list, KuroPeriodKind::Version, 0),
            Self::Relative { kind, offset } => {
                let maximum = match kind {
                    KuroPeriodKind::Month => 3,
                    KuroPeriodKind::Week => 12,
                    KuroPeriodKind::Version => 6,
                };
                if *offset > maximum {
                    return Err(
                        PeriodUserError(format!("相对期次最多支持 {maximum} 个“上”")).into(),
                    );
                }
                select_relative(list, *kind, *offset)
            }
            Self::Name(name) => select_by_name(list, name),
            Self::Index(index) => select_matching(list, |period| period.index == Some(*index))
                .or_else(|_| select_by_name(list, &index.to_string())),
        }
    }
}

fn select_by_name(list: &KuroPeriodList, raw: &str) -> Result<SelectedPeriod> {
    let name = raw.trim();
    if let Ok(exact) = select_matching(list, |period| period.title.as_deref() == Some(name)) {
        return Ok(exact);
    }
    let normalized = name
        .strip_prefix('v')
        .or_else(|| name.strip_prefix('V'))
        .unwrap_or(name);
    let as_version = format!("{normalized}版本");
    if let Ok(hit) = select_matching(list, |period| {
        period.title.as_deref() == Some(as_version.as_str())
    }) {
        return Ok(hit);
    }
    let as_month = format!("{normalized}月");
    if let Ok(hit) = select_matching(list, |period| {
        period.title.as_deref() == Some(as_month.as_str())
    }) {
        return Ok(hit);
    }
    Err(PeriodUserError(
        "没有匹配的资源简报期次，请使用 本版本、上版本、3.8版本、本月、上月、本周 或 上周".into(),
    )
    .into())
}

fn selected(kind: KuroPeriodKind, period: &KuroPeriod) -> Result<SelectedPeriod> {
    let index = period
        .index
        .ok_or_else(|| PeriodUserError("匹配期次的服务端索引未返回".into()))?;
    Ok(SelectedPeriod {
        kind,
        index,
        title: period.title.clone().unwrap_or_else(|| "标题未返回".into()),
    })
}

fn select_relative(
    list: &KuroPeriodList,
    kind: KuroPeriodKind,
    offset: usize,
) -> Result<SelectedPeriod> {
    let periods = list
        .periods(kind)
        .ok_or_else(|| PeriodUserError(format!("{}期次列表未返回", kind.label())))?;
    if periods.is_empty() {
        return Err(PeriodUserError(format!("没有可用的{}期次", kind.label())).into());
    }
    if periods.iter().any(|period| period.index.is_none()) {
        return Err(PeriodUserError("期次列表缺少服务端索引，无法确认最新期次".into()).into());
    }
    let mut ordered: Vec<&KuroPeriod> = periods.iter().collect();
    ordered.sort_by_key(|period| std::cmp::Reverse(period.index));
    let period = ordered.get(offset).ok_or_else(|| {
        PeriodUserError(format!(
            "返回的{}期次不足，无法选择该相对期次",
            kind.label()
        ))
    })?;
    selected(kind, period)
}

fn select_matching(
    list: &KuroPeriodList,
    matches: impl Fn(&KuroPeriod) -> bool,
) -> Result<SelectedPeriod> {
    for kind in [
        KuroPeriodKind::Month,
        KuroPeriodKind::Week,
        KuroPeriodKind::Version,
    ] {
        if let Some(periods) = list.periods(kind)
            && let Some(period) = periods.iter().find(|period| matches(period))
        {
            return selected(kind, period);
        }
    }
    Err(PeriodUserError(
        "没有匹配的资源简报期次，请使用本月、本周、上月、上周或完整期次标题".into(),
    )
    .into())
}
