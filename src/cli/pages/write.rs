//! Write Notion page domain operations (create, update metadata, patch, archive).

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::{
    models::NotionPage, notion::NotionClient, parser::parse_slash_command_blocks, resolver,
    storage::Storage,
};

use super::super::props::{
    database_item_properties, is_notion_validation_error, op_get_database, page_property_columns,
    property_map, title_key_from_database, title_key_from_page,
};

#[allow(clippy::too_many_arguments)]
pub async fn op_create_page(
    client: &NotionClient,
    storage: &Storage,
    parent: &str,
    title: &str,
    icon: Option<&str>,
    markdown_body: Option<&str>,
    parent_is_database: bool,
    extra_properties: Option<Value>,
) -> Result<NotionPage> {
    let ws_id = client.auth().active_workspace_id().await;
    let parent_id = if parent_is_database {
        resolver::resolve_database_id_for_write(storage, client, &ws_id, parent).await?
    } else {
        resolver::resolve_page_id_for_write(storage, client, &ws_id, parent, false).await?
    };

    let parent_json = if parent_is_database {
        json!({ "database_id": parent_id })
    } else {
        json!({ "page_id": parent_id })
    };

    let mut props = match extra_properties {
        Some(Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    let mut cached_title_key: Option<String> = None;
    if !props.values().any(|value| value.get("title").is_some()) {
        let title_key = if parent_is_database {
            let ws_c = ws_id.clone();
            let pid_c = parent_id.clone();
            let cached_db = storage
                .blocking(move |st| st.get_database(&ws_c, &pid_c))
                .await?;
            if let Some(key) = cached_db.and_then(|db| title_key_from_database(&db)) {
                cached_title_key = Some(key.clone());
                key
            } else {
                let db = op_get_database(client, storage, &parent_id, false).await?;
                title_key_from_database(&db).context("Database does not have a title property")?
            }
        } else {
            "title".to_string()
        };
        if !props.contains_key(&title_key) {
            props.insert(
                title_key,
                json!({ "title": [{ "type": "text", "text": { "content": title } }] }),
            );
        }
    }

    let mut payload = json!({
        "parent": parent_json,
        "properties": Value::Object(props),
    });
    if let Some(ic) = icon.map(str::trim).filter(|s| !s.is_empty()) {
        payload["icon"] = json!({ "type": "emoji", "emoji": ic });
    }
    let mut overflow_blocks = Vec::new();
    let mut total_blocks = 0usize;
    if let Some(body) = markdown_body.map(str::trim).filter(|s| !s.is_empty()) {
        let mut blocks = parse_slash_command_blocks(body);
        total_blocks = blocks.len();
        if blocks.len() > 100 {
            overflow_blocks = blocks.split_off(100);
        }
        if !blocks.is_empty() {
            payload["children"] = Value::Array(blocks);
        }
    }

    let created = match client.create_page(payload.clone()).await {
        Ok(page) => page,
        Err(err) if is_notion_validation_error(&err) => {
            let Some(old_key) = cached_title_key else {
                return Err(err);
            };
            let db = op_get_database(client, storage, &parent_id, false).await?;
            let fresh_key =
                title_key_from_database(&db).context("Database does not have a title property")?;
            if fresh_key != old_key {
                if let Some(map) = payload.get_mut("properties").and_then(Value::as_object_mut) {
                    if let Some(val) = map.remove(&old_key) {
                        map.insert(fresh_key, val);
                    }
                }
                client.create_page(payload).await?
            } else {
                return Err(err);
            }
        }
        Err(err) => return Err(err),
    };
    let created_c = created.clone();
    let _ = storage.blocking(move |st| st.upsert_page(&created_c)).await;
    if !overflow_blocks.is_empty() {
        if let Err(err) = client
            .append_block_children(&created.id, overflow_blocks)
            .await
        {
            return Err(crate::models::coded_with_details(
                "page_partially_created",
                format!("Page created ({0}) but appending blocks 101..{total_blocks} failed: {err}. Append the rest with: notion pages append {0} --file …", created.id),
                json!({"created_page_id": created.id}),
            ));
        }
    }
    Ok(created)
}

/// `None` leaves the field untouched. `Some(None)` clears it.
pub(crate) async fn op_update_page_metadata(
    client: &NotionClient,
    storage: &Storage,
    page: &str,
    title: Option<Option<&str>>,
    icon: Option<Option<&str>>,
) -> Result<NotionPage> {
    if title.is_none() && icon.is_none() {
        bail!("Provide title or icon");
    }
    let ws_id = client.auth().active_workspace_id().await;
    let id = resolver::resolve_page_id_for_write(storage, client, &ws_id, page, false).await?;
    let mut used_cached_key = false;
    let title_key = if title.is_some() {
        let ws_c = ws_id.clone();
        let id_c = id.clone();
        let cached = storage
            .blocking(move |st| st.get_page(&ws_c, &id_c))
            .await?;
        if let Some(key) = cached.and_then(|p| title_key_from_page(&p)) {
            used_cached_key = true;
            key
        } else {
            let current = client.get_page(&id).await?;
            let current_c = current.clone();
            let _ = storage.blocking(move |st| st.upsert_page(&current_c)).await;
            title_key_from_page(&current).context("Page has no accessible title property")?
        }
    } else {
        String::new()
    };
    let title_arg = title.map(|text| (title_key.as_str(), text));
    match patch_page_metadata(client, storage, &id, title_arg, icon).await {
        Ok(updated) => Ok(updated),
        Err(err) if used_cached_key && is_notion_validation_error(&err) => {
            let current = client.get_page(&id).await?;
            let current_c = current.clone();
            let _ = storage.blocking(move |st| st.upsert_page(&current_c)).await;
            let fresh_key =
                title_key_from_page(&current).context("Page has no accessible title property")?;
            if fresh_key != title_key {
                let retry_title = title.map(|text| (fresh_key.as_str(), text));
                patch_page_metadata(client, storage, &id, retry_title, icon).await
            } else {
                Err(err)
            }
        }
        Err(err) => Err(err),
    }
}

async fn patch_page_metadata(
    client: &NotionClient,
    storage: &Storage,
    id: &str,
    title: Option<(&str, Option<&str>)>,
    icon: Option<Option<&str>>,
) -> Result<NotionPage> {
    let mut payload = serde_json::Map::new();
    if let Some((key, text)) = title {
        let spans = match text.filter(|text| !text.is_empty()) {
            Some(text) => json!([{ "type": "text", "text": { "content": text } }]),
            None => json!([]),
        };
        payload.insert("properties".into(), json!({ (key): { "title": spans } }));
    }
    if let Some(icon) = icon {
        let value = match icon {
            Some(emoji) => json!({ "type": "emoji", "emoji": emoji }),
            None => Value::Null,
        };
        payload.insert("icon".into(), value);
    }
    let updated = client.update_page(id, Value::Object(payload)).await?;
    let updated_c = updated.clone();
    let _ = storage.blocking(move |st| st.upsert_page(&updated_c)).await;
    Ok(updated)
}

/// Fields of one `PATCH /api/v1/pages/{id}` request. `None` leaves a field as it is.
#[derive(Debug, Default)]
pub struct PagePatch<'a> {
    pub title: Option<&'a str>,
    pub icon: Option<&'a str>,
    pub archived: Option<bool>,
    pub properties: Option<Value>,
}

/// Applies every field of `patch` in one Notion `PATCH /v1/pages/{id}` call. A request with a
/// single field sends the same payload as the dedicated operation for that field.
pub async fn op_patch_page(
    client: &NotionClient,
    storage: &Storage,
    page: &str,
    patch: PagePatch<'_>,
) -> Result<NotionPage> {
    let PagePatch {
        title,
        icon,
        archived,
        properties,
    } = patch;
    if title.is_none() && icon.is_none() && archived.is_none() && properties.is_none() {
        bail!("At least one of title, icon, archived, properties is required");
    }
    let ws_id = client.auth().active_workspace_id().await;
    let id =
        resolver::resolve_page_id_for_write(storage, client, &ws_id, page, archived == Some(false))
            .await?;
    let build_patch_payload =
        |current: Option<&NotionPage>| -> Result<serde_json::Map<String, Value>> {
            let mut payload = serde_json::Map::new();
            if properties.is_some() {
                // Same property building as `op_update_database_item`.
                let props = if title.is_some() {
                    let page_ref =
                        current.context("Page metadata required to resolve title property")?;
                    let cols = page_property_columns(page_ref);
                    database_item_properties(cols.into_iter(), title, None, properties.clone())?
                } else {
                    property_map(properties.clone())?
                };
                if !props.is_empty() {
                    payload.insert("properties".into(), Value::Object(props));
                }
            } else if let Some(text) = title {
                // Same title payload as `op_update_page_metadata`.
                let page_ref =
                    current.context("Page metadata required to resolve title property")?;
                let key = title_key_from_page(page_ref)
                    .context("Page has no accessible title property")?;
                let spans = if text.is_empty() {
                    json!([])
                } else {
                    json!([{ "type": "text", "text": { "content": text } }])
                };
                payload.insert("properties".into(), json!({ (key): { "title": spans } }));
            }
            if let Some(emoji) = icon {
                payload.insert("icon".into(), json!({ "type": "emoji", "emoji": emoji }));
            }
            if let Some(archived) = archived {
                payload.insert("archived".into(), json!(archived));
            }
            if payload.is_empty() {
                bail!("At least one of title, icon, archived, properties is required");
            }
            Ok(payload)
        };

    let mut used_cached_meta = false;
    let payload = if title.is_some() {
        let ws_c = ws_id.clone();
        let id_c = id.clone();
        let cached = storage
            .blocking(move |st| st.get_page(&ws_c, &id_c))
            .await?;
        let cached_attempt = cached.and_then(|cached| build_patch_payload(Some(&cached)).ok());
        if let Some(p) = cached_attempt {
            used_cached_meta = true;
            p
        } else {
            let current = client.get_page(&id).await?;
            let current_c = current.clone();
            let _ = storage.blocking(move |st| st.upsert_page(&current_c)).await;
            build_patch_payload(Some(&current))?
        }
    } else {
        build_patch_payload(None)?
    };
    let updated = match client.update_page(&id, Value::Object(payload)).await {
        Ok(u) => u,
        Err(err) if used_cached_meta && is_notion_validation_error(&err) => {
            let current = client.get_page(&id).await?;
            let current_c = current.clone();
            let _ = storage.blocking(move |st| st.upsert_page(&current_c)).await;
            let fresh_payload = build_patch_payload(Some(&current))?;
            client
                .update_page(&id, Value::Object(fresh_payload))
                .await?
        }
        Err(err) => return Err(err),
    };
    let updated_c = updated.clone();
    let _ = storage.blocking(move |st| st.upsert_page(&updated_c)).await;
    Ok(updated)
}

pub async fn op_archive_page(
    client: &NotionClient,
    storage: &Storage,
    page: &str,
    archived: bool,
) -> Result<NotionPage> {
    let ws_id = client.auth().active_workspace_id().await;
    let id = resolver::resolve_page_id_for_write(storage, client, &ws_id, page, !archived).await?;
    let updated = client.set_page_archived(&id, archived).await?;
    let updated_c = updated.clone();
    let _ = storage.blocking(move |st| st.upsert_page(&updated_c)).await;
    Ok(updated)
}
