//! 角色理论伤害、治疗、护盾、未解锁与组合伤害分页卡片模型构建与绘制。

use crate::render::theme::{FastCanvasText, FastFontMeasure};
use anyhow::{Result, anyhow, ensure};
use nuono_canvas::{
    Canvas, Color, FontBook, FontWeight, Image, Radius, Rect, Stroke, TextAnchor, TextOverflow,
    TextStyle,
};
use nuono_plugin::ImageOutputSettings;

use crate::{
    charinfo::damage,
    database::CharacterSnapshot,
    render::{
        card_primitives::encode_canvas_with_output,
        rich_text::{StyledSpan, element_color, highlight_buff_spans, wrap_styled_spans},
        theme::{
            ElementPalette, NUM_FONT_FAMILY, draw_atmospheric_background, draw_nuono_footer,
            wuwann_font_book,
        },
    },
};

use super::{
    CARD_W, CONTENT_W, DamageView, MARGIN_X, MAX_CARD_HEIGHT, SECTION_GAP, TOP_Y,
    components::{
        HeroRightBox, draw_action_pills, draw_char_hero, draw_metric_rows, draw_section_shell,
        draw_warning_panel, layout_action_pills, wrap_plain,
    },
};

pub(super) struct BattleCardModel {
    pub(super) badge_label: String,
    pub(super) accent: Color,
    pub(super) subtitle: String,
    pub(super) hero_right: HeroRightBox,
    pub(super) unavailable_reason: Option<String>,
    pub(super) unavailable_hint: Option<String>,
    pub(super) entry_title: Option<String>,
    pub(super) entry_caption: Option<String>,
    pub(super) actions: Vec<String>,
    pub(super) team_rows: Vec<(String, String)>,
    pub(super) metrics_heading: String,
    pub(super) metrics: Vec<(String, String)>,
    pub(super) contributions_heading: String,
    pub(super) contributions: Vec<(String, String)>,
    pub(super) notes_heading: String,
    pub(super) notes: Vec<String>,
}

pub(super) fn build_damage_card_model(
    uid: &str,
    snapshot: &CharacterSnapshot,
    entry_number: u8,
    view: &DamageView,
    team: Option<&damage::TeamSummary>,
) -> BattleCardModel {
    let elem_col = element_color(
        Some(snapshot.detail.role.attribute_id),
        snapshot.detail.role.attribute_name.as_deref(),
    );
    let subtitle = format!("UID {uid}  ·  伤害条目 #{entry_number}");
    let DamageView::Available(projection) = view else {
        let reason = match view {
            DamageView::Unavailable(r) => r.clone(),
            DamageView::Available(_) => unreachable!(),
        };
        return BattleCardModel {
            badge_label: "理论伤害".to_owned(),
            accent: elem_col,
            subtitle,
            hero_right: HeroRightBox::StatusPill {
                label: "暂不可用".to_owned(),
                bg: Color::rgba(220, 140, 40, 42),
                stroke: Color::rgba(235, 165, 65, 165),
                text: Color::from_hex(0xFFD58A),
            },
            unavailable_reason: Some(format!("理论伤害暂不可用：{reason}")),
            unavailable_hint: Some(
                "请核对技能、链数与装备证据；缺少缓存时使用 ww刷新全部面板，装备仍可通过 ww面板 查看。".to_owned(),
            ),
            entry_title: None,
            entry_caption: None,
            actions: Vec::new(),
            team_rows: Vec::new(),
            metrics_heading: String::new(),
            metrics: Vec::new(),
            contributions_heading: String::new(),
            contributions: Vec::new(),
            notes_heading: String::new(),
            notes: Vec::new(),
        };
    };

    let (hero_right, caption) = match projection.critical_disposition {
        damage::CriticalDisposition::Guaranteed => (
            HeroRightBox::SingleMetric {
                label: "必定暴击伤害".to_owned(),
                value: format!("{:.2}", projection.critical_damage),
                color: Color::from_hex(0xFFE08C),
            },
            "该动作按条件必定暴击，期望伤害与暴击伤害相同。".to_owned(),
        ),
        damage::CriticalDisposition::SourceCriticalOnly => (
            HeroRightBox::SingleMetric {
                label: "源单列暴击伤害".to_owned(),
                value: format!("{:.2}", projection.critical_damage),
                color: Color::from_hex(0xFFE08C),
            },
            "原入口仅返回该暴击伤害值，下方保留实际面板暴击率。".to_owned(),
        ),
        damage::CriticalDisposition::Normal => (
            HeroRightBox::DamagePair {
                crit: format!("{:.2}", projection.critical_damage),
                expected: format!("{:.2}", projection.expected_damage),
            },
            "所列动作与当前敌人条件下的理论值，不代表实战排轴表现。".to_owned(),
        ),
    };

    let mut metrics = Vec::new();
    if team.is_some() {
        metrics.push(("伤害属性".to_owned(), projection.element.name().to_owned()));
    }
    metrics.extend(projection.display_rows());
    if matches!(
        projection.basis,
        damage::BattleBasis::Defense | damage::BattleBasis::Life
    ) {
        let basis_name = if projection.basis == damage::BattleBasis::Life {
            "生命"
        } else {
            "防御"
        };
        metrics.push((
            format!("武器节点 / 声骸{basis_name}比例"),
            format!(
                "{:.1}% / {:.1}%",
                projection.other_basis_ratio * 100.0,
                projection.echo_basis_ratio * 100.0
            ),
        ));
        metrics.push((
            format!("固定{basis_name}"),
            format!("{:.2}", projection.basis_flat),
        ));
    }

    BattleCardModel {
        badge_label: "理论伤害".to_owned(),
        accent: elem_col,
        subtitle,
        hero_right,
        unavailable_reason: None,
        unavailable_hint: None,
        entry_title: Some(projection.title.clone()),
        entry_caption: Some(caption),
        actions: projection
            .actions
            .iter()
            .map(|a| a.name().to_owned())
            .collect(),
        team_rows: team.map(|t| t.display_rows()).unwrap_or_default(),
        metrics_heading: "计算输入与乘区".to_owned(),
        metrics,
        contributions_heading: "本场景触发的增益".to_owned(),
        contributions: projection.contribution_rows(),
        notes_heading: "动作与增益假设".to_owned(),
        notes: projection.notes(),
    }
}

pub(super) fn build_healing_card_model(
    uid: &str,
    _snapshot: &CharacterSnapshot,
    entry_number: u8,
    projection: Option<&damage::HealingProjection>,
    team: Option<&damage::TeamSummary>,
    unavailable: Option<&str>,
) -> BattleCardModel {
    let accent = Color::from_hex(0x219168);
    let subtitle = format!("UID {uid}  ·  治疗条目 #{entry_number}");
    let Some(projection) = projection else {
        let reason = unavailable
            .map(|r| healing_display_explanation(r.to_owned()))
            .unwrap_or_else(|| "缺少治疗计算证据".to_owned());
        return BattleCardModel {
            badge_label: "理论治疗".to_owned(),
            accent,
            subtitle,
            hero_right: HeroRightBox::StatusPill {
                label: "暂不可用".to_owned(),
                bg: Color::rgba(220, 140, 40, 42),
                stroke: Color::rgba(235, 165, 65, 165),
                text: Color::from_hex(0xFFD58A),
            },
            unavailable_reason: Some(format!("理论治疗暂不可用：{reason}")),
            unavailable_hint: Some(
                "请核对技能、链数与装备证据；缺少缓存时使用 ww刷新全部面板。".to_owned(),
            ),
            entry_title: None,
            entry_caption: None,
            actions: Vec::new(),
            team_rows: Vec::new(),
            metrics_heading: String::new(),
            metrics: Vec::new(),
            contributions_heading: String::new(),
            contributions: Vec::new(),
            notes_heading: String::new(),
            notes: Vec::new(),
        };
    };

    let contributions = projection
        .contribution_rows()
        .into_iter()
        .map(|(k, v)| {
            let k = if k == "常态属性种子" {
                "常态属性".to_owned()
            } else {
                k
            };
            (k, healing_display_explanation(v))
        })
        .collect();
    let notes = projection
        .notes()
        .into_iter()
        .map(healing_display_explanation)
        .collect();

    BattleCardModel {
        badge_label: "理论治疗".to_owned(),
        accent,
        subtitle,
        hero_right: HeroRightBox::SingleMetric {
            label: "本次治疗量".to_owned(),
            value: format!("{:.2}", projection.healing_value),
            color: Color::from_hex(0x7CF2BC),
        },
        unavailable_reason: None,
        unavailable_hint: None,
        entry_title: Some(projection.title.clone()),
        entry_caption: Some("敌人等级、抗性与暴击属性不参与治疗公式结算。".to_owned()),
        actions: projection
            .actions
            .iter()
            .map(|a| a.name().to_owned())
            .collect(),
        team_rows: team.map(|t| t.display_rows()).unwrap_or_default(),
        metrics_heading: "治疗输入与系数".to_owned(),
        metrics: projection.display_rows(),
        contributions_heading: "本场景的来源贡献".to_owned(),
        contributions,
        notes_heading: "技能与增益假设".to_owned(),
        notes,
    }
}

pub(super) fn build_shield_card_model(
    uid: &str,
    _snapshot: &CharacterSnapshot,
    entry_number: u8,
    projection: Option<&damage::ShieldProjection>,
    team: Option<&damage::TeamSummary>,
    unavailable: Option<&str>,
) -> BattleCardModel {
    let accent = Color::from_hex(0xC6831A);
    let subtitle = format!("UID {uid}  ·  护盾条目 #{entry_number}");
    let Some(projection) = projection else {
        let reason = unavailable
            .map(|r| shield_display_explanation(r.to_owned()))
            .unwrap_or_else(|| "缺少护盾计算证据".to_owned());
        return BattleCardModel {
            badge_label: "理论护盾".to_owned(),
            accent,
            subtitle,
            hero_right: HeroRightBox::StatusPill {
                label: "暂不可用".to_owned(),
                bg: Color::rgba(220, 140, 40, 42),
                stroke: Color::rgba(235, 165, 65, 165),
                text: Color::from_hex(0xFFD58A),
            },
            unavailable_reason: Some(format!("理论护盾暂不可用：{reason}")),
            unavailable_hint: Some(
                "请核对技能、链数与装备证据；缺少缓存时使用 ww刷新全部面板。".to_owned(),
            ),
            entry_title: None,
            entry_caption: None,
            actions: Vec::new(),
            team_rows: Vec::new(),
            metrics_heading: String::new(),
            metrics: Vec::new(),
            contributions_heading: String::new(),
            contributions: Vec::new(),
            notes_heading: String::new(),
            notes: Vec::new(),
        };
    };

    let contributions = projection
        .contribution_rows()
        .into_iter()
        .map(|(k, v)| {
            let k = if k == "常态属性种子" {
                "常态属性".to_owned()
            } else {
                k
            };
            (k, shield_display_explanation(v))
        })
        .collect();
    let notes = projection
        .notes()
        .into_iter()
        .map(shield_display_explanation)
        .collect();

    BattleCardModel {
        badge_label: "理论护盾".to_owned(),
        accent,
        subtitle,
        hero_right: HeroRightBox::SingleMetric {
            label: "本次护盾量".to_owned(),
            value: format!("{:.2}", projection.shield_value),
            color: Color::from_hex(0xFFE08C),
        },
        unavailable_reason: None,
        unavailable_hint: None,
        entry_title: Some(projection.title.clone()),
        entry_caption: Some("敌人等级、抗性与暴击属性不参与护盾公式结算。".to_owned()),
        actions: projection
            .actions
            .iter()
            .map(|a| a.name().to_owned())
            .collect(),
        team_rows: team.map(|t| t.display_rows()).unwrap_or_default(),
        metrics_heading: "护盾输入与系数".to_owned(),
        metrics: projection.display_rows(),
        contributions_heading: "本场景的来源贡献".to_owned(),
        contributions,
        notes_heading: "技能与增益假设".to_owned(),
        notes,
    }
}

pub(super) fn build_locked_card_model(
    uid: &str,
    _snapshot: &CharacterSnapshot,
    entry_number: u8,
    locked: &damage::LockedProjection,
) -> BattleCardModel {
    BattleCardModel {
        badge_label: "未解锁条目".to_owned(),
        accent: Color::from_hex(0xC24358),
        subtitle: format!("UID {uid}  ·  条目 #{entry_number}"),
        hero_right: HeroRightBox::StatusPill {
            label: format!("需 {} 链解锁", locked.required_chain),
            bg: Color::rgba(208, 66, 92, 48),
            stroke: Color::rgba(242, 118, 138, 170),
            text: Color::from_hex(0xFFC2CE),
        },
        unavailable_reason: Some(format!(
            "【{}】当前 {} 链，需要 {} 链才可解锁（解锁理论值 {:.2}）。",
            locked.title, locked.confirmed_chain, locked.required_chain, locked.known_value
        )),
        unavailable_hint: Some(
            "共鸣链解锁后，使用 ww刷新全部面板 更新缓存即可重新测算。".to_owned(),
        ),
        entry_title: None,
        entry_caption: None,
        actions: Vec::new(),
        team_rows: Vec::new(),
        metrics_heading: String::new(),
        metrics: Vec::new(),
        contributions_heading: String::new(),
        contributions: Vec::new(),
        notes_heading: String::new(),
        notes: Vec::new(),
    }
}

fn healing_display_explanation(text: String) -> String {
    let text = match text.strip_prefix("常态种子：") {
        Some(note) => format!("常态属性：{note}"),
        None => text,
    };
    text.replace(
        "本治疗源入口没有套装阶段或套装终局，也不因结果类型补入治疗触发动作",
        "本条技能不额外计入套装触发效果或其他治疗触发效果",
    )
    .replace(
        "已按白芷单人原动作、追加事件与首次有效返回核对；常态谐振不重复添加，非治疗乘区贡献保留来源",
        "按所列动作触发；常态已计入的增益不重复添加，不影响治疗的属性仅显示来源",
    )
    .replace("条件伤害缺少唯一明确的所需技能等级", "此治疗条目缺少明确的所需技能等级")
    .replace("该角色没有所选伤害序号", "该角色没有所选治疗序号")
    .replace("首次有效hook后停止分派", "仅计入首次满足条件的动作")
    .replace("白芷治疗不执行套装phase", "本条技能不额外计入套装触发效果")
    .replace(
        "治疗按生命基础、固定值、生命比例和源共享加成计算；不使用暴击、敌防或抗性乘区",
        "治疗按生命、技能固定值与比例、原规则的共享加成计算；暴击和敌人属性不影响治疗量",
    )
}

fn shield_display_explanation(text: String) -> String {
    let text = match text.strip_prefix("常态种子：") {
        Some(note) => format!("常态属性：{note}"),
        None => text,
    };
    text.replace(
        "本护盾源入口没有套装阶段或套装终局，不因输出为护盾自动设置获得护盾触发条件，也不补入动作",
        "本条技能不额外计入套装触发效果或其他获得护盾的触发效果",
    )
    .replace(
        "条件伤害缺少唯一明确的所需技能等级",
        "此护盾条目缺少明确的所需技能等级",
    )
    .replace("该角色没有所选伤害序号", "该角色没有所选护盾序号")
    .replace("首次有效hook后停止分派", "仅计入首次满足条件的动作")
    .replace(
        "护盾按防御比例、固定值、描述比例及源共享加成计算，不使用暴击、敌防或抗性或伤害乘区",
        "护盾按防御、技能固定值与比例、原规则的共享加成计算；暴击和敌人属性不影响护盾量",
    )
}

pub(super) struct MetricRowLayout {
    pub(super) label: String,
    pub(super) value_lines: Vec<String>,
    pub(super) full_width: bool,
    pub(super) height: f32,
}

fn layout_metric_rows(
    fonts: &FontBook,
    rows: &[(String, String)],
    inner_w: f32,
) -> (Vec<MetricRowLayout>, f32) {
    let half_w = (inner_w - 10.0) * 0.5;
    let label_style = TextStyle::new(13.2, Color::from_hex(0x526078)).weight(FontWeight::Medium);
    let val_style = TextStyle::new(13.6, Color::from_hex(0x182338))
        .family(NUM_FONT_FAMILY)
        .weight(FontWeight::Bold);

    let mut out = Vec::with_capacity(rows.len());
    for (k, v) in rows {
        let kw = fonts.measure_fast(k, &label_style).width;
        let vw = fonts.measure_fast(v, &val_style).width;
        // 长技能倍率公式或长说明自动独占一整行，杜绝数字被挤压折断
        let full_width = kw + vw + 34.0 > half_w;
        let val_lines = if full_width {
            let max_vw = (inner_w - kw - 36.0).max(200.0);
            if vw <= max_vw {
                vec![v.clone()]
            } else {
                wrap_plain(fonts, v, 13.4, inner_w - 28.0)
            }
        } else {
            vec![v.clone()]
        };
        let height = if full_width && val_lines.len() > 1 {
            28.0 + val_lines.len() as f32 * 20.0 + 6.0
        } else {
            34.0
        };
        out.push(MetricRowLayout {
            label: k.clone(),
            value_lines: val_lines,
            full_width,
            height,
        });
    }

    // 测算 2 列流式总高度（连续半宽项成对并排，全宽项独占一行）
    let mut total_h = 0.0_f32;
    let mut i = 0usize;
    while i < out.len() {
        if out[i].full_width {
            total_h += out[i].height + 7.0;
            i += 1;
        } else if i + 1 < out.len() && !out[i + 1].full_width {
            total_h += out[i].height.max(out[i + 1].height) + 7.0;
            i += 2;
        } else {
            total_h += out[i].height + 7.0;
            i += 1;
        }
    }
    (out, (total_h - 7.0).max(0.0))
}

pub(super) fn draw_battle_card_canvas(
    model: &BattleCardModel,
    snapshot: &CharacterSnapshot,
    avatar: Option<&Image>,
) -> Result<Canvas> {
    let fonts = wuwann_font_book();
    let role = &snapshot.detail.role;
    let palette = ElementPalette::for_attribute(role.attribute_id);
    let hero_h = 136.0;
    let inner_w = CONTENT_W - 28.0;

    if let Some(reason) = &model.unavailable_reason {
        let lines = wrap_plain(fonts, reason, 14.5, CONTENT_W - 44.0);
        let warn_h = 62.0 + lines.len() as f32 * 22.0 + 36.0;
        let footer_y = TOP_Y + hero_h + SECTION_GAP + warn_h + 12.0;
        let canvas_h = (footer_y + 44.0).ceil() as u32;
        let mut canvas = Canvas::new(CARD_W, canvas_h, palette.bg_mid)
            .map_err(|e| anyhow!("创建伤害画布失败: {e}"))?;
        draw_atmospheric_background(&mut canvas, &palette);
        draw_char_hero(
            &mut canvas,
            fonts,
            Rect::new(MARGIN_X, TOP_Y, CONTENT_W, hero_h),
            role,
            avatar,
            &model.badge_label,
            model.accent,
            &model.subtitle,
            model.hero_right.clone(),
        );
        draw_warning_panel(
            &mut canvas,
            fonts,
            Rect::new(MARGIN_X, TOP_Y + hero_h + SECTION_GAP, CONTENT_W, warn_h),
            &lines,
            model.unavailable_hint.as_deref().unwrap_or(""),
        );
        draw_nuono_footer(&mut canvas, &palette, MARGIN_X, footer_y, CONTENT_W);
        return Ok(canvas);
    }

    // 测算条目头卡（标题 + 动作流 + 队伍）
    let entry_title_lines = model
        .entry_title
        .as_deref()
        .map(|t| wrap_plain(fonts, t, 18.0, inner_w - 24.0))
        .unwrap_or_default();
    let action_rows = layout_action_pills(fonts, &model.actions, inner_w - 16.0);
    let (team_layout, team_h) = layout_metric_rows(fonts, &model.team_rows, inner_w);

    let mut summary_body_h = 12.0 + entry_title_lines.len().max(1) as f32 * 25.0;
    if model.entry_caption.is_some() {
        summary_body_h += 22.0;
    }
    if !action_rows.is_empty() {
        summary_body_h += 10.0 + action_rows.len() as f32 * 30.0;
    }
    if !model.team_rows.is_empty() {
        summary_body_h += 14.0 + 24.0 + team_h;
    }
    summary_body_h += 14.0;

    // 测算核心乘区板块
    let (metric_layout, metric_grid_h) = layout_metric_rows(fonts, &model.metrics, inner_w);
    let metric_sec_h = if model.metrics.is_empty() {
        0.0
    } else {
        46.0 + 12.0 + metric_grid_h + 14.0
    };

    // 测算增益来源板块
    let contrib_wrapped: Vec<(String, Vec<Vec<StyledSpan>>)> = model
        .contributions
        .iter()
        .map(|(k, v)| {
            let spans = highlight_buff_spans(v, model.accent);
            let lines = wrap_styled_spans(fonts, &spans, 13.4, inner_w - 30.0);
            (k.clone(), lines)
        })
        .collect();
    let contrib_sec_h = if contrib_wrapped.is_empty() {
        0.0
    } else {
        let mut h = 46.0 + 12.0;
        for (_, lines) in &contrib_wrapped {
            h += 24.0 + lines.len() as f32 * 20.0 + 12.0 + 8.0;
        }
        h + 6.0
    };

    // 测算说明与假设板块
    let note_wrapped: Vec<Vec<Vec<StyledSpan>>> = model
        .notes
        .iter()
        .map(|n| {
            let spans = highlight_buff_spans(n, Color::from_hex(0x3255A8));
            wrap_styled_spans(fonts, &spans, 12.8, inner_w - 28.0)
        })
        .collect();
    let notes_sec_h = if note_wrapped.is_empty() {
        0.0
    } else {
        let mut h = 42.0 + 10.0;
        for lines in &note_wrapped {
            h += lines.len() as f32 * 19.5 + 5.0;
        }
        h + 10.0
    };

    let mut total_h = TOP_Y + hero_h + SECTION_GAP + summary_body_h;
    if metric_sec_h > 0.0 {
        total_h += SECTION_GAP + metric_sec_h;
    }
    if contrib_sec_h > 0.0 {
        total_h += SECTION_GAP + contrib_sec_h;
    }
    if notes_sec_h > 0.0 {
        total_h += SECTION_GAP + notes_sec_h;
    }
    let footer_y = total_h + 10.0;
    let canvas_h = (footer_y + 44.0).ceil() as u32;
    ensure!(canvas_h <= MAX_CARD_HEIGHT, "角色伤害图超出高度上限");

    let mut canvas = Canvas::new(CARD_W, canvas_h, palette.bg_mid)
        .map_err(|e| anyhow!("创建伤害画布失败: {e}"))?;
    draw_atmospheric_background(&mut canvas, &palette);

    let hero_rect = Rect::new(MARGIN_X, TOP_Y, CONTENT_W, hero_h);
    draw_char_hero(
        &mut canvas,
        fonts,
        hero_rect,
        role,
        avatar,
        &model.badge_label,
        model.accent,
        &model.subtitle,
        model.hero_right.clone(),
    );

    let mut y = hero_rect.bottom() + SECTION_GAP;

    // 1. 条目与动作流 + 配队卡片
    let sum_rect = Rect::new(MARGIN_X, y, CONTENT_W, summary_body_h);
    canvas.fill_rounded_rect(sum_rect, Radius::uniform(18.0), Color::WHITE);
    canvas.stroke_rounded_rect(
        sum_rect,
        Radius::uniform(18.0),
        Stroke::new(1.1, Color::from_hex(0xDCE2EE)),
    );
    let ix = sum_rect.x + 14.0;
    let mut sy = sum_rect.y + 12.0;
    for line in &entry_title_lines {
        canvas.draw_text_fast(
            fonts,
            line,
            ix + 4.0,
            sy,
            &TextStyle::new(18.0, Color::from_hex(0x162136))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftTop),
        );
        sy += 25.0;
    }
    if let Some(cap) = &model.entry_caption {
        canvas.draw_text_fast(
            fonts,
            cap,
            ix + 4.0,
            sy + 2.0,
            &TextStyle::new(12.2, Color::from_hex(0x7B869E))
                .weight(FontWeight::Medium)
                .anchor(TextAnchor::LeftTop),
        );
        sy += 22.0;
    }
    if !action_rows.is_empty() {
        sy += 10.0;
        draw_action_pills(&mut canvas, fonts, &action_rows, ix + 4.0, sy, model.accent);
        sy += action_rows.len() as f32 * 30.0;
    }
    if !model.team_rows.is_empty() {
        sy += 14.0;
        canvas.fill_rect(
            Rect::new(ix, sy - 6.0, inner_w, 1.0),
            Color::from_hex(0xE8EDF5),
        );
        canvas.draw_text_fast(
            fonts,
            "理论队伍",
            ix + 4.0,
            sy + 4.0,
            &TextStyle::new(13.0, Color::from_hex(0x4F5E78))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftTop),
        );
        draw_metric_rows(&mut canvas, fonts, &team_layout, ix, sy + 24.0, inner_w);
    }
    y = sum_rect.bottom() + SECTION_GAP;

    // 2. 计算输入与乘区
    if metric_sec_h > 0.0 {
        let mr = Rect::new(MARGIN_X, y, CONTENT_W, metric_sec_h);
        draw_section_shell(
            &mut canvas,
            fonts,
            mr,
            &model.metrics_heading,
            "",
            model.accent,
        );
        draw_metric_rows(
            &mut canvas,
            fonts,
            &metric_layout,
            ix,
            mr.y + 46.0 + 12.0,
            inner_w,
        );
        y = mr.bottom() + SECTION_GAP;
    }

    // 3. 触发增益来源
    if contrib_sec_h > 0.0 {
        let cr = Rect::new(MARGIN_X, y, CONTENT_W, contrib_sec_h);
        draw_section_shell(
            &mut canvas,
            fonts,
            cr,
            &model.contributions_heading,
            "",
            Color::from_hex(0xB87E1A),
        );
        let mut cy = cr.y + 46.0 + 12.0;
        for (source, lines) in &contrib_wrapped {
            let bh = 24.0 + lines.len() as f32 * 20.0 + 12.0;
            let br = Rect::new(ix, cy, inner_w, bh);
            canvas.fill_rounded_rect(br, Radius::uniform(10.0), Color::from_hex(0xFAFBFD));
            canvas.stroke_rounded_rect(
                br,
                Radius::uniform(10.0),
                Stroke::new(0.9, Color::from_hex(0xE4E9F3)),
            );
            canvas.fill_rounded_rect(
                Rect::new(br.x, br.y + 8.0, 3.5, br.height - 16.0),
                Radius::uniform(1.75),
                model.accent,
            );
            canvas.draw_text_fast(
                fonts,
                source,
                br.x + 14.0,
                br.y + 9.0,
                &TextStyle::new(13.2, Color::from_hex(0x1B263B))
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::LeftTop),
            );
            let mut ly = br.y + 28.0;
            for line in lines {
                let mut x = br.x + 14.0;
                for span in line {
                    let st = TextStyle::new(13.4, span.color)
                        .weight(if span.bold {
                            FontWeight::Bold
                        } else {
                            FontWeight::Medium
                        })
                        .anchor(TextAnchor::LeftTop);
                    canvas.draw_text_fast(fonts, &span.text, x, ly, &st);
                    x += fonts.measure_fast(&span.text, &st).width;
                }
                ly += 20.0;
            }
            cy += bh + 8.0;
        }
        y = cr.bottom() + SECTION_GAP;
    }

    // 4. 动作与增益假设
    if notes_sec_h > 0.0 {
        let nr = Rect::new(MARGIN_X, y, CONTENT_W, notes_sec_h);
        canvas.fill_rounded_rect(nr, Radius::uniform(16.0), Color::from_hex(0xF7F9FC));
        canvas.stroke_rounded_rect(
            nr,
            Radius::uniform(16.0),
            Stroke::new(1.0, Color::from_hex(0xE1E7F0)),
        );
        canvas.draw_text_fast(
            fonts,
            &model.notes_heading,
            ix + 2.0,
            nr.y + 14.0,
            &TextStyle::new(14.0, Color::from_hex(0x4C5B76))
                .weight(FontWeight::Bold)
                .anchor(TextAnchor::LeftTop),
        );
        let mut ny = nr.y + 40.0;
        for lines in &note_wrapped {
            canvas.fill_rounded_rect(
                Rect::new(ix + 4.0, ny + 6.0, 5.0, 5.0),
                Radius::uniform(2.5),
                Color::from_hex(0x8D9BB5),
            );
            for line in lines {
                let mut x = ix + 16.0;
                for span in line {
                    let st = TextStyle::new(12.8, span.color)
                        .weight(if span.bold {
                            FontWeight::Bold
                        } else {
                            FontWeight::Medium
                        })
                        .anchor(TextAnchor::LeftTop);
                    canvas.draw_text_fast(fonts, &span.text, x, ny, &st);
                    x += fonts.measure_fast(&span.text, &st).width;
                }
                ny += 19.5;
            }
            ny += 5.0;
        }
    }

    draw_nuono_footer(&mut canvas, &palette, MARGIN_X, footer_y, CONTENT_W);
    Ok(canvas)
}

/// 组合 / 分段伤害高定分页画册（替代旧版 `ReportDocument` 纯文本分页）。
pub(super) fn render_combined_outcome_pages(
    uid: &str,
    snapshot: &CharacterSnapshot,
    battle: &damage::OutcomeBattleProjection,
    avatar: Option<&Image>,
    output: &ImageOutputSettings,
) -> Result<Vec<Vec<u8>>> {
    let fonts = wuwann_font_book();
    let role = &snapshot.detail.role;
    let palette = ElementPalette::for_attribute(role.attribute_id);
    let elem_col = element_color(Some(role.attribute_id), role.attribute_name.as_deref());

    let (badge, entry_num, title, hero_right, explanation, components, notes) =
        match &battle.outcome {
            damage::BattleOutcome::CombinedDamage(value) => {
                let exp = match value.aggregation {
                    damage::DamageAggregation::ComponentIntegerSum => {
                        "各段独立计算，逐段按来源格式保留整数后相加。"
                    }
                    damage::DamageAggregation::RawSumThenInteger => {
                        "先汇总各段浮点原值再取整显示，逐段显示值之和可能存在 ±1 舍入差。"
                    }
                };
                (
                    "组合伤害",
                    value.entry_number,
                    value.title.as_str(),
                    HeroRightBox::DamagePair {
                        crit: format!("{:.0}", value.critical_damage),
                        expected: format!("{:.0}", value.expected_damage),
                    },
                    exp,
                    value.components.as_slice(),
                    value.notes(),
                )
            }
            damage::BattleOutcome::SplitDamage(value) => {
                let crit = value
                    .components
                    .iter()
                    .map(|p| format!("{:.0}", p.critical_damage))
                    .collect::<Vec<_>>()
                    .join(" + ");
                let exp_v = value
                    .components
                    .iter()
                    .map(|p| format!("{:.0}", p.expected_damage))
                    .collect::<Vec<_>>()
                    .join(" + ");
                (
                    "分段伤害",
                    value.entry_number,
                    value.title.as_str(),
                    HeroRightBox::DamagePair {
                        crit,
                        expected: exp_v,
                    },
                    "原规则按独立条件分段结算，下方保留每一段的完整明细。",
                    value.components.as_slice(),
                    value.notes(),
                )
            }
            _ => anyhow::bail!("非组合或分段伤害条目"),
        };

    // 将分段拆为每页不超过 6 段的清晰卡片（单页高度绝不溢出）
    const PER_PAGE: usize = 6;
    let chunks: Vec<&[damage::DamageProjection]> = components.chunks(PER_PAGE).collect();
    let total_pages = chunks.len().max(1);
    ensure!(total_pages <= 16, "组合伤害明细超过 16 页限制");

    let mut pages_bytes = Vec::with_capacity(total_pages);
    let mut total_bytes = 0usize;
    let inner_w = CONTENT_W - 28.0;

    for (page_idx, chunk) in chunks.iter().enumerate() {
        let hero_h = 136.0;
        let is_first = page_idx == 0;
        let team_rows = if is_first {
            battle.team.display_rows()
        } else {
            Vec::new()
        };
        let (team_layout, team_h) = layout_metric_rows(fonts, &team_rows, inner_w);
        let meta_h = if is_first {
            let mut h = 58.0;
            if !team_rows.is_empty() {
                h += 24.0 + team_h + 12.0;
            }
            h
        } else {
            0.0
        };

        // 测算本页各分段卡片高度
        let mut comp_layouts = Vec::with_capacity(chunk.len());
        let mut comps_h = 46.0 + 12.0;
        for comp in *chunk {
            let (ml, mh) = layout_metric_rows(fonts, &comp.display_rows(), inner_w - 20.0);
            let ch = 46.0 + mh + 16.0;
            comps_h += ch + 10.0;
            comp_layouts.push((ml, ch));
        }
        comps_h += 6.0;

        let is_last = page_idx + 1 == total_pages;
        let note_wrapped: Vec<Vec<Vec<StyledSpan>>> = if is_last {
            notes
                .iter()
                .map(|n| {
                    let sp = highlight_buff_spans(n, Color::from_hex(0x3255A8));
                    wrap_styled_spans(fonts, &sp, 12.8, inner_w - 28.0)
                })
                .collect()
        } else {
            Vec::new()
        };
        let notes_h = if note_wrapped.is_empty() {
            0.0
        } else {
            let mut h = 40.0;
            for l in &note_wrapped {
                h += l.len() as f32 * 19.5 + 5.0;
            }
            h + 10.0
        };

        let mut total_h = TOP_Y + hero_h;
        if meta_h > 0.0 {
            total_h += SECTION_GAP + meta_h;
        }
        total_h += SECTION_GAP + comps_h;
        if notes_h > 0.0 {
            total_h += SECTION_GAP + notes_h;
        }
        let footer_y = total_h + 10.0;
        let canvas_h = (footer_y + 44.0).ceil() as u32;
        ensure!(canvas_h <= MAX_CARD_HEIGHT, "组合伤害单页超出高度上限");

        let mut canvas = Canvas::new(CARD_W, canvas_h, palette.bg_mid)
            .map_err(|e| anyhow!("创建组合伤害画布失败: {e}"))?;
        draw_atmospheric_background(&mut canvas, &palette);

        let sub = if total_pages > 1 {
            format!(
                "UID {uid}  ·  条目 #{entry_num}  ·  第 {}/{total_pages} 页",
                page_idx + 1
            )
        } else {
            format!("UID {uid}  ·  条目 #{entry_num}")
        };
        draw_char_hero(
            &mut canvas,
            fonts,
            Rect::new(MARGIN_X, TOP_Y, CONTENT_W, hero_h),
            role,
            avatar,
            badge,
            elem_col,
            &sub,
            hero_right.clone(),
        );

        let mut y = TOP_Y + hero_h + SECTION_GAP;
        let ix = MARGIN_X + 14.0;

        if meta_h > 0.0 {
            let mr = Rect::new(MARGIN_X, y, CONTENT_W, meta_h);
            canvas.fill_rounded_rect(mr, Radius::uniform(16.0), Color::WHITE);
            canvas.stroke_rounded_rect(
                mr,
                Radius::uniform(16.0),
                Stroke::new(1.0, Color::from_hex(0xDCE2EE)),
            );
            canvas.draw_text_fast(
                fonts,
                title,
                ix + 2.0,
                mr.y + 12.0,
                &TextStyle::new(17.5, Color::from_hex(0x162136))
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::LeftTop),
            );
            canvas.draw_text_fast(
                fonts,
                explanation,
                ix + 2.0,
                mr.y + 36.0,
                &TextStyle::new(12.2, Color::from_hex(0x74809A))
                    .weight(FontWeight::Medium)
                    .anchor(TextAnchor::LeftTop),
            );
            if !team_rows.is_empty() {
                draw_metric_rows(&mut canvas, fonts, &team_layout, ix, mr.y + 62.0, inner_w);
            }
            y = mr.bottom() + SECTION_GAP;
        }

        let cr = Rect::new(MARGIN_X, y, CONTENT_W, comps_h);
        draw_section_shell(
            &mut canvas,
            fonts,
            cr,
            &format!("分段伤害明细（共 {} 段）", components.len()),
            "",
            elem_col,
        );
        let mut cy = cr.y + 46.0 + 12.0;
        let base_idx = page_idx * PER_PAGE;
        for (ci, (comp, (ml, ch))) in chunk.iter().zip(comp_layouts.iter()).enumerate() {
            let br = Rect::new(ix, cy, inner_w, *ch);
            canvas.fill_rounded_rect(br, Radius::uniform(12.0), Color::from_hex(0xFAFBFD));
            canvas.stroke_rounded_rect(
                br,
                Radius::uniform(12.0),
                Stroke::new(1.0, Color::from_hex(0xDFE6F2)),
            );

            // 分段顶栏：序号 + 标题 + 右侧暴击/期望值
            let nb = Rect::new(br.x + 10.0, br.y + 10.0, 28.0, 22.0);
            canvas.fill_rounded_rect(nb, Radius::uniform(6.0), elem_col);
            canvas.draw_text_fast(
                fonts,
                &format!("{:02}", base_idx + ci + 1),
                nb.x + 14.0,
                nb.y + 11.0,
                &TextStyle::new(11.5, Color::WHITE)
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::Center),
            );
            canvas.draw_text_fast(
                fonts,
                &comp.title,
                nb.right() + 10.0,
                nb.y + 11.0,
                &TextStyle::new(14.5, Color::from_hex(0x182338))
                    .weight(FontWeight::Bold)
                    .max_width(inner_w - 280.0)
                    .overflow(TextOverflow::Ellipsis { max_lines: 1 })
                    .anchor(TextAnchor::LeftCenter),
            );
            canvas.draw_text_fast(
                fonts,
                &format!(
                    "暴击 {:.0}  ·  期望 {:.0}",
                    comp.critical_damage, comp.expected_damage
                ),
                br.right() - 12.0,
                nb.y + 11.0,
                &TextStyle::new(13.8, Color::from_hex(0x9E6710))
                    .family(NUM_FONT_FAMILY)
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::RightCenter),
            );

            draw_metric_rows(
                &mut canvas,
                fonts,
                ml,
                br.x + 10.0,
                br.y + 42.0,
                inner_w - 20.0,
            );
            cy += *ch + 10.0;
        }
        y = cr.bottom() + SECTION_GAP;

        if notes_h > 0.0 {
            let nr = Rect::new(MARGIN_X, y, CONTENT_W, notes_h);
            canvas.fill_rounded_rect(nr, Radius::uniform(14.0), Color::from_hex(0xF7F9FC));
            canvas.stroke_rounded_rect(
                nr,
                Radius::uniform(14.0),
                Stroke::new(1.0, Color::from_hex(0xE1E7F0)),
            );
            canvas.draw_text_fast(
                fonts,
                "动作与增益假设",
                ix + 2.0,
                nr.y + 12.0,
                &TextStyle::new(13.5, Color::from_hex(0x4C5B76))
                    .weight(FontWeight::Bold)
                    .anchor(TextAnchor::LeftTop),
            );
            let mut ny = nr.y + 36.0;
            for lines in &note_wrapped {
                for line in lines {
                    let mut x = ix + 10.0;
                    for span in line {
                        let st = TextStyle::new(12.8, span.color)
                            .weight(if span.bold {
                                FontWeight::Bold
                            } else {
                                FontWeight::Medium
                            })
                            .anchor(TextAnchor::LeftTop);
                        canvas.draw_text_fast(fonts, &span.text, x, ny, &st);
                        x += fonts.measure_fast(&span.text, &st).width;
                    }
                    ny += 19.5;
                }
                ny += 5.0;
            }
        }

        draw_nuono_footer(&mut canvas, &palette, MARGIN_X, footer_y, CONTENT_W);
        let bytes = encode_canvas_with_output(canvas, output)?;
        total_bytes = total_bytes
            .checked_add(bytes.len())
            .ok_or_else(|| anyhow!("组合伤害图片总字节数超出范围"))?;
        ensure!(
            total_bytes <= 32 * 1024 * 1024,
            "组合伤害图片合计超过 32 MiB 限制"
        );
        pages_bytes.push(bytes);
    }

    Ok(pages_bytes)
}

// ---------------------------------------------------------------------------
// 通用高定组件（Hero、分区外壳、动作流胶囊、2 列参数格、警告面板）
