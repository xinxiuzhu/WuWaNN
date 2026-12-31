//! 管理员异常通知与运行期数据热重载维护指令。
pub mod command;
pub mod data_reload;
pub mod service;

pub use service::{MasterNotificationService, MasterNotificationServiceHandle};
