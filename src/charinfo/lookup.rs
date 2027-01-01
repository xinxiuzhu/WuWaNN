//! 统一主表角色面板检索：国服库街区与国际服导入（PCAP / 识图）共用 `wuwa_bindings` + `wuwa_characters` 主表。
//!
//! 未显式指定 `source=` / `uid=` / `server=` 筛选条件时，优先命中当前默认绑定 UID（与 `ww切换`、`ww面板` 保持一致）；
//! 仅当显式跨账号筛选或同一绑定下存在多个同名角色候选时，才要求用户选择，绝不静默切换默认账号。
use anyhow::{Result, ensure};
use std::collections::BTreeSet;

use crate::{
    database::{Binding, CharacterSnapshot, WwRepository},
    identity::ResolvedOwner,
    integrations::kuro::is_overseas_server_id,
};

const MAX_CANDIDATES: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelRegion {
    Cn,
    Global,
}

impl PanelRegion {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cn => "cn",
            Self::Global => "global",
        }
    }

    pub fn from_binding(binding: &Binding) -> Self {
        if binding
            .server_id
            .as_deref()
            .is_some_and(is_overseas_server_id)
        {
            Self::Global
        } else {
            Self::Cn
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PanelSelector {
    pub source: Option<PanelRegion>,
    pub uid: Option<String>,
    pub server: Option<String>,
}

/// 判断候选 ID 集合是否属于同一属性漂泊者的男女双性别形态（单账号只会持有其中之一）。
pub(super) fn is_single_rover_gender_pair(ids: &[u32]) -> bool {
    matches!(
        ids,
        [1501, 1502] | [1604, 1605] | [1406, 1408] | [1309, 1310]
    )
}

#[derive(Clone, Debug)]
pub struct PanelCandidate {
    pub region: PanelRegion,
    pub binding: Binding,
    pub snapshot: Option<Box<CharacterSnapshot>>,
    pub character_id: u32,
}

impl PanelCandidate {
    pub fn source(&self) -> PanelRegion {
        self.region
    }

    pub fn character_id(&self) -> u32 {
        self.character_id
    }

    pub fn uid(&self) -> &str {
        &self.binding.game_uid
    }

    pub fn server(&self) -> &str {
        self.binding.server_id.as_deref().unwrap_or_default()
    }

    pub fn provenance(&self) -> &str {
        self.snapshot
            .as_ref()
            .map(|snap| snap.source.as_str())
            .unwrap_or("kuro_api")
    }
}

#[derive(Clone, Debug, Default)]
pub struct PanelMatches {
    pub candidates: Vec<PanelCandidate>,
    /// 命中上限截断标志：要求用户缩小查询条件，绝不自动猜测。
    pub truncated: bool,
}

impl PanelMatches {
    pub fn single(&self) -> Option<&PanelCandidate> {
        (!self.truncated && self.candidates.len() == 1).then(|| &self.candidates[0])
    }
}

#[derive(Clone)]
pub struct PanelLookup {
    repository: WwRepository,
}

impl PanelLookup {
    pub fn new(repository: WwRepository) -> Self {
        Self { repository }
    }

    pub async fn find(
        &self,
        owner: &ResolvedOwner,
        character_ids: &[u32],
        selector: &PanelSelector,
    ) -> Result<PanelMatches> {
        ensure!(
            !character_ids.is_empty()
                && character_ids.len() <= 128
                && character_ids.iter().all(|id| *id > 0),
            "角色查询范围无效"
        );
        self.repository.ensure_owner_current(owner).await?;
        let ids: Vec<u32> = character_ids
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let has_explicit_selector =
            selector.source.is_some() || selector.uid.is_some() || selector.server.is_some();
        let bindings = if !has_explicit_selector {
            if let Some(default_binding) = self.repository.default_binding(owner).await? {
                vec![default_binding]
            } else {
                self.repository.bindings_for_owner(owner).await?
            }
        } else {
            self.repository.bindings_for_owner(owner).await?
        };

        let mut result = PanelMatches::default();
        for binding in bindings {
            let region = PanelRegion::from_binding(&binding);
            if selector.source.is_some_and(|want| want != region)
                || selector
                    .uid
                    .as_deref()
                    .is_some_and(|uid| uid != binding.game_uid)
                || selector.server.as_deref().is_some_and(|server| {
                    !server.eq_ignore_ascii_case(binding.server_id.as_deref().unwrap_or_default())
                })
            {
                continue;
            }
            if result.candidates.len() == MAX_CANDIDATES {
                result.truncated = true;
                break;
            }
            let cached = self
                .repository
                .cached_characters(owner, &binding, &ids)
                .await?
                .into_iter()
                .filter_map(|entry| entry.snapshot)
                .collect::<Vec<_>>();
            if cached.is_empty() {
                // 仅国服账号支持首次查询自动拉取库街区面板；国际服未导入角色不生成空候选。
                if region == PanelRegion::Cn {
                    if is_single_rover_gender_pair(&ids) {
                        // 同一属性的男女漂泊者合并为单条待刷新候选，避免尚未缓存时让玩家手选 [1309]/[1310]。
                        push(
                            &mut result,
                            PanelCandidate {
                                region,
                                binding: binding.clone(),
                                snapshot: None,
                                character_id: ids[0],
                            },
                        );
                    } else {
                        for &id in &ids {
                            push(
                                &mut result,
                                PanelCandidate {
                                    region,
                                    binding: binding.clone(),
                                    snapshot: None,
                                    character_id: id,
                                },
                            );
                            if result.truncated {
                                break;
                            }
                        }
                    }
                }
            } else {
                let selected = if cached.len() > 1 && is_single_rover_gender_pair(&ids) {
                    // 若同一账号因切换性别曾缓存过男女两版，自动取最近一次刷新到的现用性别。
                    cached
                        .into_iter()
                        .max_by_key(|snap| snap.checked_at)
                        .into_iter()
                        .collect()
                } else {
                    cached
                };
                for snapshot in selected {
                    push(
                        &mut result,
                        PanelCandidate {
                            region,
                            character_id: snapshot.detail.role.role_id,
                            binding: binding.clone(),
                            snapshot: Some(Box::new(snapshot)),
                        },
                    );
                    if result.truncated {
                        break;
                    }
                }
            }
            if result.truncated {
                break;
            }
        }

        result.candidates.sort_by(|a, b| {
            (
                a.source().as_str(),
                a.uid(),
                a.server(),
                a.character_id(),
                a.provenance(),
            )
                .cmp(&(
                    b.source().as_str(),
                    b.uid(),
                    b.server(),
                    b.character_id(),
                    b.provenance(),
                ))
        });
        self.repository.ensure_owner_current(owner).await?;
        Ok(result)
    }

    /// 发送前再次校验目标绑定与主表快照未发生并发变更。
    pub async fn ensure_current(
        &self,
        owner: &ResolvedOwner,
        candidate: &PanelCandidate,
    ) -> Result<()> {
        if let Some(snapshot) = &candidate.snapshot {
            self.repository
                .ensure_cached_character_for_binding_current(owner, &candidate.binding, snapshot)
                .await
        } else {
            let current = self
                .repository
                .binding_for_owner_on_server(
                    owner,
                    &candidate.binding.game_uid,
                    candidate.binding.server_id.as_deref(),
                )
                .await?;
            ensure!(
                current.as_ref().is_some_and(|current| {
                    current.owner_user_id == candidate.binding.owner_user_id
                        && current.game_uid == candidate.binding.game_uid
                        && current.server_id == candidate.binding.server_id
                }),
                "UID 绑定已变化，请重新查询"
            );
            Ok(())
        }
    }
}

fn push(result: &mut PanelMatches, candidate: PanelCandidate) {
    if result.candidates.len() < MAX_CANDIDATES {
        result.candidates.push(candidate);
    } else {
        result.truncated = true;
    }
}
