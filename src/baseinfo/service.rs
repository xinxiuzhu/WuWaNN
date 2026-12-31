use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_trait::async_trait;

use crate::integrations::kuro::{KuroClient, KuroTransport};

use super::RoleDetail;

pub type RoleServiceHandle = Arc<Mutex<Option<Arc<dyn RoleService>>>>;

#[async_trait]
pub trait BoundRoleService: Send + Sync {
    async fn owner_for_event(
        &self,
        event: &nuono_plugin::Event<'_>,
    ) -> Result<crate::identity::ResolvedOwner>;
    async fn ensure_owner_current(&self, owner: &crate::identity::ResolvedOwner) -> Result<()>;
    async fn default_role_for_event(
        &self,
        event: &nuono_plugin::Event<'_>,
    ) -> Result<Option<RoleDetail>>;
    async fn role_for_event(
        &self,
        event: &nuono_plugin::Event<'_>,
        uid: &str,
    ) -> Result<Option<RoleDetail>>;
}

pub type BoundRoleServiceHandle = Arc<Mutex<Option<Arc<dyn BoundRoleService>>>>;

#[async_trait]
pub trait RoleService: Send + Sync {
    async fn role_detail(&self, uid: &str) -> Result<RoleDetail>;
}

#[async_trait]
impl<T> RoleService for KuroClient<T>
where
    T: KuroTransport,
{
    async fn role_detail(&self, uid: &str) -> Result<RoleDetail> {
        KuroClient::role_detail(self, uid).await
    }
}
