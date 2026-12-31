//! 编译期内置的 WuWaNN 自身仓库更新记录，运行期无需调用 Git 或外部网络。

pub mod card;
pub mod model;

pub use model::{UpdateHistory, bundled};
