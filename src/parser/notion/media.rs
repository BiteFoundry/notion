use bitefoundry_html::{sniff_content_kind, ContentKind};

use crate::models::{spans_plain_text, NotionBlock, NotionBlockKind, NotionMediaRef};

/// Collects all embedded image/file/pdf media references recursively from a block tree.
pub fn collect_media_refs(blocks: &[NotionBlock]) -> Vec<NotionMediaRef> {
    let mut out = Vec::new();
    collect_media_refs_rec(blocks, &mut out);
    out
}

fn collect_media_refs_rec(blocks: &[NotionBlock], out: &mut Vec<NotionMediaRef>) {
    for blk in blocks {
        match &blk.kind {
            NotionBlockKind::Image { url, caption, .. } if !url.trim().is_empty() => {
                let cap = spans_plain_text(caption);
                let display_name = if !cap.trim().is_empty() {
                    cap
                } else {
                    file_name_from_url(url)
                        .unwrap_or_else(|| format!("image-{}.png", out.len() + 1))
                };
                let url_kind = sniff_content_kind(None, Some(url), None);
                let (mime_type, is_image) = match url_kind {
                    ContentKind::Html => ("text/html".to_string(), false),
                    ContentKind::Svg => ("image/svg+xml".to_string(), true),
                    _ => {
                        let mime = guess_mime_from_url(url, true);
                        let safe =
                            crate::img_preview::is_image_mime_or_name(&mime, Some(&display_name));
                        (mime, safe)
                    }
                };
                out.push(NotionMediaRef {
                    block_id: blk.id.clone(),
                    url: url.clone(),
                    display_name,
                    mime_type,
                    is_image,
                });
            }
            NotionBlockKind::File { url, name, caption } if !url.trim().is_empty() => {
                let cap = spans_plain_text(caption);
                let display_name = name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| (!cap.trim().is_empty()).then_some(cap))
                    .or_else(|| file_name_from_url(url))
                    .unwrap_or_else(|| format!("file-{}", out.len() + 1));
                let mime_type = guess_mime_from_url_and_name(url, Some(&display_name), false);
                let is_img =
                    crate::img_preview::is_image_mime_or_name(&mime_type, Some(&display_name));
                out.push(NotionMediaRef {
                    block_id: blk.id.clone(),
                    url: url.clone(),
                    display_name,
                    mime_type,
                    is_image: is_img,
                });
            }
            NotionBlockKind::Video { url, caption, .. } if !url.trim().is_empty() => {
                let cap = spans_plain_text(caption);
                let display_name = if !cap.trim().is_empty() {
                    cap
                } else {
                    file_name_from_url(url)
                        .unwrap_or_else(|| format!("video-{}.mp4", out.len() + 1))
                };
                out.push(NotionMediaRef {
                    block_id: blk.id.clone(),
                    display_name,
                    url: url.clone(),
                    mime_type: "video/mp4".to_string(),
                    is_image: false,
                });
            }
            NotionBlockKind::Audio { url, caption, .. } if !url.trim().is_empty() => {
                let cap = spans_plain_text(caption);
                let display_name = if !cap.trim().is_empty() {
                    cap
                } else {
                    file_name_from_url(url)
                        .unwrap_or_else(|| format!("audio-{}.mp3", out.len() + 1))
                };
                out.push(NotionMediaRef {
                    block_id: blk.id.clone(),
                    display_name,
                    url: url.clone(),
                    mime_type: "audio/mpeg".to_string(),
                    is_image: false,
                });
            }
            NotionBlockKind::Pdf { url, caption } if !url.trim().is_empty() => {
                let cap = spans_plain_text(caption);
                let display_name = if !cap.trim().is_empty() {
                    cap
                } else {
                    file_name_from_url(url)
                        .unwrap_or_else(|| format!("document-{}.pdf", out.len() + 1))
                };
                out.push(NotionMediaRef {
                    block_id: blk.id.clone(),
                    url: url.clone(),
                    display_name,
                    mime_type: "application/pdf".to_string(),
                    is_image: false,
                });
            }
            _ => {}
        }
        collect_media_refs_rec(&blk.children, out);
    }
}

fn file_name_from_url(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let seg = parsed.path_segments()?.next_back()?;
    let decoded = urlencoding::decode(seg).ok()?.into_owned();
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn guess_mime_from_url_and_name(url: &str, name_hint: Option<&str>, default_image: bool) -> String {
    let url_mime = guess_mime_from_url(url, false);
    if url_mime != "application/octet-stream" {
        return url_mime;
    }
    if let Some(name) = name_hint {
        let name_mime = guess_mime_from_url(name, false);
        if name_mime != "application/octet-stream" {
            return name_mime;
        }
    }
    if default_image {
        "image/png".to_string()
    } else {
        "application/octet-stream".to_string()
    }
}

fn guess_mime_from_url(url: &str, default_image: bool) -> String {
    let lower = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase();
    if lower.ends_with(".svg") {
        return "image/svg+xml".to_string();
    }
    if lower.ends_with(".xml") {
        return "application/xml".to_string();
    }
    match sniff_content_kind(None, Some(&lower), None) {
        ContentKind::Html => "text/html".to_string(),
        ContentKind::Svg => "image/svg+xml".to_string(),
        ContentKind::Pdf => "application/pdf".to_string(),
        ContentKind::Markdown => "text/markdown".to_string(),
        ContentKind::PlainText => "text/plain".to_string(),
        ContentKind::RasterImage => {
            if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
                "image/jpeg".to_string()
            } else if lower.ends_with(".gif") {
                "image/gif".to_string()
            } else if lower.ends_with(".webp") {
                "image/webp".to_string()
            } else if lower.ends_with(".bmp") {
                "image/bmp".to_string()
            } else {
                "image/png".to_string()
            }
        }
        ContentKind::Binary => {
            if default_image {
                "image/png".to_string()
            } else {
                "application/octet-stream".to_string()
            }
        }
    }
}

/// Flattens a block tree into searchable plain text for SQLite FTS5 indexing.
pub fn blocks_to_plain_text(blocks: &[NotionBlock]) -> String {
    blocks
        .iter()
        .map(NotionBlock::plain_text)
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
