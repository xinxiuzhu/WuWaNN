//! 每日体力便笺与角色基础卡渲染调度（含多 UID 自动分页与大小预算切分）。

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use nuono_canvas::{Canvas, Color, Image};
use nuono_plugin::ImageOutputSettings;

use crate::baseinfo::RoleDetail;
use crate::database::ArtworkKind;
use crate::integrations::kuro::KuroDailyInfo;

use super::{
    CardRenderer, DAILY_CARD_HEIGHT, DAILY_CARD_WIDTH, DAILY_CARDS_PER_PAGE, encode_canvas,
};

impl CardRenderer {
    pub async fn role(&self, role: RoleDetail) -> Result<Vec<u8>> {
        let output = self.image_output_settings().await?;
        self.tasks
            .render("role-card", move || {
                crate::baseinfo::card::render_with_output(&role, &output)
            })
            .await
    }

    pub async fn daily(&self, daily: KuroDailyInfo) -> Result<Vec<u8>> {
        let output = self.image_output_settings().await?;
        let assets = self.card_assets().await?;
        self.tasks
            .render("daily-card", move || {
                crate::bind::daily_card::render_with_assets_with_output(&daily, &assets, &output)
            })
            .await
    }

    async fn daily_artwork(
        &self,
        daily: &crate::stamina::presentation::DailyPresentation,
    ) -> (Option<Arc<RgbaImage>>, bool) {
        if let Some(id) = daily.preferences.stamina_background_id {
            match u32::try_from(id) {
                Ok(id) => match self.artwork.prepare(id).await {
                    Ok(frame) => (Some(frame), false),
                    Err(error) => {
                        tracing::warn!(character_id = id, %error, "体力背景加载失败，使用默认背景");
                        (
                            self.artwork
                                .prepare_default(ArtworkKind::Stamina, id)
                                .await
                                .ok(),
                            true,
                        )
                    }
                },
                Err(_) => {
                    tracing::warn!(character_id = id, "体力背景角色编号无效，使用默认背景");
                    (None, true)
                }
            }
        } else {
            // 未指定角色体力背景时，优先从全部已上传的共享体力图中随机挑一张，图库为空或读取失败时回退内置默认壁纸。
            match self
                .artwork
                .prepare_random_shared(ArtworkKind::Stamina)
                .await
            {
                Ok(Some(frame)) => (Some(frame), false),
                Ok(None) => (None, false),
                Err(error) => {
                    tracing::warn!(%error, "随机读取共享体力背景失败，使用默认背景");
                    (None, false)
                }
            }
        }
    }

    pub async fn daily_presentation(
        &self,
        daily: crate::stamina::presentation::DailyPresentation,
    ) -> Result<Vec<u8>> {
        let output = self.image_output_settings().await?;
        let (artwork, warning) = self.daily_artwork(&daily).await;
        let assets = self.card_assets().await?;
        self.tasks
            .render("daily-presentation", move || {
                crate::bind::daily_card::render_presentation_with_output(
                    &daily,
                    &assets,
                    artwork.as_deref(),
                    warning,
                    &output,
                )
            })
            .await
    }

    /// 按顺序渲染单批每日便笺；若合成图片超过平台单图体积上限则自动对半拆页而不丢弃任何 UID。
    pub async fn daily_presentations(
        &self,
        daily: Vec<crate::stamina::presentation::DailyPresentation>,
    ) -> Result<Vec<Vec<u8>>> {
        self.daily_presentations_with_avatar(daily, None).await
    }

    /// 带发送者平台头像的批量每日便笺渲染。
    pub async fn daily_presentations_with_avatar(
        &self,
        daily: Vec<crate::stamina::presentation::DailyPresentation>,
        avatar: Option<crate::user_avatar::AvatarFrame>,
    ) -> Result<Vec<Vec<u8>>> {
        let output = self.image_output_settings().await?;
        ensure!(
            !daily.is_empty() && daily.len() <= DAILY_CARDS_PER_PAGE,
            "每日便笺每批需包含 1–{DAILY_CARDS_PER_PAGE} 个 UID"
        );
        let mut frames = Vec::with_capacity(daily.len());
        for view in daily {
            let (artwork, warning) = self.daily_artwork(&view).await;
            frames.push((view, artwork, warning));
        }
        let _assets = self.card_assets().await?;
        self.tasks
            .render("daily-presentations", move || {
                let cards = frames
                    .iter()
                    .map(|(view, artwork, warning)| {
                        crate::bind::daily_card::presentation_canvas_direct(
                            view,
                            artwork.as_deref(),
                            *warning,
                            avatar.as_ref(),
                        )
                        .map(Canvas::into_image)
                    })
                    .collect::<Result<Vec<_>>>()?;
                encode_daily_images_with_output(
                    &cards,
                    nuono_plugin::media::MAX_IMAGE_BYTES,
                    &output,
                )
            })
            .await
    }
}

#[cfg(test)]
fn encode_daily_pages(cards: &[RgbaImage], max_bytes: usize) -> Result<Vec<Vec<u8>>> {
    let images = cards
        .iter()
        .map(|card| {
            Image::from_rgba8(card.width(), card.height(), card.as_raw().to_vec())
                .context("转换测试便笺图像失败")
        })
        .collect::<Result<Vec<_>>>()?;
    encode_daily_images_with_output(&images, max_bytes, &ImageOutputSettings::default())
}

fn encode_daily_images_with_output(
    cards: &[Image],
    max_bytes: usize,
    output: &ImageOutputSettings,
) -> Result<Vec<Vec<u8>>> {
    ensure!(!cards.is_empty(), "每日便笺为空");
    let encoded = if cards.len() == 1 {
        let card = &cards[0];
        ensure!(
            card.width() == DAILY_CARD_WIDTH && card.height() == DAILY_CARD_HEIGHT,
            "每日便笺卡片尺寸不一致"
        );
        nuono_plugin::image_output::encode(card, output)?
    } else {
        let height = DAILY_CARD_HEIGHT
            .checked_mul(u32::try_from(cards.len())?)
            .context("每日便笺尺寸超过上限")?;
        let mut canvas = Canvas::new(DAILY_CARD_WIDTH, height, Color::from_hex(0x10161D))?;
        for (index, card) in cards.iter().enumerate() {
            ensure!(
                card.width() == DAILY_CARD_WIDTH && card.height() == DAILY_CARD_HEIGHT,
                "每日便笺卡片尺寸不一致"
            );
            canvas.paste(card, 0, i32::try_from(DAILY_CARD_HEIGHT * index as u32)?);
        }
        encode_canvas(canvas, output)?
    };
    if encoded.len() <= max_bytes {
        return Ok(vec![encoded]);
    }
    ensure!(cards.len() > 1, "单个 UID 的便笺图片超过平台大小上限");
    drop(encoded);
    let middle = cards.len() / 2;
    let mut pages = encode_daily_images_with_output(&cards[..middle], max_bytes, output)?;
    pages.extend(encode_daily_images_with_output(
        &cards[middle..],
        max_bytes,
        output,
    )?);
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::encode_card;
    use image::imageops;

    #[test]
    fn oversized_combined_png_splits_without_losing_cards_or_exceeding_byte_limit() {
        let cards = [19u32, 37, 71].map(|seed| {
            let mut picture = RgbaImage::new(DAILY_CARD_WIDTH, DAILY_CARD_HEIGHT);
            for (x, y, pixel) in picture.enumerate_pixels_mut() {
                let value = x
                    .wrapping_mul(1_664_525)
                    .wrapping_add(y.wrapping_mul(1_013_904_223))
                    .wrapping_add(seed)
                    .rotate_left(y % 32);
                *pixel = image::Rgba([value as u8, (value >> 8) as u8, (value >> 16) as u8, 255]);
            }
            picture
        });
        let output = ImageOutputSettings::default();
        let max_bytes = cards
            .iter()
            .map(|card| encode_card(card.clone(), &output).unwrap().len())
            .max()
            .unwrap();
        let pages = encode_daily_pages(&cards, max_bytes).unwrap();
        assert!(pages.len() > 1);
        let mut rendered = 0;
        for png in pages {
            assert!(png.len() <= max_bytes);
            let image = image::load_from_memory(&png).unwrap().to_rgba8();
            for index in 0..image.height() / DAILY_CARD_HEIGHT {
                assert_eq!(
                    imageops::crop_imm(
                        &image,
                        0,
                        index * DAILY_CARD_HEIGHT,
                        DAILY_CARD_WIDTH,
                        DAILY_CARD_HEIGHT
                    )
                    .to_image(),
                    cards[rendered],
                );
                rendered += 1;
            }
        }
        assert_eq!(rendered, cards.len());
    }
}
