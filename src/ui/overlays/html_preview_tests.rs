#[cfg(feature = "html-js")]
use ratatui::{backend::TestBackend, buffer::CellDiffOption, Terminal};
use tokio::sync::{mpsc, watch};

use super::*;
use crate::{
    auth::AuthManager,
    config::AppConfig,
    notion::NotionClient,
    storage::Storage,
    sync::{FocusTarget, SyncCommand, SyncController},
};

fn make_test_state() -> (AppState, UiState) {
    let cfg = AppConfig::default();
    let auth = AuthManager::from_token(cfg.clone(), "ntn_html_test_token");
    let client = NotionClient::new(&cfg, auth.clone()).unwrap();
    let storage = Storage::open_in_memory().unwrap();
    let (focus_tx, _focus_rx) = watch::channel(FocusTarget::default());
    let (nudge_tx, _nudge_rx) = mpsc::unbounded_channel::<SyncCommand>();
    let sync_ctrl = SyncController::from_channels(focus_tx, nudge_tx);
    let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
    let app = AppState::new(cfg.clone(), auth, client, storage, sync_ctrl, ui_tx);
    let ui = UiState::from_config(&cfg);
    (app, ui)
}

#[cfg(feature = "html-js")]
fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect()
}

#[cfg(feature = "html-js")]
#[test]
fn test_html_preview_onclick_js_dom_mutation_mouse_click_at_and_raw_toggle() {
    let html = r#"<!DOCTYPE html>
<html>
<head><title>Interactive Counter</title></head>
<body>
  <h1>Demo</h1>
  <p id="status">Count: 0</p>
  <button id="inc" onclick="document.getElementById('status').textContent = 'Count: 1'; alert('Incremented!')">Increment</button>
</body>
</html>"#;

    let (app, mut ui) = make_test_state();
    let mut ov = HtmlPreviewOverlay::new("counter.html", html.to_string());
    assert!(
        ov.session.js_active,
        "onclick handler must activate QuickJS"
    );

    let area = Rect::new(0, 0, 100, 28);
    let mut terminal = Terminal::new(TestBackend::new(100, 28)).unwrap();
    let mut hitmap = HitMap::new();

    terminal
        .draw(|frame| {
            hitmap.clear();
            ov.draw(frame, area, &app, &mut ui, &mut hitmap);
        })
        .unwrap();

    let screen0 = buffer_text(&terminal);
    assert!(screen0.contains("Count: 0"));
    assert!(screen0.contains("[m: Rendered]"));
    assert!(screen0.contains("[o: Serve]"));
    assert!(hitmap
        .region_of(HitTarget::Button(ButtonId::HtmlToggleMode))
        .is_some());
    assert!(hitmap
        .region_of(HitTarget::Button(ButtonId::HtmlServeBrowser))
        .is_some());
    assert!(hitmap
        .region_of(HitTarget::Button(ButtonId::ConfirmCancel))
        .is_some());

    // Locate the rendered button coordinates and click it via handle_click -> click_at!
    let html_theme = HtmlPreviewOverlay::html_theme_from(&ui.theme);
    let ctrl = ov
        .session
        .render(ov.body_rect.width, &html_theme, false)
        .controls[0]
        .clone();
    let click_col = ov.body_rect.x + ctrl.col_start + 1;
    let click_row = ov.body_rect.y + ctrl.line as u16;

    let click_outcome = ov.handle_click(click_col, click_row);
    assert_eq!(
        click_outcome,
        OverlayOutcome::Dispatch(Action::ShowToast("Incremented!".to_string()))
    );

    // Re-render and verify JS DOM mutation is reflected live!
    terminal
        .draw(|frame| {
            hitmap.clear();
            ov.draw(frame, area, &app, &mut ui, &mut hitmap);
        })
        .unwrap();
    let screen1 = buffer_text(&terminal);
    assert!(
        screen1.contains("Count: 1"),
        "DOM mutation should show Count: 1"
    );

    // Toggle Raw mode with 'm'
    assert_eq!(ov.handle(&Action::Input('m')), OverlayOutcome::Handled);
    assert!(ov.session.raw_mode);
    terminal
        .draw(|frame| {
            hitmap.clear();
            ov.draw(frame, area, &app, &mut ui, &mut hitmap);
        })
        .unwrap();
    let screen_raw = buffer_text(&terminal);
    assert!(screen_raw.contains("[m: Raw]"));
    assert!(screen_raw.contains("<!DOCTYPE html>"));

    // Press 'o' to dispatch ServeActiveHtml
    assert_eq!(
        ov.handle(&Action::Input('o')),
        OverlayOutcome::Dispatch(Action::ServeActiveHtml)
    );
}

#[tokio::test]
async fn test_html_preview_native_server_serves_over_localhost() {
    let (app, _ui) = make_test_state();
    let url = app
        .html_server
        .serve_html("Notion Preview", "<h1>Hello Notion HTML</h1>")
        .await
        .unwrap();
    assert!(url.starts_with("http://127.0.0.1:"));
    assert!(url.contains("/view/"));

    let resp = reqwest::get(&url).await.unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let ct = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("text/html"));
    let body = resp.text().await.unwrap();
    assert!(body.contains("<h1>Hello Notion HTML</h1>"));
    app.html_server.shutdown();
}

#[test]
fn test_html_preview_keyboard_focus_input_editing_and_form_submission() {
    let html = r#"
        <form action="/apply">
          <input type="text" name="query" value="notion" />
          <button type="submit">Go</button>
        </form>
        <details><summary>More Info</summary><p>Hidden detail text</p></details>
    "#;
    let mut ov = HtmlPreviewOverlay::new("Form Test", html.to_string());
    assert!(
        !ov.session.js_active,
        "static HTML should not spawn QuickJS"
    );

    // Tab to text input, Enter to edit, type & backspace, Enter to finish
    assert_eq!(ov.handle(&Action::Tab), OverlayOutcome::Handled);
    assert_eq!(ov.session.focused_control, Some(0));
    assert_eq!(ov.handle(&Action::Activate), OverlayOutcome::Handled);
    assert!(ov.accepts_text());
    assert_eq!(ov.handle(&Action::Input('!')), OverlayOutcome::Handled);
    assert_eq!(ov.handle(&Action::Backspace), OverlayOutcome::Handled);
    assert_eq!(ov.handle(&Action::Input('2')), OverlayOutcome::Handled);
    assert_eq!(ov.handle(&Action::Activate), OverlayOutcome::Handled);
    assert!(!ov.accepts_text());

    // Tab to submit button, Space/Enter submits form with updated value
    assert_eq!(ov.handle(&Action::Tab), OverlayOutcome::Handled);
    assert_eq!(ov.session.focused_control, Some(1));
    match ov.handle(&Action::Input(' ')) {
        OverlayOutcome::Dispatch(Action::ShowToast(msg)) => {
            assert!(msg.contains("/apply"));
            assert!(msg.contains("query=notion2"));
        }
        other => panic!("expected form submission toast, got {other:?}"),
    }

    // Tab to details summary, Shift+Tab back, Tab forward, activate toggles details open
    assert_eq!(ov.handle(&Action::Tab), OverlayOutcome::Handled);
    assert_eq!(ov.session.focused_control, Some(2));
    assert_eq!(ov.handle(&Action::PrevFocus), OverlayOutcome::Handled);
    assert_eq!(ov.session.focused_control, Some(1));
    assert_eq!(ov.handle(&Action::Tab), OverlayOutcome::Handled);
    assert_eq!(ov.handle(&Action::Activate), OverlayOutcome::Handled);
    let theme = HtmlTheme::dark();
    let rendered = ov.session.render(80, &theme, false);
    let joined: String = rendered
        .lines
        .iter()
        .flat_map(|l| l.spans.iter().map(|s| s.content.as_ref()))
        .collect();
    assert!(joined.contains("Hidden detail text"));
}

#[cfg(all(feature = "svg-graphics", feature = "html-js"))]
#[test]
fn test_html_preview_inline_svg_renders_halfblock_and_preserves_button_click_coordinates() {
    let html = r##"<!DOCTYPE html>
<html>
<body>
  <h1>Graphic Report</h1>
  <svg width="120" height="60"><rect width="120" height="60" fill="#e11d48"/></svg>
  <button onclick="alert('Clicked Below SVG!')">Confirm Action</button>
</body>
</html>"##;

    let (app, mut ui) = make_test_state();
    ui.graphics_caps = img_preview::TerminalGraphicsCaps {
        protocol: TerminalImageProtocol::Halfblock,
        cell_px: (8, 16),
        cell_px_exact: true,
    };

    let mut ov = HtmlPreviewOverlay::new("graphic.html", html.to_string());
    let area = Rect::new(0, 0, 100, 32);
    let mut terminal = Terminal::new(TestBackend::new(100, 32)).unwrap();
    let mut hitmap = HitMap::new();

    terminal
        .draw(|frame| {
            ui.pending_pixel_graphics.clear();
            hitmap.clear();
            ov.draw(frame, area, &app, &mut ui, &mut hitmap);
        })
        .unwrap();

    let html_theme = HtmlPreviewOverlay::html_theme_from(&ui.theme);
    let rendered = ov.session.render(ov.body_rect.width, &html_theme, false);
    assert_eq!(rendered.graphics.len(), 1, "expected 1 inline SVG graphic");
    let graphic = &rendered.graphics[0];
    assert!(graphic.line_count >= 3);

    // Verify reserved slot contains Halfblock `▀` glyphs in the rendered TestBackend buffer
    let buf = terminal.backend().buffer();
    let mut halfblock_cells = 0usize;
    for line_idx in graphic.line_start..graphic.line_start + graphic.line_count {
        let row = ov.body_rect.y + line_idx as u16;
        if row < ov.body_rect.bottom() {
            for col in ov.body_rect.x..ov.body_rect.right() {
                if buf[(col, row)].symbol() == "▀" {
                    halfblock_cells += 1;
                }
            }
        }
    }
    assert!(
        halfblock_cells > 0,
        "expected Halfblock '▀' glyphs inside reserved SVG slot"
    );

    // Verify <button> below the SVG retains exact click coordinates via click_at(line, col)
    assert_eq!(rendered.controls.len(), 1);
    let btn = rendered.controls[0].clone();
    assert!(
        btn.line >= graphic.line_start + graphic.line_count,
        "button line {} must sit below graphic slot {}..{}",
        btn.line,
        graphic.line_start,
        graphic.line_start + graphic.line_count
    );
    let click_col = ov.body_rect.x + btn.col_start + 1;
    let click_row = ov.body_rect.y + btn.line as u16;
    assert_eq!(
        ov.handle_click(click_col, click_row),
        OverlayOutcome::Dispatch(Action::ShowToast("Clicked Below SVG!".to_string()))
    );

    // Also verify pixel protocol (Kitty) pushes to pending_pixel_graphics and marks cells skip=true
    ui.graphics_caps.protocol = TerminalImageProtocol::Kitty;
    let mut frame_cell_skipped = false;
    terminal
        .draw(|frame| {
            ui.pending_pixel_graphics.clear();
            hitmap.clear();
            ov.draw(frame, area, &app, &mut ui, &mut hitmap);
            if let Some(pg) = ui.pending_pixel_graphics.first() {
                frame_cell_skipped =
                    frame.buffer_mut()[(pg.rect.x, pg.rect.y)].diff_option == CellDiffOption::Skip;
            }
        })
        .unwrap();
    assert_eq!(ui.pending_pixel_graphics.len(), 1);
    let pg = &ui.pending_pixel_graphics[0];
    assert!(pg.cache_key.starts_with("html:"));
    assert_eq!(pg.protocol, TerminalImageProtocol::Kitty);
    assert!(pg
        .payload
        .as_deref()
        .is_some_and(|p| p.starts_with("\x1b_G")));
    assert!(
        frame_cell_skipped,
        "pixel graphic cells must be marked skip=true in frame buffer"
    );
}

#[cfg(feature = "svg-graphics")]
#[test]
fn html_preview_reuses_pixel_payload_arc_while_the_same_crop_stays_on_screen() {
    use std::sync::Arc;

    let (app, mut ui) = make_test_state();
    let area = Rect::new(0, 0, 100, 32);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 32)).unwrap();
    let mut hitmap = HitMap::new();
    let mut draw = |ov: &mut HtmlPreviewOverlay, ui: &mut UiState| {
        ui.pending_pixel_graphics.clear();
        terminal
            .draw(|frame| {
                hitmap.clear();
                ov.draw(frame, area, &app, ui, &mut hitmap);
            })
            .unwrap();
        let pg = ui
            .pending_pixel_graphics
            .first()
            .expect("pixel graphic queued");
        (
            pg.cache_key.clone(),
            Arc::clone(pg.payload.as_ref().unwrap()),
        )
    };

    // Kitty: the image-id rewrite copied the whole payload on every frame.
    ui.graphics_caps = img_preview::TerminalGraphicsCaps {
        protocol: TerminalImageProtocol::Kitty,
        cell_px: (8, 16),
        cell_px_exact: true,
    };
    let mut small = HtmlPreviewOverlay::new(
        "small.html",
        r##"<svg width="120" height="60"><rect width="120" height="60" fill="#e11d48"/></svg>"##
            .to_string(),
    );
    let (key, first) = draw(&mut small, &mut ui);
    let (key_again, second) = draw(&mut small, &mut ui);
    assert_eq!(key, key_again);
    assert!(Arc::ptr_eq(&first, &second));

    // Sixel: a scrolled graphic is cropped once and reused until the crop changes.
    ui.graphics_caps.protocol = TerminalImageProtocol::Sixel;
    let tail: String = (0..80).map(|i| format!("<p>line {i}</p>")).collect();
    let mut tall = HtmlPreviewOverlay::new(
        "tall.html",
        format!(
            r##"<svg width="120" height="1200"><rect width="120" height="1200" fill="#e11d48"/></svg>{tail}"##
        ),
    );
    tall.session.scroll_y = 10;
    let (crop_key, cropped) = draw(&mut tall, &mut ui);
    let (crop_key_again, cropped_again) = draw(&mut tall, &mut ui);
    assert!(!crop_key.contains("#crop:0,0,"), "{crop_key}");
    assert_eq!(crop_key, crop_key_again);
    assert!(Arc::ptr_eq(&cropped, &cropped_again));
    tall.session.scroll_y = 11;
    let (moved_key, moved) = draw(&mut tall, &mut ui);
    assert_ne!(moved_key, crop_key);
    assert!(!Arc::ptr_eq(&moved, &cropped));
}
