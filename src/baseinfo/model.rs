use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct RoleDetail {
    pub uid: String,
    pub name: String,
    #[serde(default)]
    pub level: u32,
    #[serde(rename = "worldLevel", default)]
    pub world_level: u32,
    #[serde(default)]
    pub energy_current: Option<i64>,
    #[serde(default)]
    pub energy_total: Option<i64>,
}

impl RoleDetail {
    pub fn summary(&self) -> String {
        let energy = match (self.energy_current, self.energy_total) {
            (Some(current), Some(total)) => format!("体力 {current}/{total}"),
            _ => "体力数据未返回".to_string(),
        };
        format!(
            "鸣潮角色：{}\nUID {}\n等级 {} · 索拉等级 {}\n{}",
            self.name, self.uid, self.level, self.world_level, energy
        )
    }
}
