//! Read-side contracts over fixed public bytes; no downloads or player state.
use super::*;
use crate::public_content::artwork_card;

fn plan(url: &str) -> ArtworkPlan {
    ArtworkPlan {
        candidates: vec![Candidate {
            source: Source::Remote(url.into()),
        }],
        refresh_command: "ww刷新日历图片",
    }
}

async fn save_manifest(assets: &PluginAssets, manifest: &Manifest) {
    assets
        .replace(MANIFEST_KEY, &serde_json::to_vec(manifest).unwrap())
        .await
        .unwrap();
}

#[tokio::test]
async fn public_art_requires_approved_receipts_and_current_bytes_version_and_dimensions() {
    let root = std::env::temp_dir().join(format!("ww-public-art-{}", uuid::Uuid::new_v4()));
    let http = PluginHttpClient::new();
    let assets = PluginAssets::new(&root, http.clone());
    let tasks = Arc::new(PluginTaskScope::new("public-art-receipt-contract"));
    let store = PublicArtworkStore::new(assets.clone(), tasks.clone(), http).unwrap();
    let url = "https://prod-alicdn-community.kurobbs.com/fixture-contract.png";

    let absent = store.prepare(plan(url)).await.unwrap();
    assert_eq!(absent.page_count(), 0);
    assert!(absent.notice.contains("未安装1张"));
    let unsupported = store
        .prepare(plan("https://unapproved.example/fixture-contract.png"))
        .await
        .unwrap();
    assert_eq!(unsupported.page_count(), 0);
    assert!(unsupported.notice.contains("来源不支持1张"));
    assert!(!assets.path(MANIFEST_KEY).unwrap().exists());

    // This is an already packaged, pinned public source image, not a generated
    // screenshot or an image obtained by a query/refresh network request.
    let raw = artwork_card::local_bytes("tower.png").unwrap();
    let image = image::load_from_memory(raw).unwrap();
    let (width, height) = (image.width(), image.height());
    assert!(width < 4096);
    let sha = digest(raw);
    let receipt = Receipt {
        sha256: sha.clone(),
        bytes: raw.len(),
        width,
        height,
        downloaded_at: "2026-10-06T00:00:00Z".into(),
    };
    assets.replace(blob_key(&sha), raw).await.unwrap();
    let mut manifest = Manifest {
        format_version: 1,
        files: BTreeMap::from([(url.into(), receipt.clone())]),
    };
    save_manifest(&assets, &manifest).await;
    let prepared = store.prepare(plan(url)).await.unwrap();
    assert_eq!(prepared.page_count(), 1);
    let (images, proof) = store.page(&prepared, 1).await.unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].bytes.as_deref(), Some(raw));
    assert_eq!(images[0].dimensions, Some((width, height)));
    assert_eq!(proof.files.len(), 1);
    store.ensure_current(&proof).await.unwrap();

    // Even with unchanged bytes/SHA and manifest format, dimensions are part
    // of the receipt proof and cannot change underneath a prepared report.
    manifest.files.get_mut(url).unwrap().width = width + 1;
    save_manifest(&assets, &manifest).await;
    assert!(store.ensure_current(&proof).await.is_err());
    let wrong_dimensions = store.prepare(plan(url)).await.unwrap();
    let (wrong_images, _) = store.page(&wrong_dimensions, 1).await.unwrap();
    assert!(
        artwork_card::verify_artwork_image(&wrong_images[0]).is_err(),
        "the verifier must reject bytes with different receipt dimensions"
    );

    manifest.files.insert(url.into(), receipt);
    save_manifest(&assets, &manifest).await;
    let mut corrupted = raw.to_vec();
    corrupted[0] ^= 0xff;
    assets.replace(blob_key(&sha), &corrupted).await.unwrap();
    assert_eq!(corrupted.len(), raw.len());
    assert!(store.ensure_current(&proof).await.is_err());
    let corrupted_prepared = store.prepare(plan(url)).await.unwrap();
    let (hidden, empty_proof) = store.page(&corrupted_prepared, 1).await.unwrap();
    assert!(
        hidden[0].bytes.is_none(),
        "unverified bytes cannot be displayed"
    );
    assert!(empty_proof.files.is_empty());

    assets.replace(blob_key(&sha), raw).await.unwrap();
    manifest.format_version = 2;
    save_manifest(&assets, &manifest).await;
    assert!(store.prepare(plan(url)).await.is_err());
    assert!(store.ensure_current(&proof).await.is_err());
    tasks.shutdown().await;
    tokio::fs::remove_dir_all(root).await.unwrap();
}
