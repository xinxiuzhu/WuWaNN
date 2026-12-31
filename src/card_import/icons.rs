//! Local icon candidates. Similarity is deliberately never treated as a confirmed fact.
use super::model::{CardDraft, IconCandidate};
use crate::{
    catalog::{Catalog, CatalogKind},
    graphics::panel_icons::PanelUi,
};
use anyhow::{Result, ensure};
use image::{
    RgbaImage,
    imageops::{self, FilterType},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const DATA: &[u8] = include_bytes!("../../assets/card_import/echo_features.bin");
#[derive(Deserialize)]
struct Manifest {
    format_version: u32,
    width: u32,
    height: u32,
    sha256: String,
    entries: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    id: u32,
    offset: usize,
    length: usize,
}
pub struct IconLibrary {
    echoes: Vec<(u32, RgbaImage)>,
    sonatas: Vec<(u32, RgbaImage)>,
}
impl IconLibrary {
    pub fn bundled(catalog: &Catalog) -> Result<Self> {
        let manifest: Manifest = serde_json::from_slice(include_bytes!(
            "../../assets/card_import/echo_features.json"
        ))?;
        ensure!(
            manifest.format_version == 1
                && manifest.width == 48
                && manifest.height == 48
                && manifest.entries.len() <= 512,
            "图标特征清单无效"
        );
        ensure!(
            format!("{:x}", Sha256::digest(DATA)) == manifest.sha256,
            "图标特征摘要不一致"
        );
        let mut echoes = vec![];
        for entry in manifest.entries {
            ensure!(
                entry.length == 48 * 48 * 4
                    && entry
                        .offset
                        .checked_add(entry.length)
                        .is_some_and(|n| n <= DATA.len()),
                "图标特征范围无效"
            );
            if catalog.entry_for(CatalogKind::Echo, entry.id).is_some() {
                let image = RgbaImage::from_raw(
                    48,
                    48,
                    DATA[entry.offset..entry.offset + entry.length].to_vec(),
                )
                .expect("validated RGBA length");
                echoes.push((entry.id, image));
            }
        }
        let ui = PanelUi::bundled()?;
        let sonatas = catalog
            .iter_entries(CatalogKind::Sonata)
            .into_iter()
            .filter_map(|(id, entry)| {
                ui.sonata(&entry.name).map(|image| {
                    (
                        id,
                        imageops::resize(image.as_ref(), 48, 48, FilterType::Lanczos3),
                    )
                })
            })
            .collect();
        Ok(Self { echoes, sonatas })
    }
    pub fn apply_candidates(&self, image: &RgbaImage, card: &mut CardDraft) -> Result<()> {
        ensure!(
            image.width() >= 320 && image.height() >= 180,
            "图像尺寸不足以识别图标"
        );
        ensure!(
            (1.70..=1.85).contains(&(f64::from(image.width()) / f64::from(image.height()))),
            "图标识别仅支持完整横版配装卡"
        );
        for echo in &mut card.echoes {
            let x = 20.0 + f64::from(echo.slot - 1) * 375.0;
            let icon = crop(image, [x, 650.0, x + 192.0, 830.0], 48, 45);
            let sonata = crop(image, [x + 246.0, 662.0, x + 296.0, 712.0], 48, 48);
            echo.candidates = rank(&icon, &self.echoes, "echo", 240);
            echo.candidates
                .extend(rank(&sonata, &self.sonatas, "sonata", 100));
        }
        Ok(())
    }
}
fn crop(image: &RgbaImage, rect: [f64; 4], width: u32, height: u32) -> RgbaImage {
    let x = (rect[0] * f64::from(image.width()) / 1920.0).round() as u32;
    let y = (rect[1] * f64::from(image.height()) / 1080.0).round() as u32;
    let right = (rect[2] * f64::from(image.width()) / 1920.0).round() as u32;
    let bottom = (rect[3] * f64::from(image.height()) / 1080.0).round() as u32;
    imageops::resize(
        &imageops::crop_imm(image, x, y, (right - x).max(1), (bottom - y).max(1)).to_image(),
        width,
        height,
        FilterType::Lanczos3,
    )
}
fn rank(
    query: &RgbaImage,
    templates: &[(u32, RgbaImage)],
    kind: &str,
    alpha: u8,
) -> Vec<IconCandidate> {
    let mut candidates: Vec<_> = templates
        .iter()
        .filter_map(|(id, template)| {
            // Card columns have rounded pixel spacing; tiny set symbols need alignment.
            let shift = if kind == "sonata" { 4i32 } else { 0 };
            let mut best = None::<f64>;
            let total = template.pixels().filter(|pixel| pixel[3] > alpha).count() * 3;
            for dy in -shift..=shift {
                for dx in -shift..=shift {
                    let mut sum = 0.0;
                    let mut count = 0usize;
                    for (x, y, source) in template.enumerate_pixels() {
                        let qx = x as i32 + dx;
                        let qy = y as i32 + dy;
                        if source[3] <= alpha
                            || qx < 0
                            || qy < 0
                            || qx >= query.width() as i32
                            || qy >= query.height() as i32
                        {
                            continue;
                        }
                        let pixel = query.get_pixel(qx as u32, qy as u32);
                        for c in 0..3 {
                            sum += (f64::from(pixel[c]) - f64::from(source[c])).powi(2);
                            count += 1;
                        }
                    }
                    if count >= 150 && count * 10 >= total * 7 {
                        let similarity =
                            (1.0 - (sum / count as f64).sqrt() / 255.0).clamp(0.0, 1.0);
                        best = Some(best.unwrap_or(0.0).max(similarity));
                    }
                }
            }
            best.map(|similarity| IconCandidate {
                kind: kind.into(),
                id: *id,
                similarity,
            })
        })
        .collect();
    candidates.sort_by(|a, b| b.similarity.total_cmp(&a.similarity));
    candidates.truncate(3);
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_candidates_stay_candidates() {
        let template = RgbaImage::from_pixel(48, 48, image::Rgba([30, 180, 200, 255]));
        let ranked = rank(
            &template,
            &[(42, template.clone()), (43, template.clone())],
            "echo",
            240,
        );
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].similarity, 1.0);
        assert_eq!(ranked[1].similarity, 1.0);
        let library = IconLibrary {
            echoes: vec![(42, template.clone()), (43, template)],
            sonatas: vec![],
        };
        let screenshot = RgbaImage::from_pixel(1920, 1080, image::Rgba([30, 180, 200, 255]));
        let mut card = CardDraft::default();
        library.apply_candidates(&screenshot, &mut card).unwrap();
        for echo in &card.echoes {
            assert!(echo.id.value.is_none());
            assert!(echo.sonata_id.value.is_none());
            assert!(echo.cost.value.is_none());
            assert_eq!(echo.candidates.len(), 2);
            assert_eq!(echo.candidates[0].similarity, echo.candidates[1].similarity);
        }
    }
}
