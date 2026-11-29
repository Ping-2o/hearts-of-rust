//! Screenshot: copy the swapchain frame back and write a 24-bit
//! BMP (the CWGUI_SHOT=<path> env — after the first drawn frame).

use std::path::Path;

/// `data`: w*h*4 bytes, `bgra` true when the source is
/// Bgra8UnormSrgb (the common macOS surface format).
pub fn write_bmp(path: &Path, w: u32, h: u32, data: &[u8], bgra: bool) -> Result<(), String> {
    if data.len() < (w as usize) * (h as usize) * 4 {
        return Err(format!("short readback: {} < {}", data.len(), w as usize * h as usize * 4));
    }
    let row = (w as usize * 3 + 3) & !3; // rows pad to 4 bytes
    let mut img = vec![0u8; 54 + row * h as usize];
    // BITMAPFILEHEADER
    img[0..2].copy_from_slice(b"BM");
    let file_len = 54 + row * h as usize;
    img[2..6].copy_from_slice(&(file_len as u32).to_le_bytes());
    img[10..14].copy_from_slice(&(54u32).to_le_bytes());
    // BITMAPINFOHEADER
    img[14..18].copy_from_slice(&(40u32).to_le_bytes());
    img[18..22].copy_from_slice(&(w as i32).to_le_bytes());
    img[22..26].copy_from_slice(&(h as i32).to_le_bytes());
    img[26..28].copy_from_slice(&(1u16).to_le_bytes());
    img[28..30].copy_from_slice(&(24u16).to_le_bytes());
    img[34..38].copy_from_slice(&((row * h as usize) as u32).to_le_bytes());
    // pixels: BMP rows are bottom-up, BGR
    for y in 0..h as usize {
        for x in 0..w as usize {
            let s = (y * w as usize + x) * 4;
            let d = 54 + (h as usize - 1 - y) * row + x * 3;
            if bgra {
                // data is BGRA (macOS surface): BMP wants BGR rows
                img[d] = data[s];
                img[d + 1] = data[s + 1];
                img[d + 2] = data[s + 2];
            } else {
                // data is RGBA: swap R and B for the BMP
                img[d] = data[s + 2];
                img[d + 1] = data[s + 1];
                img[d + 2] = data[s];
            }
        }
    }
    std::fs::write(path, img).map_err(|e| format!("{}: {e}", path.display()))
}
