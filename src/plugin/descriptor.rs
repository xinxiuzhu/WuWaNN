//! 鸣潮插件静态元数据声明：包含配置项、受管密钥、只读数据表策略与订阅主题。

use nuono_host_ext::{
    DatabaseColumnPolicy, DatabaseTablePolicy, PluginDescriptorHostExt, PluginRole,
    storage_manifest::{AccountMergePolicy, AccountReference, PluginStorageDeclaration},
};
use nuono_plugin::{
    PluginConfigField, SubscriptionTargetKind, SubscriptionTopicSpec, prelude::*,
};

use crate::database::{TOPIC_ANNOUNCEMENT, TOPIC_MASTER, TOPIC_STAMINA};

pub(super) const PLUGIN_ID: &str = "wuwann";

const DATABASE_TABLES: &[&str] = &[
    "wuwa_bindings",
    "wuwa_characters",
    "wuwa_character_echoes",
    "wuwa_gacha_records",
    "wuwa_rankings",
    "wuwa_group_members",
    "wuwa_artworks",
];

pub(super) fn describe() -> PluginDescriptor {
    let storage = storage_declaration().expect("wuwann 静态存储清单必然合法");
    PluginDescriptor::new(
        PLUGIN_ID,
        env!("CARGO_PKG_VERSION"),
        "鸣潮角色查询、面板、抽卡记录、公告、Wiki 与体力提醒插件（账号与限流委托给 kurohead）",
    )
    .display_name("WuWaNN")
    .prefix(["ww"])
    .help(
        PluginHelp::new("帮助")
            .summary("鸣潮角色面板、抽卡分析、深塔战绩与体力提醒")
            .category("游戏"),
    )
    .optional_dependencies([crate::integrations::kuro::KUROHEAD_PLUGIN_ID])
    .config_fields(config_fields())
    .migrations(crate::database::migrations_for_backends())
    .database_tables(DATABASE_TABLES.iter().copied())
    .subscription_topic(
        SubscriptionTopicSpec::group_toggle(
            TOPIC_ANNOUNCEMENT,
            "鸣潮官方公告推送",
            "自动检测鸣潮官方新公告并渲染长图推送至本群",
        )
        .schedule_hint("每 10 分钟自动巡检，发现新公告即时推送"),
    )
    .subscription_topic(
        SubscriptionTopicSpec::personal_subject(
            TOPIC_STAMINA,
            "鸣潮体力满溢提醒",
            "按设定阈值与催命间隔巡检已登录鸣潮角色体力并推送提醒",
        )
        .schedule_hint("按预计满体时间动态调度巡检"),
    )
    .subscription_topic(
        SubscriptionTopicSpec::group_toggle(
            TOPIC_MASTER,
            "鸣潮管理员异常通知",
            "管理员私聊接收库街区接口异常统计与凭据清理维护通知",
        )
        .supported_targets([SubscriptionTargetKind::Private])
        .schedule_hint("同类异常按 5 分钟窗口合并推送"),
    )
    .host_extensions(|ext| {
        ext.plugin_role(PluginRole::Feature)
            .account_merge(crate::database::identity_participant::merge())
            .database_management(database_management())
            .storage_declaration(storage)
    })
}

fn database_management() -> Vec<DatabaseTablePolicy> {
    // 写操作走业务接口，确保版本校验与数据一致性；通用管理仅暴露声明列的只读视图。
    [
        (
            "wuwa_bindings",
            vec![
                "id",
                "owner_user_id",
                "server_id",
                "game_uid",
                "kuro_account_id",
                "is_default",
                "verified",
                "created_at",
                "updated_at",
            ],
        ),
        (
            "wuwa_characters",
            vec![
                "binding_id",
                "character_id",
                "role_name",
                "star_level",
                "roster_level",
                "panel_level",
                "chain_unlocked",
                "weapon_id",
                "weapon_name",
                "weapon_level",
                "weapon_reson_level",
                "echo_cost",
                "roster_revision",
                "panel_revision",
                "panel_source",
                "panel_checked_at",
            ],
        ),
        (
            "wuwa_character_echoes",
            vec![
                "binding_id",
                "character_id",
                "slot",
                "phantom_id",
                "echo_name",
                "echo_cost",
                "echo_quality",
                "echo_level",
                "fetter_group_id",
                "fetter_name",
                "main1_name",
                "main1_value",
                "main2_name",
                "main2_value",
            ],
        ),
        (
            "wuwa_rankings",
            vec![
                "id",
                "binding_id",
                "kind",
                "period",
                "region",
                "record_key",
                "revision",
                "score",
                "score_text",
                "observed_at",
                "submitted_at",
                "source_kind",
            ],
        ),
        (
            "wuwa_gacha_records",
            vec![
                "id",
                "binding_id",
                "sequence",
                "pool_id",
                "position",
                "resource_id",
                "quality_level",
                "resource_type",
                "name",
                "item_count",
                "pulled_at",
                "source",
                "deleted",
                "created_at",
                "updated_at",
            ],
        ),
        (
            "wuwa_group_members",
            vec![
                "id",
                "group_id",
                "binding_id",
                "enabled",
                "revision",
                "created_at",
                "updated_at",
            ],
        ),
        (
            "wuwa_artworks",
            vec![
                "id",
                "kind",
                "character_id",
                "blob_sha256",
                "bytes",
                "width",
                "height",
                "media_type",
                "enabled",
                "revision",
                "created_at",
                "updated_at",
            ],
        ),
    ]
    .into_iter()
    .map(|(table, columns)| {
        DatabaseTablePolicy::read(
            table,
            columns
                .into_iter()
                .map(DatabaseColumnPolicy::read)
                .collect(),
        )
    })
    .collect()
}

fn storage_declaration() -> NuonoResult<PluginStorageDeclaration> {
    let mut declaration = PluginStorageDeclaration::from_migrations(
        PLUGIN_ID,
        crate::database::migrations_for_backends(),
    )?;
    let manifest = &mut declaration.manifest;
    manifest.table_prefix = "wuwa_".into();
    manifest.account_references = vec![AccountReference {
        table: "wuwa_bindings".into(),
        column: "owner_user_id".into(),
        merge_policy: AccountMergePolicy::FollowAccount,
    }];
    manifest.merge_participant_version = Some(1);
    Ok(declaration)
}

fn config_fields() -> Vec<PluginConfigField> {
    let mut fields = vec![
        // ── 排行服务 ──
        PluginConfigField::text(
            "rank_base_url",
            "排行统计服务地址",
            "全服排行、公开持有率与出场率的远端服务地址（留空则停用远端排行，群内本地排行不受影响）",
            "",
        )
        .with_placeholder("留空停用远端全服排行，群榜仍可用本地缓存")
        .with_hint("留空则停用远端全服排行，群榜仍可用本地缓存")
        .with_section("排行服务")
        .with_order(10),
        PluginConfigField::password(
            "rank_service_token",
            "排行服务 Token",
            "访问远端全服排行与上传接口所需的访问令牌；留空保存不覆盖已保存的令牌",
        )
        .with_placeholder("填写全服排行服务 Token（可选）")
        .with_hint("密码框加密保存；未部署远端排行服务可留空")
        .with_section("排行服务")
        .with_order(20),
        // ── 出图与面板 ──
        PluginConfigField::select(
            crate::graphics::CONFIG_IMAGE_OUTPUT_FORMAT,
            "出图格式",
            "控制鸣潮插件渲染卡片的编码格式；选择「跟随框架」时沿用系统设置 → 常规设置中的全局图片输出配置，修改后即时生效",
            "follow",
            vec![
                ("跟随框架（默认）", "follow").into(),
                ("PNG（无损）", "png").into(),
                ("JPEG（压缩）", "jpeg").into(),
            ],
        )
        .with_hint("默认跟随框架常规设置，也可单独指定本插件出图格式")
        .with_section("出图与面板")
        .with_order(10),
        PluginConfigField::number(
            crate::graphics::CONFIG_IMAGE_JPEG_QUALITY,
            "JPEG 压缩质量",
            "仅在「出图格式」选择 JPEG 时生效；数值越高画面细节越清晰、文件体积越大，推荐 80-90，修改后即时生效",
            i64::from(crate::graphics::DEFAULT_PLUGIN_JPEG_QUALITY),
        )
        .with_min(1)
        .with_max(100)
        .with_visible_when(crate::graphics::CONFIG_IMAGE_OUTPUT_FORMAT, "jpeg")
        .with_hint("1-100，推荐 80-90，数值越高越清晰")
        .with_section("出图与面板")
        .with_order(15),
        PluginConfigField::boolean(
            "panel_auto_refresh",
            "角色面板自动刷新",
            "查看本人国服单角色面板时尝试刷新；遵守单角色冷却间隔，刷新失败时自动保留已保存面板",
            true,
        )
        .with_hint("查看本人国服单角色面板时自动尝试刷新")
        .with_section("出图与面板")
        .with_order(20),
        PluginConfigField::boolean(
            "at_check",
            "允许 @ 提及他人查询",
            "允许在群聊中通过 @ 提及查询对方默认 UID 的战绩与展柜；关闭后仅支持直接填写 UID 走公开访客接口",
            true,
        )
        .with_hint("总开关：控制是否允许通过 @他人 查询")
        .with_section("出图与面板")
        .with_order(30),
        PluginConfigField::select(
            crate::database::CONFIG_AT_DELEGATE_MODE,
            "@他人 代查完整战绩",
            "控制 @ 已绑定群友时是否使用对方登录会话拉取完整战绩与展柜（矩阵/深塔/海墟/全息/探索/皮肤/打牌/账号卡片）；体力与抽卡记录等私人数据始终禁止代查",
            "allow_opt_out",
            vec![
                ("默认允许（个人可关）", "allow_opt_out").into(),
                ("默认关闭（需个人开启）", "deny_opt_in").into(),
                ("关闭（仅公开访客）", "off").into(),
            ],
        )
        .with_visible_when("at_check", true)
        .with_hint("群友可随时发送 ww允许被查 / ww禁止被查 单独设置个人隐私偏好")
        .with_section("出图与面板")
        .with_order(32),
        PluginConfigField::number(
            "panel_refresh_single_seconds",
            "单角色刷新冷却",
            "查询单角色面板自动刷新时的冷却秒数；默认 0 表示每次查询直接请求库街区实时刷新，修改即时生效",
            0,
        )
        .with_min(0)
        .with_max(86400)
        .with_unit("秒")
        .with_hint("0 表示关闭冷却（推荐），修改即时生效")
        .with_section("出图与面板")
        .with_order(40),
        PluginConfigField::number(
            "panel_refresh_all_seconds",
            "全量面板刷新冷却",
            "手动执行 ww刷新全部面板 成功后的等待秒数（登录后自动刷新不计入冷却）；0 关闭冷却，修改即时生效",
            300,
        )
        .with_min(0)
        .with_max(86400)
        .with_unit("秒")
        .with_hint("默认 300 秒，0 表示关闭冷却")
        .with_section("出图与面板")
        .with_order(50),
        PluginConfigField::boolean(
            "pcap_enabled",
            "国际服抓包（PCAP）导入",
            "允许用户通过一次性网页链接或私聊发送 .pcap 抓包文件导入国际服全角色面板",
            true,
        )
        .with_hint("支持一次性网页上传或私聊发送 .pcap 导入国际服面板")
        .with_section("出图与面板")
        .with_order(60),
        // ── 推送与提醒 ──
        PluginConfigField::boolean(
            "stamina_push_enabled",
            "体力满溢提醒",
            "允许用户订阅体力满溢提醒；关闭后暂停发送，保留用户已保存的阈值与订阅设置",
            true,
        )
        .with_hint("关闭后暂停推送，保留用户已保存的订阅与阈值")
        .with_section("推送与提醒")
        .with_order(10),
        PluginConfigField::boolean(
            "announcement_push_enabled",
            "官方公告自动推送",
            "允许群管理订阅官方公告；关闭后暂停发送，保留群订阅与重试记录",
            true,
        )
        .with_hint("允许群管理订阅公告；关闭后暂停推送但保留订阅")
        .with_section("推送与提醒")
        .with_order(20),
        PluginConfigField::boolean(
            "announcement_send_link",
            "公告附带原帖链接",
            "开启后在公告详情最后一页附上库街区原帖链接，方便直接跳转查看",
            false,
        )
        .with_visible_when("announcement_push_enabled", true)
        .with_hint("在公告详情最后一页附上库街区原帖地址")
        .with_section("推送与提醒")
        .with_order(30),
        // ── 排行与上传 ──
        PluginConfigField::boolean(
            "rank_requires_login",
            "群排行仅限已登录账号",
            "未单独设置的群跟随此选项；开启后群内排行仅纳入已核实账号归属的 UID",
            false,
        )
        .group_scoped()
        .with_hint("支持按群单独覆盖；开启后仅纳入已验证归属的 UID")
        .with_section("排行与上传")
        .with_order(10),
        PluginConfigField::boolean(
            "rank_upload_enabled",
            "允许主动上传全服排行",
            "允许用户明确上传本人的角色排行、抽卡统计或挑战成绩，需要配置排行服务 Token；查询、刷新面板和模拟不会自动上传",
            false,
        )
        .with_hint("仅在显式执行上传指令时生效，需配置排行服务 Token")
        .with_section("排行与上传")
        .with_order(20),
    ];
    fields.extend(crate::card_import::config::fields());
    fields
}
