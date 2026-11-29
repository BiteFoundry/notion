//! Root UI facade: Notion minimal-chrome breadcrumb bar, collapsible Workspace sidebar,
//! adaptive Page / Database canvas, status bar, and overlay stack.

pub mod action;
pub mod app;
pub mod chrome;
pub mod composer;
pub mod event;
pub mod hitmap;
pub mod keymap;
pub mod nav_pane;
pub mod notification;
pub mod notion_view;
pub mod overlays;
pub mod render;
pub mod theme;
pub mod toast;

pub use self::{chrome::truncate_width, render::draw};
