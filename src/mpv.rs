//! Minimal libmpv bindings, loaded at runtime with `libloading`.
//!
//! Loading at runtime (instead of linking) means the app builds without an
//! import library and can show a clear error if libmpv is missing.

use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
use std::ptr;
use std::sync::{Arc, Mutex};

use libloading::Library;

// ---- C types -------------------------------------------------------------

#[repr(C)]
struct RawHandle {
    _p: [u8; 0],
}
#[repr(C)]
struct RawRenderCtx {
    _p: [u8; 0],
}

#[repr(C)]
struct RawEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RawEventProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct RawEventEndFile {
    reason: c_int,
    error: c_int,
}

#[repr(C)]
struct RawRenderParam {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct RawGlInitParams {
    get_proc_address: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
struct RawGlFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;

const EVENT_NONE: c_int = 0;
const EVENT_SHUTDOWN: c_int = 1;
const EVENT_COMMAND_REPLY: c_int = 5;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_PROPERTY_CHANGE: c_int = 22;

const END_FILE_ERROR: c_int = 4;

const RENDER_PARAM_INVALID: c_int = 0;
const RENDER_PARAM_API_TYPE: c_int = 1;
const RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
const RENDER_PARAM_OPENGL_FBO: c_int = 3;
const RENDER_PARAM_FLIP_Y: c_int = 4;

const RENDER_UPDATE_FRAME: u64 = 1;

type Callback = unsafe extern "C" fn(*mut c_void);

/// Function table resolved from the shared library.
struct Api {
    create: unsafe extern "C" fn() -> *mut RawHandle,
    initialize: unsafe extern "C" fn(*mut RawHandle) -> c_int,
    terminate_destroy: unsafe extern "C" fn(*mut RawHandle),
    set_option_string: unsafe extern "C" fn(*mut RawHandle, *const c_char, *const c_char) -> c_int,
    set_property: unsafe extern "C" fn(*mut RawHandle, *const c_char, c_int, *mut c_void) -> c_int,
    command: unsafe extern "C" fn(*mut RawHandle, *mut *const c_char) -> c_int,
    set_property_async: unsafe extern "C" fn(*mut RawHandle, u64, *const c_char, c_int, *mut c_void) -> c_int,
    command_async: unsafe extern "C" fn(*mut RawHandle, u64, *mut *const c_char) -> c_int,
    observe_property: unsafe extern "C" fn(*mut RawHandle, u64, *const c_char, c_int) -> c_int,
    wait_event: unsafe extern "C" fn(*mut RawHandle, c_double) -> *mut RawEvent,
    set_wakeup_callback: unsafe extern "C" fn(*mut RawHandle, Option<Callback>, *mut c_void),
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    get_property_string: unsafe extern "C" fn(*mut RawHandle, *const c_char) -> *mut c_char,
    free: unsafe extern "C" fn(*mut c_void),
    render_create:
        unsafe extern "C" fn(*mut *mut RawRenderCtx, *mut RawHandle, *mut RawRenderParam) -> c_int,
    render_set_update_callback:
        unsafe extern "C" fn(*mut RawRenderCtx, Option<Callback>, *mut c_void),
    render_update: unsafe extern "C" fn(*mut RawRenderCtx) -> u64,
    render_render: unsafe extern "C" fn(*mut RawRenderCtx, *mut RawRenderParam) -> c_int,
    render_free: unsafe extern "C" fn(*mut RawRenderCtx),
    _lib: Library,
}

// The resolved C function pointers and shared library handle are thread-safe.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

static API: Mutex<Option<Arc<Api>>> = Mutex::new(None);

impl Api {
    fn shared() -> Result<Arc<Self>, String> {
        let mut slot = API.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(api) = slot.as_ref() {
            return Ok(Arc::clone(api));
        }
        let api = Arc::new(Self::load()?);
        *slot = Some(Arc::clone(&api));
        Ok(api)
    }

    fn load() -> Result<Self, String> {
        let lib = open_library()?;
        macro_rules! sym {
            ($name:literal) => {
                unsafe {
                    *lib.get(concat!($name, "\0").as_bytes())
                        .map_err(|e| format!("libmpv is missing {}: {e}", $name))?
                }
            };
        }
        Ok(Self {
            create: sym!("mpv_create"),
            initialize: sym!("mpv_initialize"),
            terminate_destroy: sym!("mpv_terminate_destroy"),
            set_option_string: sym!("mpv_set_option_string"),
            set_property: sym!("mpv_set_property"),
            command: sym!("mpv_command"),
            set_property_async: sym!("mpv_set_property_async"),
            command_async: sym!("mpv_command_async"),
            observe_property: sym!("mpv_observe_property"),
            wait_event: sym!("mpv_wait_event"),
            set_wakeup_callback: sym!("mpv_set_wakeup_callback"),
            error_string: sym!("mpv_error_string"),
            get_property_string: sym!("mpv_get_property_string"),
            free: sym!("mpv_free"),
            render_create: sym!("mpv_render_context_create"),
            render_set_update_callback: sym!("mpv_render_context_set_update_callback"),
            render_update: sym!("mpv_render_context_update"),
            render_render: sym!("mpv_render_context_render"),
            render_free: sym!("mpv_render_context_free"),
            _lib: lib,
        })
    }
}

fn library_names() -> &'static [&'static str] {
    if cfg!(target_os = "windows") {
        &["libmpv-2.dll", "mpv-2.dll"]
    } else if cfg!(target_os = "macos") {
        &["libmpv.2.dylib", "libmpv.dylib"]
    } else {
        &["libmpv.so.2", "libmpv.so"]
    }
}

fn open_library() -> Result<Library, String> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let mut candidates = Vec::new();
    for name in library_names() {
        if let Some(dir) = &exe_dir {
            candidates.push(dir.join(name));
            // Inside a macOS .app bundle: Contents/MacOS/../Frameworks
            candidates.push(dir.join("../Frameworks").join(name));
        }
        candidates.push(name.into());
    }
    // A file that exists but won't load says far more than the later names
    // that aren't there, so that error is the one to report.
    let mut first_err: Option<String> = None;
    let mut last_err = String::new();
    for path in candidates {
        match unsafe { Library::new(&path) } {
            Ok(lib) => return Ok(lib),
            Err(e) => {
                last_err = format!("{}: {e}", path.display());
                if path.exists() && first_err.is_none() {
                    first_err = Some(last_err.clone());
                }
            }
        }
    }
    Err(format!("couldn't load libmpv ({})", first_err.unwrap_or(last_err)))
}

// ---- Public API ----------------------------------------------------------

/// Values reported by observed properties.
#[derive(Debug, Clone)]
pub enum PropValue {
    Double(f64),
    Flag(bool),
    Int(i64),
    Str(String),
    None,
}

#[derive(Debug, Clone)]
pub enum Event {
    PropertyChange { name: String, value: PropValue },
    FileLoaded,
    /// `error` says why it couldn't be opened or played on; None when it
    /// ended, was stopped, or made way for another file.
    EndFile { error: Option<String> },
    /// What became of a [`Mpv::request`].
    Reply { id: u64, ok: bool },
    Shutdown,
}

/// Property formats for [`Mpv::observe`].
#[derive(Clone, Copy)]
pub enum Format {
    Double,
    Flag,
    Int,
    Str,
}

type Wakeup = Box<dyn Fn() + Send + Sync>;

pub struct Mpv {
    api: Arc<Api>,
    handle: *mut RawHandle,
    /// Raw `Box::into_raw` pointer mpv calls from its threads; reclaimed in drop
    /// only after `mpv_terminate_destroy` returns.
    wakeup: Mutex<Option<*mut Wakeup>>,
}

// The mpv client API is thread-safe.
unsafe impl Send for Mpv {}

impl Mpv {
    /// Creates and initializes an mpv instance configured for embedding.
    pub fn new(options: &[(&str, &str)]) -> Result<Self, String> {
        let api = Api::shared()?;
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err("mpv_create failed".into());
        }
        let mpv = Self { api, handle, wakeup: Mutex::new(None) };
        for (k, v) in options {
            mpv.set_option(k, v)?;
        }
        mpv.check(unsafe { (mpv.api.initialize)(mpv.handle) }, "mpv_initialize")?;
        Ok(mpv)
    }

    fn check(&self, code: c_int, what: &str) -> Result<(), String> {
        if code >= 0 { Ok(()) } else { Err(format!("{what}: {}", self.error_text(code))) }
    }

    fn error_text(&self, code: c_int) -> String {
        unsafe { CStr::from_ptr((self.api.error_string)(code)) }.to_string_lossy().into_owned()
    }

    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        let (n, v) = (cstr(name), cstr(value));
        let code = unsafe { (self.api.set_option_string)(self.handle, n.as_ptr(), v.as_ptr()) };
        self.check(code, &format!("option {name}={value}"))
    }

    pub fn command(&self, args: &[&str]) -> Result<(), String> {
        let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(ptr::null());
        let code = unsafe { (self.api.command)(self.handle, ptrs.as_mut_ptr()) };
        self.check(code, &format!("command {}", args.first().unwrap_or(&"")))
    }

    /// Like [`Self::command`], but queued without waiting for the core.
    /// Calls on the render thread must not wait: while a file opens, the core
    /// waits for a frame to be rendered, and a waiting call stalls both.
    ///
    /// Of queued and waiting calls, the waiting ones can go first. So what
    /// the player on screen is told is all queued, and stays in order.
    pub fn command_async(&self, args: &[&str]) {
        self.request(0, args);
    }

    /// Like [`Self::command_async`]; what becomes of it is reported as an
    /// [`Event::Reply`] with this `id`, unless that is 0.
    pub fn request(&self, id: u64, args: &[&str]) {
        let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(ptr::null());
        // mpv copies the arguments before returning.
        unsafe { (self.api.command_async)(self.handle, id, ptrs.as_mut_ptr()) };
    }

    /// Like [`Self::set_property_string`], without waiting for the core.
    pub fn set_property_async(&self, name: &str, value: &str) {
        let (n, v) = (cstr(name), cstr(value));
        let mut p = v.as_ptr();
        // mpv copies the value before returning.
        unsafe { (self.api.set_property_async)(self.handle, 0, n.as_ptr(), FORMAT_STRING, (&raw mut p).cast()) };
    }

    /// Without waiting for the core, as [`Self::set_property_async`].
    pub fn set_double(&self, name: &str, mut value: f64) {
        let n = cstr(name);
        unsafe {
            (self.api.set_property_async)(self.handle, 0, n.as_ptr(), FORMAT_DOUBLE, (&raw mut value).cast());
        }
    }

    /// Reads a property as a string (None if unavailable).
    pub fn get_string(&self, name: &str) -> Option<String> {
        let n = cstr(name);
        let raw = unsafe { (self.api.get_property_string)(self.handle, n.as_ptr()) };
        if raw.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(raw) }.to_string_lossy().into_owned();
        unsafe { (self.api.free)(raw.cast()) };
        Some(s)
    }

    /// Sets a property from its string form (as on mpv's command line), and
    /// waits for the core: not for the player on screen.
    pub fn set_property_string(&self, name: &str, value: &str) {
        let n = cstr(name);
        let v = cstr(value);
        let mut p = v.as_ptr();
        unsafe {
            (self.api.set_property)(self.handle, n.as_ptr(), FORMAT_STRING, (&raw mut p).cast());
        }
    }

    /// Without waiting for the core, as [`Self::set_property_async`].
    pub fn set_flag(&self, name: &str, value: bool) {
        let n = cstr(name);
        let mut v: c_int = value.into();
        unsafe {
            (self.api.set_property_async)(self.handle, 0, n.as_ptr(), FORMAT_FLAG, (&raw mut v).cast());
        }
    }

    pub fn observe(&self, name: &str, format: Format) {
        let n = cstr(name);
        let f = match format {
            Format::Double => FORMAT_DOUBLE,
            Format::Flag => FORMAT_FLAG,
            Format::Int => FORMAT_INT64,
            Format::Str => FORMAT_STRING,
        };
        unsafe {
            (self.api.observe_property)(self.handle, 0, n.as_ptr(), f);
        }
    }

    /// Calls `f` from an mpv thread whenever new events are queued.
    pub fn set_wakeup(&self, f: Wakeup) {
        let raw = Box::into_raw(Box::new(f));
        unsafe {
            (self.api.set_wakeup_callback)(self.handle, Some(trampoline), raw.cast());
        }
        // mpv calls the callback under the lock that setting it takes, so the
        // one this replaces is no longer running and can go.
        let mut slot = self.wakeup.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = slot.replace(raw) {
            unsafe { drop(Box::from_raw(old)) };
        }
    }

    /// Drains all pending events without blocking.
    pub fn poll_events(&self) -> Vec<Event> {
        let mut out = Vec::new();
        loop {
            match self.next_event(0.0) {
                Ok(Some(ev)) => out.push(ev),
                Ok(None) => {}
                Err(()) => break,
            }
        }
        out
    }

    /// Blocks up to `timeout` seconds for one interesting event.
    /// Returns None on timeout.
    pub fn wait_event(&self, timeout: f64) -> Option<Event> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs_f64(timeout);
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now()).as_secs_f64();
            match self.next_event(left) {
                Ok(Some(ev)) => return Some(ev),
                Ok(None) => {}
                Err(()) => return None,
            }
            if left <= 0.0 {
                return None;
            }
        }
    }

    /// Ok(Some) = an event we care about, Ok(None) = an event we ignore,
    /// Err = the queue is empty (timed out).
    fn next_event(&self, timeout: f64) -> Result<Option<Event>, ()> {
        let ev = unsafe { &*(self.api.wait_event)(self.handle, timeout) };
        Ok(match ev.event_id {
            EVENT_NONE => return Err(()),
            EVENT_SHUTDOWN => Some(Event::Shutdown),
            EVENT_FILE_LOADED => Some(Event::FileLoaded),
            EVENT_END_FILE => {
                let end = unsafe { (ev.data as *const RawEventEndFile).as_ref() };
                let error = end.filter(|e| e.reason == END_FILE_ERROR).map(|e| self.error_text(e.error));
                Some(Event::EndFile { error })
            }
            EVENT_COMMAND_REPLY if ev.reply_userdata != 0 => Some(Event::Reply { id: ev.reply_userdata, ok: ev.error >= 0 }),
            EVENT_PROPERTY_CHANGE if !ev.data.is_null() => {
                let p = unsafe { &*(ev.data as *const RawEventProperty) };
                let name = unsafe { CStr::from_ptr(p.name) }.to_string_lossy().into_owned();
                let value = unsafe { read_value(p.format, p.data) };
                Some(Event::PropertyChange { name, value })
            }
            _ => None,
        })
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        unsafe { (self.api.terminate_destroy)(self.handle) };
        let mut slot = self.wakeup.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(raw) = slot.take() {
            unsafe { drop(Box::from_raw(raw)) };
        }
    }
}

unsafe fn read_value(format: c_int, data: *mut c_void) -> PropValue {
    if data.is_null() {
        return PropValue::None;
    }
    unsafe {
        match format {
            FORMAT_DOUBLE => PropValue::Double(*(data as *const f64)),
            FORMAT_FLAG => PropValue::Flag(*(data as *const c_int) != 0),
            FORMAT_INT64 => PropValue::Int(*(data as *const i64)),
            FORMAT_STRING => {
                let s = *(data as *const *const c_char);
                if s.is_null() {
                    PropValue::None
                } else {
                    PropValue::Str(CStr::from_ptr(s).to_string_lossy().into_owned())
                }
            }
            _ => PropValue::None,
        }
    }
}

unsafe extern "C" fn trampoline(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let f = unsafe { &*(data as *const Wakeup) };
        f();
    }));
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

// ---- OpenGL render context -----------------------------------------------

type ProcAddr = dyn Fn(&CStr) -> *const c_void + Send + Sync;

/// Renders video frames into an OpenGL framebuffer supplied by the app.
pub struct RenderContext {
    ctx: *mut RawRenderCtx,
    api: Arc<Api>,
    proc_ptr: *mut Arc<ProcAddr>,
    update_ptr: *mut Wakeup,
}

impl RenderContext {
    /// Must be called on the thread that owns the GL context.
    pub fn new(
        mpv: &Mpv,
        get_proc_address: Arc<ProcAddr>,
        on_update: Wakeup,
    ) -> Result<Self, String> {
        let proc_ptr = Box::into_raw(Box::new(get_proc_address));
        let mut init = RawGlInitParams {
            get_proc_address: gl_proc_trampoline,
            get_proc_address_ctx: proc_ptr.cast(),
        };
        let api_type = c"opengl";
        let mut params = [
            RawRenderParam { kind: RENDER_PARAM_API_TYPE, data: api_type.as_ptr() as *mut c_void },
            RawRenderParam {
                kind: RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: (&raw mut init).cast(),
            },
            RawRenderParam { kind: RENDER_PARAM_INVALID, data: ptr::null_mut() },
        ];
        let mut ctx = ptr::null_mut();
        let code = unsafe { (mpv.api.render_create)(&mut ctx, mpv.handle, params.as_mut_ptr()) };
        if let Err(e) = mpv.check(code, "mpv_render_context_create") {
            unsafe { drop(Box::from_raw(proc_ptr)) };
            return Err(e);
        }

        let update_ptr = Box::into_raw(Box::new(on_update));
        unsafe {
            (mpv.api.render_set_update_callback)(ctx, Some(trampoline), update_ptr.cast());
        }
        Ok(Self {
            ctx,
            api: Arc::clone(&mpv.api),
            proc_ptr,
            update_ptr,
        })
    }

    /// Returns true if a new video frame is ready to be rendered.
    pub fn frame_ready(&self) -> bool {
        unsafe { (self.api.render_update)(self.ctx) & RENDER_UPDATE_FRAME != 0 }
    }

    /// Renders the current frame into `fbo` (0 = default framebuffer).
    pub fn render(&self, fbo: i32, w: i32, h: i32, flip_y: bool) {
        let mut target = RawGlFbo { fbo, w, h, internal_format: 0 };
        let mut flip: c_int = flip_y.into();
        let mut params = [
            RawRenderParam { kind: RENDER_PARAM_OPENGL_FBO, data: (&raw mut target).cast() },
            RawRenderParam { kind: RENDER_PARAM_FLIP_Y, data: (&raw mut flip).cast() },
            RawRenderParam { kind: RENDER_PARAM_INVALID, data: ptr::null_mut() },
        ];
        unsafe { (self.api.render_render)(self.ctx, params.as_mut_ptr()) };
    }
}

impl Drop for RenderContext {
    fn drop(&mut self) {
        // Must happen before the mpv handle is destroyed, and before freeing
        // the callbacks mpv holds pointers to.
        unsafe {
            (self.api.render_free)(self.ctx);
            drop(Box::from_raw(self.update_ptr));
            drop(Box::from_raw(self.proc_ptr));
        }
    }
}

unsafe extern "C" fn gl_proc_trampoline(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if ctx.is_null() || name.is_null() {
        return ptr::null_mut();
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let f = unsafe { &*(ctx as *const Arc<ProcAddr>) };
        f(unsafe { CStr::from_ptr(name) }) as *mut c_void
    }))
    .unwrap_or(ptr::null_mut())
}
