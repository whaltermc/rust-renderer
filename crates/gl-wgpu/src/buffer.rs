//! Buffer objects.
//!
//! The CPU copy is authoritative; GPU copies are caches realized at draw time. That keeps GL
//! ordering (later writes never affect earlier draws): small, frequently rewritten buffers are
//! copied into the per-submission stream arena, static ones into a dedicated GPU buffer. A
//! dedicated buffer already used by recorded commands is updated with a copy command, never by
//! a queue write or a submission (which would invalidate arena allocations of the current draw).

use std::sync::atomic::{AtomicU64, Ordering};

use crate::consts as gl;
use crate::pass::{Frame, BUFFER_USAGES};

const STREAM_LIMIT: usize = 512 * 1024;
/// Slack after the data so widened vertex formats never read past the end.
const PADDING: usize = 16;

static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);

/// Globally unique content version.
pub fn next_version() -> u64 {
    NEXT_VERSION.fetch_add(1, Ordering::Relaxed)
}

pub fn padded_size(len: usize) -> u64 {
    ((len + PADDING + 3) & !3) as u64
}

#[derive(Clone, Copy, Debug)]
pub struct Mapping {
    pub offset: usize,
    pub len: usize,
    pub access: u32,
}

struct Dedicated {
    buffer: wgpu::Buffer,
    size: u64,
    used_epoch: u64,
}

struct Stream {
    buffer: wgpu::Buffer,
    offset: u64,
    version: u64,
    epoch: u64,
}

pub struct Buffer {
    pub data: Vec<u8>,
    pub usage: u32,
    pub version: u64,
    pub immutable: bool,
    pub storage_flags: u32,
    pub map: Option<Mapping>,
    dirty: Option<(usize, usize)>,
    /// Times the dedicated copy changed while in use; such buffers switch to streaming.
    rewrites: u32,
    dedicated: Option<Dedicated>,
    stream: Option<Stream>,
}

impl Default for Buffer {
    fn default() -> Self {
        Self {
            data: Vec::new(),
            usage: gl::STATIC_DRAW,
            version: next_version(),
            immutable: false,
            storage_flags: 0,
            map: None,
            dirty: None,
            rewrites: 0,
            dedicated: None,
            stream: None,
        }
    }
}

impl Buffer {
    /// `glBufferData`: replace the whole store.
    pub fn allocate(&mut self, size: usize, data: Option<&[u8]>, usage: u32) -> bool {
        let mut new = Vec::new();
        if new.try_reserve_exact(size).is_err() {
            return false;
        }
        match data {
            Some(d) => new.extend_from_slice(&d[..size.min(d.len())]),
            None => {}
        }
        new.resize(size, 0);
        self.data = new;
        self.usage = usage;
        self.map = None;
        self.changed(0, size);
        true
    }

    /// Records that `start..end` of `data` changed.
    pub fn changed(&mut self, start: usize, end: usize) {
        self.version = next_version();
        let (s, e) = self.dirty.map_or((start, end), |(s, e)| (s.min(start), e.max(end)));
        self.dirty = Some((s, e));
    }

    pub fn write(&mut self, offset: usize, src: &[u8]) -> bool {
        let Some(end) = offset.checked_add(src.len()).filter(|&e| e <= self.data.len()) else {
            return false;
        };
        self.data[offset..end].copy_from_slice(src);
        self.changed(offset, end);
        true
    }

    fn streams(&self) -> bool {
        let is_static = matches!(self.usage, gl::STATIC_DRAW | gl::STATIC_COPY) && self.rewrites < 3;
        self.data.len() <= STREAM_LIMIT && !is_static
    }

    /// GPU buffer and base offset holding the current contents.
    pub fn realize(&mut self, frame: &mut Frame) -> (wgpu::Buffer, u64) {
        // Writes through a persistent mapping are not announced.
        if let Some(m) = self.map.filter(|m| m.access & gl::MAP_PERSISTENT_BIT != 0 && m.access & gl::MAP_WRITE_BIT != 0) {
            self.changed(m.offset, m.offset + m.len);
        }
        if self.streams() {
            if let Some(s) = &self.stream {
                if s.version == self.version && s.epoch == frame.epoch {
                    return (s.buffer.clone(), s.offset);
                }
            }
            let (buffer, offset) = frame.upload_padded(&self.data, padded_size(self.data.len()));
            self.stream = Some(Stream {
                buffer: buffer.clone(),
                offset,
                version: self.version,
                epoch: frame.epoch,
            });
            self.dedicated = None;
            self.dirty = None;
            return (buffer, offset);
        }
        self.stream = None;
        let size = padded_size(self.data.len());
        let current = self.dedicated.as_ref().is_some_and(|d| d.size == size);
        if !current {
            let buffer = frame.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage: BUFFER_USAGES,
                mapped_at_creation: false,
            });
            write_aligned(&frame.gpu.queue, &buffer, &self.data, 0, self.data.len());
            frame.note_upload(size);
            self.dedicated = Some(Dedicated {
                buffer,
                size,
                used_epoch: 0,
            });
        } else if let Some((start, end)) = self.dirty {
            let used = self.dedicated.as_ref().is_some_and(|d| d.used_epoch == frame.epoch);
            let end = end.min(self.data.len());
            if let Some(d) = &self.dedicated {
                if used {
                    self.rewrites += 1;
                    let (from, to) = (start & !3, (end + 3) & !3);
                    let (staging, offset) = frame.upload_padded(&self.data[from..end], (to - from) as u64);
                    frame
                        .encoder()
                        .copy_buffer_to_buffer(&staging, offset, &d.buffer, from as u64, Some((to - from) as u64));
                } else {
                    write_aligned(&frame.gpu.queue, &d.buffer, &self.data, start, end);
                    frame.note_upload((end - start) as u64);
                }
            }
        }
        self.dirty = None;
        let d = self.dedicated.as_mut().expect("dedicated buffer exists");
        d.used_epoch = frame.epoch;
        (d.buffer.clone(), 0)
    }

    /// Frees GPU copies (used when the object is deleted).
    pub fn release(&mut self) {
        self.dedicated = None;
        self.stream = None;
    }
}

/// `write_buffer` with the 4-byte alignment wgpu needs.
fn write_aligned(queue: &wgpu::Queue, buffer: &wgpu::Buffer, data: &[u8], start: usize, end: usize) {
    let start = start & !3;
    let end = (end + 3) & !3;
    if start >= end {
        return;
    }
    if end <= data.len() {
        queue.write_buffer(buffer, start as u64, &data[start..end]);
    } else {
        let mut tail = data[start.min(data.len())..].to_vec();
        tail.resize(end - start, 0);
        queue.write_buffer(buffer, start as u64, &tail);
    }
}
