//! 公开游戏图片素材管理：负责静态素材仓多镜像高速补齐、启动自动同步与官方 CDN 按需落盘缓存。
pub(crate) mod cache;
pub mod command;
mod index;
mod service;
mod sources;

pub use service::{
    InstalledResourceImage, ResourceMode, ResourceService, ResourceServiceHandle, installed_images,
};
