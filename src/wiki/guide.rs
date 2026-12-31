//! Explicit lookup of downloaded public author guides. No lookup downloads or
//! examines player files; the current atomic image read must match its receipt.
use std::{collections::BTreeMap, io::Cursor};

use anyhow::{Result, ensure};
use nuono_plugin::{PluginAssets, PluginTaskScope};
use sha2::{Digest, Sha256};

use super::service::WikiUserError;
use crate::{
    render::RenderedPage,
    resource::{InstalledResourceImage, installed_images},
};

const AUTHORS: [(&str, &str); 7] = [
    ("JinLingZi", "金铃子攻略组"),
    ("JieXing", "結星"),
    ("Moealkyne", "Moealkyne"),
    ("XMu", "小沐XMu"),
    ("XiaoYang", "小羊早睡不遭罪"),
    ("WuHen", "吃我无痕"),
    ("XvanEr", "轩儿"),
];

fn select(
    images: Vec<InstalledResourceImage>,
    character: &str,
) -> Result<Vec<(String, InstalledResourceImage)>> {
    ensure!(images.len() <= 32_000, "攻略资源清单超过预算");
    let mut choices = BTreeMap::new();
    for image in images {
        let Some(relative) = image.source_path.strip_prefix("guide/") else {
            continue;
        };
        let Some((author, filename)) = relative.split_once('/') else {
            continue;
        };
        // The original "all" policy included new author directories too.
        // Only direct author files are eligible; unknown public authors retain
        // their source name and sort after the original seven known authors.
        if filename.contains('/') || !filename.starts_with(character) || author.is_empty() {
            continue;
        }
        let (order, display) = AUTHORS
            .iter()
            .enumerate()
            .find(|(_, (id, _))| *id == author)
            .map(|(order, (_, display))| (order, *display))
            .unwrap_or((AUTHORS.len(), author));
        let extension = filename
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "webp") {
            continue;
        }
        ensure!(
            image.bytes > 0 && image.bytes <= 32 * 1024 * 1024,
            "攻略图片超过资源大小限制"
        );
        // An image can have several resource keys. Choose one deterministic
        // receipt rather than count the same published page multiple times.
        let key = (order, author.to_owned(), filename.to_owned());
        let display = display.to_owned();
        choices.entry(key).or_insert((display, image));
    }
    if choices.is_empty() {
        return Err(WikiUserError(format!(
            "暂无「{character}」的公开攻略图（后台会自动同步公开素材，若刚启动请稍等片刻再查，或由管理员发送 ww下载全部资源 立即补齐；部分新角色尚无攻略）。"
        ))
        .into());
    }
    ensure!(
        choices.len() <= 128,
        "角色攻略超过 128 张，请更新或整理公开资源"
    );
    Ok(choices.into_values().collect())
}

type GuidePageSpec = (String, InstalledResourceImage, Option<(u32, u32, u32, u32)>);

async fn collect_page_specs(
    assets: &PluginAssets,
    tasks: &PluginTaskScope,
    character: &str,
) -> Result<Vec<GuidePageSpec>> {
    let choices = select(installed_images(assets, tasks, "guide").await?, character)?;
    // 大于单图发送上限的攻略原图按 1024px 无损切分，保证清晰度与发送成功率。
    let mut pages = Vec::new();
    for (author, image) in choices {
        ensure!(
            image.width > 0
                && image.width <= 8192
                && image.height > 0
                && image.height <= 65535
                && u64::from(image.width) * u64::from(image.height) <= 32_000_000,
            "攻略图片尺寸超过资源预算"
        );
        if image.bytes <= nuono_plugin::media::MAX_IMAGE_BYTES {
            pages.push((author, image, None));
        } else {
            let columns = image.width.div_ceil(1024);
            let rows = image.height.div_ceil(1024);
            let parts = columns * rows;
            for row in 0..rows {
                for column in 0..columns {
                    let part = row * columns + column + 1;
                    pages.push((
                        author.clone(),
                        image.clone(),
                        Some((column * 1024, row * 1024, part, parts)),
                    ));
                }
            }
        }
        if pages.len() > 128 {
            return Err(
                WikiUserError("该角色攻略超过 128 页，请更新或整理攻略资源后再查".into()).into(),
            );
        }
    }
    Ok(pages)
}

async fn render_page_spec(
    assets: &PluginAssets,
    tasks: &PluginTaskScope,
    character: &str,
    page: usize,
    total_pages: usize,
    (author, image, tile): GuidePageSpec,
) -> Result<RenderedPage> {
    let raw = assets.read(&image.key).await?;
    if raw.len() != image.bytes
        || raw.len() > 32 * 1024 * 1024
        || format!("{:x}", Sha256::digest(&raw)) != image.sha256
    {
        return Err(
            WikiUserError("攻略图片校验未通过，请由管理员刷新资源后重试".into()).into(),
        );
    }
    let bytes = if let Some((x, y, _, _)) = tile {
        tasks
            .render("wiki-guide-tile", move || {
                let mut reader =
                    image::ImageReader::new(Cursor::new(&raw)).with_guessed_format()?;
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(8192);
                limits.max_image_height = Some(65535);
                limits.max_alloc = Some(128 * 1024 * 1024);
                reader.limits(limits);
                let decoded = reader.decode()?;
                ensure!(
                    decoded.width() == image.width && decoded.height() == image.height,
                    "攻略原图尺寸与收据不一致"
                );
                let tile = decoded
                    .crop_imm(
                        x,
                        y,
                        (image.width - x).min(1024),
                        (image.height - y).min(1024),
                    )
                    .to_rgba8();
                let bytes = crate::graphics::encode_png(tile)?;
                ensure!(
                    bytes.len() <= nuono_plugin::media::MAX_IMAGE_BYTES,
                    "攻略分片超过发送限制"
                );
                Ok(bytes)
            })
            .await?
    } else {
        raw.to_vec()
    };
    let fragment = tile
        .map(|(_, _, part, parts)| format!(" · 分片 {part}/{parts}"))
        .unwrap_or_default();
    let notice = if total_pages > 1 {
        format!("{character}攻略（{page}/{total_pages}）· 作者：{author}{fragment}")
    } else {
        format!("{character}攻略 · 作者：{author}{fragment}")
    };
    Ok(RenderedPage {
        bytes,
        page,
        total_pages,
        source_notice: Some(notice),
    })
}

pub(super) async fn page(
    assets: &PluginAssets,
    tasks: &PluginTaskScope,
    character: &str,
    page: usize,
) -> Result<RenderedPage> {
    let pages = collect_page_specs(assets, tasks, character).await?;
    let total_pages = pages.len();
    let Some(spec) = page
        .checked_sub(1)
        .and_then(|index| pages.get(index))
        .cloned()
    else {
        return Err(WikiUserError(format!(
            "「{character}」攻略共有 {total_pages} 张，请选择 1–{total_pages}"
        ))
        .into());
    };
    render_page_spec(assets, tasks, character, page, total_pages, spec).await
}

/// 一次性读取该角色的全部攻略图，供 `ww<角色>攻略` 无页码查询时直接全部发送。
pub(super) async fn all_pages(
    assets: &PluginAssets,
    tasks: &PluginTaskScope,
    character: &str,
) -> Result<Vec<RenderedPage>> {
    let pages = collect_page_specs(assets, tasks, character).await?;
    let total_pages = pages.len();
    let mut rendered = Vec::with_capacity(total_pages);
    for (idx, spec) in pages.into_iter().enumerate() {
        rendered
            .push(render_page_spec(assets, tasks, character, idx + 1, total_pages, spec).await?);
    }
    Ok(rendered)
}
