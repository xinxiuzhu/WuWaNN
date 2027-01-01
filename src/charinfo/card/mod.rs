//! 角色声骸评分权重（`ww<角色>权重`）、理论伤害 / 治疗 / 护盾 / 组合伤害（`ww<角色>伤害`）
//! 与面板比较 / 模拟页眉横幅绘制器（纯 `nuono-canvas`）。
//!
//! 视觉与排版规范（880px 竖长窄画幅 · 白瓷鎏金高定风格 · 与 `panel_v2` 一脉相承）：
//! - 顶栏深曜石流光 Hero：角色高清头像 + 角色名与属性徽标 + 右侧核心结论大字卡（总分评级 / 暴击与期望伤害 / 治疗或护盾量）；
//! - 权重卡：副词条 S/A/B 分级带 + 2 列带比例条有效权重网格 + 技能通道系数 + COST 4/3/1 三列主词条卡 + 5 槽位当前声骸评分；
//! - 伤害卡：条目名与胶囊动作流链路 + 理论配队卡 + 2 列乘区参数格（长公式自动整行防拆断）+ 来源增益清单 + 组合伤害分段卡。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
mod battle;
mod components;
#[cfg(test)]
mod tests;
mod weights;

use anyhow::{Result, anyhow};
use nuono_canvas::{
    Canvas, Color, FontWeight, Image, LinearGradient, Radius, Rect, Stroke, TextAnchor, TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use crate::{
    database::CharacterSnapshot,
    render::{
        card_primitives::encode_canvas_with_output,
        rich_text::{highlight_buff_spans, wrap_styled_spans},
        theme::{NUM_FONT_FAMILY, wuwann_font_book},
    },
};

use battle::{
    build_damage_card_model, build_healing_card_model, build_locked_card_model,
    build_shield_card_model, draw_battle_card_canvas, render_combined_outcome_pages,
};
use weights::draw_weights_canvas;

pub(super) const CARD_W: u32 = 880;
pub(super) const MARGIN_X: f32 = 22.0;
pub(super) const TOP_Y: f32 = 22.0;
pub(super) const CONTENT_W: f32 = CARD_W as f32 - MARGIN_X * 2.0;
pub(super) const SECTION_GAP: f32 = 14.0;
pub(super) const MAX_CARD_HEIGHT: u32 = 6400;

/// 计算结果容器：保持计算与绘图分离，不可用时严格展示原因，绝不编造 0 分或 0 伤害。
pub(crate) enum CombatView {
    Available(Box<super::combat::CombatProjection>),
    Unavailable(String),
}

impl CombatView {
    pub(crate) fn calculate(
        archive: &super::combat::CombatArchive,
        detail: &super::model::CharacterDetail,
    ) -> Self {
        match archive.calculate(detail, &super::combat::CalculationPolicy::default()) {
            Ok(projection) => Self::Available(Box::new(projection)),
            Err(error) => Self::Unavailable(error.to_string()),
        }
    }
}

pub(crate) enum ScoreView {
    Available(Box<super::scoring::ScoreProjection>),
    Unavailable(String),
}

pub(crate) enum DamageView {
    Available(Box<super::damage::DamageProjection>),
    Unavailable(String),
}

pub(crate) enum OutcomeView {
    Available(Box<super::damage::OutcomeBattleProjection>),
    Unavailable(String),
}

impl OutcomeView {
    pub(crate) fn calculate(
        archive: &super::damage::DamageArchive,
        detail: &super::model::CharacterDetail,
        scenario: &super::damage::BattleScenario,
    ) -> Self {
        match archive.calculate_outcome(detail, scenario) {
            Ok(projection) => Self::Available(Box::new(projection)),
            Err(error) => Self::Unavailable(error.to_string()),
        }
    }
}

pub(crate) enum BattleView {
    Available(Box<super::damage::BattleProjection>),
    Unavailable(String),
}

impl BattleView {
    pub(crate) fn calculate(
        archive: &super::damage::DamageArchive,
        detail: &super::model::CharacterDetail,
        scenario: &super::damage::BattleScenario,
    ) -> Self {
        match archive.calculate_battle(detail, scenario) {
            Ok(projection) => Self::Available(Box::new(projection)),
            Err(error) => Self::Unavailable(error.to_string()),
        }
    }
}

impl DamageView {
    pub(crate) fn calculate(
        archive: &super::damage::DamageArchive,
        detail: &super::model::CharacterDetail,
        scenario: &super::damage::DamageScenario,
    ) -> Self {
        match archive.calculate(detail, scenario) {
            Ok(projection) => Self::Available(Box::new(projection)),
            Err(error) => Self::Unavailable(error.to_string()),
        }
    }
}

impl ScoreView {
    pub(crate) fn calculate(
        archive: &super::scoring::ScoringArchive,
        detail: &super::model::CharacterDetail,
    ) -> Self {
        match archive.calculate(detail) {
            Ok(projection) => Self::Available(Box::new(projection)),
            Err(error) => Self::Unavailable(error.to_string()),
        }
    }

    pub(crate) fn calculate_with_configuration(
        archive: &super::scoring::ScoringArchive,
        detail: &super::model::CharacterDetail,
        configuration: &crate::scoring_config::ScoringConfigSnapshot,
    ) -> Self {
        if configuration.characters.is_empty() {
            return Self::calculate(archive, detail);
        }
        match archive.calculate_with_configuration(detail, configuration) {
            Ok(projection) => Self::Available(Box::new(projection)),
            Err(error) => Self::Unavailable(error.to_string()),
        }
    }
}

pub(crate) struct PanelProjection {
    pub combat: CombatView,
    pub score: ScoreView,
}

impl PanelProjection {
    pub(crate) fn calculate(
        combat: &super::combat::CombatArchive,
        scoring: &super::scoring::ScoringArchive,
        detail: &super::model::CharacterDetail,
    ) -> Self {
        Self {
            combat: CombatView::calculate(combat, detail),
            score: ScoreView::calculate(scoring, detail),
        }
    }

    pub(crate) fn calculate_with_configuration(
        combat: &super::combat::CombatArchive,
        scoring: &super::scoring::ScoringArchive,
        detail: &super::model::CharacterDetail,
        configuration: &crate::scoring_config::ScoringConfigSnapshot,
    ) -> Self {
        if configuration.characters.is_empty() {
            return Self::calculate(combat, scoring, detail);
        }
        Self {
            combat: CombatView::calculate(combat, detail),
            score: ScoreView::calculate_with_configuration(scoring, detail, configuration),
        }
    }
}

// ---------------------------------------------------------------------------
// 公共入口函数
// ---------------------------------------------------------------------------

#[cfg(test)]
pub(crate) fn render_weights(
    uid: &str,
    snapshot: &CharacterSnapshot,
    view: &ScoreView,
    avatar: Option<&Image>,
) -> Result<Vec<u8>> {
    render_weights_with_output(uid, snapshot, view, avatar, &ImageOutputSettings::default())
}

pub(crate) fn render_weights_with_output(
    uid: &str,
    snapshot: &CharacterSnapshot,
    view: &ScoreView,
    avatar: Option<&Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = draw_weights_canvas(Some(uid), &snapshot.detail.role, view, avatar)?;
    encode_canvas_with_output(canvas, output)
}

/// 渲染未缓存角色时回退展示的 0 链默认参考权重卡（不附带个人 UID 与空声骸槽位）。
pub(crate) fn render_default_weights_with_output(
    role: &super::model::CharacterSummary,
    view: &ScoreView,
    avatar: Option<&Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let canvas = draw_weights_canvas(None, role, view, avatar)?;
    encode_canvas_with_output(canvas, output)
}

pub(crate) fn render_damage_with_output(
    uid: &str,
    snapshot: &CharacterSnapshot,
    scenario: &super::damage::DamageScenario,
    view: &DamageView,
    avatar: Option<&Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let model = build_damage_card_model(uid, snapshot, scenario.entry_number, view, None);
    let canvas = draw_battle_card_canvas(&model, snapshot, avatar)?;
    encode_canvas_with_output(canvas, output)
}

pub(crate) fn render_battle_damage_with_output(
    uid: &str,
    snapshot: &CharacterSnapshot,
    scenario: &super::damage::BattleScenario,
    view: &BattleView,
    avatar: Option<&Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    match view {
        BattleView::Available(projection) => {
            let damage = DamageView::Available(Box::new(projection.damage.clone()));
            let show_team = !projection.team.members.is_empty()
                || snapshot.detail.role.role_id == 1102
                || !matches!(scenario.team, super::damage::TeamSelection::EntryDefault);
            let model = build_damage_card_model(
                uid,
                snapshot,
                scenario.entry_number,
                &damage,
                show_team.then_some(&projection.team),
            );
            let canvas = draw_battle_card_canvas(&model, snapshot, avatar)?;
            encode_canvas_with_output(canvas, output)
        }
        BattleView::Unavailable(reason) => {
            let damage = DamageView::Unavailable(reason.clone());
            let model =
                build_damage_card_model(uid, snapshot, scenario.entry_number, &damage, None);
            let canvas = draw_battle_card_canvas(&model, snapshot, avatar)?;
            encode_canvas_with_output(canvas, output)
        }
    }
}

pub(crate) fn render_outcome_with_output(
    uid: &str,
    snapshot: &CharacterSnapshot,
    scenario: &super::damage::BattleScenario,
    view: &OutcomeView,
    avatar: Option<&Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<u8>> {
    let model = match view {
        OutcomeView::Available(projection) => match &projection.outcome {
            super::damage::BattleOutcome::Damage(damage) => {
                let dv = DamageView::Available(Box::new(damage.clone()));
                let show_team = !projection.team.members.is_empty()
                    || snapshot.detail.role.role_id == 1102
                    || !matches!(scenario.team, super::damage::TeamSelection::EntryDefault);
                build_damage_card_model(
                    uid,
                    snapshot,
                    scenario.entry_number,
                    &dv,
                    show_team.then_some(&projection.team),
                )
            }
            super::damage::BattleOutcome::Healing(healing) => build_healing_card_model(
                uid,
                snapshot,
                scenario.entry_number,
                Some(healing),
                Some(&projection.team),
                None,
            ),
            super::damage::BattleOutcome::Shield(shield) => build_shield_card_model(
                uid,
                snapshot,
                scenario.entry_number,
                Some(shield),
                Some(&projection.team),
                None,
            ),
            super::damage::BattleOutcome::Locked(locked) => {
                build_locked_card_model(uid, snapshot, scenario.entry_number, locked)
            }
            super::damage::BattleOutcome::CombinedDamage(_)
            | super::damage::BattleOutcome::SplitDamage(_) => {
                anyhow::bail!("组合伤害需要完整分页展示，请使用分页绘图入口")
            }
        },
        OutcomeView::Unavailable(reason)
            if snapshot.detail.role.role_id == 1601 && matches!(scenario.entry_number, 5 | 6) =>
        {
            build_shield_card_model(
                uid,
                snapshot,
                scenario.entry_number,
                None,
                None,
                Some(reason),
            )
        }
        OutcomeView::Unavailable(reason)
            if matches!(
                (snapshot.detail.role.role_id, scenario.entry_number),
                (1103, _)
                    | (1503, 1..=3)
                    | (1307, 1 | 2)
                    | (1406 | 1408, 6)
                    | (1607, 7)
                    | (1106, 3..=5)
                    | (1209, 1 | 2)
            ) =>
        {
            build_healing_card_model(
                uid,
                snapshot,
                scenario.entry_number,
                None,
                None,
                Some(reason),
            )
        }
        OutcomeView::Unavailable(reason) => {
            let dv = DamageView::Unavailable(reason.clone());
            build_damage_card_model(uid, snapshot, scenario.entry_number, &dv, None)
        }
    };
    let canvas = draw_battle_card_canvas(&model, snapshot, avatar)?;
    encode_canvas_with_output(canvas, output)
}

#[cfg(test)]
pub(crate) fn render_outcome_pages(
    uid: &str,
    snapshot: &CharacterSnapshot,
    scenario: &super::damage::BattleScenario,
    view: &OutcomeView,
    avatar: Option<&Image>,
) -> Result<Vec<Vec<u8>>> {
    render_outcome_pages_with_output(
        uid,
        snapshot,
        scenario,
        view,
        avatar,
        &ImageOutputSettings::default(),
    )
}

pub(crate) fn render_outcome_pages_with_output(
    uid: &str,
    snapshot: &CharacterSnapshot,
    scenario: &super::damage::BattleScenario,
    view: &OutcomeView,
    avatar: Option<&Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<Vec<u8>>> {
    let OutcomeView::Available(battle) = view else {
        return Ok(vec![render_outcome_with_output(
            uid, snapshot, scenario, view, avatar, output,
        )?]);
    };
    if !matches!(
        battle.outcome,
        super::damage::BattleOutcome::CombinedDamage(_)
            | super::damage::BattleOutcome::SplitDamage(_)
    ) {
        return Ok(vec![render_outcome_with_output(
            uid, snapshot, scenario, view, avatar, output,
        )?]);
    }

    render_combined_outcome_pages(uid, snapshot, battle, avatar, output)
}

/// 面板比较 / 模拟页眉横幅（深曜石鎏金样式，严格对齐下方画布宽度，避免左右留白）。
pub(crate) fn render_report_banner(
    width: u32,
    notes: &[String],
    comparison: bool,
    simulated: bool,
    index: usize,
    total: usize,
) -> Result<Vec<u8>> {
    let fonts = wuwann_font_book();
    let width = width.max(600);
    let pad_x = 32.0;
    let inner_w = width as f32 - pad_x * 2.0;
    let mut wrapped_notes = Vec::new();
    for n in notes {
        let spans = highlight_buff_spans(n, Color::from_hex(0xF6D98B));
        wrapped_notes.push(wrap_styled_spans(fonts, &spans, 15.0, inner_w));
    }
    let notes_lines: usize = wrapped_notes.iter().map(Vec::len).sum();
    let base_h = if comparison { 90.0 } else { 70.0 };
    let extra_h = if notes_lines > 0 {
        notes_lines as f32 * 23.0 + 16.0
    } else {
        0.0
    };
    let height = (base_h + extra_h).ceil() as u32;

    let mut canvas = Canvas::new(width, height, Color::from_hex(0x161B28))
        .map_err(|e| anyhow!("创建页眉横幅失败: {e}"))?;
    let bg = LinearGradient::horizontal(
        0.0,
        width as f32,
        Color::from_hex(0x1B2234),
        Color::from_hex(0x283148),
    );
    canvas.fill_linear_gradient(
        Rect::new(0.0, 0.0, width as f32, height as f32),
        Radius::ZERO,
        &bg,
    );
    canvas.fill_rect(
        Rect::new(0.0, (height - 2) as f32, width as f32, 2.0),
        Color::rgba(224, 182, 92, 175),
    );

    let title = if comparison {
        "鸣潮 · 面板比较"
    } else if simulated {
        "鸣潮 · 模拟面板"
    } else {
        "鸣潮 · 角色面板"
    };
    canvas.draw_text_fast(
        fonts,
        title,
        pad_x,
        22.0,
        &TextStyle::new(24.0, Color::WHITE)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::LeftTop),
    );

    if total > 1 {
        let page_txt = format!("第 {index} / {total} 页");
        let ps = TextStyle::new(13.0, Color::from_hex(0xFFE3A0))
            .family(NUM_FONT_FAMILY)
            .weight(FontWeight::Bold)
            .anchor(TextAnchor::Center);
        let pw = fonts.measure_fast(&page_txt, &ps).width + 24.0;
        let pr = Rect::new(width as f32 - pad_x - pw, 20.0, pw, 28.0);
        canvas.fill_rounded_rect(pr, Radius::uniform(14.0), Color::rgba(232, 178, 62, 38));
        canvas.stroke_rounded_rect(
            pr,
            Radius::uniform(14.0),
            Stroke::new(1.0, Color::rgba(242, 198, 98, 155)),
        );
        canvas.draw_text_fast(fonts, &page_txt, pr.x + pw * 0.5, pr.y + 14.0, &ps);
    }

    let mut y = 54.0;
    if comparison {
        canvas.draw_text_fast(
            fonts,
            "左侧：本人 / 本次模拟　　右侧：目标 UID",
            pad_x,
            y,
            &TextStyle::new(14.0, Color::rgba(218, 226, 244, 210))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftTop),
        );
        y += 25.0;
    }
    if !wrapped_notes.is_empty() {
        y += 4.0;
        for lines in &wrapped_notes {
            for line in lines {
                let mut x = pad_x;
                for span in line {
                    let color = if span.bold {
                        Color::from_hex(0xFFE092)
                    } else {
                        Color::rgba(224, 232, 248, 220)
                    };
                    let st = TextStyle::new(15.0, color)
                        .weight(if span.bold {
                            FontWeight::Bold
                        } else {
                            FontWeight::Medium
                        })
                        .anchor(TextAnchor::LeftTop);
                    canvas.draw_text_fast(fonts, &span.text, x, y, &st);
                    x += fonts.measure_fast(&span.text, &st).width;
                }
                y += 23.0;
            }
        }
    }

    encode_canvas_with_output(canvas, &ImageOutputSettings::default())
}
