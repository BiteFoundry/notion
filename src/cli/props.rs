//! Shared Notion property-mapping, validation, and database lookup helpers for CLI operations.
//!
//! Kept as a leaf submodule under `src/cli/` so `cli/pages` and `cli/databases` form an acyclic DAG.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::{
    models::{coded, NotionDatabase, NotionPage, NotionPropertyValue},
    notion::{NotionApiError, NotionClient},
    resolver,
    storage::Storage,
};

pub async fn op_get_database(
    client: &NotionClient,
    storage: &Storage,
    database: &str,
    offline: bool,
) -> Result<NotionDatabase> {
    let ws_id = client.auth().active_workspace_id().await;
    let id = resolver::resolve_database_id(storage, (!offline).then_some(client), &ws_id, database)
        .await?;
    if offline {
        let ws_c = ws_id.clone();
        let id_c = id.clone();
        return storage
            .blocking(move |st| st.get_database(&ws_c, &id_c))
            .await?
            .ok_or_else(|| {
                coded(
                    "not_cached",
                    format!("Database '{database}' not found in local cache"),
                )
            });
    }
    let db = match client.get_database(&id).await {
        Ok(d) => d,
        Err(err) => {
            if NotionClient::is_authoritative_not_found(&err) {
                let ws_c = ws_id.clone();
                let id_c = id.clone();
                let _ = storage
                    .blocking(move |st| st.mark_database_archived(&ws_c, &id_c))
                    .await;
            }
            return Err(err);
        }
    };
    let db_c = db.clone();
    let _ = storage.blocking(move |st| st.upsert_database(&db_c)).await;
    Ok(db)
}

pub(super) fn is_notion_validation_error(err: &anyhow::Error) -> bool {
    err.chain()
        .find_map(|c| c.downcast_ref::<NotionApiError>())
        .is_some_and(|e| e.status == 400 && e.code == "validation_error")
}

pub(super) fn title_key_from_database(db: &NotionDatabase) -> Option<String> {
    db.schema
        .iter()
        .find_map(|(name, prop)| (prop.prop_type == "title").then(|| name.clone()))
}

pub(super) fn title_key_from_page(page: &NotionPage) -> Option<String> {
    page.properties.iter().find_map(|(name, prop)| {
        matches!(prop, NotionPropertyValue::Title(_)).then(|| name.clone())
    })
}

pub(super) fn page_property_columns(page: &NotionPage) -> Vec<(&str, &'static str)> {
    page.properties
        .iter()
        .filter_map(|(name, value)| {
            let kind = match value {
                NotionPropertyValue::Title(_) => "title",
                NotionPropertyValue::Status(_) => "status",
                NotionPropertyValue::Select(_) => "select",
                _ => return None,
            };
            Some((name.as_str(), kind))
        })
        .collect()
}

pub(super) fn property_map(extra: Option<Value>) -> Result<serde_json::Map<String, Value>> {
    match extra {
        Some(Value::Object(map)) => Ok(map),
        None => Ok(serde_json::Map::new()),
        Some(_) => bail!("properties must be a JSON object"),
    }
}

fn explicit_property_compatible_with_status(existing: &Value, kind: &str, status: &str) -> bool {
    let Some(obj) = existing.as_object() else {
        return false;
    };
    if obj.is_empty() {
        return true;
    }
    if obj.len() != 1 {
        return false;
    }
    let Some(inner) = obj.get(kind).and_then(Value::as_object) else {
        return false;
    };
    if inner.is_empty() {
        return true;
    }
    inner.len() == 1 && inner.get("name").and_then(Value::as_str).map(str::trim) == Some(status)
}

pub(super) fn database_item_properties<'a>(
    columns: impl Iterator<Item = (&'a str, &'a str)>,
    title: Option<&str>,
    status: Option<&str>,
    extra: Option<Value>,
) -> Result<serde_json::Map<String, Value>> {
    let mut props = property_map(extra)?;
    let columns: Vec<_> = columns.collect();
    if let Some(title) = title {
        let (name, _) = columns
            .iter()
            .copied()
            .find(|(_, kind)| *kind == "title")
            .context("Database does not have a title property")?;
        props.insert(
            name.to_owned(),
            json!({ "title": [{ "type": "text", "text": { "content": title } }] }),
        );
    }
    if let Some(status) = status.map(str::trim).filter(|s| !s.is_empty()) {
        let status_columns: Vec<_> = columns
            .iter()
            .copied()
            .filter(|(_, kind)| *kind == "status")
            .collect();
        let choice = if !status_columns.is_empty() {
            let explicit_status: Vec<_> = status_columns
                .iter()
                .copied()
                .filter(|(name, _)| props.contains_key(*name))
                .collect();
            match (status_columns.as_slice(), explicit_status.as_slice()) {
                ([choice], _) | (_, [choice]) => *choice,
                _ => {
                    bail!(
                        "Cannot choose a status property. Specify a single status property in properties."
                    )
                }
            }
        } else {
            let select_columns: Vec<_> = columns
                .iter()
                .copied()
                .filter(|(_, kind)| *kind == "select")
                .collect();
            let explicit_select: Vec<_> = select_columns
                .iter()
                .copied()
                .filter(|(name, _)| props.contains_key(*name))
                .collect();
            match (select_columns.as_slice(), explicit_select.as_slice()) {
                ([choice], _) | (_, [choice]) => *choice,
                _ => {
                    bail!(
                        "Cannot choose a status or select property. Specify the property in properties."
                    )
                }
            }
        };
        let (name, kind) = choice;
        if let Some(existing) = props.get(name) {
            if !explicit_property_compatible_with_status(existing, kind, status) {
                bail!(
                    "Conflicting value for property '{name}': explicit properties value does not match --status '{status}'"
                );
            }
        }
        props.insert(name.to_owned(), json!({ (kind): { "name": status } }));
    }
    Ok(props)
}
