//! Shared terminal image preview engine re-exported from [`bitefoundry_media`].

pub use bitefoundry_media::{
    cell_px_from_window_px, choose_kitty_fit_axis, color_to_rgb, compute_halfblock_dims,
    compute_pixel_fit_for_protocol, compute_rounded_cell_px, compute_sixel_safe_pixel_height,
    decode_and_render_for_protocol, decode_and_render_halfblocks,
    decode_and_render_halfblocks_with_cell_px, decode_data_image_uri, detect_graphics_caps,
    detect_graphics_caps_auto, detect_stdout_protocol, encode_sixel_rgba,
    erase_pixel_rect_sequence, is_image_attachment, is_image_mime_or_name, is_safe_raster_image,
    is_stackbite_env, is_stackbite_env_with, kitty_delete_all_sequence,
    kitty_delete_preview_sequence, looks_like_html_bytes, looks_like_svg_bytes,
    parse_csi_cell_size_reply, parse_csi_win_size_reply, parse_da1_has_sixel, parse_kitty_query_ok,
    preview_cache_key, preview_image_cache_key_for_fit as preview_image_cache_key,
    probe_terminal_graphics_caps, redmean_dist_sq, refresh_cell_pixel_size, render_ansi_stdout,
    render_ansi_stdout_with_caps, render_ansi_stdout_with_pref, render_for_stdout,
    render_for_stdout_with_protocol, render_halfblocks, render_halfblocks_with_bg,
    resolve_protocol_from_env_map, restore_windows_console_mode_flags, validate_raster_image_bytes,
    ActivePixelGraphic, DecodedImageCache, FitBox, ImageProtocolPreference, KittyFitAxis,
    RenderedTerminalImage, TerminalGraphicsCaps, TerminalGraphicsProtocol, TerminalImageProtocol,
    DEFAULT_FALLBACK_CELL_PX, DEFAULT_MAX_IMAGE_CACHE_ENTRIES, DEFAULT_PREVIEW_BG_RGB,
    ENV_CELL_PX_KEYS, ENV_PROTOCOL_KEYS, KITTY_PREVIEW_IMAGE_ID, MAX_IMAGE_CACHE_BYTES,
    MAX_QUANT_LOOKUP_CACHE, MAX_RENDER_PX_H, MAX_RENDER_PX_W, MAX_SIXEL_PIXELS,
    WIN_ENABLE_EXTENDED_FLAGS, WIN_ENABLE_QUICK_EDIT_MODE, WIN_ENABLE_VIRTUAL_TERMINAL_INPUT,
};
