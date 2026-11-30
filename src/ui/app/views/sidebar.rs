//! Cached Workspace sidebar tree construction and natural sorting.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use crate::models::{NotionDatabase, NotionPageSummary};

use super::super::state::{AppState, SidebarItem, UiState, SIDEBAR_MAX_TREE_DEPTH};

#[derive(Debug, Clone, PartialEq, Eq)]
struct SidebarCacheKey {
    pages_gen: u64,
    dbs_gen: u64,
    collapsed_gen: u64,
    workspace_id: String,
    pages_len: usize,
    pages_ptr: usize,
    dbs_len: usize,
    dbs_ptr: usize,
    block_owners_len: usize,
    child_positions_len: usize,
    collapsed_len: usize,
    collapsed_hash: u64,
}

pub(in crate::ui::app) struct CachedSidebarItems {
    key: SidebarCacheKey,
    items: Arc<[SidebarItem]>,
}

pub(crate) fn hash_string_set(set: &HashSet<String>) -> u64 {
    let mut acc = 0u64;
    for s in set {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for b in s.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        acc ^= h;
    }
    acc
}

impl AppState {
    pub fn sidebar_items_cached(&self, ui: &UiState) -> Arc<[SidebarItem]> {
        let key = SidebarCacheKey {
            pages_gen: self.pages_gen,
            dbs_gen: self.dbs_gen,
            collapsed_gen: ui.collapsed_gen,
            workspace_id: self.workspace_id.clone(),
            pages_len: self.pages.len(),
            pages_ptr: self.pages.as_ptr() as usize,
            dbs_len: self.databases.len(),
            dbs_ptr: self.databases.as_ptr() as usize,
            block_owners_len: self.block_owner_pages.len(),
            child_positions_len: self.child_page_positions.len(),
            collapsed_len: ui.collapsed_nodes.len(),
            collapsed_hash: hash_string_set(&ui.collapsed_nodes),
        };
        {
            let guard = self
                .sidebar_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(ref cached) = *guard {
                if cached.key == key {
                    return Arc::clone(&cached.items);
                }
            }
        }
        let items: Arc<[SidebarItem]> = Arc::from(self.build_sidebar_items_uncached(ui));
        let mut guard = self
            .sidebar_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some(CachedSidebarItems {
            key,
            items: Arc::clone(&items),
        });
        items
    }

    pub fn build_sidebar_items(&self, ui: &UiState) -> Vec<SidebarItem> {
        self.sidebar_items_cached(ui).to_vec()
    }

    /// Resolves the effective active parent page ID for `page_id` in the workspace tree,
    /// returning `None` when the page sits at the workspace root or its parent is not an
    /// active non-database page.
    pub fn effective_parent_page_id(&self, page_id: &str) -> Option<String> {
        let page = self
            .pages
            .iter()
            .find(|p| !p.archived && p.id == page_id && p.parent_type != "database_id")?;
        let raw_parent = if page.parent_type == "page_id" {
            page.parent_id.as_deref()
        } else if page.parent_type == "block_id" {
            page.parent_id
                .as_deref()
                .and_then(|bid| self.block_owner_pages.get(bid).map(String::as_str))
                .or_else(|| self.block_owner_pages.get(&page.id).map(String::as_str))
        } else {
            None
        }?;
        if raw_parent == page.id.as_str() {
            return None;
        }
        let parent_exists = self
            .pages
            .iter()
            .any(|p| !p.archived && p.parent_type != "database_id" && p.id == raw_parent);
        parent_exists.then(|| raw_parent.to_string())
    }

    /// Returns `true` when `candidate_id` is nested (directly or transitively) under `ancestor_id`.
    pub fn is_descendant_page(&self, ancestor_id: &str, candidate_id: &str) -> bool {
        let mut cur = candidate_id.to_string();
        let mut visited = HashSet::new();
        while visited.insert(cur.clone()) {
            let Some(parent) = self.effective_parent_page_id(&cur) else {
                return false;
            };
            if parent == ancestor_id {
                return true;
            }
            cur = parent;
        }
        false
    }

    fn build_sidebar_items_uncached(&self, ui: &UiState) -> Vec<SidebarItem> {
        let mut items = Vec::new();
        let active_pages: Vec<_> = self.pages.iter().filter(|p| !p.archived).collect();
        let trashed_pages: Vec<_> = self.pages.iter().filter(|p| p.archived).collect();

        self.push_favorites_section(&active_pages, &mut items);
        self.push_workspace_tree_section(&active_pages, &ui.collapsed_nodes, &mut items);
        self.push_databases_section(&mut items);
        push_trash_section(trashed_pages, &mut items);

        items
    }

    fn push_favorites_section(
        &self,
        active_pages: &[&NotionPageSummary],
        items: &mut Vec<SidebarItem>,
    ) {
        let fav_pages: Vec<_> = active_pages
            .iter()
            .copied()
            .filter(|p| p.is_favorite)
            .collect();
        let fav_dbs: Vec<&NotionDatabase> =
            self.databases.iter().filter(|d| d.is_favorite).collect();
        if fav_pages.is_empty() && fav_dbs.is_empty() {
            return;
        }
        items.push(SidebarItem {
            id: "__sec_favorites".into(),
            label: "FAVORITES".into(),
            icon: "★".into(),
            depth: 0,
            is_database: false,
            is_section_header: true,
            collapsible: false,
            collapsed: false,
            is_favorite: true,
            archived: false,
        });
        for p in fav_pages {
            items.push(SidebarItem {
                id: p.id.clone(),
                label: p.display_title().to_string(),
                icon: p.display_icon().to_string(),
                depth: 0,
                is_database: false,
                is_section_header: false,
                collapsible: false,
                collapsed: false,
                is_favorite: true,
                archived: false,
            });
        }
        for d in fav_dbs {
            items.push(SidebarItem {
                id: d.id.clone(),
                label: d.display_title().to_string(),
                icon: d.display_icon().to_string(),
                depth: 0,
                is_database: true,
                is_section_header: false,
                collapsible: false,
                collapsed: false,
                is_favorite: true,
                archived: false,
            });
        }
    }

    fn push_workspace_tree_section(
        &self,
        active_pages: &[&NotionPageSummary],
        collapsed_nodes: &HashSet<String>,
        items: &mut Vec<SidebarItem>,
    ) {
        items.push(SidebarItem {
            id: "__sec_workspace".into(),
            label: "WORKSPACE".into(),
            icon: "".into(),
            depth: 0,
            is_database: false,
            is_section_header: true,
            collapsible: false,
            collapsed: false,
            is_favorite: false,
            archived: false,
        });

        // Database rows are never rendered in WORKSPACE, so they cannot be tree parents either: a
        // subpage nested inside a database row is promoted to a root instead of being orphaned
        // under a parent that never appears.
        let page_ids: HashSet<&str> = active_pages
            .iter()
            .filter(|p| p.parent_type != "database_id")
            .map(|p| p.id.as_str())
            .collect();
        let mut effective_parent: HashMap<&str, &str> = HashMap::new();
        for p in active_pages {
            if p.parent_type == "database_id" {
                continue;
            }
            let parent_page_id: Option<&str> = if p.parent_type == "page_id" {
                p.parent_id.as_deref()
            } else if p.parent_type == "block_id" {
                p.parent_id
                    .as_deref()
                    .and_then(|bid| self.block_owner_pages.get(bid).map(String::as_str))
                    .or_else(|| self.block_owner_pages.get(&p.id).map(String::as_str))
            } else {
                None
            };
            if let Some(pid) = parent_page_id {
                if pid != p.id.as_str() && page_ids.contains(pid) {
                    effective_parent.insert(p.id.as_str(), pid);
                }
            }
        }

        // Break any cycles in parent links by detaching cycle members to roots.
        let mut cycle_nodes: HashSet<&str> = HashSet::new();
        for &start in effective_parent.keys() {
            let mut seen = HashSet::new();
            let mut cur = start;
            while let Some(&next) = effective_parent.get(cur) {
                if !seen.insert(cur) {
                    cycle_nodes.insert(start);
                    break;
                }
                cur = next;
            }
        }

        let mut children_by_parent: HashMap<&str, Vec<&NotionPageSummary>> = HashMap::new();
        let mut roots = Vec::new();
        for &p in active_pages {
            // Never dump database rows as top-level WORKSPACE pages (even if DB wasn't synced yet).
            if p.parent_type == "database_id" {
                continue;
            }
            if !cycle_nodes.contains(p.id.as_str()) {
                if let Some(&pid) = effective_parent.get(p.id.as_str()) {
                    children_by_parent.entry(pid).or_default().push(p);
                    continue;
                }
            }
            roots.push(p);
        }

        let is_untitled = |p: &NotionPageSummary| -> bool {
            let t = p.display_title().trim();
            t.is_empty() || t.eq_ignore_ascii_case("untitled")
        };

        for kids in children_by_parent.values_mut() {
            kids.sort_by_cached_key(|p| {
                let p = *p;
                let pos = self
                    .child_page_positions
                    .get(&p.id)
                    .copied()
                    .unwrap_or(i64::MAX);
                (
                    pos,
                    is_untitled(p),
                    natural_sort_key(p.display_title()),
                    p.id.as_str(),
                )
            });
        }

        roots.sort_by_cached_key(|p| {
            let p = *p;
            (
                is_untitled(p),
                !p.is_favorite,
                natural_sort_key(p.display_title()),
                p.id.as_str(),
            )
        });

        let mut visited = HashSet::new();
        for root in roots {
            push_sidebar_tree_node(
                root,
                0,
                &children_by_parent,
                collapsed_nodes,
                &mut visited,
                items,
            );
        }
    }

    fn push_databases_section(&self, items: &mut Vec<SidebarItem>) {
        if self.databases.is_empty() {
            return;
        }
        items.push(SidebarItem {
            id: "__sec_databases".into(),
            label: "DATABASES".into(),
            icon: "".into(),
            depth: 0,
            is_database: false,
            is_section_header: true,
            collapsible: false,
            collapsed: false,
            is_favorite: false,
            archived: false,
        });
        for db in &self.databases {
            items.push(SidebarItem {
                id: db.id.clone(),
                label: db.display_title().to_string(),
                icon: db.display_icon().to_string(),
                depth: 0,
                is_database: true,
                is_section_header: false,
                collapsible: false,
                collapsed: false,
                is_favorite: db.is_favorite,
                archived: false,
            });
        }
    }
}

fn push_trash_section(trashed_pages: Vec<&NotionPageSummary>, items: &mut Vec<SidebarItem>) {
    if trashed_pages.is_empty() {
        return;
    }
    items.push(SidebarItem {
        id: "__sec_trash".into(),
        label: format!("TRASH ({})", trashed_pages.len()),
        icon: "🗑".into(),
        depth: 0,
        is_database: false,
        is_section_header: true,
        collapsible: false,
        collapsed: false,
        is_favorite: false,
        archived: true,
    });
    for tp in trashed_pages.into_iter().take(5) {
        items.push(SidebarItem {
            id: tp.id.clone(),
            label: tp.display_title().to_string(),
            icon: tp.display_icon().to_string(),
            depth: 0,
            is_database: false,
            is_section_header: false,
            collapsible: false,
            collapsed: false,
            is_favorite: false,
            archived: true,
        });
    }
}

fn push_sidebar_tree_node<'a>(
    node: &'a NotionPageSummary,
    depth: usize,
    children_map: &HashMap<&'a str, Vec<&'a NotionPageSummary>>,
    collapsed: &HashSet<String>,
    visited: &mut HashSet<&'a str>,
    out: &mut Vec<SidebarItem>,
) {
    if !visited.insert(node.id.as_str()) {
        return;
    }
    let has_kids = children_map
        .get(node.id.as_str())
        .is_some_and(|kids| !kids.is_empty());
    // Past the recursion cap the children cannot be listed, so show the node collapsed.
    let is_collapsed = collapsed.contains(&node.id) || depth >= SIDEBAR_MAX_TREE_DEPTH;
    out.push(SidebarItem {
        id: node.id.clone(),
        label: node.display_title().to_string(),
        icon: node.display_icon().to_string(),
        depth,
        is_database: false,
        is_section_header: false,
        collapsible: has_kids,
        collapsed: is_collapsed,
        is_favorite: node.is_favorite,
        archived: false,
    });
    if has_kids && !is_collapsed {
        if let Some(kids) = children_map.get(node.id.as_str()) {
            for kid in kids {
                push_sidebar_tree_node(kid, depth + 1, children_map, collapsed, visited, out);
            }
        }
    }
    visited.remove(node.id.as_str());
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum NatSortChunk {
    Text(String),
    Num(u128, usize),
}

fn natural_sort_key(s: &str) -> Vec<NatSortChunk> {
    let mut chunks = Vec::new();
    let mut chars = s.trim().chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_ascii_digit() {
            let mut num = 0u128;
            let mut len = 0usize;
            while let Some(&d) = chars.peek() {
                if let Some(digit) = d.to_digit(10) {
                    num = num.saturating_mul(10).saturating_add(digit as u128);
                    len += 1;
                    chars.next();
                } else {
                    break;
                }
            }
            chunks.push(NatSortChunk::Num(num, len));
        } else {
            let mut text = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_ascii_digit() {
                    break;
                }
                for lc in c.to_lowercase() {
                    text.push(lc);
                }
                chars.next();
            }
            chunks.push(NatSortChunk::Text(text));
        }
    }
    chunks
}
