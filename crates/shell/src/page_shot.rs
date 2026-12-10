//! PRISM-14: «📷» в линзе «Призмы» — снимок страницы в PNG на диск.
//!
//! The screenshot itself comes from the automation path
//! ([`Lumen::render_current_page_to_png`](crate::Lumen::render_current_page_to_png)); this module
//! owns the part that has no browser around it — where the file goes and what the viewer page
//! looks like.

use std::path::{Path, PathBuf};

/// `<data>/screenshots` — the one folder every lens screenshot lands in.
pub(crate) fn screenshot_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("screenshots")
}

/// `shot-<stamp_ms>.png`; the caller passes the clock so the name is testable.
pub(crate) fn screenshot_path(dir: &Path, stamp_ms: u128) -> PathBuf {
    dir.join(format!("shot-{stamp_ms}.png"))
}

/// Write `png` into `dir` under a fresh timestamp name.
pub(crate) fn save(dir: &Path, png: &[u8], stamp_ms: u128) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = screenshot_path(dir, stamp_ms);
    std::fs::write(&path, png)?;
    Ok(path)
}

/// A self-contained page that shows the shot and names the saved file. The image travels as a
/// `data:` URL, so the tab has no dependency on the file still being there.
pub(crate) fn viewer_html(png: &[u8], path: &Path) -> String {
    let b64 = lumen_core::hash::base64_encode(png);
    let saved = crate::reader_view::html_escape(&path.display().to_string());
    format!(
        r#"<!DOCTYPE html>
<html><head><meta charset="utf-8"><title>Снимок страницы</title>
<style>
  html, body {{ margin: 0; background: #1b1b1f; color: #c9c9d1; font: 13px/1.4 sans-serif; }}
  header {{ padding: 8px 14px; }}
  img {{ display: block; max-width: 100%; height: auto; margin: 0 auto 20px; }}
</style></head>
<body><header>Снимок страницы · {saved}</header>
<img src="data:image/png;base64,{b64}" alt="Снимок страницы"></body></html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_lives_in_the_screenshots_folder() {
        let dir = screenshot_dir(Path::new("data"));
        assert_eq!(screenshot_path(&dir, 42), Path::new("data/screenshots/shot-42.png"));
    }

    #[test]
    fn save_writes_the_exact_bytes() {
        let dir = std::env::temp_dir().join(format!("lumen-shot-test-{}", std::process::id()));
        let path = save(&dir, b"\x89PNG-probe", 7).expect("save");
        assert_eq!(std::fs::read(&path).expect("read back"), b"\x89PNG-probe");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn viewer_carries_the_image_and_the_saved_path() {
        let html = viewer_html(b"png", Path::new("data/screenshots/shot-1.png"));
        assert!(html.contains("data:image/png;base64,"));
        assert!(html.contains("data/screenshots/shot-1.png"));
    }
}
