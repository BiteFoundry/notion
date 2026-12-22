//! TUI presentation and interaction state (`UiState`).

use std::collections::{HashMap, HashSet};

use bitefoundry_theme::ThemePickerLayout;
use bitefoundry_tui_chrome::{IconSet, LeaderState};
use bitefoundry_tui_mouse::{
    ClickTracker, DragDropState, DragSelectionState, HoverState, PaneDividerDrag, ScrollbarDrag,
};
use ratatui::layout::Rect;

use crate::{
    config::{AppConfig, DensityMode, PageWidthMode},
    img_preview::{TerminalGraphicsCaps, TerminalImageProtocol},
    models::{DatabaseSortMode, DatabaseViewMode, NotionBlock},
    ui::{
        hitmap::{DividerId, HitMap, HitTarget, ScrollId},
        keymap::KeyMap,
        overlays::{notion_form::NotionFormMode, Overlay},
        theme::Theme,
        toast::{TaskBoard, ToastQueue},
    },
};

use super::{
    super::editor_state::{CanvasBlockLayout, CanvasLinkHit, InlineBlockEditor, InlinePageEditor},
    types::{Focus, NarrowPane, NotionDragPayload, NotionDropTarget, PendingPixelGraphic},
};

pub struct UiState {
    pub focus: Focus,
    pub narrow_pane: NarrowPane,
    pub show_sidebar: bool,
    pub zoomed_pane: Option<Focus>,
    pub leader: Option<LeaderState>,
    pub icons: IconSet,
    pub page_width: PageWidthMode,
    pub density: DensityMode,
    pub inline_images: bool,
    pub show_inline_hrefs: bool,
    pub theme: Theme,
    pub theme_before_picker: Option<Theme>,
    pub keymap: KeyMap,
    pub hitmap: HitMap,
    pub toasts: ToastQueue,
    pub tasks: TaskBoard,
    pub overlays: Vec<Overlay>,
    pub inline_editor: Option<InlinePageEditor>,
    pub block_editor: Option<InlineBlockEditor>,
    pub canvas_block_layouts: Vec<CanvasBlockLayout>,
    pub canvas_link_hits: Vec<CanvasLinkHit>,
    pub page_confirmed_blocks: HashMap<String, Vec<NotionBlock>>,
    pub optimistic_block_seq: u64,
    pub cursor_pos: Option<(u16, u16)>,
    pub page_edit_generations: HashMap<String, u64>,
    pub page_synced_generations: HashMap<String, u64>,
    pub page_sync_in_flight: HashMap<String, String>,
    pub pending_page_sync: HashMap<String, (u64, String, Vec<NotionBlock>)>,
    pub page_refresh_seq: HashMap<String, u64>,
    pub preview_request_seq: u64,
    pub sidebar_selected: usize,
    pub sidebar_scroll: usize,
    pub sidebar_follow_selected: bool,
    pub collapsed_nodes: HashSet<String>,
    pub collapsed_gen: u64,
    pub expanded_toggles: HashSet<String>,
    /// Blocks whose unloaded children are being fetched on demand (toggle expanded past the
    /// recursive tree-fetch depth cap).
    pub hydrating_blocks: HashSet<String>,
    pub selected_block: usize,
    pub canvas_scroll: u16,
    pub canvas_follow_selected: bool,
    pub(crate) canvas_scene_cache: Option<crate::ui::notion_view::PageCanvasSceneCache>,
    pub comments_drawer_open: bool,
    pub comments_scroll: u16,
    pub comment_reply_input: String,
    pub comment_drafts: HashMap<String, std::collections::VecDeque<String>>,
    pub db_view_mode: DatabaseViewMode,
    pub db_sort: DatabaseSortMode,
    pub db_filter: String,
    /// Cancelled New Page / New Database Item drafts (title, body) by (parent, form).
    pub form_drafts: HashMap<(String, NotionFormMode), (String, String)>,
    pub db_selected_row: usize,
    pub db_board_col: usize,
    pub db_board_row: usize,
    pub spinner_tick: usize,
    pub poll_retrying: bool,
    pub editor_requested: bool,
    pub term_width: u16,
    pub term_height: u16,
    pub graphics_caps: TerminalGraphicsCaps,
    pub kitty_keyboard_supported: bool,
    pub pending_pixel_graphics: Vec<PendingPixelGraphic>,
    pub active_pixel_graphic: Option<(String, Rect, TerminalImageProtocol)>,
    pub sidebar_width_override: Option<u16>,
    pub comments_width_override: Option<u16>,
    pub theme_picker_layout: ThemePickerLayout,
    pub theme_picker_hover: Option<usize>,
    pub mouse_clicks: ClickTracker,
    pub drag_selection: DragSelectionState,
    pub item_drag: DragDropState<NotionDragPayload, NotionDropTarget>,
    pub divider_drag: PaneDividerDrag<DividerId>,
    pub scrollbar_drag: ScrollbarDrag<ScrollId>,
    pub hover: HoverState,
    pub mouse_capture_sync_needed: bool,
    pub pending_osc52: Option<String>,
}

impl Default for UiState {
    fn default() -> Self {
        Self::new()
    }
}

impl UiState {
    pub fn stash_comment(&mut self, page: Option<&String>) {
        if let Some(id) = page.filter(|_| !self.comment_reply_input.is_empty()) {
            self.comment_drafts
                .entry(id.clone())
                .or_default()
                .push_front(std::mem::take(&mut self.comment_reply_input));
        }
    }

    pub fn resume_comment(&mut self, page: Option<&String>) {
        if !self.comment_reply_input.is_empty() {
            return;
        }
        let Some(id) = page else {
            return;
        };
        if let Some(queue) = self.comment_drafts.get_mut(id) {
            if let Some(text) = queue.pop_front() {
                self.comment_reply_input = text;
            }
            if queue.is_empty() {
                self.comment_drafts.remove(id);
            }
            self.info("Restored comment draft");
        }
    }

    pub fn new() -> Self {
        Self::from_config(&AppConfig::default())
    }

    pub fn from_config(cfg: &AppConfig) -> Self {
        Self {
            focus: Focus::Sidebar,
            narrow_pane: NarrowPane::Canvas,
            show_sidebar: cfg.show_sidebar,
            zoomed_pane: None,
            leader: None,
            icons: IconSet::unicode(),
            page_width: cfg.page_width,
            density: cfg.density,
            inline_images: cfg.inline_images,
            show_inline_hrefs: cfg.show_inline_hrefs,
            theme: Theme::resolve_theme(
                cfg.theme,
                cfg.theme_name.as_deref(),
                None,
                &crate::config::config_dir(),
            ),
            theme_before_picker: None,
            keymap: KeyMap,
            hitmap: HitMap::new(),
            toasts: ToastQueue::new(),
            tasks: TaskBoard::default(),
            overlays: Vec::new(),
            inline_editor: None,
            block_editor: None,
            canvas_block_layouts: Vec::new(),
            canvas_link_hits: Vec::new(),
            page_confirmed_blocks: HashMap::new(),
            optimistic_block_seq: 0,
            cursor_pos: None,
            page_edit_generations: HashMap::new(),
            page_synced_generations: HashMap::new(),
            page_sync_in_flight: HashMap::new(),
            pending_page_sync: HashMap::new(),
            page_refresh_seq: HashMap::new(),
            preview_request_seq: 0,
            sidebar_selected: 0,
            sidebar_scroll: 0,
            sidebar_follow_selected: true,
            collapsed_nodes: HashSet::new(),
            collapsed_gen: 0,
            expanded_toggles: HashSet::new(),
            hydrating_blocks: HashSet::new(),
            selected_block: 0,
            canvas_scroll: 0,
            canvas_follow_selected: false,
            canvas_scene_cache: None,
            comments_drawer_open: false,
            comments_scroll: 0,
            comment_reply_input: String::new(),
            comment_drafts: HashMap::new(),
            db_view_mode: DatabaseViewMode::Table,
            db_sort: DatabaseSortMode::LastEditedDesc,
            db_filter: String::new(),
            form_drafts: HashMap::new(),
            db_selected_row: 0,
            db_board_col: 0,
            db_board_row: 0,
            spinner_tick: 0,
            poll_retrying: false,
            editor_requested: false,
            term_width: 120,
            term_height: 36,
            graphics_caps: TerminalGraphicsCaps::default(),
            kitty_keyboard_supported: false,
            pending_pixel_graphics: Vec::new(),
            active_pixel_graphic: None,
            sidebar_width_override: None,
            comments_width_override: None,
            theme_picker_layout: ThemePickerLayout::default(),
            theme_picker_hover: None,
            mouse_clicks: ClickTracker::new(),
            drag_selection: DragSelectionState::default(),
            item_drag: DragDropState::new(),
            divider_drag: PaneDividerDrag::new(),
            scrollbar_drag: ScrollbarDrag::new(),
            hover: HoverState::new(),
            mouse_capture_sync_needed: false,
            pending_osc52: None,
        }
    }

    pub fn from_config_with_options(cfg: &AppConfig, no_nerd_fonts: bool) -> Self {
        let mut s = Self::from_config(cfg);
        s.icons = IconSet::resolve(no_nerd_fonts);
        s
    }

    pub fn is_zoomed(&self) -> bool {
        self.zoomed_pane.is_some()
    }

    pub fn focus(&self) -> Focus {
        if !self.overlays.is_empty() {
            Focus::Overlay
        } else {
            self.focus
        }
    }

    /// The workspace pane whose rendered origin matches `pane` (none while an overlay is open).
    pub fn selection_focus(&self, pane: Rect) -> Option<Focus> {
        if !self.overlays.is_empty() {
            return None;
        }
        [Focus::Sidebar, Focus::Comments, Focus::Canvas]
            .into_iter()
            .find(|&f| {
                self.hitmap
                    .region_of(HitTarget::Pane(f))
                    .is_some_and(|r| (r.x, r.y) == (pane.x, pane.y))
            })
    }

    /// Logical scroll offset of the drag-selectable `pane` (`0` for overlays / fixed panes).
    pub fn selection_scroll(&self, pane: Rect) -> usize {
        match self.selection_focus(pane) {
            Some(Focus::Sidebar) => self.sidebar_scroll,
            Some(Focus::Comments) => self.comments_scroll.into(),
            Some(Focus::Canvas) => self
                .inline_editor
                .as_ref()
                .map_or(self.canvas_scroll, |ed| ed.scroll_y)
                .into(),
            _ => 0,
        }
    }

    pub fn accepts_text_input(&self) -> bool {
        if let Some(top) = self.overlays.last() {
            return top.accepts_text();
        }
        if (self.inline_editor.is_some() || self.block_editor.is_some())
            && self.focus == Focus::Canvas
        {
            return true;
        }
        self.focus == Focus::Comments
    }

    pub fn has_unsaved_edits(&self) -> bool {
        self.inline_editor
            .as_ref()
            .is_some_and(|ed| ed.is_dirty() || ed.sync_in_flight)
            || self.block_editor.as_ref().is_some_and(|b| b.dirty)
            || !self.page_sync_in_flight.is_empty()
            || !self.pending_page_sync.is_empty()
    }

    pub fn info(&mut self, msg: impl Into<String>) {
        self.toasts.info(msg);
    }

    pub fn success(&mut self, msg: impl Into<String>) {
        self.toasts.success(msg);
    }

    pub fn warning(&mut self, msg: impl Into<String>) {
        self.toasts.warning(msg);
    }

    pub fn error(&mut self, msg: impl Into<String>) {
        self.toasts.error(msg);
    }

    pub fn next_page_refresh_seq(&mut self, page_id: &str) -> u64 {
        let entry = self
            .page_refresh_seq
            .entry(page_id.to_string())
            .or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    }

    pub fn bump_preview_request_seq(&mut self) -> u64 {
        self.preview_request_seq = self.preview_request_seq.wrapping_add(1);
        self.preview_request_seq
    }
}
