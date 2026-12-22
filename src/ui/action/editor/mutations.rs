//! Async page mutations: block append, markdown submit, page creation, and archiving.

use crate::ui::{
    app::{AppState, CanvasView, UiMsg, UiState},
    overlays::{notion_form::NotionFormMode, Overlay},
};

use super::super::{dispatch, selected_db_row_page, Action};

pub(super) fn try_dispatch(
    action: Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> Result<bool, Action> {
    match action {
        Action::SubmitSlashAppend(text) => submit_slash_append(text, app, ui),
        Action::SubmitPageEdit(edited_markdown) => {
            let _ = app.submit_page_edit_markdown(ui, edited_markdown);
        }
        Action::SubmitCreatePage {
            title,
            icon,
            body,
            in_database,
        } => submit_create_page(title, icon, body, in_database, app, ui),
        Action::ConfirmArchivePage => confirm_archive_page(app, ui),
        Action::ConfirmArchivePageById { id, title } => {
            ui.overlays.push(Overlay::confirm_destructive(
                "Archive Page",
                "Archive this page in Notion (moves it to Trash for all workspace members).",
                vec![
                    ("Page".to_string(), title),
                    ("Page ID".to_string(), id.clone()),
                    ("Workspace".to_string(), app.workspace_name.clone()),
                    ("Action".to_string(), "Archive page in Notion".to_string()),
                ],
                Some(Action::ArchivePageById(id)),
            ));
        }
        Action::ArchiveActivePage => {
            if app.active_view != CanvasView::Page {
                return Ok(false);
            }
            let Some(page_id) = app.active_page_id.clone() else {
                return Ok(false);
            };
            return Ok(dispatch(Action::ArchivePageById(page_id), app, ui));
        }
        Action::ArchivePageById(page_id) => archive_page_by_id(page_id, app, ui),
        other => return Err(other),
    }
    Ok(false)
}

fn submit_slash_append(text: String, app: &mut AppState, ui: &mut UiState) {
    if app.active_view != CanvasView::Page {
        ui.warning("Open a page before appending blocks");
        return;
    }
    let Some(page_id) = app.active_page_id.clone() else {
        return;
    };
    // Render the appended blocks in memory immediately (never persisted with synthetic IDs).
    app.apply_optimistic_append_local(&page_id, &text, ui);
    let req_seq = ui.next_page_refresh_seq(&page_id);
    let client = app.client.clone();
    let storage = app.storage.clone();
    let ui_tx = app.ui_tx.clone();
    ui.tasks.begin("append");
    tokio::spawn(async move {
        let res = crate::cli::op_append_blocks(&client, &storage, &page_id, &text).await;
        match res {
            Ok(_) => {
                let ws_id = client.auth().active_workspace_id().await;
                let st = storage.clone();
                let pid = page_id.clone();
                let cached_detail = tokio::task::spawn_blocking(move || {
                    if st.load_cached_children(&ws_id, &pid)?.is_some() {
                        st.load_page_detail(&ws_id, &pid)
                    } else {
                        Ok(None)
                    }
                })
                .await
                .ok()
                .and_then(Result::ok)
                .flatten();
                if let Some(detail) = cached_detail {
                    let _ = ui_tx.send(UiMsg::PageRefreshed {
                        detail: Box::new(detail),
                        seq: req_seq,
                        task_label: "append",
                    });
                } else if let Ok(detail) =
                    crate::sync::sync_page_detail_force(&client, &storage, &page_id).await
                {
                    let _ = ui_tx.send(UiMsg::PageRefreshed {
                        detail: Box::new(detail),
                        seq: req_seq,
                        task_label: "append",
                    });
                } else {
                    let _ = ui_tx.send(UiMsg::TaskDone {
                        label: "append".into(),
                        toast: "Appended blocks".into(),
                    });
                }
            }
            Err(err) => {
                let _ = ui_tx.send(UiMsg::AppendFailed {
                    page_id,
                    text,
                    error: err.to_string(),
                });
            }
        }
    });
}

fn submit_create_page(
    title: String,
    icon: Option<String>,
    body: String,
    in_database: bool,
    app: &AppState,
    ui: &mut UiState,
) {
    let parent_id = if in_database {
        app.active_database_id.clone()
    } else {
        app.active_page_id
            .clone()
            .or_else(|| app.pages.first().map(|p| p.id.clone()))
    };
    let Some(parent) = parent_id else {
        ui.warning("Select a parent page or database first");
        return;
    };
    let client = app.client.clone();
    let storage = app.storage.clone();
    let ui_tx = app.ui_tx.clone();
    ui.tasks.begin("create");
    tokio::spawn(async move {
        let has_body = !body.trim().is_empty();
        let res = crate::cli::op_create_page(
            &client,
            &storage,
            &parent,
            &title,
            icon.as_deref(),
            has_body.then_some(body.as_str()),
            in_database,
            None,
        )
        .await;
        match res {
            Ok(created) => {
                let preview_detail = (!in_database).then(|| {
                    Box::new(crate::ui::app::build_created_page_preview(
                        created.clone(),
                        &body,
                    ))
                });
                let _ = ui_tx.send(UiMsg::PageCreated {
                    page: created,
                    preview_detail,
                });
            }
            Err(err) => {
                let error = err.to_string();
                let msg = if err
                    .downcast_ref::<crate::models::CodedError>()
                    .is_some_and(|e| e.code == "page_partially_created")
                {
                    UiMsg::TaskFailed {
                        label: "create".into(),
                        error,
                    }
                } else {
                    let mode = if in_database {
                        NotionFormMode::NewDatabaseItem
                    } else {
                        NotionFormMode::NewChildPage
                    };
                    UiMsg::CreatePageFailed {
                        draft_key: (parent, mode),
                        title,
                        body,
                        error,
                    }
                };
                let _ = ui_tx.send(msg);
            }
        }
    });
}

fn confirm_archive_page(app: &AppState, ui: &mut UiState) {
    match app.active_view {
        CanvasView::Page => {
            if let Some(detail) = app.active_page_detail.as_ref() {
                ui.overlays.push(Overlay::confirm_destructive(
                    "Archive Page",
                    "Archive this page in Notion (moves it to Trash for all workspace members).",
                    vec![
                        ("Page".to_string(), detail.page.display_title().to_string()),
                        ("Page ID".to_string(), detail.page.id.clone()),
                        ("Workspace".to_string(), app.workspace_name.clone()),
                        ("Action".to_string(), "Archive page in Notion".to_string()),
                    ],
                    Some(Action::ArchiveActivePage),
                ));
            } else {
                ui.warning("Open a page to archive");
            }
        }
        CanvasView::Database => {
            if let Some(row) = selected_db_row_page(app, ui) {
                let db_title = app
                    .active_database()
                    .map(|d| d.display_title().to_string())
                    .unwrap_or_else(|| "Database".to_string());
                ui.overlays.push(Overlay::confirm_destructive(
                    "Archive Database Item",
                    "Archive this database item in Notion (moves it to Trash for all workspace members).",
                    vec![
                        ("Item".to_string(), row.display_title().to_string()),
                        ("Page ID".to_string(), row.id.clone()),
                        ("Database".to_string(), db_title),
                        ("Action".to_string(), "Archive item in Notion".to_string()),
                    ],
                    Some(Action::ArchivePageById(row.id)),
                ));
            } else {
                ui.warning("Select a database item to archive");
            }
        }
    }
}

fn archive_page_by_id(page_id: String, app: &AppState, ui: &mut UiState) {
    let client = app.client.clone();
    let storage = app.storage.clone();
    let ui_tx = app.ui_tx.clone();
    ui.tasks.begin("archive");
    tokio::spawn(async move {
        match crate::cli::op_archive_page(&client, &storage, &page_id, true).await {
            Ok(updated) => {
                let _ = ui_tx.send(UiMsg::PageArchived(updated.id));
            }
            Err(err) => {
                let _ = ui_tx.send(UiMsg::TaskFailed {
                    label: "archive".into(),
                    error: err.to_string(),
                });
            }
        }
    });
}
