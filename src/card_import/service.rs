//! 配装识图编排：草稿阶段保存在账号 KV，确认后同步规范化写入 `wuwa_characters` + `wuwa_character_echoes` 主表。
use super::{
    convert::draft_to_detail,
    model::CardDraft,
    scoring::{ImportScoreReport, score_card},
    store::{CardImportStore, ImportOrigin, ImportScope, ImportedSnapshot, StoredDraft},
};
use crate::{
    database::{PanelDataSource, WwRepository},
    identity::ResolvedOwner,
    utils::hot_data::{CatalogHandle, ScoringHandle},
};
use anyhow::{Context, Result};
use chrono::Utc;
use nuono_plugin::Database;

#[derive(Clone)]
pub struct CardImportService {
    store: CardImportStore,
    repository: WwRepository,
    catalog: CatalogHandle,
    scoring: ScoringHandle,
}

impl CardImportService {
    pub fn new(
        db: Database,
        catalog: impl Into<CatalogHandle>,
        scoring: impl Into<ScoringHandle>,
    ) -> Self {
        Self {
            store: CardImportStore::new(db.clone()),
            repository: WwRepository::new(db),
            catalog: catalog.into(),
            scoring: scoring.into(),
        }
    }

    pub fn store(&self) -> &CardImportStore {
        &self.store
    }

    pub fn repository(&self) -> &WwRepository {
        &self.repository
    }

    pub async fn create_draft(
        &self,
        owner: &ResolvedOwner,
        card: CardDraft,
        origin: ImportOrigin,
    ) -> Result<StoredDraft> {
        self.store.create_draft(owner, card, origin).await
    }

    pub async fn patch_draft(
        &self,
        owner: &ResolvedOwner,
        id: &str,
        revision: i64,
        candidate: CardDraft,
    ) -> Result<StoredDraft> {
        self.store.patch_draft(owner, id, revision, candidate).await
    }

    /// 确认草稿并同步写入统一角色面板主表（`wuwa_characters` + `wuwa_character_echoes`），
    /// 使 `ww<角色>面板`、`ww练度`、`ww伤害` 与声骸查询对国际服无缝生效。
    pub async fn confirm_draft(
        &self,
        owner: &ResolvedOwner,
        id: &str,
        revision: i64,
        scope: ImportScope,
    ) -> Result<ImportedSnapshot> {
        scope.validate()?;
        let draft = self
            .store
            .draft(owner, id)
            .await?
            .context("草稿不存在或不属于当前用户")?;
        let catalog = self.catalog.get();
        let detail = draft_to_detail(&draft.card, &catalog)?;
        let snapshot = self.store.confirm_draft(owner, id, revision, scope).await?;
        self.repository
            .save_imported_panels(
                owner,
                &snapshot.scope.uid,
                &snapshot.scope.server,
                &[detail],
                PanelDataSource::CardOcr,
                false,
                catalog.version(),
                Utc::now(),
            )
            .await?;
        Ok(snapshot)
    }

    pub fn score(&self, card: &CardDraft) -> Result<ImportScoreReport> {
        let catalog = self.catalog.get();
        let scoring = self.scoring.get();
        score_card(card, &catalog, &scoring)
    }

    pub async fn score_snapshot(
        &self,
        owner: &ResolvedOwner,
        id: &str,
    ) -> Result<(ImportedSnapshot, ImportScoreReport)> {
        let snapshot = self
            .store
            .snapshot(owner, id)
            .await?
            .context("配装快照不存在或不属于当前用户")?;
        let report = self.score(&snapshot.card)?;
        Ok((snapshot, report))
    }
}
