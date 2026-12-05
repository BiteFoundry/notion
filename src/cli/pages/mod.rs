//! Notion page CLI subcommands and shared page domain operations.

mod read;
mod write;

use std::{fs, path::PathBuf};

use anyhow::{bail, Context, Result};
use bitefoundry_runtime::cli::read_text_input;
use serde_json::{json, Value};

use crate::{
    config,
    models::{coded, NotionPage},
    notion::NotionClient,
    parser::incomplete_block_ids,
    resolver,
    safe_text::{sanitize_terminal_inline, sanitize_terminal_text},
    storage::Storage,
    sync,
};

use super::{
    args::PagesCommand,
    blocks::{apply_page_edit, op_append_blocks, op_replace_page_markdown},
    format::{
        list_envelope, print_json, print_page_ansi, read_body_or_file, warn_incomplete_blocks,
        warn_more_results,
    },
};

pub use read::{
    op_get_page, op_get_page_compact, op_get_page_fields, op_get_page_for_output,
    op_get_page_with_options, op_list_pages,
};
pub(crate) use write::op_update_page_metadata;
pub use write::{op_archive_page, op_create_page, op_patch_page, PagePatch};

struct PagesCtx<'a> {
    cfg: &'a config::AppConfig,
    theme_override: Option<&'a str>,
    no_nerd_fonts: bool,
    client: &'a NotionClient,
    storage: &'a Storage,
}

struct ListPagesArgs {
    archived: bool,
    refresh: bool,
    offline: bool,
    limit: usize,
    cursor: Option<String>,
    as_json: bool,
}

struct GetPageArgs {
    page: String,
    format: String,
    refresh: bool,
    offline: bool,
    as_json: bool,
    full: bool,
    compact: bool,
    fields: Vec<String>,
    as_print: bool,
    pager: bool,
}

struct CreatePageArgs {
    parent: String,
    title: String,
    icon: Option<String>,
    body: Option<String>,
    file: Option<PathBuf>,
    database: bool,
    as_json: bool,
}

pub(super) async fn handle_pages_cmd(
    cfg: &config::AppConfig,
    theme_override: Option<&str>,
    no_nerd_fonts: bool,
    client: &NotionClient,
    storage: &Storage,
    action: PagesCommand,
) -> Result<()> {
    let ctx = PagesCtx {
        cfg,
        theme_override,
        no_nerd_fonts,
        client,
        storage,
    };
    match action {
        PagesCommand::List {
            archived,
            refresh,
            offline,
            limit,
            cursor,
            json: as_json,
        } => {
            handle_list(
                &ctx,
                ListPagesArgs {
                    archived,
                    refresh,
                    offline,
                    limit,
                    cursor,
                    as_json,
                },
            )
            .await
        }
        PagesCommand::Get {
            page,
            format,
            refresh,
            offline,
            json: as_json,
            full,
            compact,
            fields,
            print: as_print,
            pager,
        } => {
            handle_get(
                &ctx,
                GetPageArgs {
                    page,
                    format,
                    refresh,
                    offline,
                    as_json,
                    full,
                    compact,
                    fields,
                    as_print,
                    pager,
                },
            )
            .await
        }
        PagesCommand::Create {
            parent,
            title,
            icon,
            body,
            file,
            database,
            json: as_json,
        } => {
            handle_create(
                &ctx,
                CreatePageArgs {
                    parent,
                    title,
                    icon,
                    body,
                    file,
                    database,
                    as_json,
                },
            )
            .await
        }
        PagesCommand::Append {
            page,
            body,
            file,
            json: as_json,
            full,
        } => handle_append(&ctx, page, body, file, as_json, full).await,
        PagesCommand::Edit {
            page,
            title,
            icon,
            editor,
            file,
            json: as_json,
        } => handle_edit(&ctx, page, title, icon, editor, file, as_json).await,
        PagesCommand::Export {
            page,
            out,
            offline,
            json: as_json,
        } => handle_export(&ctx, page, out, offline, as_json).await,
        PagesCommand::Archive {
            page,
            unarchive,
            json: as_json,
        } => handle_archive(&ctx, page, unarchive, as_json).await,
    }
}

async fn handle_list(ctx: &PagesCtx<'_>, args: ListPagesArgs) -> Result<()> {
    let list = op_list_pages(
        ctx.client,
        ctx.storage,
        args.archived,
        args.refresh,
        args.offline,
        args.limit,
        args.cursor.as_deref(),
    )
    .await?;
    if args.as_json {
        print_json(&list_envelope("pages", &list))?;
    } else {
        for p in &list.items {
            let fav = if p.is_favorite { "★ " } else { "" };
            println!(
                "{fav}{} {} ({})",
                sanitize_terminal_inline(p.display_icon()),
                sanitize_terminal_inline(p.display_title()),
                sanitize_terminal_inline(&p.id)
            );
        }
        warn_more_results(&list);
    }
    Ok(())
}

async fn handle_get(ctx: &PagesCtx<'_>, args: GetPageArgs) -> Result<()> {
    let _ = args.compact;
    if args.as_json && !args.fields.is_empty() {
        let val = op_get_page_fields(
            ctx.client,
            ctx.storage,
            &args.page,
            args.refresh,
            args.offline,
            &args.fields,
        )
        .await?;
        print_json(&val)?;
    } else if args.as_json && !args.full {
        let val = op_get_page_compact(
            ctx.client,
            ctx.storage,
            &args.page,
            args.refresh,
            args.offline,
            |id| format!("notion pages get {id} --json --full"),
        )
        .await?;
        print_json(&val)?;
    } else if args.as_json {
        let (detail, comments_has_more) = op_get_page_for_output(
            ctx.client,
            ctx.storage,
            &args.page,
            args.refresh,
            args.offline,
        )
        .await?;
        print_json(&detail.full_json(comments_has_more))?;
    } else {
        let detail = op_get_page_with_options(
            ctx.client,
            ctx.storage,
            &args.page,
            args.refresh,
            args.offline,
        )
        .await?;
        if let Some(error) = &detail.comments_error {
            eprintln!("Could not load comments: {error}");
        }
        if args.as_print || args.pager {
            print_page_ansi(
                &detail,
                ctx.cfg,
                ctx.theme_override,
                ctx.no_nerd_fonts,
                args.pager,
            )?;
        } else {
            match args.format.as_str() {
                "plain" => println!("{}", sanitize_terminal_text(&detail.page.plain_text)),
                "blocks" => print_json(&detail.blocks)?,
                _ => {
                    println!(
                        "# {} {}\n",
                        sanitize_terminal_inline(detail.page.display_icon()),
                        sanitize_terminal_inline(detail.page.display_title())
                    );
                    println!("{}", sanitize_terminal_text(&detail.markdown));
                }
            }
        }
        warn_incomplete_blocks(&detail.blocks);
    }
    Ok(())
}

async fn handle_create(ctx: &PagesCtx<'_>, args: CreatePageArgs) -> Result<()> {
    let md = read_body_or_file(args.body, args.file)?;
    let created = op_create_page(
        ctx.client,
        ctx.storage,
        &args.parent,
        &args.title,
        args.icon.as_deref(),
        md.as_deref(),
        args.database,
        None,
    )
    .await?;
    if args.as_json {
        print_json(&created)?;
    } else {
        println!(
            "Created page '{}' ({}) -> {}",
            sanitize_terminal_inline(&created.title),
            sanitize_terminal_inline(&created.id),
            sanitize_terminal_inline(&created.url)
        );
    }
    Ok(())
}

async fn handle_append(
    ctx: &PagesCtx<'_>,
    page: String,
    body: Option<String>,
    file: Option<PathBuf>,
    as_json: bool,
    full: bool,
) -> Result<()> {
    let text = read_body_or_file(body, file)?
        .ok_or_else(|| anyhow::anyhow!("Provide content via positional body or --file"))?;
    let blocks = op_append_blocks(ctx.client, ctx.storage, &page, &text).await?;
    if as_json {
        if full {
            print_json(&json!({ "ok": true, "appended": blocks.len(), "blocks": blocks }))?;
        } else {
            let block_ids: Vec<&str> = blocks.iter().map(|b| b.id.as_str()).collect();
            print_json(&json!({
                "ok": true,
                "appended": blocks.len(),
                "block_ids": block_ids,
            }))?;
        }
    } else {
        println!("Appended {} block(s).", blocks.len());
    }
    Ok(())
}

async fn edit_page_in_editor(
    client: &NotionClient,
    storage: &Storage,
    page_id: &str,
) -> Result<NotionPage> {
    let detail = sync::sync_page_detail_force(client, storage, page_id).await?;
    let initial = crate::page_edit::editor_markdown_for_detail(&detail);
    let edited = crate::editor::external_edit(&initial)
        .context("Failed to edit page in external $EDITOR")?;
    if edited.trim_end() == initial.trim_end() {
        return Ok(detail.page);
    }
    let save_result: Result<NotionPage> = async {
        let _ = crate::page_edit::PageEdit::plan(page_id, &detail.blocks, &edited)?;
        let fresh = client.fetch_block_tree(page_id, None).await?;
        if !crate::page_edit::same_edit_baseline(&detail.blocks, &fresh) {
            bail!("Page blocks changed while the editor was open. Reopen the page before saving.");
        }
        Ok(
            apply_page_edit(client, storage, page_id, &edited, Some(fresh), false)
                .await?
                .page,
        )
    }
    .await;
    match save_result {
        Ok(page) => Ok(page),
        Err(err) => match crate::page_edit::save_edit_recovery(page_id, &edited) {
            Ok(path) => {
                bail!(
                    "{err}\nEdited text saved for recovery at: {}",
                    path.display()
                );
            }
            Err(_) => Err(err),
        },
    }
}

async fn handle_edit(
    ctx: &PagesCtx<'_>,
    page: String,
    title: Option<String>,
    icon: Option<String>,
    editor: bool,
    file: Option<PathBuf>,
    as_json: bool,
) -> Result<()> {
    // Read the new body before any write; `-` reads stdin.
    let markdown = read_text_input(None, file.as_deref())?;
    let ws_id = ctx.client.auth().active_workspace_id().await;
    let page_id =
        resolver::resolve_page_id_for_write(ctx.storage, ctx.client, &ws_id, &page, false).await?;
    let edited_page = if editor {
        Some(edit_page_in_editor(ctx.client, ctx.storage, &page_id).await?)
    } else if let Some(markdown) = markdown {
        let detail =
            op_replace_page_markdown(ctx.client, ctx.storage, &page_id, &markdown, None).await?;
        Some(detail.page)
    } else {
        None
    };
    let icon_opt = icon
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(Some);
    let updated = if title.is_some() || icon_opt.is_some() {
        op_update_page_metadata(
            ctx.client,
            ctx.storage,
            &page_id,
            title.as_deref().map(Some),
            icon_opt,
        )
        .await?
    } else if let Some(page) = edited_page {
        page
    } else {
        return Err(coded(
            "invalid_input",
            "Provide --title, --icon, --editor, or --file",
        ));
    };
    if as_json {
        print_json(&updated)?;
    } else {
        println!(
            "Updated page '{}' ({}).",
            sanitize_terminal_inline(&updated.title),
            sanitize_terminal_inline(&updated.id)
        );
    }
    Ok(())
}

async fn handle_export(
    ctx: &PagesCtx<'_>,
    page: String,
    out: Option<PathBuf>,
    offline: bool,
    as_json: bool,
) -> Result<()> {
    let detail = op_get_page(ctx.client, ctx.storage, &page, offline).await?;
    let full_md = format!("# {}\n\n{}\n", detail.page.display_title(), detail.markdown);
    if let Some(ref path) = out {
        config::ensure_parent(path)?;
        fs::write(path, full_md.as_bytes())?;
    }
    if as_json {
        if let Some(path) = out {
            print_json(&json!({
                "ok": true,
                "page_id": detail.page.id,
                "title": detail.page.title,
                "path": path.to_string_lossy().into_owned(),
                "bytes": full_md.len(),
                "incomplete_blocks": incomplete_block_ids(&detail.blocks),
            }))?;
        } else {
            print_json(&json!({
                "ok": true,
                "page_id": detail.page.id,
                "title": detail.page.title,
                "path": Value::Null,
                "markdown": full_md,
                "incomplete_blocks": incomplete_block_ids(&detail.blocks),
            }))?;
        }
    } else {
        if let Some(path) = out {
            println!(
                "Exported '{}' -> {}",
                sanitize_terminal_inline(&detail.page.title),
                path.display()
            );
        } else {
            print!("{}", sanitize_terminal_text(&full_md));
        }
        warn_incomplete_blocks(&detail.blocks);
    }
    Ok(())
}

async fn handle_archive(
    ctx: &PagesCtx<'_>,
    page: String,
    unarchive: bool,
    as_json: bool,
) -> Result<()> {
    let updated = op_archive_page(ctx.client, ctx.storage, &page, !unarchive).await?;
    if as_json {
        print_json(&updated)?;
    } else {
        let verb = if unarchive { "Restored" } else { "Archived" };
        println!(
            "{verb} page '{}' ({}).",
            sanitize_terminal_inline(&updated.title),
            sanitize_terminal_inline(&updated.id)
        );
    }
    Ok(())
}
