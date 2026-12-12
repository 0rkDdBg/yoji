//! SVG rendering to PNG. SVG can carry scripts and links, so the WebView is
//! never given one.

use std::sync::{Arc, LazyLock};

use resvg::{tiny_skia, usvg};

use crate::Image;

pub(crate) const MIME: &str = "image/svg+xml";

/// Pixels per CSS pixel, so the image stays sharp on high-DPI screens.
const DENSITY: f32 = 2.0;
/// Pixel budget regardless of the declared size: 32 MB to render into.
const MAX_PIXELS: f32 = 8_000_000.0;

/// Font database for SVG text. Only the font metadata is read, once. The
/// fonts themselves are mapped from disk when a rendering needs them.
static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut db = usvg::fontdb::Database::new();
    db.load_system_fonts();
    Arc::new(db)
});

/// Returns whether `bytes` could be an SVG that the server did not label as
/// one.
pub(crate) fn looks_like(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(4096)].windows(4).any(|w| w == b"<svg")
}

/// Renders the SVG to a PNG off the async threads. Returns None if `bytes` is
/// not an SVG.
pub(crate) async fn draw(bytes: Vec<u8>) -> Option<Image> {
    tokio::task::spawn_blocking(move || draw_now(&bytes)).await.ok().flatten()
}

pub(crate) fn draw_now(bytes: &[u8]) -> Option<Image> {
    let opt = usvg::Options {
        // An embedded <image> may use data: URLs only, never local files.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
            resolve_string: Box::new(|_, _| None),
        },
        fontdb: FONTS.clone(),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_data(bytes, &opt).ok()?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let area = w * h * DENSITY * DENSITY;
    let scale = if area > MAX_PIXELS { DENSITY * (MAX_PIXELS / area).sqrt() } else { DENSITY };
    if !(scale.is_finite() && scale > 0.0) {
        return None;
    }
    let mut pixmap = tiny_skia::Pixmap::new((w * scale).ceil().max(1.0) as u32, (h * scale).ceil().max(1.0) as u32)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(Image { mime: "image/png", bytes: pixmap.encode_png().ok()?, density: scale })
}
