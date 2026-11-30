use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ratatui::{layout::Rect, text::Line};
use rustc_hash::{FxHashMap, FxHasher};
use smallvec::SmallVec;

use crate::{
    models::{NotionBlockKind, NotionPageDetail},
    ui::{
        app::{AppState, CanvasBlockLayout, UiState, VisibleBlock},
        hitmap::HitTarget,
        theme::Theme,
    },
};

use super::{
    block_editor::rendered_block_prefix_metrics,
    blocks::{attach_block_inline_link_hits, render_block_lines},
};

/// One rendered canvas visual line plus optional full-line hit target and compact
/// stack-allocated inline hits/links (`SmallVec` avoids heap allocs for 0..=2 items).
#[derive(Debug, Clone)]
pub(super) struct RenderedCanvasLine {
    pub(super) line: Line<'static>,
    pub(super) target: Option<HitTarget>,
    pub(super) inline_hits: SmallVec<[(u16, u16, HitTarget); 2]>,
    pub(super) inline_links: SmallVec<[(u16, u16, String); 2]>,
}

impl RenderedCanvasLine {
    #[inline]
    pub(super) fn new(line: Line<'static>, target: Option<HitTarget>) -> Self {
        Self {
            line,
            target,
            inline_hits: SmallVec::new(),
            inline_links: SmallVec::new(),
        }
    }
}

#[inline]
pub(super) fn remap_hit_target_block_idx(target: HitTarget, block_idx: usize) -> HitTarget {
    match target {
        HitTarget::CanvasBlock(_) => HitTarget::CanvasBlock(block_idx),
        HitTarget::TodoToggle(_) => HitTarget::TodoToggle(block_idx),
        HitTarget::ToggleBlock(_) => HitTarget::ToggleBlock(block_idx),
        HitTarget::ChildCard(_) => HitTarget::ChildCard(block_idx),
        HitTarget::MediaChip(_) => HitTarget::MediaChip(block_idx),
        HitTarget::NotionButton(_) => HitTarget::NotionButton(block_idx),
        HitTarget::CodeHtmlPreview(_) => HitTarget::CodeHtmlPreview(block_idx),
        other => other,
    }
}

pub(super) const BLOCK_RENDER_CACHE_MAX: usize = 2048;

const BLOCK_FLAG_SHOW_HREFS: u8 = 1 << 0;
const BLOCK_FLAG_SELECTED: u8 = 1 << 1;
const BLOCK_FLAG_TOGGLE_OPEN: u8 = 1 << 2;
const BLOCK_FLAG_HAS_CHILDREN: u8 = 1 << 3;
const BLOCK_FLAG_HYDRATING: u8 = 1 << 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct BlockRenderKey {
    pub(super) block_id_hash: u64,
    pub(super) rev_hash: u64,
    pub(super) theme_sig: u64,
    pub(super) width: u16,
    pub(super) depth: u16,
    pub(super) flags: u8,
}

#[derive(Clone)]
pub(super) struct RenderedBlock {
    pub(super) lines: Arc<[RenderedCanvasLine]>,
    pub(super) first_prefix_w: u16,
    pub(super) cont_prefix_w: u16,
    pub(super) text_width: u16,
    pub(super) has_leading_toggle: bool,
    pub(super) text_line_offset: usize,
}

pub(super) struct BlockRenderCache {
    entries: FxHashMap<BlockRenderKey, (u64, u64, RenderedBlock)>,
    frame_clock: u64,
    access_seq: u64,
}

impl BlockRenderCache {
    pub(super) fn new() -> Self {
        Self {
            entries: FxHashMap::default(),
            frame_clock: 0,
            access_seq: 0,
        }
    }

    pub(super) fn bump_frame(&mut self) -> u64 {
        self.frame_clock = self.frame_clock.wrapping_add(1);
        self.frame_clock
    }

    fn next_seq(&mut self) -> u64 {
        self.access_seq = self.access_seq.wrapping_add(1);
        self.access_seq
    }

    pub(super) fn get(&mut self, key: &BlockRenderKey, frame: u64) -> Option<RenderedBlock> {
        let seq = self.next_seq();
        let entry = self.entries.get_mut(key)?;
        entry.0 = frame;
        entry.1 = seq;
        Some(entry.2.clone())
    }

    pub(super) fn insert(&mut self, key: BlockRenderKey, frame: u64, val: RenderedBlock) {
        let seq = self.next_seq();
        self.entries.insert(key, (frame, seq, val));
        if self.entries.len() > BLOCK_RENDER_CACHE_MAX {
            self.evict_half(frame);
        }
    }

    fn evict_half(&mut self, current_frame: u64) {
        let target_keep = BLOCK_RENDER_CACHE_MAX / 2;
        if self.entries.len() <= target_keep {
            return;
        }
        let current_frame_count = self
            .entries
            .values()
            .filter(|(f, _, _)| *f == current_frame)
            .count();
        let old_count = self.entries.len() - current_frame_count;
        if old_count > 0
            && current_frame_count > target_keep
            && current_frame_count <= BLOCK_RENDER_CACHE_MAX
        {
            self.entries.retain(|_, (f, _, _)| *f == current_frame);
            return;
        }

        let mut seqs: Vec<u64> = self.entries.values().map(|(_, seq, _)| *seq).collect();
        let pivot_idx = seqs.len().saturating_sub(target_keep);
        let (_, pivot, _) = seqs.select_nth_unstable(pivot_idx);
        let cutoff = *pivot;
        self.entries.retain(|_, (_, seq, _)| *seq >= cutoff);
    }

    #[cfg(test)]
    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}

thread_local! {
    pub(super) static BLOCK_RENDER_CACHE: RefCell<BlockRenderCache> = RefCell::new(BlockRenderCache::new());
    #[cfg(test)]
    pub(super) static RENDERED_BLOCKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn compute_theme_sig(theme: &Theme) -> u64 {
    let mut h = FxHasher::default();
    theme.no_color.hash(&mut h);
    theme.ansi16_only.hash(&mut h);
    theme.is_light.hash(&mut h);
    theme.bg_canvas.hash(&mut h);
    theme.bg_header.hash(&mut h);
    theme.bg_card.hash(&mut h);
    theme.bg_code.hash(&mut h);
    theme.bg_elevated.hash(&mut h);
    theme.bg_selected.hash(&mut h);
    theme.fg_primary.hash(&mut h);
    theme.fg_secondary.hash(&mut h);
    theme.fg_muted.hash(&mut h);
    theme.fg_subtle.hash(&mut h);
    theme.accent.hash(&mut h);
    theme.accent_soft.hash(&mut h);
    theme.success.hash(&mut h);
    theme.warning.hash(&mut h);
    theme.error.hash(&mut h);
    theme.code_fg.hash(&mut h);
    theme.border.hash(&mut h);
    theme.divider.hash(&mut h);
    theme.selection_bg.hash(&mut h);
    theme.selection_fg.hash(&mut h);
    theme.fg.hash(&mut h);
    theme.muted.hash(&mut h);
    h.finish()
}

fn compute_block_render_key(
    vblk: &VisibleBlock,
    selected: bool,
    width: usize,
    ui: &UiState,
    theme_sig: u64,
) -> BlockRenderKey {
    let mut id_h = FxHasher::default();
    vblk.block.id.hash(&mut id_h);
    let block_id_hash = id_h.finish();

    let mut rev_h = FxHasher::default();
    vblk.block.kind.hash(&mut rev_h);
    vblk.numbered_index.hash(&mut rev_h);
    vblk.block.children.len().hash(&mut rev_h);
    if matches!(vblk.block.kind, NotionBlockKind::Table { .. }) {
        for child in &vblk.block.children {
            if let NotionBlockKind::TableRow { cells } = &child.kind {
                cells.hash(&mut rev_h);
            }
        }
    }

    let mut flags = 0u8;
    if ui.show_inline_hrefs {
        flags |= BLOCK_FLAG_SHOW_HREFS;
    }
    if selected {
        flags |= BLOCK_FLAG_SELECTED;
    }
    if vblk.is_toggle_open {
        flags |= BLOCK_FLAG_TOGGLE_OPEN;
    }
    if vblk.block.has_children {
        flags |= BLOCK_FLAG_HAS_CHILDREN;
    }
    if ui.hydrating_blocks.contains(&vblk.block.id) {
        flags |= BLOCK_FLAG_HYDRATING;
    }

    BlockRenderKey {
        block_id_hash,
        rev_hash: rev_h.finish(),
        theme_sig,
        width: width.min(u16::MAX as usize) as u16,
        depth: vblk.depth.min(u16::MAX as usize) as u16,
        flags,
    }
}

fn render_block_uncached(
    vblk: &VisibleBlock,
    selected: bool,
    content_w: usize,
    ui: &UiState,
    theme: &Theme,
) -> RenderedBlock {
    #[cfg(test)]
    RENDERED_BLOCKS.with(|c| c.set(c.get().saturating_add(1)));

    let mut lines: Vec<RenderedCanvasLine> = Vec::new();
    // Render with canonical block index 0; `draw_page_canvas` remaps visible rows on the fly
    // so insertions/expansions above this block never invalidate its cached lines.
    render_block_lines(vblk, 0, selected, content_w, ui, theme, &mut lines);
    if !lines.is_empty() {
        attach_block_inline_link_hits(vblk, theme, &mut lines);
    }
    let (first_prefix_w, cont_prefix_w, has_leading_toggle, text_line_offset) =
        rendered_block_prefix_metrics(vblk, content_w);
    let text_width = (content_w.saturating_sub(first_prefix_w as usize)).max(1) as u16;
    RenderedBlock {
        lines: Arc::from(lines),
        first_prefix_w,
        cont_prefix_w,
        text_width,
        has_leading_toggle,
        text_line_offset,
    }
}

pub(super) fn render_block_cached(
    vblk: &VisibleBlock,
    selected: bool,
    content_w: usize,
    ui: &UiState,
    theme: &Theme,
    theme_sig: u64,
) -> RenderedBlock {
    let key = compute_block_render_key(vblk, selected, content_w, ui, theme_sig);
    BLOCK_RENDER_CACHE.with_borrow_mut(|cache| {
        let frame = cache.frame_clock;
        if let Some(hit) = cache.get(&key, frame) {
            return hit;
        }
        let built = render_block_uncached(vblk, selected, content_w, ui, theme);
        cache.insert(key, frame, built.clone());
        built
    })
}

pub(super) struct ActiveBlockRenderInfo {
    pub(super) visible_idx: usize,
    pub(super) text_start_line: usize,
    pub(super) prefix_w: u16,
    pub(super) wrap_w: u16,
    pub(super) visual_lines: Vec<(usize, usize)>,
    pub(super) cursor_row: usize,
    pub(super) cursor_col: usize,
    pub(super) total_text_rows: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PageCanvasCacheKey {
    page_id: String,
    blocks_gen: u64,
    blocks_len: usize,
    blocks_ptr: usize,
    comments_len: usize,
    media_len: usize,
    is_favorite: bool,
    last_edited_time: Option<String>,
    pub(super) width: u16,
    show_inline_hrefs: bool,
    expanded_toggles_len: usize,
    expanded_toggles_hash: u64,
    hydrating_blocks_len: usize,
    hydrating_blocks_hash: u64,
    theme: Theme,
}

impl PageCanvasCacheKey {
    pub(super) fn from_state(
        app: &AppState,
        detail: &NotionPageDetail,
        ui: &UiState,
        theme: &Theme,
        width: u16,
    ) -> Self {
        Self {
            page_id: detail.page.id.clone(),
            blocks_gen: app.blocks_gen,
            blocks_len: detail.blocks.len(),
            blocks_ptr: detail.blocks.as_ptr() as usize,
            comments_len: detail.comments.len(),
            media_len: detail.media.len(),
            is_favorite: detail.page.is_favorite,
            last_edited_time: detail.page.last_edited_time.clone(),
            width,
            show_inline_hrefs: ui.show_inline_hrefs,
            expanded_toggles_len: ui.expanded_toggles.len(),
            expanded_toggles_hash: crate::ui::app::hash_string_set(&ui.expanded_toggles),
            hydrating_blocks_len: ui.hydrating_blocks.len(),
            hydrating_blocks_hash: crate::ui::app::hash_string_set(&ui.hydrating_blocks),
            theme: theme.clone(),
        }
    }
}

pub(crate) struct PageCanvasSceneCache {
    pub(super) key: PageCanvasCacheKey,
    pub(super) scene: Arc<PageCanvasScene>,
}

#[derive(Clone)]
pub(super) enum CanvasSegment {
    Static(Arc<[RenderedCanvasLine]>),
    Block {
        visible_idx: usize,
        block_id: String,
        lines: Arc<[RenderedCanvasLine]>,
        first_prefix_w: u16,
        cont_prefix_w: u16,
        text_width: u16,
        has_leading_toggle: bool,
        text_line_offset: usize,
    },
}

pub(super) struct PageCanvasScene {
    pub(super) theme_sig: u64,
    pub(super) segments: Arc<[CanvasSegment]>,
    /// Cumulative line counts per segment: `prefix_sums[i]` = total lines in `segments[0..=i]`.
    pub(super) prefix_sums: Arc<[usize]>,
    /// Inclusive `(start_line, end_line)` for each visible block index (`None` if zero lines).
    pub(super) block_ranges: Arc<[Option<(usize, usize)>]>,
    pub(super) visible_blocks: Arc<[VisibleBlock]>,
    pub(super) active_block_edit: Option<ActiveBlockRenderInfo>,
}

impl PageCanvasScene {
    #[inline]
    pub(super) fn total_lines(&self) -> usize {
        self.prefix_sums.last().copied().unwrap_or(0)
    }

    #[inline]
    pub(super) fn block_range_for(&self, visible_idx: usize) -> Option<(usize, usize)> {
        self.block_ranges.get(visible_idx).copied().flatten()
    }

    /// Visits only visible lines in `scroll..(scroll + view_h)` in O(log S + view_h)
    /// using binary search (`partition_point`) over `prefix_sums`.
    pub(super) fn for_each_visible_line(
        &self,
        scroll: usize,
        view_h: usize,
        mut f: impl FnMut(usize, Option<usize>, usize, &RenderedCanvasLine),
    ) {
        let total = self.total_lines();
        let end = scroll.saturating_add(view_h).min(total);
        if scroll >= end {
            return;
        }
        let mut seg_idx = self.prefix_sums.partition_point(|&cum| cum <= scroll);
        let mut global_idx = scroll;
        while global_idx < end && seg_idx < self.segments.len() {
            let seg_start = if seg_idx == 0 {
                0
            } else {
                self.prefix_sums[seg_idx - 1]
            };
            let local_start = global_idx.saturating_sub(seg_start);
            let (seg_block_idx, lines): (Option<usize>, &[RenderedCanvasLine]) =
                match &self.segments[seg_idx] {
                    CanvasSegment::Static(lines) => (None, lines),
                    CanvasSegment::Block {
                        visible_idx, lines, ..
                    } => (Some(*visible_idx), lines),
                };
            let take = (end - global_idx).min(lines.len().saturating_sub(local_start));
            for (i, line) in lines[local_start..local_start + take].iter().enumerate() {
                f(global_idx, seg_block_idx, local_start + i, line);
                global_idx += 1;
            }
            seg_idx += 1;
        }
    }

    /// Collects `CanvasBlockLayout` entries ONLY for block segments intersecting `scroll..view_end`
    /// in O(log S + visible_blocks) via `prefix_sums` binary search.
    pub(super) fn collect_visible_block_layouts(
        &self,
        scroll: usize,
        view_h: usize,
        content_area: Rect,
        out: &mut Vec<CanvasBlockLayout>,
    ) {
        let total = self.total_lines();
        let view_end = scroll.saturating_add(view_h).min(total);
        if scroll >= view_end {
            return;
        }
        let mut seg_idx = self.prefix_sums.partition_point(|&cum| cum <= scroll);
        while seg_idx < self.segments.len() {
            let seg_start = if seg_idx == 0 {
                0
            } else {
                self.prefix_sums[seg_idx - 1]
            };
            if seg_start >= view_end {
                break;
            }
            let seg_end_excl = self.prefix_sums[seg_idx];
            if seg_end_excl > seg_start {
                if let CanvasSegment::Block {
                    visible_idx,
                    ref block_id,
                    first_prefix_w,
                    cont_prefix_w,
                    text_width,
                    has_leading_toggle,
                    text_line_offset,
                    ..
                } = self.segments[seg_idx]
                {
                    let end_line = seg_end_excl - 1;
                    let text_start_line = seg_start.saturating_add(text_line_offset).min(end_line);
                    let first_screen_row = content_area
                        .y
                        .saturating_add(seg_start.saturating_sub(scroll) as u16);
                    let last_screen_row = content_area.y.saturating_add(
                        end_line
                            .saturating_sub(scroll)
                            .min(view_h.saturating_sub(1)) as u16,
                    );
                    let text_first_screen_row = content_area
                        .y
                        .saturating_add(text_start_line.saturating_sub(scroll) as u16);
                    out.push(CanvasBlockLayout {
                        visible_idx,
                        block_id: block_id.clone(),
                        first_screen_row,
                        last_screen_row,
                        text_first_screen_row,
                        first_text_x: content_area.x.saturating_add(first_prefix_w),
                        cont_text_x: content_area.x.saturating_add(cont_prefix_w),
                        text_width,
                        has_leading_toggle,
                    });
                }
            }
            seg_idx += 1;
        }
    }

    #[cfg(test)]
    pub(super) fn flatten_lines(&self) -> Vec<(Line<'static>, Option<HitTarget>)> {
        let mut out = Vec::with_capacity(self.total_lines());
        for seg in self.segments.iter() {
            match seg {
                CanvasSegment::Static(lines) => {
                    for l in lines.iter() {
                        out.push((l.line.clone(), l.target));
                    }
                }
                CanvasSegment::Block {
                    visible_idx, lines, ..
                } => {
                    for l in lines.iter() {
                        out.push((
                            l.line.clone(),
                            l.target
                                .map(|t| remap_hit_target_block_idx(t, *visible_idx)),
                        ));
                    }
                }
            }
        }
        out
    }

    #[cfg(test)]
    pub(super) fn flatten_inline_hits(&self) -> Vec<(usize, u16, u16, HitTarget)> {
        let mut out = Vec::new();
        let mut line_idx = 0usize;
        for seg in self.segments.iter() {
            match seg {
                CanvasSegment::Static(lines) => {
                    for l in lines.iter() {
                        for &(rx, w, hit) in &l.inline_hits {
                            out.push((line_idx, rx, w, hit));
                        }
                        line_idx += 1;
                    }
                }
                CanvasSegment::Block {
                    visible_idx, lines, ..
                } => {
                    for l in lines.iter() {
                        for &(rx, w, hit) in &l.inline_hits {
                            out.push((
                                line_idx,
                                rx,
                                w,
                                remap_hit_target_block_idx(hit, *visible_idx),
                            ));
                        }
                        line_idx += 1;
                    }
                }
            }
        }
        out
    }
}
