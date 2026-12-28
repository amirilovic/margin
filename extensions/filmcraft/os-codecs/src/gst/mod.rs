//! GStreamer, loaded at run time.
//!
//! The extension links no GStreamer library. [`load`] opens `libgstreamer-1.0.so.0`,
//! `libgstapp-1.0.so.0`, `libgobject-2.0.so.0` and `libglib-2.0.so.0` with `dlopen` the first time
//! a codec is asked for, and looks up the few functions this crate calls. A machine without
//! GStreamer still starts the extension, and [`load`] says it is not installed. The functions are
//! the C API of GStreamer 1.20 (Ubuntu 22.04) and later.
//!
//! The loader is adapted from `crates/margin/src/preview/av/gst.rs` of the Margin core (same
//! repository and licence), which does the same for the media preview. The core reads structs only
//! through functions, except `GError` and `GstMapInfo`. Three more structs are read here, because
//! they have no accessor: the header of a `GstBuffer` (its timestamps, which carry FilmCraft's
//! presentation times through a pipeline), `GstVideoMeta` (the planes of a decoded picture) and
//! nothing else. All three are public ABI, which GStreamer's own macros read, and the tests that
//! decode real streams would fail if a layout differed.
//!
//! Every codec is an `appsrc ! element ! converter ! appsink` pipeline the codec owns, fed with
//! `gst_app_src_push_buffer` and read with `gst_app_sink_try_pull_sample`. No GLib main loop runs.
//!
//! FFI module: every `unsafe` block has a `// SAFETY:` comment, and the public items are safe.

pub mod aac;
pub mod h264;
mod hw;
pub mod video;

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::sync::OnceLock;
use std::time::Duration;

use libloading::Library;

/// A `GObject`, `GstMiniObject` or other pointer GStreamer owns.
type Ptr = *mut c_void;

const STATE_NULL: c_int = 1;
const STATE_PLAYING: c_int = 4;
const STATE_CHANGE_FAILURE: c_int = 0;
const MESSAGE_ERROR: c_uint = 2;
/// `GST_MAP_READ`.
const MAP_READ: c_uint = 1;
/// `GST_FLOW_OK`.
const FLOW_OK: c_int = 0;

#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: *mut c_char,
}

/// `GstMapInfo`.
#[repr(C)]
#[allow(dead_code)] // Only `data` and `size` are read; the rest fixes the layout.
struct MapInfo {
    memory: Ptr,
    flags: c_uint,
    data: *mut u8,
    size: usize,
    maxsize: usize,
    user_data: [Ptr; 4],
    reserved: [Ptr; 4],
}

impl MapInfo {
    fn new() -> Self {
        Self {
            memory: std::ptr::null_mut(),
            flags: 0,
            data: std::ptr::null_mut(),
            size: 0,
            maxsize: 0,
            user_data: [std::ptr::null_mut(); 4],
            reserved: [std::ptr::null_mut(); 4],
        }
    }
}

/// The head of a `GstBuffer` (`gstbuffer.h`): the mini object, the pool, and the times.
#[repr(C)]
#[allow(dead_code)] // Only the timestamps are used; the rest fixes the layout.
struct BufferHeader {
    mini_type: usize,
    refcount: c_int,
    lockstate: c_int,
    flags: c_uint,
    copy: Ptr,
    dispose: Ptr,
    free: Ptr,
    priv_uint: c_uint,
    priv_pointer: Ptr,
    pool: Ptr,
    pts: u64,
    dts: u64,
    duration: u64,
    offset: u64,
    offset_end: u64,
}

/// `GstVideoMeta` (`gstvideometa.h`): the plane offsets and strides of one picture.
#[repr(C)]
#[allow(dead_code)] // Only the planes are read; the rest fixes the layout.
struct VideoMeta {
    meta_flags: c_uint,
    meta_info: Ptr,
    buffer: Ptr,
    flags: c_uint,
    format: c_int,
    id: c_int,
    width: c_uint,
    height: c_uint,
    n_planes: c_uint,
    // GST_VIDEO_MAX_PLANES is 4; a larger array would put `stride` past the real one.
    offset: [usize; 4],
    stride: [c_int; 4],
}

type Variadic = unsafe extern "C" fn(Ptr, *const c_char, ...);

/// The functions this crate uses.
struct Fns {
    gst_init_check: unsafe extern "C" fn(*mut c_int, *mut c_void, *mut *mut GError) -> c_int,
    gst_version: unsafe extern "C" fn(*mut c_uint, *mut c_uint, *mut c_uint, *mut c_uint),
    gst_element_factory_find: unsafe extern "C" fn(*const c_char) -> Ptr,
    gst_parse_launch: unsafe extern "C" fn(*const c_char, *mut *mut GError) -> Ptr,
    gst_bin_get_by_name: unsafe extern "C" fn(Ptr, *const c_char) -> Ptr,
    gst_element_set_state: unsafe extern "C" fn(Ptr, c_int) -> c_int,
    gst_element_get_bus: unsafe extern "C" fn(Ptr) -> Ptr,
    gst_element_get_static_pad: unsafe extern "C" fn(Ptr, *const c_char) -> Ptr,
    gst_pad_get_current_caps: unsafe extern "C" fn(Ptr) -> Ptr,
    gst_bus_pop_filtered: unsafe extern "C" fn(Ptr, c_uint) -> Ptr,
    gst_message_parse_error: unsafe extern "C" fn(Ptr, *mut *mut GError, *mut *mut c_char),
    gst_mini_object_unref: unsafe extern "C" fn(Ptr),
    gst_object_ref_sink: unsafe extern "C" fn(Ptr) -> Ptr,
    gst_object_unref: unsafe extern "C" fn(Ptr),
    gst_caps_from_string: unsafe extern "C" fn(*const c_char) -> Ptr,
    gst_caps_to_string: unsafe extern "C" fn(Ptr) -> *mut c_char,
    gst_caps_get_structure: unsafe extern "C" fn(Ptr, c_uint) -> Ptr,
    gst_structure_get_int: unsafe extern "C" fn(Ptr, *const c_char, *mut c_int) -> c_int,
    gst_structure_get_string: unsafe extern "C" fn(Ptr, *const c_char) -> *const c_char,
    gst_sample_get_buffer: unsafe extern "C" fn(Ptr) -> Ptr,
    gst_sample_get_caps: unsafe extern "C" fn(Ptr) -> Ptr,
    gst_buffer_new_allocate: unsafe extern "C" fn(Ptr, usize, Ptr) -> Ptr,
    gst_buffer_fill: unsafe extern "C" fn(Ptr, usize, *const c_void, usize) -> usize,
    gst_buffer_map: unsafe extern "C" fn(Ptr, *mut MapInfo, c_uint) -> c_int,
    gst_buffer_unmap: unsafe extern "C" fn(Ptr, *mut MapInfo),
    gst_app_src_push_buffer: unsafe extern "C" fn(Ptr, Ptr) -> c_int,
    gst_app_src_end_of_stream: unsafe extern "C" fn(Ptr) -> c_int,
    gst_app_sink_try_pull_sample: unsafe extern "C" fn(Ptr, u64) -> Ptr,
    gst_app_sink_is_eos: unsafe extern "C" fn(Ptr) -> c_int,
    /// `libgstvideo`, which every machine with `videoconvert` has. Without it pictures are read in
    /// GStreamer's default layout.
    gst_buffer_get_video_meta: Option<unsafe extern "C" fn(Ptr) -> *mut VideoMeta>,
    g_object_set: Variadic,
    g_error_free: unsafe extern "C" fn(*mut GError),
    g_free: unsafe extern "C" fn(*mut c_void),
}

/// The loaded libraries and their functions. Never unloaded: the pointers stay valid for the life
/// of the process.
pub(crate) struct Gst {
    f: Fns,
    _libs: Vec<Library>,
}

/// The libraries, by the sonames every GStreamer 1.x install has.
const CORE: &str = "libgstreamer-1.0.so.0";
const APP: &str = "libgstapp-1.0.so.0";
const VIDEO: &str = "libgstvideo-1.0.so.0";
const GOBJECT: &str = "libgobject-2.0.so.0";
const GLIB: &str = "libglib-2.0.so.0";

/// GStreamer, loaded and started on first use. A failure is remembered for the rest of the run, and
/// its text says what did not load.
pub(crate) fn load() -> Result<&'static Gst, &'static str> {
    static GST: OnceLock<Result<Gst, String>> = OnceLock::new();
    GST.get_or_init(Gst::open).as_ref().map_err(String::as_str)
}

impl Gst {
    fn open() -> Result<Self, String> {
        let open = |name: &str| -> Result<Library, String> {
            // SAFETY: These are GStreamer's and GLib's own libraries. Loading runs their
            // initialisers, which is what a program that links them does at start.
            unsafe { Library::new(name) }.map_err(|e| format!("{name}: {e}"))
        };
        let core = open(CORE)?;
        let app = open(APP)?;
        let gobject = open(GOBJECT)?;
        let glib = open(GLIB)?;
        let video = open(VIDEO).ok();
        macro_rules! sym {
            ($lib:expr, $name:ident) => {
                symbol(&$lib, concat!(stringify!($name), "\0"))?
            };
        }
        let f = Fns {
            gst_init_check: sym!(core, gst_init_check),
            gst_version: sym!(core, gst_version),
            gst_element_factory_find: sym!(core, gst_element_factory_find),
            gst_parse_launch: sym!(core, gst_parse_launch),
            gst_bin_get_by_name: sym!(core, gst_bin_get_by_name),
            gst_element_set_state: sym!(core, gst_element_set_state),
            gst_element_get_bus: sym!(core, gst_element_get_bus),
            gst_element_get_static_pad: sym!(core, gst_element_get_static_pad),
            gst_pad_get_current_caps: sym!(core, gst_pad_get_current_caps),
            gst_bus_pop_filtered: sym!(core, gst_bus_pop_filtered),
            gst_message_parse_error: sym!(core, gst_message_parse_error),
            gst_mini_object_unref: sym!(core, gst_mini_object_unref),
            gst_object_ref_sink: sym!(core, gst_object_ref_sink),
            gst_object_unref: sym!(core, gst_object_unref),
            gst_caps_from_string: sym!(core, gst_caps_from_string),
            gst_caps_to_string: sym!(core, gst_caps_to_string),
            gst_caps_get_structure: sym!(core, gst_caps_get_structure),
            gst_structure_get_int: sym!(core, gst_structure_get_int),
            gst_structure_get_string: sym!(core, gst_structure_get_string),
            gst_sample_get_buffer: sym!(core, gst_sample_get_buffer),
            gst_sample_get_caps: sym!(core, gst_sample_get_caps),
            gst_buffer_new_allocate: sym!(core, gst_buffer_new_allocate),
            gst_buffer_fill: sym!(core, gst_buffer_fill),
            gst_buffer_map: sym!(core, gst_buffer_map),
            gst_buffer_unmap: sym!(core, gst_buffer_unmap),
            gst_app_src_push_buffer: sym!(app, gst_app_src_push_buffer),
            gst_app_src_end_of_stream: sym!(app, gst_app_src_end_of_stream),
            gst_app_sink_try_pull_sample: sym!(app, gst_app_sink_try_pull_sample),
            gst_app_sink_is_eos: sym!(app, gst_app_sink_is_eos),
            gst_buffer_get_video_meta: video
                .as_ref()
                .and_then(|lib| symbol(lib, "gst_buffer_get_video_meta\0").ok()),
            g_object_set: sym!(gobject, g_object_set),
            g_error_free: sym!(glib, g_error_free),
            g_free: sym!(glib, g_free),
        };
        let mut error: *mut GError = std::ptr::null_mut();
        // SAFETY: Null argc and argv are allowed; `error` is a local out pointer.
        let ok =
            unsafe { (f.gst_init_check)(std::ptr::null_mut(), std::ptr::null_mut(), &mut error) };
        let init_error = take_error(&f, error);
        if ok == 0 {
            return Err(format!(
                "GStreamer did not start: {}",
                init_error.unwrap_or_default()
            ));
        }
        let mut v = (0, 0, 0, 0);
        // SAFETY: Four out pointers to locals.
        unsafe { (f.gst_version)(&mut v.0, &mut v.1, &mut v.2, &mut v.3) };
        log::info!("GStreamer {}.{}.{} loaded", v.0, v.1, v.2);
        let mut libs = vec![core, app, gobject, glib];
        libs.extend(video);
        Ok(Self { f, _libs: libs })
    }

    /// Whether a plugin has an element called `factory`. `FILMCRAFT_GST_SKIP`, a comma separated
    /// list of element names, hides elements, so a test can run on a machine as if they were not
    /// installed.
    pub fn has_element(&self, factory: &str) -> bool {
        if std::env::var("FILMCRAFT_GST_SKIP")
            .is_ok_and(|skip| skip.split(',').any(|name| name.trim() == factory))
        {
            return false;
        }
        let factory = cstring(factory);
        // SAFETY: A valid C string; a found factory comes with a reference, released below.
        let found = unsafe { (self.f.gst_element_factory_find)(factory.as_ptr()) };
        if found.is_null() {
            return false;
        }
        // SAFETY: Releases the reference `gst_element_factory_find` gave.
        unsafe { (self.f.gst_object_unref)(found) };
        true
    }

    /// `g_free` for text GLib allocated.
    fn free(&self, text: *mut c_char) {
        // SAFETY: `text` was allocated by GLib's allocator and is freed once.
        unsafe { (self.f.g_free)(text.cast()) };
    }
}

/// The text of a `GError`, freed.
fn take_error(f: &Fns, error: *mut GError) -> Option<String> {
    if error.is_null() {
        return None;
    }
    // SAFETY: A non-null `GError` from GStreamer: its message is a C string (or null). It is freed
    // once, here.
    unsafe {
        let e = &*error;
        let text = if e.message.is_null() {
            String::new()
        } else {
            CStr::from_ptr(e.message).to_string_lossy().into_owned()
        };
        (f.g_error_free)(error);
        Some(text)
    }
}

/// The function `name` (ending in a NUL) of `lib`, as the C prototype `T` the caller declares.
fn symbol<T: Copy>(lib: &Library, name: &str) -> Result<T, String> {
    // SAFETY: `T` is the function pointer type of the C prototype of this symbol, which is the
    // caller's field type.
    unsafe { lib.get::<T>(name.as_bytes()) }
        .map(|symbol| *symbol)
        .map_err(|e| format!("{}: {e}", name.trim_end_matches('\0')))
}

fn cstring(text: &str) -> CString {
    // A NUL inside the text would end it early; GStreamer never needs one.
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// A reference to a `GstObject` (pipeline, element, bus, pad), released on drop.
struct Object {
    gst: &'static Gst,
    ptr: Ptr,
}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: Releases the one reference this value holds.
        unsafe { (self.gst.f.gst_object_unref)(self.ptr) };
    }
}

/// A reference to a `GstMiniObject` (sample, caps), released on drop.
struct Mini {
    gst: &'static Gst,
    ptr: Ptr,
}

impl Drop for Mini {
    fn drop(&mut self) {
        // SAFETY: Releases the one reference this value holds.
        unsafe { (self.gst.f.gst_mini_object_unref)(self.ptr) };
    }
}

/// What the stream of samples looks like, from a sample's caps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CapsInfo {
    pub width: u32,
    pub height: u32,
    pub rate: u32,
    pub channels: u32,
    /// The `format` field: `I420`, `F32LE`, and so on.
    pub format: String,
}

/// A picture, a block of sound or a unit of encoded data an appsink delivered.
pub(crate) struct Sample {
    mini: Mini,
}

/// The planes of a picture as its buffer's video meta gives them.
pub(crate) struct MetaPlanes {
    pub offsets: [usize; 3],
    pub strides: [usize; 3],
}

impl Sample {
    fn buffer(&self) -> Ptr {
        // SAFETY: The buffer belongs to the sample, which this value keeps alive.
        unsafe { (self.mini.gst.f.gst_sample_get_buffer)(self.mini.ptr) }
    }

    /// The buffer's presentation timestamp, `u64::MAX` when it has none.
    pub fn pts(&self) -> u64 {
        let buffer = self.buffer();
        if buffer.is_null() {
            return u64::MAX;
        }
        // SAFETY: A live `GstBuffer`, whose first fields are `BufferHeader`'s.
        unsafe { (*buffer.cast::<BufferHeader>()).pts }
    }

    /// The fields of the first caps structure this crate reads.
    pub fn caps(&self) -> CapsInfo {
        let gst = self.mini.gst;
        // SAFETY: Caps and structure belong to the sample; the out pointers are locals.
        unsafe {
            let caps = (gst.f.gst_sample_get_caps)(self.mini.ptr);
            caps_info(gst, caps)
        }
    }

    /// The video meta's planes, when the buffer has one.
    pub fn planes(&self) -> Option<MetaPlanes> {
        let gst = self.mini.gst;
        let get = gst.f.gst_buffer_get_video_meta?;
        let buffer = self.buffer();
        if buffer.is_null() {
            return None;
        }
        // SAFETY: A live buffer; the meta, when there is one, belongs to it and is only read here.
        let meta = unsafe { get(buffer) };
        if meta.is_null() {
            return None;
        }
        // SAFETY: A non-null `GstVideoMeta`, whose layout `VideoMeta` mirrors.
        let meta = unsafe { &*meta };
        let n = meta.n_planes as usize;
        if !(2..=3).contains(&n) {
            return None;
        }
        let mut offsets = [0usize; 3];
        let mut strides = [0usize; 3];
        for plane in 0..n {
            offsets[plane] = meta.offset[plane];
            strides[plane] = usize::try_from(meta.stride[plane])
                .ok()
                .filter(|s| *s > 0)?;
        }
        Some(MetaPlanes { offsets, strides })
    }

    /// Runs `read` on the buffer's bytes, mapped for reading.
    pub fn with_bytes<R>(&self, read: impl FnOnce(&[u8]) -> R) -> Option<R> {
        let gst = self.mini.gst;
        let buffer = self.buffer();
        if buffer.is_null() {
            return None;
        }
        let mut map = MapInfo::new();
        // SAFETY: A live buffer, mapped for reading and unmapped below.
        if unsafe { (gst.f.gst_buffer_map)(buffer, &mut map, MAP_READ) } == 0 {
            return None;
        }
        let result = if map.data.is_null() {
            read(&[])
        } else {
            // SAFETY: The map is `map.size` readable bytes until the unmap.
            read(unsafe { std::slice::from_raw_parts(map.data, map.size) })
        };
        // SAFETY: Unmaps the map made above.
        unsafe { (gst.f.gst_buffer_unmap)(buffer, &mut map) };
        Some(result)
    }
}

/// The fields of the first structure of `caps`.
///
/// # Safety
/// `caps` is null or a live `GstCaps`.
unsafe fn caps_info(gst: &Gst, caps: Ptr) -> CapsInfo {
    let mut info = CapsInfo::default();
    if caps.is_null() {
        return info;
    }
    // SAFETY: By this function's contract `caps` is live; the structure belongs to it.
    let structure = unsafe { (gst.f.gst_caps_get_structure)(caps, 0) };
    if structure.is_null() {
        return info;
    }
    let int = |name: &CStr| -> u32 {
        let mut value: c_int = 0;
        // SAFETY: A live structure, a C string and a local out pointer.
        let ok = unsafe { (gst.f.gst_structure_get_int)(structure, name.as_ptr(), &mut value) };
        if ok != 0 {
            u32::try_from(value).unwrap_or(0)
        } else {
            0
        }
    };
    info.width = int(c"width");
    info.height = int(c"height");
    info.rate = int(c"rate");
    info.channels = int(c"channels");
    // SAFETY: A live structure and a C string; the result is a C string the structure owns, or null.
    let format = unsafe { (gst.f.gst_structure_get_string)(structure, c"format".as_ptr()) };
    if !format.is_null() {
        // SAFETY: Non-null, so a C string the structure owns, copied here.
        info.format = unsafe { CStr::from_ptr(format) }
            .to_string_lossy()
            .into_owned();
    }
    info
}

/// A pipeline of the shape `appsrc name=src ! ... ! appsink name=sink`, playing.
pub(crate) struct Pipeline {
    gst: &'static Gst,
    pipeline: Object,
    src: Object,
    sink: Object,
    bus: Object,
}

// SAFETY: GStreamer objects are thread safe and reference counted, and a pipeline is used from one
// thread at a time (every use of it takes `&self` or `&mut self` of its owner).
unsafe impl Send for Pipeline {}

impl Pipeline {
    /// Builds `description`, gives the app source the caps `src_caps` and the app sink `sink_caps`,
    /// and starts it. Errors say what GStreamer said, such as a missing element.
    pub fn start(
        gst: &'static Gst,
        description: &str,
        src_caps: &str,
        sink_caps: Option<&str>,
    ) -> Result<Self, String> {
        let text = cstring(description);
        let mut error: *mut GError = std::ptr::null_mut();
        // SAFETY: A valid C string and a local out pointer.
        let ptr = unsafe { (gst.f.gst_parse_launch)(text.as_ptr(), &mut error) };
        let error = take_error(&gst.f, error);
        if ptr.is_null() {
            return Err(error.unwrap_or_else(|| "no pipeline".into()));
        }
        // SAFETY: A live object that was just made; its floating reference becomes a normal one.
        unsafe { (gst.f.gst_object_ref_sink)(ptr) };
        let pipeline = Object { gst, ptr };
        let by_name = |name: &CStr| -> Result<Object, String> {
            // SAFETY: A live bin and a C string; the element comes with a reference for the caller.
            let ptr = unsafe { (gst.f.gst_bin_get_by_name)(pipeline.ptr, name.as_ptr()) };
            if ptr.is_null() {
                Err(format!("the pipeline has no {}", name.to_string_lossy()))
            } else {
                Ok(Object { gst, ptr })
            }
        };
        let src = by_name(c"src")?;
        let sink = by_name(c"sink")?;
        gst.set_caps(&src, src_caps)?;
        if let Some(caps) = sink_caps {
            gst.set_caps(&sink, caps)?;
        }
        // SAFETY: A live pipeline; the bus comes with a reference for the caller.
        let bus = unsafe { (gst.f.gst_element_get_bus)(pipeline.ptr) };
        if bus.is_null() {
            return Err("the pipeline has no bus".into());
        }
        let bus = Object { gst, ptr: bus };
        // SAFETY: A live pipeline.
        let change = unsafe { (gst.f.gst_element_set_state)(pipeline.ptr, STATE_PLAYING) };
        if change == STATE_CHANGE_FAILURE {
            // SAFETY: A live pipeline; GStreamer expects it in the NULL state before it is freed.
            unsafe { (gst.f.gst_element_set_state)(pipeline.ptr, STATE_NULL) };
            return Err("the pipeline would not start".into());
        }
        Ok(Self {
            gst,
            pipeline,
            src,
            sink,
            bus,
        })
    }

    /// Feeds `data` with the timestamp `pts`. The decode time is `dts` when the element needs one
    /// (OpenH264's decoder carries it through as its picture's time), else it is left unset: the
    /// decoders order pictures by their stream, and a made-up decode time would only confuse them.
    pub fn push(&self, data: &[u8], pts: u64, dts: Option<u64>) -> Result<(), String> {
        let gst = self.gst;
        // SAFETY: Null allocator and parameters mean the default ones.
        let buffer = unsafe {
            (gst.f.gst_buffer_new_allocate)(std::ptr::null_mut(), data.len(), std::ptr::null_mut())
        };
        if buffer.is_null() {
            return Err("GStreamer has no memory for a buffer".into());
        }
        // SAFETY: A buffer of `data.len()` bytes this code owns; `data` is that many readable bytes.
        unsafe { (gst.f.gst_buffer_fill)(buffer, 0, data.as_ptr().cast(), data.len()) };
        // SAFETY: The buffer is new and not shared yet, so its header can be written; it starts
        // with `BufferHeader`'s fields.
        unsafe {
            let header = buffer.cast::<BufferHeader>();
            (*header).pts = pts;
            (*header).dts = dts.unwrap_or(u64::MAX);
        }
        // SAFETY: A live app source; the call takes over the buffer's reference.
        let flow = unsafe { (gst.f.gst_app_src_push_buffer)(self.src.ptr, buffer) };
        if flow == FLOW_OK {
            Ok(())
        } else {
            Err(self
                .error()
                .unwrap_or_else(|| format!("the pipeline refused data (flow {flow})")))
        }
    }

    /// Tells the pipeline no more data comes, so it hands out what it holds.
    pub fn end_of_stream(&self) {
        // SAFETY: A live app source.
        unsafe { (self.gst.f.gst_app_src_end_of_stream)(self.src.ptr) };
    }

    /// The next sample, waiting up to `wait` for one.
    pub fn pull(&self, wait: Duration) -> Option<Sample> {
        let ns = u64::try_from(wait.as_nanos()).unwrap_or(u64::MAX);
        // SAFETY: A live app sink; the sample, if any, comes with a reference for the caller.
        let ptr = unsafe { (self.gst.f.gst_app_sink_try_pull_sample)(self.sink.ptr, ns) };
        (!ptr.is_null()).then(|| Sample {
            mini: Mini { gst: self.gst, ptr },
        })
    }

    /// Whether the app sink has seen the end of the stream.
    pub fn is_eos(&self) -> bool {
        // SAFETY: A live app sink.
        unsafe { (self.gst.f.gst_app_sink_is_eos)(self.sink.ptr) != 0 }
    }

    /// The text of an error the pipeline has posted, if one is waiting.
    pub fn error(&self) -> Option<String> {
        let gst = self.gst;
        // SAFETY: A live bus; the message, if any, comes with a reference for the caller.
        let message = unsafe { (gst.f.gst_bus_pop_filtered)(self.bus.ptr, MESSAGE_ERROR) };
        if message.is_null() {
            return None;
        }
        let message = Mini { gst, ptr: message };
        let mut error: *mut GError = std::ptr::null_mut();
        let mut debug: *mut c_char = std::ptr::null_mut();
        // SAFETY: An error message and local out pointers; both results are freed.
        unsafe {
            (gst.f.gst_message_parse_error)(message.ptr, &mut error, &mut debug);
        }
        if !debug.is_null() {
            gst.free(debug);
        }
        Some(take_error(&gst.f, error).unwrap_or_else(|| "GStreamer reported an error".into()))
    }

    /// The negotiated caps of the app sink: the fields this crate reads, and the caps as text.
    pub fn sink_caps_text(&self) -> Option<(CapsInfo, String)> {
        let gst = self.gst;
        // SAFETY: A live app sink and a C string; the pad comes with a reference, released below.
        let pad = unsafe { (gst.f.gst_element_get_static_pad)(self.sink.ptr, c"sink".as_ptr()) };
        if pad.is_null() {
            return None;
        }
        let pad = Object { gst, ptr: pad };
        // SAFETY: A live pad; the caps, if any, come with a reference for the caller.
        let caps = unsafe { (gst.f.gst_pad_get_current_caps)(pad.ptr) };
        if caps.is_null() {
            return None;
        }
        let caps = Mini { gst, ptr: caps };
        // SAFETY: Live caps, kept alive by `caps`.
        let info = unsafe { caps_info(gst, caps.ptr) };
        // SAFETY: Live caps; the text is allocated by GLib and freed below.
        let text = unsafe { (gst.f.gst_caps_to_string)(caps.ptr) };
        let text = if text.is_null() {
            String::new()
        } else {
            // SAFETY: A C string GLib allocated, copied here and then freed.
            let own = unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned();
            gst.free(text);
            own
        };
        Some((info, text))
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        // SAFETY: A live pipeline; stopping it joins its threads before the references go.
        unsafe { (self.gst.f.gst_element_set_state)(self.pipeline.ptr, STATE_NULL) };
    }
}

impl Gst {
    /// Sets the `caps` property of `object` (an app source or sink) to the caps in `text`.
    fn set_caps(&'static self, object: &Object, text: &str) -> Result<(), String> {
        let wanted = cstring(text);
        // SAFETY: A valid C string.
        let caps = unsafe { (self.f.gst_caps_from_string)(wanted.as_ptr()) };
        if caps.is_null() {
            return Err(format!("GStreamer cannot read the caps {text}"));
        }
        let caps = Mini {
            gst: self,
            ptr: caps,
        };
        // SAFETY: A `GstCaps` property takes a pointer and copies the caps; the list ends in null.
        unsafe {
            (self.f.g_object_set)(
                object.ptr,
                c"caps".as_ptr(),
                caps.ptr,
                std::ptr::null::<c_char>(),
            );
        }
        Ok(())
    }
}

/// What GStreamer offers on this machine.
pub(crate) fn probe() -> crate::SystemCodecs {
    use crate::gst_caps::{
        AAC_DECODERS, AAC_ENCODERS, H264_DECODERS, H264_ENCODERS, HEVC_DECODERS, first_found,
    };
    let family = crate::distro::family(&crate::distro::os_release());
    let Ok(gst) = load() else {
        let (hw_h264, hw_hevc) = hw::hardware();
        return crate::SystemCodecs {
            hw_h264,
            hw_hevc,
            ..crate::SystemCodecs::gstreamer_none(family)
        };
    };
    let (hw_h264, hw_hevc) = hw::hardware();
    let any = |names: &[&'static str]| first_found(names, |n| gst.has_element(n)).is_some();
    crate::SystemCodecs {
        framework: crate::Framework::GStreamer,
        loaded: true,
        family,
        hw_h264,
        hw_hevc,
        h264_decoder: any(H264_DECODERS),
        hevc_decoder: any(HEVC_DECODERS),
        aac_decoder: any(AAC_DECODERS),
        h264_encoder: any(H264_ENCODERS),
        aac_encoder: any(AAC_ENCODERS),
    }
}

/// Whether an H.264 export can be made here: GStreamer has both the H.264 and the AAC encoder.
fn h264_export_exists() -> bool {
    let codecs = crate::probe::system_codecs();
    codecs.h264_encoder && codecs.aac_encoder
}

/// Registers GStreamer's codecs with FilmCraft, once per process. Returns whether GStreamer loaded.
///
/// The factories are registered even when GStreamer is missing: each then says so, which is what
/// the editor shows instead of a silent failure. Call this before `filmcraft_platform::register`:
/// factories registered later are tried first, and VA-API, NVDEC and NVENC must stay in front.
pub(crate) fn register() -> bool {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        filmcraft_codecs::register_video_decoder(video::factory);
        filmcraft_codecs::audio::register_aac_decoder(aac::decoder_factory);
        filmcraft_export::register_audio_encoder(aac::encoder_factory);
        filmcraft_export::register_encoder(h264::encoder_factory);
        filmcraft_export::register_format_gate(filmcraft_export::Format::H264, h264_export_exists);
        filmcraft_platform::register_software_fallback(video::fallback);
        log::info!(
            "GStreamer on this machine: {}",
            crate::probe::system_codecs().describe()
        );
    });
    load().is_ok()
}

/// The AAC decoder element this machine would use, for tests and logs.
pub fn aac_decoder_element() -> Option<&'static str> {
    let gst = load().ok()?;
    crate::gst_caps::first_found(crate::gst_caps::AAC_DECODERS, |n| gst.has_element(n))
}

/// Whether GStreamer is loaded and has an element called `name`, for tests and logs.
pub fn has_element(name: &str) -> bool {
    load().is_ok_and(|gst| gst.has_element(name))
}
