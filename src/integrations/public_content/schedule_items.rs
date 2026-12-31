//! Public Slash keepsake descriptions. Child reads are owned by this call;
//! missing descriptions and failed requests are deliberately separate states.
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    sync::Arc,
    time::Duration,
};

use anyhow::{Result, anyhow, ensure};
use serde_json::Value;
use tokio::task::JoinSet;

use super::PublicContentTransport;

const MAX_IDS: usize = 128;
const CONCURRENT_READS: usize = 4;
const READ_WINDOW: Duration = Duration::from_secs(15);
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_RETAINED_TEXT_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScheduleItems {
    /// A key with None means a successful response without a description.
    /// Failed or unfinished reads have no entry and appear in failed_ids.
    pub entries: BTreeMap<u32, Option<String>>,
    pub failed_ids: Vec<u32>,
}

pub(super) async fn item_details(
    transport: Arc<dyn PublicContentTransport>,
    ids: &[u32],
) -> Result<ScheduleItems> {
    let mut unique = BTreeSet::new();
    for &id in ids {
        ensure!(id > 0, "公共信物ID必须为正整数");
        unique.insert(id);
        ensure!(unique.len() <= MAX_IDS, "公共信物数量超过限制");
    }
    let mut pending = unique.iter().copied();
    let mut tasks = JoinSet::new();
    let deadline = tokio::time::Instant::now() + READ_WINDOW;
    for id in pending.by_ref().take(CONCURRENT_READS) {
        spawn_item(&mut tasks, transport.clone(), id);
    }
    let mut result = ScheduleItems::default();
    let mut text_bytes = 0usize;
    loop {
        match tokio::time::timeout_at(deadline, tasks.join_next()).await {
            Ok(Some(Ok((id, Ok(description))))) => {
                let size = description.as_ref().map_or(0, String::len);
                if size <= MAX_RETAINED_TEXT_BYTES.saturating_sub(text_bytes) {
                    text_bytes += size;
                    result.entries.insert(id, description);
                }
            }
            // Failed and panicked tasks remain absent from entries. Every
            // requested ID is accounted for after the child tasks are drained.
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
        if let Some(id) = pending.next() {
            spawn_item(&mut tasks, transport.clone(), id);
        }
    }
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    result.failed_ids = unique
        .into_iter()
        .filter(|id| !result.entries.contains_key(id))
        .collect();
    // If the parent is cancelled earlier, dropping JoinSet aborts every live
    // request. No task is detached and no retry runs after this call finishes.
    Ok(result)
}

fn spawn_item(
    tasks: &mut JoinSet<(u32, Result<Option<String>>)>,
    transport: Arc<dyn PublicContentTransport>,
    id: u32,
) {
    tasks.spawn(async move {
        let response = transport
            .get_json(&format!(
                "https://api-v2.encore.moe/api/zh-Hans/item/{id}?v=Beta"
            ))
            .await;
        let result = response.and_then(|response| description(response, id));
        (id, result)
    });
}

fn description(response: Value, requested_id: u32) -> Result<Option<String>> {
    bounded_response(&response)?;
    let object = response
        .as_object()
        .ok_or_else(|| anyhow!("公共信物响应格式无效"))?;
    for key in ["Id", "id"] {
        if let Some(value) = object.get(key)
            && !value.is_null()
        {
            let returned_id = match value {
                Value::Number(value) => value.as_u64().and_then(|id| u32::try_from(id).ok()),
                Value::String(text)
                    if text.len() <= 64
                        && !text.is_empty()
                        && text.bytes().all(|byte| byte.is_ascii_digit()) =>
                {
                    text.parse::<u32>().ok()
                }
                _ => None,
            }
            .ok_or_else(|| anyhow!("公共信物响应ID格式无效"))?;
            ensure!(returned_id == requested_id, "公共信物响应ID不匹配");
        }
    }
    let pascal = object.get("AttributesDescription");
    let camel = object.get("attributesDescription");
    if let (Some(pascal), Some(camel)) = (pascal, camel) {
        ensure!(pascal == camel, "公共信物描述字段不一致");
    }
    match pascal.or(camel) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        _ => Err(anyhow!("公共信物描述格式无效")),
    }
}

fn bounded_response(response: &Value) -> Result<()> {
    struct Budget(usize);
    impl Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.0 {
                return Err(io::Error::other("schedule item response budget"));
            }
            self.0 -= bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    // The shared transport bounds its network body. This smaller source budget
    // prevents retaining oversized item metadata or cloning oversized text.
    serde_json::to_writer(Budget(MAX_RESPONSE_BYTES), response)
        .map_err(|_| anyhow!("公共信物响应超过限制"))?;
    Ok(())
}
