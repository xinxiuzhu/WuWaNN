//! 鸣潮角色绑定引用的外部库街区账号锚点（不含任何明文密钥或私钥键名）。
//!
//! 实际凭据（token / did）统一由 `kurohead` 底层服务插件托管，本结构体仅记录稳定的外部库洛 `userId`。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    /// Nuono 内部 64 位 `user_id`。
    pub owner_user_id: i64,
    /// 库洛侧稳定的外部 `userId`（TEXT），严禁存放 `kurohead` 内部自增主键。
    pub kuro_account_id: String,
    pub display_name: Option<String>,
}
