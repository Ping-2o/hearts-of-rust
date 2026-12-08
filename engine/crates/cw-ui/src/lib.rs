//! cw-ui — S4: the Clausewitz UI resource layer.
//!
//! Evidence: the shipped `interface/*.gfx` (156 files) and
//! `interface/*.gui` (445 files) are CW-grammar data; the widget
//! classes are the clausewitzlib graphics RTTI census
//! (CContainerWindow, CButton, CGridBox, CTextBuffer…, ~104
//! classes — analysis/classes.txt); textures are `.dds`
//! (uncompressed RGBA ×372 + DXT1/3/5 ×28 across gfx/interface)
//! and `.tga`; fonts are BMFont `.fnt` text + page atlases
//! (`interface/fonts.gfx` → `gfx/fonts/*`).
//!
//! Differentials: `tests/ui.rs` parses EVERY shipped .gfx/.gui
//! file, resolves every sprite reference and every texture path.

pub mod dds;
pub mod fnt;
pub mod fonts;
pub mod gfx;
pub mod gui;
pub mod layout;
pub mod loc;
pub mod pdxasset;
pub mod png;
pub mod tga;

pub use fnt::BitmapFont;
pub use gfx::{GfxDb, SpriteDef, SpriteKind};
pub use gui::{GuiDb, Widget, WidgetKind};
pub use png::png_rgba;
pub use tga::tga_rgba;

/// A decoded RGBA8 image (row-major, top-down).
#[derive(Clone, Debug)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Load a texture from the game dir by its .gfx-relative path
/// (e.g. `gfx/interface/topbar.dds`) — the DDS/TGA dispatch.
pub fn load_texture(game_dir: &std::path::Path, rel: &str) -> Result<Rgba, String> {
    let p = game_dir.join(rel.trim_start_matches('/'));
    let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let lower = rel.to_ascii_lowercase();
    if lower.ends_with(".dds") {
        dds::dds_rgba(&bytes)
    } else if lower.ends_with(".tga") {
        tga_rgba(&bytes)
    } else if lower.ends_with(".png") {
        png::png_rgba(&bytes)
    } else {
        Err(format!("unknown texture format: {rel}"))
    }
}
