//! Visible block accessors, database filtering/sorting, Kanban board grouping, and breadcrumbs.

use crate::models::{
    DatabaseSortMode, NotionColor, NotionPage, NotionPageDetail, NotionPropertyValue,
};

use super::{
    super::state::{AppState, BoardColumn, NavTarget, UiState, VisibleBlock},
    block_tree::flatten_visible_blocks,
};

fn ascii_contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    let n = needle_lower.as_bytes();
    if n.is_empty() {
        return true;
    }
    let h = haystack.as_bytes();
    if h.len() < n.len() {
        return false;
    }
    h.windows(n.len()).any(|w| {
        w.iter()
            .zip(n.iter())
            .all(|(&a, &b)| a.to_ascii_lowercase() == b)
    })
}

impl AppState {
    /// Flattens the active page's block tree into visible interactive blocks respecting expanded toggles.
    pub fn visible_blocks(&self, ui: &UiState) -> Vec<VisibleBlock> {
        let Some(detail) = self.active_page_detail.as_ref() else {
            return Vec::new();
        };
        Self::visible_detail_blocks(detail, ui)
    }

    pub fn visible_detail_blocks(detail: &NotionPageDetail, ui: &UiState) -> Vec<VisibleBlock> {
        let mut out = Vec::new();
        flatten_visible_blocks(&detail.blocks, 0, &ui.expanded_toggles, &mut out);
        out
    }

    /// Returns borrowed filtered & sorted rows for the active Database without cloning every `NotionPage`.
    pub fn filtered_sorted_db_row_refs(&self, ui: &UiState) -> Vec<&NotionPage> {
        let q = ui.db_filter.trim().to_ascii_lowercase();
        let mut rows: Vec<&NotionPage> = self
            .active_database_rows
            .iter()
            .filter(|r| !r.archived)
            .filter(|r| {
                if q.is_empty() {
                    true
                } else {
                    ascii_contains_ignore_case(&r.title, &q)
                        || ascii_contains_ignore_case(&r.properties_summary(), &q)
                }
            })
            .collect();

        match ui.db_sort {
            DatabaseSortMode::LastEditedDesc => {
                rows.sort_by(|a, b| b.last_edited_time.cmp(&a.last_edited_time));
            }
            DatabaseSortMode::LastEditedAsc => {
                rows.sort_by(|a, b| a.last_edited_time.cmp(&b.last_edited_time));
            }
            DatabaseSortMode::TitleAsc => {
                rows.sort_by_cached_key(|a| a.title.to_ascii_lowercase());
            }
            DatabaseSortMode::TitleDesc => {
                rows.sort_by_cached_key(|a| std::cmp::Reverse(a.title.to_ascii_lowercase()));
            }
            DatabaseSortMode::StatusAsc => {
                let status_key = |p: &NotionPage| -> String {
                    p.properties
                        .values()
                        .find_map(|v| match v {
                            NotionPropertyValue::Status(Some(o))
                            | NotionPropertyValue::Select(Some(o)) => {
                                Some(o.name.to_ascii_lowercase())
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| "zzz".to_string())
                };
                rows.sort_by_cached_key(|a| status_key(a));
            }
        }
        rows
    }

    /// Returns filtered & sorted rows for the active Database.
    pub fn filtered_sorted_db_rows(&self, ui: &UiState) -> Vec<NotionPage> {
        self.filtered_sorted_db_row_refs(ui)
            .into_iter()
            .cloned()
            .collect()
    }

    /// Groups active Database rows into Kanban columns by `status` (or first `select`) property.
    pub fn build_board_columns(&self, ui: &UiState) -> Vec<BoardColumn> {
        let rows = self.filtered_sorted_db_rows(ui);
        let group_schema = self
            .active_database()
            .and_then(|db| db.board_group_property());

        let (prop_name, prop_type) = match group_schema {
            Some(s) => (s.name.clone(), s.prop_type.clone()),
            None => ("Status".to_string(), "status".to_string()),
        };

        let mut cols: Vec<BoardColumn> = Vec::new();
        if let Some(schema) = group_schema {
            for opt in &schema.options {
                cols.push(BoardColumn {
                    property_name: prop_name.clone(),
                    property_type: prop_type.clone(),
                    label: opt.name.clone(),
                    color: opt.color,
                    cards: Vec::new(),
                    is_synthetic: false,
                });
            }
        }

        for row in rows {
            let (label, color, is_synthetic) = row
                .properties
                .get(&prop_name)
                .and_then(|v| match v {
                    NotionPropertyValue::Status(Some(o)) | NotionPropertyValue::Select(Some(o)) => {
                        Some((o.name.clone(), o.color, false))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| ("No Status".to_string(), NotionColor::Gray, true));

            if let Some(col) = cols
                .iter_mut()
                .find(|c| c.label.eq_ignore_ascii_case(&label))
            {
                col.cards.push(row);
            } else {
                cols.push(BoardColumn {
                    property_name: prop_name.clone(),
                    property_type: prop_type.clone(),
                    label,
                    color,
                    cards: vec![row],
                    is_synthetic,
                });
            }
        }

        if cols.is_empty() {
            cols.push(BoardColumn {
                property_name: prop_name,
                property_type: prop_type,
                label: "Backlog".into(),
                color: NotionColor::Gray,
                cards: Vec::new(),
                is_synthetic: true,
            });
        }
        cols
    }

    /// Breadcrumb trail strings (Workspace / ...history... / Current Item).
    pub fn breadcrumb_labels(&self) -> Vec<String> {
        let mut crumbs = Vec::new();
        for target in &self.nav_stack {
            let label = match target {
                NavTarget::Page(pid) => self
                    .pages
                    .iter()
                    .find(|p| p.id == *pid)
                    .map(|p| format!("{} {}", p.display_icon(), p.display_title()))
                    .unwrap_or_else(|| "Page".into()),
                NavTarget::Database(did) => self
                    .databases
                    .iter()
                    .find(|d| d.id == *did)
                    .map(|d| format!("{} {}", d.display_icon(), d.display_title()))
                    .unwrap_or_else(|| "Database".into()),
            };
            crumbs.push(label);
        }
        crumbs
    }
}
