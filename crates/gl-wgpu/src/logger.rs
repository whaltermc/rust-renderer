//! `log` backend: logcat AND stderr on Android (the launcher captures stderr into the
//! game log, so renderer errors show up next to Minecraft's), stderr elsewhere.

use std::sync::OnceLock;

struct Logger {
    #[cfg(target_os = "android")]
    write: Option<unsafe extern "C" fn(i32, *const std::os::raw::c_char, *const std::os::raw::c_char) -> i32>,
}

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::max_level()
    }

    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        // wgpu and naga are chatty below warnings.
        if r.level() > log::Level::Warn && (r.target().starts_with("wgpu") || r.target().starts_with("naga")) {
            return;
        }
        let line = format!("[RustGL {}] {}", r.level(), r.args());
        #[cfg(target_os = "android")]
        if let Some(write) = self.write {
            let priority = match r.level() {
                log::Level::Error => 6,
                log::Level::Warn => 5,
                log::Level::Info => 4,
                _ => 3,
            };
            if let Ok(msg) = std::ffi::CString::new(format!("{}", r.args())) {
                // SAFETY: both strings are NUL-terminated and live across the call.
                unsafe { write(priority, c"RustGL".as_ptr(), msg.as_ptr()) };
            }
        }
        // Also write to stderr: launchers capture the game's stderr into the client
        // log (mclo.gs pastes), so renderer errors surface right next to Minecraft's.
        eprintln!("{}", line);
    }

    fn flush(&self) {}
}

pub fn init() {
    static LOGGER: OnceLock<Logger> = OnceLock::new();
    let logger = LOGGER.get_or_init(|| {
        #[cfg(target_os = "android")]
        {
            // SAFETY: liblog is part of Android; the symbol has this signature.
            let write = unsafe {
                libloading::Library::new("liblog.so").ok().and_then(|lib| {
                    let f = lib.get(b"__android_log_write\0").ok().map(|s| *s);
                    std::mem::forget(lib);
                    f
                })
            };
            Logger { write }
        }
        #[cfg(not(target_os = "android"))]
        Logger {}
    });
    if log::set_logger(logger).is_ok() {
        let level = match std::env::var("RENDERER_DEBUG").as_deref() {
            Ok("1" | "true" | "yes") => log::LevelFilter::Debug,
            _ => log::LevelFilter::Info,
        };
        log::set_max_level(level);
    }
}
