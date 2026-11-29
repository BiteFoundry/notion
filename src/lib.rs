#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod auth;
pub mod cli;
pub mod config;
pub mod daemon;
pub mod editor;
pub mod http;
pub mod img_preview;
pub mod mcp;
pub mod models;
pub mod notion;
mod page_edit;
pub mod parser;
pub mod resolver;
pub mod safe_text;
pub mod serve;
pub mod storage;
pub mod sync;
pub mod tui;
pub mod ui;
pub mod updater;
