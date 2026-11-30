//! Single-source-of-truth action registry (`NOTION_ACTIONS`) for `which-key` leader popups,
//! scoped responsive hints, `?` Help groups, and Command Palette commands.

mod descriptors;

use bitefoundry_tui_chrome::ActionRegistry;

use super::Action;
use crate::{
    models::DatabaseViewMode,
    ui::{
        app::{CanvasView, Focus},
        overlays::OverlayKind,
    },
};

pub use descriptors::NOTION_ACTION_DESCRIPTORS;

/// Logical UI scope for filtering [`NOTION_ACTIONS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotionActionScope {
    Sidebar,
    Page,
    Database,
    Comments,
}

impl NotionActionScope {
    #[must_use]
    pub const fn from_state(focus: Focus, active_view: CanvasView) -> Self {
        match focus {
            Focus::Sidebar => Self::Sidebar,
            Focus::Comments => Self::Comments,
            Focus::Canvas | Focus::Overlay => match active_view {
                CanvasView::Page => Self::Page,
                CanvasView::Database => Self::Database,
            },
        }
    }
}

/// Human-readable `which-key` popup title for a registered leader prefix.
#[must_use]
pub const fn leader_title(leader: char) -> &'static str {
    match leader {
        'g' => "g · Go",
        'y' => "y · Yank",
        _ => "Leader",
    }
}

/// Canonical identifier for every action declared in [`NOTION_ACTIONS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotionActionId {
    // Leader `g` (Go)
    GoSidebar,
    GoCanvas,
    GoDatabase,
    GoTop,
    GoBottom,

    // Leader `y` (Yank)
    YankMarkdown,
    YankQuick,
    YankLink,
    YankId,

    // View & Zoom
    ToggleZoom,
    ToggleSidebar,
    TogglePageWidth,
    OpenThemePicker,

    // Navigation & Preview
    OpenCommandPalette,
    PreviewScrollDown,
    PreviewScrollUp,
    PreviewScrollHalfPageDown,
    PreviewScrollHalfPageUp,
    NextFocus,
    NavigateBack,

    // Page Canvas & Authoring
    OpenQuickAppend,
    OpenNewPageModal,
    OpenPageEditor,
    RequestExternalEditor,
    ToggleCommentsDrawer,
    ToggleFavorite,
    ToggleActiveBlock,
    OpenLinkExtractor,
    ToggleShowLinkUrls,
    OpenImagePreview,
    OpenAttachments,
    OpenActiveInBrowser,
    ConfirmArchivePage,

    // Database & Workspace
    DbTableView,
    DbBoardView,
    DbListView,
    OpenDbFilter,
    CycleDbSort,
    BoardMoveCard,
    OpenSearch,
    OpenFilePicker,
    OpenWorkspaceSwitcher,
    RefreshAll,
    FullResync,
    OpenSettings,
    OpenHelp,
    QuitConfirm,
}

impl NotionActionId {
    /// Converts a registry identifier into a dispatchable [`Action`].
    #[must_use]
    pub fn to_action(self) -> Action {
        match self {
            Self::GoSidebar => Action::GoSidebar,
            Self::GoCanvas => Action::GoCanvas,
            Self::GoDatabase => Action::GoDatabase,
            Self::GoTop => Action::ScrollTop,
            Self::GoBottom => Action::ScrollBottom,
            Self::YankMarkdown | Self::YankQuick => Action::CopySelectionOrMarkdown,
            Self::YankLink => Action::CopyActiveLink,
            Self::YankId => Action::CopyActiveId,
            Self::ToggleZoom => Action::ToggleZoom,
            Self::ToggleSidebar => Action::ToggleSidebar,
            Self::TogglePageWidth => Action::TogglePageWidth,
            Self::OpenThemePicker => Action::OpenOverlay(OverlayKind::ThemePicker),
            Self::OpenCommandPalette => Action::OpenOverlay(OverlayKind::CommandPalette),
            Self::PreviewScrollDown => Action::PreviewScrollDown,
            Self::PreviewScrollUp => Action::PreviewScrollUp,
            Self::PreviewScrollHalfPageDown => Action::PreviewScrollHalfPageDown,
            Self::PreviewScrollHalfPageUp => Action::PreviewScrollHalfPageUp,
            Self::NextFocus => Action::NextFocus,
            Self::NavigateBack => Action::NavigateBack,
            Self::OpenQuickAppend => Action::OpenQuickAppend,
            Self::OpenNewPageModal => Action::OpenNewPageModal,
            Self::OpenPageEditor => Action::OpenPageEditor,
            Self::RequestExternalEditor => Action::RequestExternalEditor,
            Self::ToggleCommentsDrawer => Action::ToggleCommentsDrawer,
            Self::ToggleFavorite => Action::ToggleFavorite,
            Self::ToggleActiveBlock => Action::ToggleActiveBlock,
            Self::OpenLinkExtractor => Action::OpenLinkExtractor,
            Self::ToggleShowLinkUrls => Action::ToggleShowLinkUrls,
            Self::OpenImagePreview => Action::OpenImagePreview,
            Self::OpenAttachments => Action::OpenOverlay(OverlayKind::Attachments),
            Self::OpenActiveInBrowser => Action::OpenActiveInBrowser,
            Self::ConfirmArchivePage => Action::ConfirmArchivePage,
            Self::DbTableView => Action::SetDbViewMode(DatabaseViewMode::Table),
            Self::DbBoardView => Action::SetDbViewMode(DatabaseViewMode::Board),
            Self::DbListView => Action::SetDbViewMode(DatabaseViewMode::List),
            Self::OpenDbFilter => Action::OpenDbFilter,
            Self::CycleDbSort => Action::CycleDbSort,
            Self::BoardMoveCard => Action::BoardMoveCardNextColumn,
            Self::OpenSearch => Action::OpenSearch,
            Self::OpenFilePicker => Action::OpenFilePicker,
            Self::OpenWorkspaceSwitcher => Action::OpenOverlay(OverlayKind::WorkspaceSwitcher),
            Self::RefreshAll => Action::RefreshAll,
            Self::FullResync => Action::FullResync,
            Self::OpenSettings => Action::OpenOverlay(OverlayKind::Settings),
            Self::OpenHelp => Action::OpenOverlay(OverlayKind::Help),
            Self::QuitConfirm => Action::QuitConfirm,
        }
    }
}

/// Single-source-of-truth action registry for the Notion TUI.
pub static NOTION_ACTIONS: ActionRegistry<NotionActionId, NotionActionScope> =
    ActionRegistry::new(NOTION_ACTION_DESCRIPTORS);
