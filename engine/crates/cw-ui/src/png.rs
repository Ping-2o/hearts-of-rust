//! PNG texture decoding.
//!
//! HOI4's shipped interface art is overwhelmingly `.dds`/`.tga`, but mods and
//! a handful of assets ship `.png`. The workspace dependency tree already
//! contains the `png` crate (see `Cargo.lock`), so we reuse it instead of
//! writing a second inflate. Output is always RGBA8, top-down, matching
//! [`crate::Rgba`] and the DDS/TGA decoders.

use crate::Rgba;

/// Decode an 8-bit (or palette/16-bit) PNG into RGBA8.
///
/// The decoder is told to expand palettes / grayscale / tRNS and to strip
/// 16-bit samples to 8-bit, so every supported colour type lands in a small
/// set we convert to RGBA below.
pub fn png_rgba(bytes: &[u8]) -> Result<Rgba, String> {
    let cursor = std::io::Cursor::new(bytes);
    let mut decoder = png::Decoder::new(cursor);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| format!("png header: {e}"))?;
    let mut buf = vec![0u8; reader.output_buffer_size().ok_or("png: image too large")?];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("png decode: {e}"))?;
    let src = &buf[..info.buffer_size()];
    let (w, h) = (info.width as usize, info.height as usize);
    if w == 0 || h == 0 {
        return Err("png: empty image".to_string());
    }

    // After EXPAND/STRIP_16 only 8-bit Grey/GreyAlpha/Rgb/Rgba remain.
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1usize,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => {
            return Err("png: indexed image not expanded".to_string())
        }
    };
    let expected = w * h * channels;
    if src.len() < expected {
        return Err(format!(
            "png: short payload ({} < {expected})",
            src.len()
        ));
    }

    let mut data = Vec::with_capacity(w * h * 4);
    match channels {
        4 => data.extend_from_slice(&src[..expected]),
        3 => {
            for px in src[..expected].chunks_exact(3) {
                data.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        2 => {
            for px in src[..expected].chunks_exact(2) {
                data.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        _ => {
            for &g in &src[..expected] {
                data.extend_from_slice(&[g, g, g, 255]);
            }
        }
    }

    Ok(Rgba {
        width: w as u32,
        height: h as u32,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round-trip: encode a known RGBA raster with the `png` crate, decode it
    /// with our reader, and require byte-identical pixels.
    #[test]
    fn rgba_round_trip() {
        let (w, h) = (5u32, 3u32);
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for i in 0..(w * h) {
            pixels.extend_from_slice(&[i as u8, 255 - i as u8, (i * 3) as u8, 255]);
        }
        let mut encoded = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut encoded, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(&pixels).unwrap();
        }
        let decoded = png_rgba(&encoded).expect("decode");
        assert_eq!(decoded.width, w);
        assert_eq!(decoded.height, h);
        assert_eq!(decoded.data, pixels);
    }

    /// RGB PNGs are expanded to opaque RGBA.
    #[test]
    fn rgb_expands_to_opaque() {
        let pixels = vec![10u8, 20, 30, 40, 50, 60];
        let mut encoded = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut encoded, 2, 1);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(&pixels).unwrap();
        }
        let decoded = png_rgba(&encoded).expect("decode");
        assert_eq!(decoded.data, vec![10, 20, 30, 255, 40, 50, 60, 255]);
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(png_rgba(b"not a png").is_err());
        assert!(png_rgba(&[]).is_err());
    }
}
