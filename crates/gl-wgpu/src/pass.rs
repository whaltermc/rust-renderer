//! Command recording: one encoder per submission, a render pass that stays open while the
//! targets do not change, and a stream arena for per-submission data.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::buffer::next_version;
use crate::device::Gpu;
use crate::framebuffer::Targets;

pub const BUFFER_USAGES: wgpu::BufferUsages = wgpu::BufferUsages::VERTEX
    .union(wgpu::BufferUsages::INDEX)
    .union(wgpu::BufferUsages::UNIFORM)
    .union(wgpu::BufferUsages::STORAGE)
    .union(wgpu::BufferUsages::INDIRECT)
    .union(wgpu::BufferUsages::COPY_SRC)
    .union(wgpu::BufferUsages::COPY_DST);

const CHUNK_SIZE: u64 = 4 << 20;
const ALIGN: u64 = 256;
/// Queued upload data and draws before an automatic submission (bounds staging memory when
/// an application loads for a long time without swapping buffers).
const FLUSH_BYTES: u64 = 32 << 20;
const FLUSH_DRAWS: u32 = 8192;
/// Submissions the CPU may get ahead of the GPU.
const MAX_IN_FLIGHT: usize = 3;

struct Chunk {
    buffer: wgpu::Buffer,
    size: u64,
    data: Vec<u8>,
}

#[derive(Default)]
struct Arena {
    chunks: Vec<Chunk>,
    current: usize,
}

impl Arena {
    /// Allocates `size` bytes (>= `data.len()`, zero filled after the data).
    fn alloc(&mut self, device: &wgpu::Device, data: &[u8], size: u64) -> (wgpu::Buffer, u64) {
        let size = (size.max(data.len() as u64) + 3) & !3;
        loop {
            if let Some(chunk) = self.chunks.get_mut(self.current) {
                let offset = (chunk.data.len() as u64 + ALIGN - 1) & !(ALIGN - 1);
                if offset + size <= chunk.size {
                    chunk.data.resize(offset as usize, 0);
                    chunk.data.extend_from_slice(data);
                    chunk.data.resize((offset + size) as usize, 0);
                    return (chunk.buffer.clone(), offset);
                }
                if !chunk.data.is_empty() {
                    self.current += 1;
                    continue;
                }
                // An empty chunk that is still too small: replace it.
                self.chunks.remove(self.current);
            }
            let chunk_size = CHUNK_SIZE.max(size);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("stream"),
                size: chunk_size,
                usage: BUFFER_USAGES,
                mapped_at_creation: false,
            });
            let at = self.current.min(self.chunks.len());
            self.chunks.insert(
                at,
                Chunk {
                    buffer,
                    size: chunk_size,
                    data: Vec::new(),
                },
            );
        }
    }

    fn flush(&mut self, queue: &wgpu::Queue) {
        for chunk in &mut self.chunks {
            if !chunk.data.is_empty() {
                chunk.data.resize((chunk.data.len() + 3) & !3, 0);
                queue.write_buffer(&chunk.buffer, 0, &chunk.data);
                chunk.data.clear();
            }
        }
        // Oversized chunks are not kept around.
        self.chunks.retain(|c| c.size <= CHUNK_SIZE);
        self.current = 0;
    }
}

#[derive(Clone, Copy, Default)]
pub struct ClearValues {
    pub color: [Option<wgpu::Color>; 8],
    pub depth: Option<f32>,
    pub stencil: Option<u32>,
}

impl ClearValues {
    pub fn is_empty(&self) -> bool {
        self.color.iter().all(Option::is_none) && self.depth.is_none() && self.stencil.is_none()
    }
}

struct ActivePass {
    pass: wgpu::RenderPass<'static>,
    key: PassKey,
}

#[derive(PartialEq)]
struct PassKey {
    colors: [Option<wgpu::TextureView>; 8],
    depth: Option<wgpu::TextureView>,
}

fn key_of(targets: &Targets) -> PassKey {
    PassKey {
        colors: std::array::from_fn(|i| targets.colors[i].as_ref().map(|c| c.view.clone())),
        depth: targets.depth.as_ref().map(|d| d.view.clone()),
    }
}

pub struct Frame {
    pub gpu: Arc<Gpu>,
    encoder: Option<wgpu::CommandEncoder>,
    pass: Option<ActivePass>,
    /// Identifies the current submission; unique across contexts, which may share objects.
    pub epoch: u64,
    arena: Arena,
    in_flight: VecDeque<wgpu::SubmissionIndex>,
    pending_bytes: u64,
    draws: u32,
}

impl Frame {
    pub fn new(gpu: Arc<Gpu>) -> Self {
        Self {
            gpu,
            encoder: None,
            pass: None,
            epoch: next_version(),
            arena: Arena::default(),
            in_flight: VecDeque::new(),
            pending_bytes: 0,
            draws: 0,
        }
    }

    pub fn upload(&mut self, data: &[u8]) -> (wgpu::Buffer, u64) {
        self.upload_padded(data, data.len() as u64)
    }

    pub fn upload_padded(&mut self, data: &[u8], size: u64) -> (wgpu::Buffer, u64) {
        self.note_upload(size.max(data.len() as u64));
        self.arena.alloc(&self.gpu.device, data, size)
    }

    /// Accounts for data queued outside the arena (queue writes).
    pub fn note_upload(&mut self, bytes: u64) {
        self.pending_bytes += bytes;
    }

    pub fn note_draw(&mut self) {
        self.draws += 1;
    }

    /// Submits if a lot of work is queued. Only call between GL commands: submitting
    /// recycles the arena.
    pub fn flush_if_large(&mut self) {
        if self.pending_bytes >= FLUSH_BYTES || self.draws >= FLUSH_DRAWS {
            self.submit();
        }
    }

    pub fn end_pass(&mut self) {
        self.pass = None;
    }

    /// The command encoder, with any open render pass ended.
    pub fn encoder(&mut self) -> &mut wgpu::CommandEncoder {
        self.pass = None;
        let device = &self.gpu.device;
        self.encoder
            .get_or_insert_with(|| device.create_command_encoder(&Default::default()))
    }

    /// Render pass for `targets`, reusing the open one. `clear` starts a new pass that clears.
    pub fn pass(&mut self, targets: &Targets, clear: Option<&ClearValues>) -> &mut wgpu::RenderPass<'static> {
        let key = key_of(targets);
        let reuse = clear.is_none() && self.pass.as_ref().is_some_and(|p| p.key == key);
        if !reuse {
            self.pass = None;
            let clear = clear.copied().unwrap_or_default();
            let device = &self.gpu.device;
            let encoder = self
                .encoder
                .get_or_insert_with(|| device.create_command_encoder(&Default::default()));
            let colors: Vec<Option<wgpu::RenderPassColorAttachment>> = targets
                .colors
                .iter()
                .enumerate()
                .take(targets.color_count())
                .map(|(i, c)| {
                    c.as_ref().map(|c| wgpu::RenderPassColorAttachment {
                        view: &c.view,
                        depth_slice: c.depth_slice,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: match clear.color[i] {
                                Some(color) => wgpu::LoadOp::Clear(color),
                                None => wgpu::LoadOp::Load,
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    })
                })
                .collect();
            let depth = targets.depth.as_ref().map(|d| wgpu::RenderPassDepthStencilAttachment {
                view: &d.view,
                depth_ops: d.format.has_depth_aspect().then(|| wgpu::Operations {
                    load: match clear.depth {
                        Some(v) => wgpu::LoadOp::Clear(v),
                        None => wgpu::LoadOp::Load,
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: d.format.has_stencil_aspect().then(|| wgpu::Operations {
                    load: match clear.stencil {
                        Some(v) => wgpu::LoadOp::Clear(v),
                        None => wgpu::LoadOp::Load,
                    },
                    store: wgpu::StoreOp::Store,
                }),
            });
            let pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &colors,
                    depth_stencil_attachment: depth,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            self.pass = Some(ActivePass { pass, key });
        }
        &mut self.pass.as_mut().expect("pass open").pass
    }

    /// Submits everything recorded so far.
    pub fn submit(&mut self) {
        self.pass = None;
        self.arena.flush(&self.gpu.queue);
        // Without an encoder this still pushes pending buffer and texture writes.
        let buffers = self.encoder.take().map(wgpu::CommandEncoder::finish);
        if let Some(index) = self.gpu.queue.submit(buffers) {
            self.in_flight.push_back(index);
        }
        while self.in_flight.len() > MAX_IN_FLIGHT {
            let oldest = self.in_flight.pop_front();
            // A bounded wait: an unbounded one hangs the whole game forever when a
            // mobile driver loses the device or a submission stalls (seen on Mali).
            let result = self.gpu.device.poll(wgpu::PollType::Wait {
                submission_index: oldest,
                timeout: Some(std::time::Duration::from_secs(5)),
            });
            if matches!(result, Err(wgpu::PollError::Timeout)) {
                log::warn!("GPU submission did not complete within 5s; continuing");
                break;
            }
        }
        self.pending_bytes = 0;
        self.draws = 0;
        self.epoch = next_version();
    }

    /// Submits and waits until the GPU has finished.
    pub fn finish(&mut self) {
        self.submit();
        // Bounded wait: never freeze the game indefinitely on a lost device.
        let result = self.gpu.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(10)),
        });
        if matches!(result, Err(wgpu::PollError::Timeout)) {
            log::warn!("GPU did not idle within 10s; continuing");
        }
        self.in_flight.clear();
    }

    /// Dispatch a compute pass. Ends any active render pass first.
    pub fn dispatch_compute(
        &mut self,
        pipeline: &wgpu::ComputePipeline,
        bind_groups: &[(u32, wgpu::BindGroup)],
        x: u32,
        y: u32,
        z: u32,
    ) {
        self.pass = None;
        let device = &self.gpu.device;
        let encoder = self
            .encoder
            .get_or_insert_with(|| device.create_command_encoder(&Default::default()));
        let mut compute_pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: None,
            timestamp_writes: None,
        });
        compute_pass.set_pipeline(pipeline);
        for (slot, bg) in bind_groups {
            compute_pass.set_bind_group(*slot, bg, &[]);
        }
        compute_pass.dispatch_workgroups(x, y, z);
    }

    /// Dispatch a compute pass with the workgroup counts read from a buffer
    /// (`glDispatchComputeIndirect`: three u32 words at `offset`).
    pub fn dispatch_compute_indirect(
        &mut self,
        pipeline: &wgpu::ComputePipeline,
        bind_groups: &[(u32, wgpu::BindGroup)],
        buffer: &wgpu::Buffer,
        offset: u64,
    ) {
        self.pass = None;
        let device = &self.gpu.device;
        let encoder = self
            .encoder
            .get_or_insert_with(|| device.create_command_encoder(&Default::default()));
        let mut compute_pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: None,
            timestamp_writes: None,
        });
        compute_pass.set_pipeline(pipeline);
        for (slot, bg) in bind_groups {
            compute_pass.set_bind_group(*slot, bg, &[]);
        }
        compute_pass.dispatch_workgroups_indirect(buffer, offset);
    }
}
