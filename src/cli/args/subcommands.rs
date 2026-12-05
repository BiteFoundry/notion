//! Subcommand `clap` argument enums for `notion` CLI domains.

use std::path::PathBuf;

use clap::Subcommand;

#[derive(Debug, Subcommand)]
pub enum WorkspacesCommand {
    /// List configured Notion workspace profiles
    List {
        #[arg(long)]
        json: bool,
    },
    /// Switch the default active Notion workspace profile
    Use {
        name: String,
        #[arg(long)]
        json: bool,
    },
    /// Add a named Notion workspace profile using an Internal Integration Token
    Add {
        name: String,
        #[arg(long)]
        token: String,
        /// Keep the current active workspace instead of switching to this one
        #[arg(long)]
        no_activate: bool,
        #[arg(long)]
        json: bool,
    },
    /// Remove a Notion workspace profile and its stored credential
    Remove {
        name: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum PagesCommand {
    /// List synced/accessible Notion pages
    List {
        #[arg(long)]
        archived: bool,
        #[arg(long)]
        refresh: bool,
        #[arg(long)]
        offline: bool,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Continue from the next_cursor of a previous --json reply
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Fetch and display a Notion page (metadata + rendered blocks)
    Get {
        page: String,
        #[arg(long, default_value = "md", value_parser = ["md", "plain", "blocks"])]
        format: String,
        #[arg(long)]
        refresh: bool,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        json: bool,
        /// Return every field: page properties, block tree, comments and media
        #[arg(long, requires = "json", conflicts_with = "compact")]
        full: bool,
        /// Compatibility alias: compact output is already the --json default
        #[arg(long, requires = "json")]
        compact: bool,
        /// Select specific standard fields or dynamic property names (comma-separated or repeatable)
        #[arg(
            long,
            requires = "json",
            conflicts_with = "full",
            value_delimiter = ','
        )]
        fields: Vec<String>,
        /// Render styled ANSI terminal output using the TUI page renderer (respects NO_COLOR=1)
        #[arg(short = 'p', long = "print", conflicts_with = "json")]
        print: bool,
        /// Pipe styled ANSI output through $PAGER (implies --print)
        #[arg(long, conflicts_with = "json")]
        pager: bool,
    },
    /// Create a new Notion page under a parent page or database
    Create {
        #[arg(long)]
        parent: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        icon: Option<String>,
        #[arg(long)]
        body: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        database: bool,
        #[arg(long)]
        json: bool,
    },
    /// Append Markdown or slash-style blocks (`/h1`, `/todo`, `/callout`, ...) to a page
    Append {
        page: String,
        body: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
        /// Return the full appended block objects instead of IDs
        #[arg(long, requires = "json")]
        full: bool,
    },
    /// Edit a Notion page title/icon or open its Markdown body in `$EDITOR`
    Edit {
        page: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        icon: Option<String>,
        #[arg(long)]
        editor: bool,
        /// Replace the page body with this Markdown file (`-` reads stdin)
        #[arg(long, value_name = "PATH", conflicts_with = "editor")]
        file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Export a Notion page to clean Markdown (stdout or `--out <file>`)
    Export {
        page: String,
        #[arg(long, short = 'o')]
        out: Option<PathBuf>,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        json: bool,
    },
    /// Archive (or `--unarchive`) a Notion page
    Archive {
        page: String,
        #[arg(long)]
        unarchive: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum BlocksCommand {
    /// List child blocks of a page or block
    List {
        block_id: String,
        #[arg(long)]
        offline: bool,
        /// Maximum items to return [default: 50 with --json, all otherwise]
        #[arg(long)]
        limit: Option<usize>,
        /// Continue from the next_cursor of a previous --json reply
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Append Markdown or slash-style blocks to a page or block
    Append {
        block_id: String,
        body: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
        /// Return the full appended block objects instead of IDs
        #[arg(long, requires = "json")]
        full: bool,
    },
    /// Edit the inline Markdown text of one block
    Edit {
        block_id: String,
        #[arg(long, required_unless_present = "text_file")]
        text: Option<String>,
        /// Read the new text from a file (`-` reads stdin)
        #[arg(long, value_name = "PATH", conflicts_with = "text")]
        text_file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Toggle a `to_do` block's checked state
    Toggle {
        block_id: String,
        /// Optional explicit checked state (`true` or `false`); flips current state if omitted
        #[arg(long)]
        checked: Option<bool>,
        #[arg(long)]
        json: bool,
    },
    /// Delete (archive) a Notion block
    Delete {
        block_id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum DbCommand {
    /// List Notion databases
    List {
        #[arg(long)]
        refresh: bool,
        #[arg(long)]
        offline: bool,
        /// Maximum items to return [default: 50 with --json, all otherwise]
        #[arg(long)]
        limit: Option<usize>,
        /// Continue from the next_cursor of a previous --json reply
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect a Notion database schema & properties
    Get {
        database: String,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        json: bool,
    },
    /// Query rows of a Notion database with optional JSON filter & sorts
    Query {
        database: String,
        #[arg(long)]
        filter: Option<String>,
        #[arg(long)]
        sorts: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Continue from the next_cursor of a previous --json reply
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        json: bool,
        /// Render styled ANSI terminal output using the TUI database renderer (respects NO_COLOR=1)
        #[arg(short = 'p', long = "print", conflicts_with = "json")]
        print: bool,
        /// Pipe styled ANSI output through $PAGER (implies --print)
        #[arg(long, conflicts_with = "json")]
        pager: bool,
    },
    /// Create a new row item inside a Notion database
    #[command(name = "create-item")]
    CreateItem {
        database: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        properties: Option<String>,
        /// Read the properties JSON from a file (`-` reads stdin)
        #[arg(long, value_name = "PATH", conflicts_with = "properties")]
        properties_file: Option<PathBuf>,
        #[arg(long)]
        body: Option<String>,
        /// Read the Markdown body from a file (`-` reads stdin)
        #[arg(long, value_name = "PATH", conflicts_with = "body")]
        body_file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Update properties on an existing database row page
    #[command(name = "update-item")]
    UpdateItem {
        page_id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        properties: Option<String>,
        /// Read the properties JSON from a file (`-` reads stdin)
        #[arg(long, value_name = "PATH", conflicts_with = "properties")]
        properties_file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum CommentsCommand {
    /// List comments on a Notion page
    List {
        page: String,
        #[arg(long)]
        offline: bool,
        /// Maximum items to return [default: 50 with --json, all otherwise]
        #[arg(long)]
        limit: Option<usize>,
        /// Continue from the next_cursor of a previous --json reply
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Add a comment to a Notion page or discussion thread
    Add {
        page: String,
        #[arg(required_unless_present = "file")]
        text: Option<String>,
        /// Read the comment from a file (`-` reads stdin)
        #[arg(long, value_name = "PATH", conflicts_with = "text")]
        file: Option<PathBuf>,
        #[arg(long)]
        discussion: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum UsersCommand {
    /// List Notion workspace users
    List {
        /// Maximum items to return [default: 50 with --json, all otherwise]
        #[arg(long)]
        limit: Option<usize>,
        /// Continue from the next_cursor of a previous --json reply
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum DaemonCommand {
    Start {
        #[arg(long)]
        json: bool,
    },
    Status {
        #[arg(long)]
        json: bool,
    },
    Stop {
        #[arg(long)]
        json: bool,
    },
    Restart {
        #[arg(long)]
        json: bool,
    },
    #[command(hide = true)]
    Run,
}
