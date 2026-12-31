use anyhow::{Result, anyhow};
use nuono_plugin::RuntimeBotRoute;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountOwner {
    pub route: RuntimeBotRoute,
    pub user_id: String,
}

impl AccountOwner {
    pub fn new(route: RuntimeBotRoute, user_id: impl Into<String>) -> Self {
        Self {
            route,
            user_id: user_id.into(),
        }
    }

    pub fn key(&self) -> Result<String> {
        if self.user_id.trim().is_empty() {
            return Err(anyhow!("登录用户身份为空"));
        }
        Ok(serde_json::to_string(self)?)
    }
}
