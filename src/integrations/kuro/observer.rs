//! A diagnostics boundary: only locally defined labels leave the response parser.
//! The transport invokes this once per wire response, before fan-out to in-flight readers.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Endpoint {
    Roles,
    RoleToken,
    PanelRefresh,
    Base,
    Calabash,
    Roster,
    Character,
    Explore,
    Skin,
    Activity,
    Tower,
    TowerChallenge,
    Slash,
    Matrix,
    DevelopRefresh,
    DevelopRoles,
    DevelopWeapons,
    DevelopEchoes,
    DevelopOwned,
    DevelopStatus,
    DevelopCost,
    PeriodMonth,
    PeriodWeek,
    PeriodVersion,
    PeriodList,
    Daily,
    Announcements,
    AnnouncementDetail,
    Sms,
    Login,
    Other,
}

impl Endpoint {
    fn from_path(path: &str) -> Self {
        // A query, base URL, dynamic ID, or unrecognised path is never retained.
        match path {
            "/gamer/role/list" => Self::Roles,
            "/aki/roleBox/requestToken" => Self::RoleToken,
            "/aki/roleBox/akiBox/refreshData" => Self::PanelRefresh,
            "/aki/roleBox/akiBox/baseData" => Self::Base,
            "/aki/roleBox/akiBox/calabashData" => Self::Calabash,
            "/aki/roleBox/akiBox/roleData" => Self::Roster,
            "/aki/roleBox/akiBox/getRoleDetail" => Self::Character,
            "/aki/roleBox/akiBox/exploreIndex" => Self::Explore,
            "/aki/roleBox/akiBox/skinData" => Self::Skin,
            "/aki/roleBox/akiBox/moreActivity" => Self::Activity,
            "/aki/roleBox/akiBox/towerDataDetail" | "/aki/roleBox/akiBox/towerIndex" => Self::Tower,
            "/aki/roleBox/akiBox/challengeDetails" => Self::TowerChallenge,
            "/aki/roleBox/akiBox/slashDetail" | "/aki/roleBox/akiBox/slashIndex" => Self::Slash,
            "/aki/roleBox/akiBox/newTowerDetail" | "/aki/roleBox/akiBox/newTowerIndex" => {
                Self::Matrix
            }
            "/aki/calculator/refreshData" => Self::DevelopRefresh,
            "/aki/calculator/listRole" => Self::DevelopRoles,
            "/aki/calculator/listWeapon" => Self::DevelopWeapons,
            "/aki/calculator/listPhantom" => Self::DevelopEchoes,
            "/aki/calculator/queryOwnedRole" => Self::DevelopOwned,
            "/aki/calculator/roleCultivateStatus" => Self::DevelopStatus,
            "/aki/calculator/batchRoleCost" => Self::DevelopCost,
            "/aki/resource/month" => Self::PeriodMonth,
            "/aki/resource/week" => Self::PeriodWeek,
            "/aki/resource/version" => Self::PeriodVersion,
            "/aki/resource/period/list" => Self::PeriodList,
            "/gamer/widget/game3/refresh" => Self::Daily,
            "/forum/companyEvent/findEventList" => Self::Announcements,
            "/forum/getPostDetail" => Self::AnnouncementDetail,
            "/user/getSmsCodeForH5" => Self::Sms,
            "/user/sdkLogin" => Self::Login,
            _ => Self::Other,
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Roles => "kuro.roles",
            Self::RoleToken => "kuro.role-token",
            Self::PanelRefresh => "kuro.panel-refresh",
            Self::Base => "kuro.base-info",
            Self::Calabash => "kuro.calabash",
            Self::Roster => "kuro.roster",
            Self::Character => "kuro.character",
            Self::Explore => "kuro.explore",
            Self::Skin => "kuro.skin",
            Self::Activity => "kuro.activity",
            Self::Tower => "kuro.tower",
            Self::TowerChallenge => "kuro.tower-challenge",
            Self::Slash => "kuro.slash",
            Self::Matrix => "kuro.matrix",
            Self::DevelopRefresh => "kuro.develop-refresh",
            Self::DevelopRoles => "kuro.develop-roles",
            Self::DevelopWeapons => "kuro.develop-weapons",
            Self::DevelopEchoes => "kuro.develop-echoes",
            Self::DevelopOwned => "kuro.develop-owned",
            Self::DevelopStatus => "kuro.develop-status",
            Self::DevelopCost => "kuro.develop-cost",
            Self::PeriodMonth => "kuro.period-month",
            Self::PeriodWeek => "kuro.period-week",
            Self::PeriodVersion => "kuro.period-version",
            Self::PeriodList => "kuro.period-list",
            Self::Daily => "kuro.daily",
            Self::Announcements => "kuro.announcements",
            Self::AnnouncementDetail => "kuro.announcement-detail",
            Self::Sms => "kuro.sms",
            Self::Login => "kuro.login",
            Self::Other => "kuro.other",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum FailureKind {
    RiskEnvironment,
    Maintenance,
    UnexpectedRejection,
}

/// No response message, data, credentials, UID, URL, or account identity is stored here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct KuroApiObservation {
    endpoint: Endpoint,
    failure: FailureKind,
}

impl KuroApiObservation {
    pub fn from_response(path: &str, response: &Value) -> Option<Self> {
        let code = response.get("code")?;
        let code = code.as_i64().or_else(|| {
            let text = code.as_str()?;
            (text.len() <= 20)
                .then(|| text.parse::<i64>().ok())
                .flatten()
        })?;
        let message = response
            .get("msg")
            .or_else(|| response.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let failure = if code == 270 {
            FailureKind::RiskEnvironment
        } else {
            // The pinned plugin excludes ordinary login/captcha/role failures.
            if matches!(code, -999 | 0 | 200 | 220 | 10903 | 130 | 132 | 1000)
                || message.trim().is_empty()
                || [
                    "操作频繁",
                    "系统繁忙",
                    "角色查询失败",
                    "请重新选择角色",
                    "登录已过期",
                    "重新登录",
                    "数据令牌已失效",
                    "验证码错误",
                    "验证码已经过期",
                    "未开启展示",
                    "未开启对外展示",
                    "未公开",
                    "未展示",
                    "未拥有",
                    "没有权限",
                    "权限不足",
                ]
                .iter()
                .any(|known| message.contains(known))
            {
                return None;
            }
            if ["维护", "停机", "升级中", "系统升级", "请求服务器失败"]
                .iter()
                .any(|known| message.contains(known))
            {
                FailureKind::Maintenance
            } else {
                FailureKind::UnexpectedRejection
            }
        };
        Some(Self {
            endpoint: Endpoint::from_path(path),
            failure,
        })
    }
    pub fn endpoint_key(self) -> &'static str {
        self.endpoint.key()
    }
    pub fn error_key(self) -> &'static str {
        match self.failure {
            FailureKind::RiskEnvironment => "risk_environment",
            FailureKind::Maintenance => "service_maintenance",
            FailureKind::UnexpectedRejection => "unexpected_rejection",
        }
    }
    pub fn error_label(self) -> &'static str {
        match self.failure {
            FailureKind::RiskEnvironment => "请求环境被上游拒绝",
            FailureKind::Maintenance => "上游维护或暂不可用",
            FailureKind::UnexpectedRejection => "非预期业务拒绝",
        }
    }
}

/// Observers are synchronous and must not delay requests or recursively call an API.
pub trait KuroResponseObserver: Send + Sync + 'static {
    fn observe(&self, event: KuroApiObservation);
}
