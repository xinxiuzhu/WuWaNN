use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(super) struct KuroRole {
    #[serde(rename = "roleId")]
    pub(super) role_id: String,
    #[serde(rename = "roleName")]
    pub(super) role_name: String,
    pub(super) level: Option<u32>,
    #[serde(rename = "worldLevel")]
    pub(super) world_level: Option<u32>,
    #[serde(rename = "serverId")]
    pub(super) server_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct KuroEnvelope<T> {
    #[serde(default)]
    pub(super) code: i32,
    #[serde(default, alias = "msg")]
    pub(super) message: String,
    pub(super) data: Option<T>,
}
