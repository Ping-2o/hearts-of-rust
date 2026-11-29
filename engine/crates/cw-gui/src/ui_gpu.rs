//! GPU-resident UI texture cache (`TextureSink` implementation) and
//! retained screen vertex mesh (`GpuScreenMesh`) with exact painter's-order
//! run batching and per-run scissor rects.

use crate::screens::{Screen, ScreenQuad, TexId, TexKey, TextureSink};
use std::collections::HashMap;
use std::sync::Arc;

/// GPU texture cache implementing [`TextureSink`]: uploads decoded RGBA
/// sprites/glyph pages once and hands back opaque [`TexId`] handles.
pub struct GpuTextureCache {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    map: HashMap<TexKey, (TexId, u32, u32)>,
    binds: Vec<wgpu::BindGroup>,
}

impl GpuTextureCache {
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        layout: wgpu::BindGroupLayout,
        sampler: wgpu::Sampler,
    ) -> Self {
        Self {
            device,
            queue,
            layout,
            sampler,
            map: HashMap::new(),
            binds: Vec::new(),
        }
    }

    pub fn bind(&self, id: TexId) -> Option<&wgpu::BindGroup> {
        self.binds.get(id.0)
    }

    pub fn len(&self) -> usize {
        self.binds.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.binds.is_empty()
    }
}

impl TextureSink for GpuTextureCache {
    fn get(&self, key: &TexKey) -> Option<(TexId, u32, u32)> {
        self.map.get(key).copied()
    }

    fn upload(&mut self, key: TexKey, rgba: &cw_ui::Rgba) -> (TexId, u32, u32) {
        if let Some(&hit) = self.map.get(&key) {
            return hit;
        }
        let size = wgpu::Extent3d {
            width: rgba.width,
            height: rgba.height,
            depth_or_array_layers: 1,
        };
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ui texture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // Pass unpadded bytes_per_row = width * 4 directly so wgpu-core takes
        // its copy-aligned fast path on Metal without CPU row repacking.
        self.queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &rgba.data,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(rgba.width * 4),
                rows_per_image: Some(rgba.height),
            },
            size,
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui texture bind"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let id = TexId(self.binds.len());
        self.binds.push(bind);
        let entry = (id, rgba.width, rgba.height);
        self.map.insert(key, entry);
        entry
    }
}

/// Retained GPU vertex buffer and painter's-order draw runs for one [`Screen`].
#[derive(Default)]
pub struct GpuScreenMesh {
    vbuf: Option<wgpu::Buffer>,
    cap_bytes: usize,
    runs: Vec<(TexId, u32, u32, Option<[u32; 4]>)>,
    last_size: (u32, u32),
}

impl GpuScreenMesh {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &mut Screen,
        sw: u32,
        sh: u32,
    ) {
        if !screen.dirty && self.last_size == (sw, sh) && self.vbuf.is_some() {
            return;
        }
        self.runs.clear();
        if screen.quads.is_empty() || sw == 0 || sh == 0 {
            screen.dirty = false;
            self.last_size = (sw, sh);
            return;
        }

        let all = build_vertices_and_runs(&screen.quads, sw, sh, &mut self.runs);
        let bytes: &[u8] = bytemuck::cast_slice(&all);
        if bytes.len() > self.cap_bytes || self.vbuf.is_none() {
            let new_cap = bytes.len().next_power_of_two().max(256);
            self.vbuf = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ui screen verts"),
                size: new_cap as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.cap_bytes = new_cap;
        }
        if let Some(vbuf) = &self.vbuf {
            queue.write_buffer(vbuf, 0, bytes);
        }
        screen.dirty = false;
        self.last_size = (sw, sh);
    }

    pub fn draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        pipeline: &'a wgpu::RenderPipeline,
        cache: &'a GpuTextureCache,
        sw: u32,
        sh: u32,
    ) {
        if self.runs.is_empty() || sw == 0 || sh == 0 {
            return;
        }
        let Some(vbuf) = &self.vbuf else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_vertex_buffer(0, vbuf.slice(..));

        let mut cur_scissor: Option<[u32; 4]> = None;
        for &(tex, first, count, scissor) in &self.runs {
            let desired = match scissor {
                Some(raw) => {
                    let clamped = clamp_scissor(raw, sw, sh);
                    if clamped[2] == 0 || clamped[3] == 0 {
                        continue;
                    }
                    if clamped == [0, 0, sw, sh] {
                        None
                    } else {
                        Some(clamped)
                    }
                }
                None => None,
            };
            let Some(bind) = cache.bind(tex) else {
                continue;
            };
            if desired != cur_scissor {
                let [sx, sy, swc, shc] = desired.unwrap_or([0, 0, sw, sh]);
                pass.set_scissor_rect(sx, sy, swc, shc);
                cur_scissor = desired;
            }
            pass.set_bind_group(0, bind, &[]);
            pass.draw(first..first + count, 0..1);
        }
        if cur_scissor.is_some() {
            pass.set_scissor_rect(0, 0, sw, sh);
        }
    }
}

fn build_vertices_and_runs(
    quads: &[ScreenQuad],
    sw: u32,
    sh: u32,
    runs: &mut Vec<(TexId, u32, u32, Option<[u32; 4]>)>,
) -> Vec<f32> {
    let sw_f = sw as f32;
    let sh_f = sh as f32;
    let nx = |px: f32| px / sw_f * 2.0 - 1.0;
    let ny = |py: f32| 1.0 - py / sh_f * 2.0;

    let mut all = Vec::with_capacity(quads.len() * 54);
    for q in quads {
        let first_vert = (all.len() / 9) as u32;
        let lx = nx(q.pos.0);
        let ty = ny(q.pos.1);
        let rx = nx(q.pos.0 + q.size.0);
        let by = ny(q.pos.1 + q.size.1);
        let (u0, v0, u1, v1) = q.uv;
        let (tr, tg, tb, ta) = (q.color[0], q.color[1], q.color[2], q.color[3]);
        let ds = q.desat;
        all.extend_from_slice(&[
            lx, ty, u0, v0, tr, tg, tb, ta, ds,
            rx, ty, u1, v0, tr, tg, tb, ta, ds,
            lx, by, u0, v1, tr, tg, tb, ta, ds,
            rx, ty, u1, v0, tr, tg, tb, ta, ds,
            rx, by, u1, v1, tr, tg, tb, ta, ds,
            lx, by, u0, v1, tr, tg, tb, ta, ds,
        ]);
        if let Some(last) = runs.last_mut() {
            if last.0 == q.texture && last.3 == q.scissor {
                last.2 += 6;
                continue;
            }
        }
        runs.push((q.texture, first_vert, 6, q.scissor));
    }
    all
}

fn clamp_scissor(rect: [u32; 4], sw: u32, sh: u32) -> [u32; 4] {
    let sx = rect[0].min(sw);
    let sy = rect[1].min(sh);
    let swc = rect[2].min(sw - sx);
    let shc = rect[3].min(sh - sy);
    [sx, sy, swc, shc]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(tex: usize, scissor: Option<[u32; 4]>) -> ScreenQuad {
        ScreenQuad {
            pos: (10.0, 20.0),
            size: (100.0, 50.0),
            texture: TexId(tex),
            uv: (0.0, 0.0, 1.0, 1.0),
            color: [1.0, 0.5, 0.25, 0.75],
            desat: 0.0,
            scissor,
        }
    }

    #[test]
    fn runs_preserve_painters_order_and_merge_only_matching_adjacent() {
        let sc = Some([0, 0, 100, 100]);
        let quads = vec![
            quad(1, None),
            quad(1, None),
            quad(2, None),
            quad(1, None),
            quad(1, sc),
            quad(1, sc),
        ];
        let mut runs = Vec::new();
        let verts = build_vertices_and_runs(&quads, 200, 100, &mut runs);
        assert_eq!(verts.len(), quads.len() * 54);
        assert_eq!(
            runs,
            vec![
                (TexId(1), 0, 12, None),
                (TexId(2), 12, 6, None),
                (TexId(1), 18, 6, None),
                (TexId(1), 24, 12, sc),
            ]
        );
    }

    #[test]
    fn clamp_scissor_bounds() {
        assert_eq!(clamp_scissor([10, 20, 50, 60], 100, 100), [10, 20, 50, 60]);
        assert_eq!(clamp_scissor([80, 90, 50, 50], 100, 100), [80, 90, 20, 10]);
        assert_eq!(clamp_scissor([120, 10, 50, 50], 100, 100), [100, 10, 0, 50]);
    }
}
