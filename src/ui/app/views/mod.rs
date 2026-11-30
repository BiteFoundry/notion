//! Sidebar tree builder, visible block flattener, database query/Kanban views, and block tree helpers.

mod block_tree;
mod database;
mod sidebar;

#[cfg(test)]
pub(super) use self::block_tree::flatten_visible_blocks;
pub use self::block_tree::{build_created_page_preview, build_optimistic_append_blocks};
pub(crate) use self::sidebar::hash_string_set;
pub(super) use self::{
    block_tree::{
        all_blocks_have_server_ids, attach_children_in_tree, find_parent_block_id_in_tree,
        insert_sibling_after_in_tree, reconcile_server_block_ids, set_todo_in_tree,
        update_block_in_tree, update_block_media_url_in_tree,
    },
    sidebar::CachedSidebarItems,
};
