//! Statistics preserve the original draw-count and guarantee semantics.
use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::model::{DISPLAY_POOL_ORDER, NormalizedPull, pool_name};

const STANDARD_NAMES: [&str; 19] = [
    "凌阳",
    "安可",
    "卡卡罗",
    "鉴心",
    "维里奈",
    "漂泊者",
    "漂泊者·衍射",
    "漂泊者·湮灭",
    "漂泊者·气动",
    "千古洑流",
    "停驻之烟",
    "擎渊怒涛",
    "漪澜浮录",
    "浩境粼光",
    "源能机锋",
    "镭射切变",
    "相位涟漪",
    "脉冲协臂",
    "玻色星仪",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FiveStarPull {
    pub pull: NormalizedPull,
    pub pity: u64,
    pub is_up: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PoolAnalysis {
    pub pool_id: u8,
    pub pool_name: String,
    pub total_pulls: u64,
    pub three_star: u64,
    pub four_star: u64,
    pub five_star: u64,
    pub up_count: u64,
    pub current_pity: u64,
    pub avg_gold: Option<f64>,
    pub avg_up: Option<f64>,
    /// Small-guarantee win percentage; guaranteed UPs are excluded from trials.
    pub non_deviation_rate: Option<f64>,
    pub small_guarantee_trials: u64,
    pub small_guarantee_wins: u64,
    pub max_consecutive_up: u64,
    /// Legacy meaning: losses separated by one guaranteed UP remain in the same streak.
    /// Two consecutive UPs end the streak.
    pub max_consecutive_non_up: u64,
    pub level: u8,
    pub earliest_time: Option<String>,
    pub latest_time: Option<String>,
    pub elapsed_seconds: Option<i64>,
    /// True when wall-clock records cannot all be compared as known UTC instants.
    pub timezone_ambiguous: bool,
    /// Newest first, with equal-second order inherited from the input list.
    pub five_stars: Vec<FiveStarPull>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GachaAnalysis {
    pub total_pulls: u64,
    /// All thirteen pools in the legacy presentation order, including empty pools.
    pub pools: Vec<PoolAnalysis>,
}

pub fn analyze_pulls(pulls: &[NormalizedPull]) -> Result<GachaAnalysis> {
    let catalog = crate::catalog::Catalog::bundled()?;
    let standard_ids = pulls
        .iter()
        .filter(|pull| pull.quality == 5)
        .filter_map(|pull| {
            let id = pull.resource_id.to_string();
            let entry = catalog
                .entry("characters", &id)
                .or_else(|| catalog.entry("weapons", &id))?;
            STANDARD_NAMES
                .contains(&entry.name.as_str())
                .then_some(pull.resource_id)
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    analyze_with_standard_ids(pulls, &standard_ids)
}

/// Catalog-backed callers may supplement the original Chinese standard-item names.
pub fn analyze_with_standard_ids(
    pulls: &[NormalizedPull],
    standard_ids: &[i64],
) -> Result<GachaAnalysis> {
    for pull in pulls {
        pull.validate()?;
    }
    let mut pools = Vec::with_capacity(13);
    for pool_id in DISPLAY_POOL_ORDER {
        let mut records: Vec<_> = pulls
            .iter()
            .filter(|pull| pull.pool_id == pool_id)
            .collect();
        // Stable: same-second records keep the original newest-first list order.
        records.sort_by(|a, b| b.time.cmp(&a.time));
        let mut result = PoolAnalysis {
            pool_id,
            pool_name: pool_name(pool_id).expect("known pool").to_owned(),
            total_pulls: records.len() as u64,
            three_star: 0,
            four_star: 0,
            five_star: 0,
            up_count: 0,
            current_pity: 0,
            avg_gold: None,
            avg_up: None,
            non_deviation_rate: None,
            small_guarantee_trials: 0,
            small_guarantee_wins: 0,
            max_consecutive_up: 0,
            max_consecutive_non_up: 0,
            level: 2,
            earliest_time: records.last().map(|pull| pull.time.clone()),
            latest_time: records.first().map(|pull| pull.time.clone()),
            elapsed_seconds: match (records.last(), records.first()) {
                (Some(first), Some(last)) => {
                    Some((last.local_time()? - first.local_time()?).num_seconds())
                }
                _ => None,
            },
            timezone_ambiguous: !records.is_empty()
                && (records
                    .iter()
                    .any(|pull| pull.timezone_offset_minutes.is_none())
                    || records.iter().any(|pull| {
                        pull.timezone_offset_minutes != records[0].timezone_offset_minutes
                    })),
            five_stars: Vec::new(),
        };
        let mut completed_pulls = 0;
        for pull in records.iter().rev() {
            result.current_pity += 1;
            match pull.quality {
                3 => result.three_star += 1,
                4 => result.four_star += 1,
                5 => {
                    result.five_star += 1;
                    let is_up = !STANDARD_NAMES.contains(&pull.name.as_str())
                        && !standard_ids.contains(&pull.resource_id);
                    result.up_count += u64::from(is_up);
                    completed_pulls += result.current_pity;
                    result.five_stars.push(FiveStarPull {
                        pull: (*pull).clone(),
                        pity: result.current_pity,
                        is_up,
                    });
                    result.current_pity = 0;
                }
                _ => unreachable!("validated quality"),
            }
        }
        result.avg_gold = average(completed_pulls, result.five_star, 100.0);
        result.avg_up = average(completed_pulls, result.up_count, 100.0);
        if matches!(pool_id, 1 | 8 | 10 | 12) {
            guarantees(&mut result);
        }
        result.level = match pool_id {
            1 | 8 | 10 | 12 => result
                .avg_up
                .map(|value| grade(value, [65., 80., 85., 113., 128.]))
                .or_else(|| {
                    result
                        .avg_gold
                        .map(|value| grade(value, [36., 52., 56., 71., 74.]))
                })
                .unwrap_or(2),
            2 | 3 | 4 | 6 => result
                .avg_gold
                .map(|value| grade(value, [36., 52., 56., 71., 74.]))
                .unwrap_or(2),
            5 => result
                .avg_gold
                .map(|value| grade(value, [10., 20., 30., 40., 45.]))
                .unwrap_or(2),
            _ => 2,
        };
        result.five_stars.reverse();
        pools.push(result);
    }
    Ok(GachaAnalysis {
        total_pulls: pulls.len() as u64,
        pools,
    })
}

fn average(numerator: u64, denominator: u64, precision: f64) -> Option<f64> {
    (denominator != 0)
        .then(|| ((numerator as f64 / denominator as f64) * precision).round() / precision)
}

fn grade(value: f64, thresholds: [f64; 5]) -> u8 {
    if value == 0.0 {
        return 2;
    }
    thresholds
        .iter()
        .position(|limit| value <= *limit)
        .map_or(0, |index| 4 - index as u8)
}

fn guarantees(pool: &mut PoolAnalysis) {
    // The legacy first observed character five-star counts as a small guarantee;
    // no assertion is made that the export contains the account's entire history.
    for (index, star) in pool.five_stars.iter().enumerate() {
        let eligible = star.pull.resource_type == "角色"
            && (index == 0
                || (pool.five_stars[index - 1].pull.resource_type == "角色"
                    && pool.five_stars[index - 1].is_up));
        if eligible {
            pool.small_guarantee_trials += 1;
            pool.small_guarantee_wins += u64::from(star.is_up);
        }
    }
    pool.non_deviation_rate = average(
        pool.small_guarantee_wins * 100,
        pool.small_guarantee_trials,
        10.0,
    );
    let (mut ups, mut losses, mut previous_up) = (0, 0, false);
    for star in &pool.five_stars {
        if star.pull.resource_type != "角色" {
            continue;
        }
        if star.is_up {
            ups += 1;
            pool.max_consecutive_up = pool.max_consecutive_up.max(ups);
            if previous_up {
                losses = 0;
            }
            previous_up = true;
        } else {
            ups = 0;
            losses += 1;
            pool.max_consecutive_non_up = pool.max_consecutive_non_up.max(losses);
            previous_up = false;
        }
    }
}
