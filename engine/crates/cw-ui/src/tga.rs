//! .tga decoding (the 24-bit and 32-bit uncompressed + RLE forms
//! observed in `gfx/`).

use crate::Rgba;

pub fn tga_rgba(bytes: &[u8]) -> Result<Rgba, String> {
    if bytes.len() < 18 {
        return Err("short TGA".into());
    }
    let id_len = bytes[0] as usize;
    let cmap_type = bytes[1];
    let img_type = bytes[2];
    let _cmap_origin = u16::from_le_bytes(bytes[3..5].try_into().unwrap()) as usize;
    let cmap_len = u16::from_le_bytes(bytes[5..7].try_into().unwrap()) as usize;
    let cmap_bpp = bytes[7] as usize;
    let (x_org, y_org) = (
        u16::from_le_bytes(bytes[8..10].try_into().unwrap()),
        u16::from_le_bytes(bytes[10..12].try_into().unwrap()),
    );
    let _ = (x_org, y_org);
    let width = u16::from_le_bytes(bytes[12..14].try_into().unwrap()) as u32;
    let height = u16::from_le_bytes(bytes[14..16].try_into().unwrap()) as u32;
    let bpp = bytes[16] as usize;
    let desc = bytes[17];
    let top_down = desc & 0x20 != 0; // top-origin bit

    let mut o = 18 + id_len;
    if cmap_type != 0 {
        // the color-map palette
        let entry = (cmap_bpp + 7) / 8;
        o += cmap_len * entry;
        if cmap_bpp == 0 {
            return Err("colormapped TGA without palette bpp".into());
        }
    }

    let w = width as usize;
    let h = height as usize;
    let n = w * h;
    let row_bytes = w * 4;
    let mut out = vec![0u8; n * 4];
    let mut needs_flip = false;

    match (img_type, bpp) {
        (2, 24) | (3, 24) => {
            let px = &bytes[o..];
            if px.len() < n * 3 {
                return Err("short TGA body".into());
            }
            for y in 0..h {
                let dst_y = if top_down { y } else { h - 1 - y };
                let dst_row = &mut out[dst_y * row_bytes..(dst_y + 1) * row_bytes];
                let src_row = &px[y * w * 3..(y + 1) * w * 3];
                for (dst, p) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(3)) {
                    dst.copy_from_slice(&[p[2], p[1], p[0], 255]);
                }
            }
        }
        (2, 32) => {
            let px = &bytes[o..];
            if px.len() < n * 4 {
                return Err("short TGA body".into());
            }
            for y in 0..h {
                let dst_y = if top_down { y } else { h - 1 - y };
                let dst_row = &mut out[dst_y * row_bytes..(dst_y + 1) * row_bytes];
                let src_row = &px[y * row_bytes..(y + 1) * row_bytes];
                for (dst, p) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                    // BGRA -> RGBA
                    dst.copy_from_slice(&[p[2], p[1], p[0], p[3]]);
                }
            }
        }
        (2, 8) => {
            let px = &bytes[o..];
            if px.len() < n {
                return Err("short TGA body".into());
            }
            for y in 0..h {
                let dst_y = if top_down { y } else { h - 1 - y };
                let dst_row = &mut out[dst_y * row_bytes..(dst_y + 1) * row_bytes];
                let src_row = &px[y * w..(y + 1) * w];
                for (dst, &v) in dst_row.chunks_exact_mut(4).zip(src_row.iter()) {
                    dst[0] = v;
                    dst[3] = 255;
                }
            }
        }
        (10, 24) | (10, 32) => {
            // RLE (runs can cross scanlines — decode linearly then flip in-place if needed)
            needs_flip = !top_down;
            let bypp = bpp / 8;
            let mut i = 0usize;
            let mut src = o;
            while i < n && src < bytes.len() {
                let hdr = bytes[src];
                src += 1;
                let count = (hdr & 0x7f) as usize + 1;
                if hdr & 0x80 != 0 {
                    if src + bypp > bytes.len() {
                        return Err("short RLE packet".into());
                    }
                    let p = &bytes[src..src + bypp];
                    src += bypp;
                    for _ in 0..count {
                        if i >= n {
                            break;
                        }
                        write_px(&mut out[i * 4..i * 4 + 4], p, bpp);
                        i += 1;
                    }
                } else {
                    if src + count * bypp > bytes.len() {
                        return Err("short RLE raw packet".into());
                    }
                    for _ in 0..count {
                        if i >= n {
                            break;
                        }
                        let p = &bytes[src..src + bypp];
                        src += bypp;
                        write_px(&mut out[i * 4..i * 4 + 4], p, bpp);
                        i += 1;
                    }
                }
            }
            if i < n {
                return Err(format!("RLE produced {i}/{n} pixels"));
            }
        }
        (t, b) => return Err(format!("unsupported TGA type {t} bpp {b}")),
    }

    if needs_flip && h > 1 {
        // Flip bottom-up rows in-place with zero extra allocation.
        for y in 0..(h / 2) {
            let top_start = y * row_bytes;
            let bot_start = (h - 1 - y) * row_bytes;
            let (top_part, bot_part) = out.split_at_mut(bot_start);
            top_part[top_start..top_start + row_bytes]
                .swap_with_slice(&mut bot_part[..row_bytes]);
        }
    }

    Ok(Rgba { width, height, data: out })
}

#[inline]
fn write_px(dst: &mut [u8], p: &[u8], bpp: usize) {
    match bpp {
        24 => dst.copy_from_slice(&[p[2], p[1], p[0], 255]),
        32 => dst.copy_from_slice(&[p[2], p[1], p[0], p[3]]),
        8 => {
            dst[0] = p[0];
            dst[1] = p[0];
            dst[2] = p[0];
            dst[3] = 255;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tga_bottom_up_uncompressed_and_rle_flip_in_place() {
        // 2x3 32-bit bottom-up uncompressed TGA (desc bit 5 = 0)
        // Row 0 in file = bottom row (blue), row 1 = mid (green), row 2 = top (red)
        let mut raw = vec![0u8; 18];
        raw[2] = 2; // uncompressed true-color
        raw[12..14].copy_from_slice(&2u16.to_le_bytes());
        raw[14..16].copy_from_slice(&3u16.to_le_bytes());
        raw[16] = 32;
        raw[17] = 0x00; // bottom-up
        // BGRA pixels
        raw.extend_from_slice(&[255, 0, 0, 255, 255, 0, 0, 255]); // bottom: blue
        raw.extend_from_slice(&[0, 255, 0, 255, 0, 255, 0, 255]); // mid: green
        raw.extend_from_slice(&[0, 0, 255, 255, 0, 0, 255, 255]); // top: red
        let img = tga_rgba(&raw).expect("uncompressed tga");
        assert_eq!((img.width, img.height), (2, 3));
        assert_eq!(&img.data[0..4], &[255, 0, 0, 255]); // top row: red
        assert_eq!(&img.data[8..12], &[0, 255, 0, 255]); // mid row: green
        assert_eq!(&img.data[16..20], &[0, 0, 255, 255]); // bottom row: blue

        // 2x2 32-bit bottom-up RLE TGA (in-place flip path)
        let mut rle = vec![0u8; 18];
        rle[2] = 10; // RLE true-color
        rle[12..14].copy_from_slice(&2u16.to_le_bytes());
        rle[14..16].copy_from_slice(&2u16.to_le_bytes());
        rle[16] = 32;
        rle[17] = 0x00; // bottom-up
        // 2 blue pixels (bottom row), then 2 red pixels (top row)
        rle.push(0x80 | 1); // repeat count 2
        rle.extend_from_slice(&[255, 0, 0, 255]); // BGRA blue
        rle.push(0x80 | 1); // repeat count 2
        rle.extend_from_slice(&[0, 0, 255, 255]); // BGRA red
        let img2 = tga_rgba(&rle).expect("rle tga");
        assert_eq!(&img2.data[0..4], &[255, 0, 0, 255]); // top row: red
        assert_eq!(&img2.data[8..12], &[0, 0, 255, 255]); // bottom row: blue
    }
}
