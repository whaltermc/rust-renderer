//! Query objects and fence syncs.
//!
//! wgpu occlusion queries only report a boolean on most drivers and are tied to render passes,
//! so sample queries report "visible". Timers use the CPU clock.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::consts as gl;
use crate::context::{Context, Shared};

#[derive(Default)]
pub struct Query {
    pub target: u32,
    pub active: bool,
    pub result: u64,
    started: Option<Instant>,
}

impl Query {
    pub fn new(target: u32) -> Self {
        Self {
            target,
            ..Self::default()
        }
    }
}

pub struct SyncObject {
    done: Arc<AtomicBool>,
}

fn timestamp_ns() -> u64 {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

fn is_target(target: u32) -> bool {
    matches!(
        target,
        gl::SAMPLES_PASSED
            | gl::ANY_SAMPLES_PASSED
            | gl::ANY_SAMPLES_PASSED_CONSERVATIVE
            | gl::PRIMITIVES_GENERATED
            | gl::TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN
            | gl::TIME_ELAPSED
    )
}

pub fn begin(c: &mut Context, target: u32, id: u32) {
    if !is_target(target) {
        return c.set_error(gl::INVALID_ENUM);
    }
    if id == 0 || c.state.active_queries.contains_key(&target) {
        return c.set_error(gl::INVALID_OPERATION);
    }
    let q = c.queries.get_or_create(id, Query::default);
    if q.active || (q.target != 0 && q.target != target) {
        return c.set_error(gl::INVALID_OPERATION);
    }
    q.target = target;
    q.active = true;
    q.started = Some(Instant::now());
    c.state.active_queries.insert(target, id);
}

pub fn end(c: &mut Context, target: u32) {
    let Some(id) = c.state.active_queries.remove(&target) else {
        return c.set_error(gl::INVALID_OPERATION);
    };
    if let Some(q) = c.queries.get_mut(id) {
        q.active = false;
        q.result = match target {
            gl::SAMPLES_PASSED | gl::ANY_SAMPLES_PASSED | gl::ANY_SAMPLES_PASSED_CONSERVATIVE => 1,
            gl::TIME_ELAPSED => q.started.map_or(0, |t| t.elapsed().as_nanos() as u64),
            _ => 0,
        };
    }
}

pub fn counter(c: &mut Context, id: u32, target: u32) {
    if target != gl::TIMESTAMP || id == 0 {
        return c.set_error(gl::INVALID_ENUM);
    }
    let q = c.queries.get_or_create(id, Query::default);
    q.target = target;
    q.result = timestamp_ns();
}

/// `glGetQueryObject*`
pub fn object(c: &mut Context, id: u32, pname: u32) -> Option<u64> {
    let Some(q) = c.queries.get(id) else {
        c.set_error(gl::INVALID_OPERATION);
        return None;
    };
    match pname {
        gl::QUERY_RESULT | gl::QUERY_RESULT_NO_WAIT => Some(q.result),
        gl::QUERY_RESULT_AVAILABLE => Some(u64::from(!q.active)),
        _ => {
            c.set_error(gl::INVALID_ENUM);
            None
        }
    }
}

pub fn fence(c: &mut Context, s: &mut Shared, condition: u32, flags: u32) -> usize {
    if condition != gl::SYNC_GPU_COMMANDS_COMPLETE || flags != 0 {
        c.set_error(gl::INVALID_ENUM);
        return 0;
    }
    c.frame.submit();
    let done = Arc::new(AtomicBool::new(false));
    let signal = done.clone();
    c.gpu.queue.on_submitted_work_done(move || signal.store(true, Ordering::Release));
    s.next_sync += 1;
    let id = s.next_sync;
    s.syncs.insert(id, SyncObject { done });
    id
}

pub fn client_wait(c: &mut Context, s: &mut Shared, sync: usize, flags: u32, timeout_ns: u64) -> u32 {
    let Some(object) = s.syncs.get(&sync) else {
        c.set_error(gl::INVALID_VALUE);
        return gl::WAIT_FAILED;
    };
    let done = object.done.clone();
    if flags & gl::SYNC_FLUSH_COMMANDS_BIT != 0 {
        c.frame.submit();
    }
    let _ = c.gpu.device.poll(wgpu::PollType::Poll);
    if done.load(Ordering::Acquire) {
        return gl::ALREADY_SIGNALED;
    }
    let start = Instant::now();
    let timeout = Duration::from_nanos(timeout_ns.min(10_000_000_000));
    while start.elapsed() < timeout {
        let _ = c.gpu.device.poll(wgpu::PollType::Poll);
        if done.load(Ordering::Acquire) {
            return gl::CONDITION_SATISFIED;
        }
        std::thread::sleep(Duration::from_micros(50));
    }
    gl::TIMEOUT_EXPIRED
}

pub fn status(c: &mut Context, s: &Shared, sync: usize) -> Option<u32> {
    let object = s.syncs.get(&sync)?;
    let _ = c.gpu.device.poll(wgpu::PollType::Poll);
    Some(if object.done.load(Ordering::Acquire) {
        gl::SIGNALED
    } else {
        gl::UNSIGNALED
    })
}
