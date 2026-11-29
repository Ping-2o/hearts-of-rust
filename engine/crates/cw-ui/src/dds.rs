//! .dds decoding: the DDS container (uncompressed RGBA + DXT1/
//! DXT3 (BC2)/DXT5 (BC3) blocks — the complete inventory observed
//! across `gfx/interface/*.dds` and `map/terrain/*.dds`), plus
//! zero-decompression BC3 mip extraction for direct GPU upload.

use crate::Rgba;

struct Header {
    height: u32,
    width: u32,
    mipmap_count: u32,
    pixelformat_flags: u32,
    fourcc: [u8; 4],
    rgb_bit_count: u32,
    red_mask: u32,
    green_mask: u32,
    blue_mask: u32,
    alpha_mask: u32,
}

const DDSD_PIXELFORMAT: u32 = 0x1000;
const DDPF_FOURCC: u32 = 0x4;
const DDPF_RGB: u32 = 0x40;
const DDPF_ALPHAPIXELS: u32 = 0x1;

/// Raw BC3 (DXT5) mip chain extracted directly from a DDS buffer for
/// zero-CPU-decompression GPU upload (`TextureFormat::Bc3RgbaUnorm`).
#[derive(Clone, Debug)]
pub struct Bc3Mips<'a> {
    pub width: u32,
    pub height: u32,
    /// `(mip_width, mip_height, raw_bc3_block_bytes)` for each present mip
    /// level, starting at mip 0.
    pub mips: Vec<(u32, u32, &'a [u8])>,
}

/// Alias for [`Bc3Mips`].
pub type Bc3Texture<'a> = Bc3Mips<'a>;

fn parse_header(bytes: &[u8]) -> Result<Header, String> {
    if bytes.len() < 128 || &bytes[0..4] != b"DDS " {
        return Err("not a DDS file".into());
    }
    if rd32(bytes, 8) & DDSD_PIXELFORMAT == 0 {
        return Err("missing pixel format".into());
    }
    Ok(Header {
        height: rd32(bytes, 12),
        width: rd32(bytes, 16),
        mipmap_count: rd32(bytes, 28).max(1),
        pixelformat_flags: rd32(bytes, 80),
        fourcc: bytes[84..88].try_into().unwrap(),
        rgb_bit_count: rd32(bytes, 88),
        red_mask: rd32(bytes, 92),
        green_mask: rd32(bytes, 96),
        blue_mask: rd32(bytes, 100),
        alpha_mask: rd32(bytes, 104),
    })
}

/// Validate a DXT5 (`FourCC == b"DXT5"`) DDS header and return raw BC3 block
/// slices for every present mip level (zero CPU decompression, zero copy).
pub fn dds_bc3_mips(bytes: &[u8]) -> Result<Bc3Mips<'_>, String> {
    let h = parse_header(bytes)?;
    if h.pixelformat_flags & DDPF_FOURCC == 0 || &h.fourcc != b"DXT5" {
        return Err(format!(
            "not a DXT5/BC3 DDS (flags={:#x}, fourcc={:?})",
            h.pixelformat_flags,
            std::str::from_utf8(&h.fourcc).unwrap_or("????")
        ));
    }
    if h.width == 0 || h.height == 0 {
        return Err("zero-sized DDS".into());
    }
    let mut mips = Vec::with_capacity(h.mipmap_count as usize);
    let mut off = 128usize;
    let mut mw = h.width;
    let mut mh = h.height;
    for level in 0..h.mipmap_count {
        let bw = (mw as usize).div_ceil(4);
        let bh = (mh as usize).div_ceil(4);
        let sz = bw * bh * 16;
        if off + sz > bytes.len() {
            if level == 0 {
                return Err(format!(
                    "short BC3 mip 0: need {} bytes, have {}",
                    sz,
                    bytes.len().saturating_sub(off)
                ));
            }
            break;
        }
        mips.push((mw, mh, &bytes[off..off + sz]));
        off += sz;
        if mw == 1 && mh == 1 {
            break;
        }
        mw = (mw / 2).max(1);
        mh = (mh / 2).max(1);
    }
    Ok(Bc3Mips { width: h.width, height: h.height, mips })
}

/// Decode a DDS file to RGBA8 (mip 0 only).
pub fn dds_rgba(bytes: &[u8]) -> Result<Rgba, String> {
    let mut h = parse_header(bytes)?;
    // THE SHIPPED-FILE QUIRK: a handful of map/terrain DDS files carry a
    // garbage `height` field (it holds the mip-0 pitch instead of the
    // row count: colormap_water_0 says 2883584, RiverSurface_diffuse_0
    // says 32768, underwater_terrain_0 says 131072). Repair it from the
    // payload — the block-compressed size of mip 0 is
    // ceil(w/4)·ceil(h/4)·block, and the .dds ships mip 0 first, so
    // h = payload_bytes / (w·bytes_per_pixel) is exact.
    let data = &bytes[128..];
    let data_len = data.len();
    let bpp = if h.pixelformat_flags & DDPF_FOURCC != 0 {
        match &h.fourcc {
            b"DXT1" => 0.5_f64,
            b"DXT3" | b"DXT5" => 1.0,
            _ => (h.rgb_bit_count.max(8) / 8) as f64,
        }
    } else {
        (h.rgb_bit_count.max(8) / 8) as f64
    };
    if h.width > 0 && h.height > 0 {
        let expect = (h.width as f64 * h.height as f64 * bpp) as usize;
        // allow a mip chain: only distrust heights that make mip 0 alone
        // exceed the payload
        if expect > data_len {
            let fixed = (data_len as f64 / (h.width as f64 * bpp)) as u32;
            if fixed > 0 && fixed < h.height {
                h.height = fixed;
            }
        }
    }
    decode_payload(&h, data)
}

fn decode_payload(h: &Header, data: &[u8]) -> Result<Rgba, String> {
    if h.pixelformat_flags & DDPF_FOURCC != 0 {
        match &h.fourcc {
            b"DXT1" => dxt1(h, data),
            b"DXT3" => dxt3(h, data),
            b"DXT5" => dxt5(h, data),
            b"DX10" => Err("DX10 extension unsupported".into()),
            four => Err(format!("unknown FourCC {:?}", four)),
        }
    } else if h.pixelformat_flags & DDPF_RGB != 0 {
        uncompressed(h, data)
    } else {
        Err("unsupported pixel format".into())
    }
}

#[inline]
fn rd32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

/// Decode a DDS **cube map** (all 6 faces, mip 0) to RGBA8 directly from the
/// face slices without temporary header/payload copies.
pub fn dds_cube_rgba(bytes: &[u8]) -> Result<Vec<Rgba>, String> {
    let h = parse_header(bytes)?;
    let caps2 = rd32(bytes, 112);
    if caps2 & 0x200 == 0 {
        return Err("not a cube map (DDS_CUBEMAP missing)".into());
    }
    let is_fourcc = h.pixelformat_flags & DDPF_FOURCC != 0;
    let mip_bytes = |mw: u32, mh: u32| -> usize {
        let mw = mw.max(1) as usize;
        let mh = mh.max(1) as usize;
        match (is_fourcc, &h.fourcc) {
            (true, b"DXT1") => mw.div_ceil(4) * mh.div_ceil(4) * 8,
            (true, b"DXT3") | (true, b"DXT5") => mw.div_ceil(4) * mh.div_ceil(4) * 16,
            _ => mw * mh * (h.rgb_bit_count as usize / 8),
        }
    };
    let face_bytes = mip_bytes(h.width, h.height);
    // Compute byte stride of one face's full mip chain.
    let mut chain = 0usize;
    {
        let (mut cw, mut ch) = (h.width, h.height);
        for _ in 0..h.mipmap_count {
            chain += mip_bytes(cw, ch);
            cw = (cw / 2).max(1);
            ch = (ch / 2).max(1);
        }
    }
    let mut out = Vec::with_capacity(6);
    for face in 0..6 {
        let off = 128 + face * chain;
        if off >= bytes.len() {
            break;
        }
        let end = (off + face_bytes).min(bytes.len());
        out.push(decode_payload(&h, &bytes[off..end])?);
    }
    Ok(out)
}

fn uncompressed(h: &Header, data: &[u8]) -> Result<Rgba, String> {
    let (w, ht) = (h.width, h.height);
    match (h.rgb_bit_count, h.pixelformat_flags & DDPF_ALPHAPIXELS != 0) {
        (32, true) => {
            let expect = (w * ht * 4) as usize;
            if data.len() < expect {
                return Err(format!("short RGBA8: {} < {expect}", data.len()));
            }
            // THE SHIPPED MASKS ARE BGRA IN MEMORY: every 32-bit
            // uncompressed .dds here declares R=0x00ff0000 G=0x0000ff00
            // B=0x000000ff A=0xff000000, i.e. little-endian bytes [B,G,R,A].
            let (rm, gm, bm, am) = (h.red_mask, h.green_mask, h.blue_mask, h.alpha_mask);
            if (rm, gm, bm, am) == (0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000) {
                let mut out = data[..expect].to_vec();
                for px in out.chunks_exact_mut(4) {
                    px.swap(0, 2); // B,G,R,A -> R,G,B,A
                }
                return Ok(Rgba { width: w, height: ht, data: out });
            }
            if (rm, gm, bm, am) == (0x0000_00ff, 0x0000_ff00, 0x00ff_0000, 0xff00_0000) {
                return Ok(Rgba { width: w, height: ht, data: data[..expect].to_vec() });
            }
            let ext = |v: u32, mask: u32| -> u8 {
                if mask == 0 {
                    return 255;
                }
                let shift = mask.trailing_zeros();
                let bits = mask.count_ones();
                let raw = (v & mask) >> shift;
                let max = (1u32 << bits) - 1;
                ((raw * 255 + max / 2) / max) as u8
            };
            let mut out = Vec::with_capacity(expect);
            for px in data[..expect].chunks_exact(4) {
                let v = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
                out.extend_from_slice(&[
                    ext(v, rm),
                    ext(v, gm),
                    ext(v, bm),
                    if h.pixelformat_flags & DDPF_ALPHAPIXELS != 0 { ext(v, am) } else { 255 },
                ]);
            }
            Ok(Rgba { width: w, height: ht, data: out })
        }
        (24, false) => {
            let mut out = Vec::with_capacity((w * ht * 4) as usize);
            for px in data.chunks_exact(3).take((w * ht) as usize) {
                out.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
            Ok(Rgba { width: w, height: ht, data: out })
        }
        (bits, _) => Err(format!(
            "uncompressed bit count {bits} masks r={:#x} g={:#x} b={:#x} a={:#x}",
            h.red_mask, h.green_mask, h.blue_mask, h.alpha_mask
        )),
    }
}

fn dxt1(h: &Header, data: &[u8]) -> Result<Rgba, String> {
    decode_bc(h, data, AlphaMode::Dxt1)
}
fn dxt3(h: &Header, data: &[u8]) -> Result<Rgba, String> {
    decode_bc(h, data, AlphaMode::Dxt3)
}
fn dxt5(h: &Header, data: &[u8]) -> Result<Rgba, String> {
    decode_bc(h, data, AlphaMode::Dxt5)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AlphaMode {
    Dxt1,
    Dxt3,
    Dxt5,
}

fn decode_bc(h: &Header, data: &[u8], mode: AlphaMode) -> Result<Rgba, String> {
    let (w, ht) = (h.width as usize, h.height as usize);
    let bw = w.div_ceil(4);
    let bh = ht.div_ceil(4);
    let full_bw = w / 4;
    let full_bh = ht / 4;
    let block = match mode {
        AlphaMode::Dxt1 => 8,
        _ => 16,
    };
    let expect = bw * bh * block;
    if data.len() < expect {
        return Err(format!("short BC data: {} < {expect}", data.len()));
    }
    let mut out = vec![0u8; w * ht * 4];
    let row_stride = w * 4;
    for by in 0..bh {
        let interior_y = by < full_bh;
        for bx in 0..bw {
            let off = (by * bw + bx) * block;
            let (alphas, color_off) = match mode {
                AlphaMode::Dxt1 => ([255u8; 16], off),
                AlphaMode::Dxt3 => {
                    let mut a = [0u8; 16];
                    let src = &data[off..off + 8];
                    for i in 0..8 {
                        let v = src[i];
                        let lo = v & 0x0f;
                        let hi = v & 0xf0;
                        a[i * 2] = (lo << 4) | lo;
                        a[i * 2 + 1] = hi | (hi >> 4);
                    }
                    (a, off + 8)
                }
                AlphaMode::Dxt5 => {
                    let a0 = data[off];
                    let a1 = data[off + 1];
                    let mut lut = [a0, a1, 0, 0, 0, 0, 0, 0];
                    if a0 > a1 {
                        let (a0u, a1u) = (a0 as u32, a1 as u32);
                        lut[2] = ((6 * a0u + a1u) / 7) as u8;
                        lut[3] = ((5 * a0u + 2 * a1u) / 7) as u8;
                        lut[4] = ((4 * a0u + 3 * a1u) / 7) as u8;
                        lut[5] = ((3 * a0u + 4 * a1u) / 7) as u8;
                        lut[6] = ((2 * a0u + 5 * a1u) / 7) as u8;
                        lut[7] = ((a0u + 6 * a1u) / 7) as u8;
                    } else {
                        let (a0u, a1u) = (a0 as u32, a1 as u32);
                        lut[2] = ((4 * a0u + a1u) / 5) as u8;
                        lut[3] = ((3 * a0u + 2 * a1u) / 5) as u8;
                        lut[4] = ((2 * a0u + 3 * a1u) / 5) as u8;
                        lut[5] = ((a0u + 4 * a1u) / 5) as u8;
                        lut[6] = 0;
                        lut[7] = 255;
                    }
                    let b = &data[off + 2..off + 8];
                    let bits = (b[0] as u64)
                        | ((b[1] as u64) << 8)
                        | ((b[2] as u64) << 16)
                        | ((b[3] as u64) << 24)
                        | ((b[4] as u64) << 32)
                        | ((b[5] as u64) << 40);
                    let mut a = [0u8; 16];
                    for i in 0..16 {
                        a[i] = lut[((bits >> (3 * i)) & 7) as usize];
                    }
                    (a, off + 8)
                }
            };

            let c0 = rd16(data, color_off);
            let c1 = rd16(data, color_off + 2);
            let (r0, g0, b0) = rgb565(c0);
            let (r1, g1, b1) = rgb565(c1);
            let dxt1_alpha_zero = mode == AlphaMode::Dxt1 && c0 <= c1;
            let colors: [[u8; 3]; 4] = if mode != AlphaMode::Dxt1 || c0 > c1 {
                [
                    [r0 as u8, g0 as u8, b0 as u8],
                    [r1 as u8, g1 as u8, b1 as u8],
                    [
                        ((2 * r0 + r1) / 3) as u8,
                        ((2 * g0 + g1) / 3) as u8,
                        ((2 * b0 + b1) / 3) as u8,
                    ],
                    [
                        ((r0 + 2 * r1) / 3) as u8,
                        ((g0 + 2 * g1) / 3) as u8,
                        ((b0 + 2 * b1) / 3) as u8,
                    ],
                ]
            } else {
                [
                    [r0 as u8, g0 as u8, b0 as u8],
                    [r1 as u8, g1 as u8, b1 as u8],
                    [((r0 + r1) >> 1) as u8, ((g0 + g1) >> 1) as u8, ((b0 + b1) >> 1) as u8],
                    [0, 0, 0],
                ]
            };
            let bits = u32::from_le_bytes(data[color_off + 4..color_off + 8].try_into().unwrap());

            if interior_y && bx < full_bw {
                // Fast interior block path: no per-pixel bounds checks.
                let base_x = bx * 16;
                let mut row_off = (by * 4) * row_stride + base_x;
                let mut shift = 0u32;
                let mut a_idx = 0usize;
                for _ in 0..4 {
                    let row = &mut out[row_off..row_off + 16];
                    for px in 0..4 {
                        let idx = ((bits >> shift) & 3) as usize;
                        shift += 2;
                        let c = colors[idx];
                        let o = px * 4;
                        row[o] = c[0];
                        row[o + 1] = c[1];
                        row[o + 2] = c[2];
                        row[o + 3] = if dxt1_alpha_zero && idx == 3 { 0 } else { alphas[a_idx] };
                        a_idx += 1;
                    }
                    row_off += row_stride;
                }
            } else {
                // Edge block path (non-4-aligned textures).
                for py in 0..4 {
                    let y = by * 4 + py;
                    if y >= ht {
                        break;
                    }
                    for px in 0..4 {
                        let x = bx * 4 + px;
                        if x >= w {
                            break;
                        }
                        let p = py * 4 + px;
                        let idx = ((bits >> (2 * p)) & 3) as usize;
                        let c = colors[idx];
                        let o = y * row_stride + x * 4;
                        out[o] = c[0];
                        out[o + 1] = c[1];
                        out[o + 2] = c[2];
                        out[o + 3] = if dxt1_alpha_zero && idx == 3 { 0 } else { alphas[p] };
                    }
                }
            }
        }
    }
    Ok(Rgba { width: h.width, height: h.height, data: out })
}

#[inline]
fn rd16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(b[o..o + 2].try_into().unwrap())
}

/// Exact hardware 5-6-5 → 8-8-8 bit replication.
#[inline(always)]
fn rgb565(v: u16) -> (u32, u32, u32) {
    let r = (v >> 11) as u32;
    let g = ((v >> 5) & 0x3f) as u32;
    let b = (v & 0x1f) as u32;
    ((r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_dxt_header(w: u32, h: u32, mips: u32, fourcc: &[u8; 4]) -> Vec<u8> {
        let mut hdr = vec![0u8; 128];
        hdr[0..4].copy_from_slice(b"DDS ");
        hdr[4..8].copy_from_slice(&124u32.to_le_bytes());
        hdr[8..12].copy_from_slice(&0x1000u32.to_le_bytes()); // DDSD_PIXELFORMAT
        hdr[12..16].copy_from_slice(&h.to_le_bytes());
        hdr[16..20].copy_from_slice(&w.to_le_bytes());
        hdr[28..32].copy_from_slice(&mips.to_le_bytes());
        hdr[76..80].copy_from_slice(&32u32.to_le_bytes());
        hdr[80..84].copy_from_slice(&DDPF_FOURCC.to_le_bytes());
        hdr[84..88].copy_from_slice(fourcc);
        hdr[108..112].copy_from_slice(&0x1000u32.to_le_bytes());
        hdr
    }

    #[test]
    fn dxt1_block_decodes() {
        let mut f = make_dxt_header(4, 4, 1, b"DXT1");
        f.extend_from_slice(&0xffffu16.to_le_bytes()); // c0 white
        f.extend_from_slice(&0x0000u16.to_le_bytes()); // c1 black
        f.extend_from_slice(&[0u8; 4]); // all color idx 0
        let rgba = dds_rgba(&f).expect("decodes");
        assert_eq!((rgba.width, rgba.height), (4, 4));
        assert_eq!(&rgba.data[..4], &[255, 255, 255, 255]);
    }

    #[test]
    fn bc3_mips_extracts_synthetic_and_validates_fourcc() {
        let dxt1 = make_dxt_header(4, 4, 1, b"DXT1");
        assert!(dds_bc3_mips(&dxt1).is_err());

        // 8x8 with 2 mips: mip0 = 4 blocks (64 B), mip1 = 1 block (16 B)
        let mut f = make_dxt_header(8, 8, 2, b"DXT5");
        f.extend_from_slice(&[0xAAu8; 64]);
        f.extend_from_slice(&[0x55u8; 16]);
        let bc3 = dds_bc3_mips(&f).expect("bc3 mips");
        assert_eq!((bc3.width, bc3.height), (8, 8));
        assert_eq!(bc3.mips.len(), 2);
        assert_eq!((bc3.mips[0].0, bc3.mips[0].1, bc3.mips[0].2.len()), (8, 8, 64));
        assert_eq!((bc3.mips[1].0, bc3.mips[1].1, bc3.mips[1].2.len()), (4, 4, 16));
        assert_eq!(bc3.mips[0].2[0], 0xAA);
        assert_eq!(bc3.mips[1].2[0], 0x55);
    }

    #[test]
    fn bc3_mips_on_shipped_atlas0() {
        let Ok(gd) = std::env::var("HOI4_DIR") else { return };
        let path = std::path::Path::new(&gd).join("map/terrain/atlas0.dds");
        if !path.exists() {
            return;
        }
        let bytes = std::fs::read(&path).expect("read atlas0.dds");
        let bc3 = dds_bc3_mips(&bytes).expect("dds_bc3_mips atlas0");
        assert_eq!((bc3.width, bc3.height), (2048, 2048));
        assert_eq!(bc3.mips.len(), 10);
        assert_eq!((bc3.mips[0].0, bc3.mips[0].1, bc3.mips[0].2.len()), (2048, 2048, 4_194_304));
        assert_eq!((bc3.mips[9].0, bc3.mips[9].1, bc3.mips[9].2.len()), (4, 4, 16));
    }
}
