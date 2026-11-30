//! Clipboard RGBA-to-PNG encoding and temporary file persistence.

use image::{codecs::png::PngEncoder, ExtendedColorType, ImageBuffer, ImageEncoder, Rgba};

/// Encodes raw RGBA8 pixel buffer into PNG bytes.
pub fn encode_rgba_to_png(width: u32, height: u32, rgba: Vec<u8>) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("Clipboard has 0x0 image data".to_string());
    }
    let img = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(width, height, rgba)
        .ok_or_else(|| "Clipboard image RGBA buffer size mismatch".to_string())?;
    let mut out = Vec::new();
    let encoder = PngEncoder::new(&mut out);
    encoder
        .write_image(img.as_raw(), width, height, ExtendedColorType::Rgba8)
        .map_err(|err| format!("Failed to encode clipboard image as PNG: {err}"))?;
    Ok(out)
}

/// Encodes raw clipboard RGBA8 pixels to PNG and writes them to `<temp_dir>/onenote-pasted-<unix_ms>.png`.
pub fn save_clipboard_rgba_to_temp_png(
    temp_dir: &std::path::Path,
    unix_ms: u128,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
) -> Result<(std::path::PathBuf, Vec<u8>), String> {
    let png_bytes = encode_rgba_to_png(width, height, rgba)?;
    let path = temp_dir.join(format!("notion-pasted-{unix_ms}.png"));
    std::fs::write(&path, &png_bytes).map_err(|err| {
        format!(
            "Failed to save clipboard image to {}: {err}",
            path.display()
        )
    })?;
    Ok((path, png_bytes))
}
