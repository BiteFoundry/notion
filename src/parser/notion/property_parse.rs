use serde_json::Value;

use crate::models::{spans_plain_text, NotionColor, NotionPropertyValue, SelectOption};

use super::entity_parse::{extract_media_url, parse_rich_text_array};

fn summarize_json_value(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(arr) if arr.is_empty() => String::new(),
        Value::Object(map) if map.is_empty() => String::new(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

pub(super) fn parse_select_option(val: &Value) -> SelectOption {
    SelectOption {
        id: val.get("id").and_then(Value::as_str).map(str::to_string),
        name: val
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        color: NotionColor::from_notion_str(val.get("color").and_then(Value::as_str)),
    }
}

fn infer_property_type(val: &Value) -> &'static str {
    if val.get("title").is_some() {
        "title"
    } else if val.get("rich_text").is_some() {
        "rich_text"
    } else if val.get("status").is_some() {
        "status"
    } else if val.get("select").is_some() {
        "select"
    } else if val.get("multi_select").is_some() {
        "multi_select"
    } else if val.get("checkbox").is_some() {
        "checkbox"
    } else {
        ""
    }
}

fn parse_files_property(val: &Value) -> Vec<String> {
    val.get("files")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|f| {
                    let name = f
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let (extracted_url, _) = extract_media_url(Some(f));
                    let url = if !extracted_url.trim().is_empty() {
                        Some(extracted_url.trim().to_string())
                    } else {
                        f.get("url")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    };
                    match (name, url) {
                        (Some(n), Some(u)) => Some(format!("[{n}]({u})")),
                        (Some(n), None) => Some(n.to_string()),
                        (None, Some(u)) => Some(u),
                        (None, None) => None,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_formula_property(val: &Value) -> String {
    val.get("formula")
        .and_then(|x| {
            x.get("string")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    x.get("number")
                        .and_then(Value::as_f64)
                        .map(|n| n.to_string())
                })
                .or_else(|| {
                    x.get("boolean")
                        .and_then(Value::as_bool)
                        .map(|b| b.to_string())
                })
                .or_else(|| {
                    x.get("date")
                        .and_then(|d| d.get("start"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
        })
        .unwrap_or_default()
}

fn parse_rollup_property(val: &Value) -> String {
    val.get("rollup")
        .map(|r| match r.get("type").and_then(Value::as_str) {
            Some("number") => r
                .get("number")
                .and_then(Value::as_f64)
                .map(|n| n.to_string())
                .unwrap_or_default(),
            Some("date") => {
                let d = r.get("date");
                NotionPropertyValue::Date {
                    start: d
                        .and_then(|x| x.get("start"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    end: d
                        .and_then(|x| x.get("end"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                }
                .to_plain_string()
            }
            Some("array") => r
                .get("array")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|elem| {
                            parse_property_value(elem)
                                .to_plain_string()
                                .trim()
                                .to_string()
                        })
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default(),
            other => {
                let payload = other
                    .and_then(|key| r.get(key))
                    .or_else(|| r.get("string"))
                    .or_else(|| r.get("boolean"));
                match payload {
                    Some(v) => summarize_json_value(v),
                    None => {
                        if let Some(obj) = r.as_object() {
                            let extras: serde_json::Map<String, Value> = obj
                                .iter()
                                .filter(|(k, v)| {
                                    !matches!(k.as_str(), "type" | "function") && !v.is_null()
                                })
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect();
                            if extras.is_empty() {
                                String::new()
                            } else {
                                serde_json::to_string(&Value::Object(extras)).unwrap_or_default()
                            }
                        } else {
                            summarize_json_value(r)
                        }
                    }
                }
            }
        })
        .unwrap_or_default()
}

fn parse_other_property(val: &Value, ptype: &str) -> String {
    let payload = if !ptype.is_empty() {
        val.get(ptype)
    } else {
        None
    };
    match payload {
        Some(v) => summarize_json_value(v),
        None => {
            if let Some(obj) = val.as_object() {
                let extras: serde_json::Map<String, Value> = obj
                    .iter()
                    .filter(|(k, v)| !matches!(k.as_str(), "id" | "type") && !v.is_null())
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                if extras.is_empty() {
                    String::new()
                } else {
                    serde_json::to_string(&Value::Object(extras)).unwrap_or_default()
                }
            } else {
                summarize_json_value(val)
            }
        }
    }
}

pub fn parse_property_value(val: &Value) -> NotionPropertyValue {
    let inferred = infer_property_type(val);
    let ptype = val.get("type").and_then(Value::as_str).unwrap_or(inferred);
    match ptype {
        "title" => {
            NotionPropertyValue::Title(spans_plain_text(&parse_rich_text_array(val.get("title"))))
        }
        "rich_text" => NotionPropertyValue::RichText(spans_plain_text(&parse_rich_text_array(
            val.get("rich_text"),
        ))),
        "status" => NotionPropertyValue::Status(
            val.get("status")
                .filter(|v| v.is_object())
                .map(parse_select_option),
        ),
        "select" => NotionPropertyValue::Select(
            val.get("select")
                .filter(|v| v.is_object())
                .map(parse_select_option),
        ),
        "multi_select" => NotionPropertyValue::MultiSelect(
            val.get("multi_select")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().map(parse_select_option).collect())
                .unwrap_or_default(),
        ),
        "date" => {
            let d = val.get("date");
            NotionPropertyValue::Date {
                start: d
                    .and_then(|x| x.get("start"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                end: d
                    .and_then(|x| x.get("end"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            }
        }
        "checkbox" => NotionPropertyValue::Checkbox(
            val.get("checkbox")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
        "number" => NotionPropertyValue::Number(val.get("number").and_then(Value::as_f64)),
        "people" => NotionPropertyValue::People(
            val.get("people")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|u| {
                            u.get("name")
                                .and_then(Value::as_str)
                                .or_else(|| u.get("id").and_then(Value::as_str))
                                .map(str::to_string)
                        })
                        .collect()
                })
                .unwrap_or_default(),
        ),
        "url" => {
            NotionPropertyValue::Url(val.get("url").and_then(Value::as_str).map(str::to_string))
        }
        "email" => {
            NotionPropertyValue::Email(val.get("email").and_then(Value::as_str).map(str::to_string))
        }
        "phone_number" => NotionPropertyValue::PhoneNumber(
            val.get("phone_number")
                .and_then(Value::as_str)
                .map(str::to_string),
        ),
        "files" => NotionPropertyValue::Files(parse_files_property(val)),
        "relation" => NotionPropertyValue::Relation(
            val.get("relation")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|r| r.get("id").and_then(Value::as_str).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
        ),
        "formula" => NotionPropertyValue::Formula(parse_formula_property(val)),
        "rollup" => NotionPropertyValue::Rollup(parse_rollup_property(val)),
        "created_time" => NotionPropertyValue::CreatedTime(
            val.get("created_time")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        ),
        "last_edited_time" => NotionPropertyValue::LastEditedTime(
            val.get("last_edited_time")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        ),
        "unique_id" => {
            let uid = val.get("unique_id");
            let prefix = uid.and_then(|u| u.get("prefix")).and_then(Value::as_str);
            let num = uid.and_then(|u| u.get("number")).and_then(Value::as_i64);
            let formatted = match (prefix, num) {
                (Some(p), Some(n)) => format!("{p}-{n}"),
                (None, Some(n)) => n.to_string(),
                _ => String::new(),
            };
            NotionPropertyValue::UniqueId(formatted)
        }
        "created_by" | "last_edited_by" => {
            let s = val
                .get(ptype)
                .and_then(|u| {
                    u.get("name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .or_else(|| u.get("id").and_then(Value::as_str))
                })
                .unwrap_or_default()
                .to_string();
            NotionPropertyValue::Other(s)
        }
        "verification" => {
            let s = val
                .get("verification")
                .and_then(|v| v.get("state"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            NotionPropertyValue::Other(s)
        }
        other => NotionPropertyValue::Other(parse_other_property(val, other)),
    }
}
