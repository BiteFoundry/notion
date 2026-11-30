use serde_json::Value;

/// Normalizes a Notion UUID (with or without dashes) into canonical hyphenated lowercase form when 32 hex chars.
pub fn normalize_notion_id(raw: &str) -> String {
    let trimmed = raw.trim();
    let hex_only: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_ascii_lowercase();
    if hex_only.len() == 32 && trimmed.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        format!(
            "{}-{}-{}-{}-{}",
            &hex_only[0..8],
            &hex_only[8..12],
            &hex_only[12..16],
            &hex_only[16..20],
            &hex_only[20..32]
        )
    } else {
        trimmed.to_string()
    }
}

/// Splits a Notion URL into its path and query parts (fragment dropped); `None` for other hosts.
fn notion_url_path_and_query(input: &str) -> Option<(&str, &str)> {
    let trimmed = input.trim();
    if !trimmed.contains("notion.so") && !trimmed.contains("notion.site") {
        return None;
    }
    let no_frag = trimmed.split('#').next().unwrap_or(trimmed);
    Some(no_frag.split_once('?').unwrap_or((no_frag, "")))
}

/// Reads the ID at the end of one URL path segment: `Title-<32hex>`, a bare `<32hex>`,
/// or a hyphenated UUID with or without a title slug (`Title-8-4-4-4-12`).
///
/// The ID is matched as whole hyphen-separated tokens, so letters of a title slug that happen
/// to be hex digits are never absorbed into a shorter, malformed ID.
fn id_from_segment(seg: &str) -> Option<String> {
    let tokens: Vec<&str> = seg.split('-').collect();
    let last = tokens.last().copied().unwrap_or("");
    let hex_only: String = last.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex_only.len() == 32 {
        return Some(normalize_notion_id(&hex_only));
    }
    const UUID_GROUPS: [usize; 5] = [8, 4, 4, 4, 12];
    if tokens.len() < UUID_GROUPS.len() {
        return None;
    }
    let tail = &tokens[tokens.len() - UUID_GROUPS.len()..];
    let is_uuid = tail
        .iter()
        .zip(UUID_GROUPS)
        .all(|(tok, len)| tok.len() == len && tok.chars().all(|c| c.is_ascii_hexdigit()));
    is_uuid.then(|| normalize_notion_id(&tail.concat()))
}

/// Extracts the Notion 32-hex page/database ID from the path of a `notion.so` URL if provided.
///
/// Query parameters are ignored, so for a peek URL (`<database>?v=<view>&p=<row>`) this returns
/// the database. Page commands use [`extract_page_id_from_notion_url`].
pub fn extract_id_from_notion_url(input: &str) -> Option<String> {
    let (path, _query) = notion_url_path_and_query(input)?;
    let last_seg = path.rsplit('/').find(|seg| !seg.is_empty())?;
    id_from_segment(last_seg)
}

/// Like [`extract_id_from_notion_url`], but a valid `p=<id>` query parameter (the page opened
/// in side or center peek) wins over the path. `v=` (view) and `pvs=` are never returned.
pub fn extract_page_id_from_notion_url(input: &str) -> Option<String> {
    let (_path, query) = notion_url_path_and_query(input)?;
    let peeked = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .filter(|(key, _)| *key == "p")
        .find_map(|(_, value)| {
            let compact: String = value.chars().filter(|c| *c != '-').collect();
            (compact.len() == 32 && compact.chars().all(|c| c.is_ascii_hexdigit()))
                .then(|| normalize_notion_id(&compact))
        });
    peeked.or_else(|| extract_id_from_notion_url(input))
}

/// Structured application error carrying a machine-readable code and optional details.
#[derive(Debug, Clone)]
pub struct CodedError {
    pub code: &'static str,
    pub message: String,
    pub details: Option<Value>,
}

impl std::fmt::Display for CodedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CodedError {}

pub fn coded(code: &'static str, msg: impl Into<String>) -> anyhow::Error {
    CodedError {
        code,
        message: msg.into(),
        details: None,
    }
    .into()
}

pub fn coded_with_details(
    code: &'static str,
    msg: impl Into<String>,
    details: Value,
) -> anyhow::Error {
    CodedError {
        code,
        message: msg.into(),
        details: Some(details),
    }
    .into()
}
