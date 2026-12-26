//! GStreamer loaded at run time. Margin links no GStreamer library: this opens
//! `libgstreamer-1.0.so.0`, `libgstapp-1.0.so.0` and the GLib libraries with `dlopen` the first
//! time a media file opens, and looks up the few functions the player needs. A machine without
//! GStreamer still starts Margin, and opening a media file there gives [`Missing::Library`].
//!
//! The functions are the stable C API of GStreamer 1.x. Structs are read through functions
//! only, except `GError` and `GstMapInfo`, whose layout is part of the ABI.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::path::Path;
use std::sync::OnceLock;

use libloading::Library;

/// A `GObject`, `GstMiniObject` or other pointer GStreamer owns.
pub type Ptr = *mut c_void;

pub const STATE_NULL: c_int = 1;
pub const STATE_PAUSED: c_int = 3;
pub const STATE_PLAYING: c_int = 4;
pub const STATE_CHANGE_FAILURE: c_int = 0;
pub const STATE_CHANGE_SUCCESS: c_int = 1;
pub const STATE_CHANGE_ASYNC: c_int = 2;
pub const STATE_CHANGE_NO_PREROLL: c_int = 3;
pub const FORMAT_TIME: c_int = 3;
/// `GST_SEEK_FLAG_FLUSH | GST_SEEK_FLAG_ACCURATE`.
pub const SEEK_FLUSH_ACCURATE: c_uint = 1 | 2;
pub const MESSAGE_EOS: c_uint = 1;
pub const MESSAGE_ERROR: c_uint = 2;
pub const MESSAGE_ELEMENT: c_uint = 1 << 15;
pub const MESSAGE_ASYNC_DONE: c_uint = 1 << 21;
/// What the player reads from the bus, in one mask (see [`Message::event`]).
pub const MESSAGE_PLAYER: c_uint =
    MESSAGE_EOS | MESSAGE_ERROR | MESSAGE_ELEMENT | MESSAGE_ASYNC_DONE;
/// `GST_PLAY_FLAG_VIDEO` and `GST_PLAY_FLAG_AUDIO` of `playbin`'s `flags`.
pub const PLAY_FLAG_VIDEO: c_uint = 1;
pub const PLAY_FLAG_AUDIO: c_uint = 2;
pub const PLAY_FLAG_TEXT: c_uint = 4;
pub const SECOND: i64 = 1_000_000_000;

#[repr(C)]
pub struct GError {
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

// core-names: allow the C calling convention is written extern "C"
type Variadic = unsafe extern "C" fn(Ptr, *const c_char, ...);

/// The functions the player uses.
struct Fns {
    gst_init_check: unsafe extern "C" fn(*mut c_int, *mut c_void, *mut *mut GError) -> c_int,
    gst_version: unsafe extern "C" fn(*mut c_uint, *mut c_uint, *mut c_uint, *mut c_uint),
    gst_element_factory_make: unsafe extern "C" fn(*const c_char, *const c_char) -> Ptr,
    gst_parse_launch: unsafe extern "C" fn(*const c_char, *mut *mut GError) -> Ptr,
    gst_filename_to_uri: unsafe extern "C" fn(*const c_char, *mut *mut GError) -> *mut c_char,
    gst_element_set_state: unsafe extern "C" fn(Ptr, c_int) -> c_int,
    gst_element_get_state: unsafe extern "C" fn(Ptr, *mut c_int, *mut c_int, u64) -> c_int,
    gst_element_query_duration: unsafe extern "C" fn(Ptr, c_int, *mut i64) -> c_int,
    gst_element_query_position: unsafe extern "C" fn(Ptr, c_int, *mut i64) -> c_int,
    gst_element_seek_simple: unsafe extern "C" fn(Ptr, c_int, c_uint, i64) -> c_int,
    gst_element_get_bus: unsafe extern "C" fn(Ptr) -> Ptr,
    gst_bus_pop_filtered: unsafe extern "C" fn(Ptr, c_uint) -> Ptr,
    #[allow(dead_code)] // The tests wait for a file they write to finish.
    gst_bus_timed_pop_filtered: unsafe extern "C" fn(Ptr, u64, c_uint) -> Ptr,
    gst_message_parse_error: unsafe extern "C" fn(Ptr, *mut *mut GError, *mut *mut c_char),
    gst_message_get_structure: unsafe extern "C" fn(Ptr) -> Ptr,
    gst_structure_has_name: unsafe extern "C" fn(Ptr, *const c_char) -> c_int,
    gst_structure_get_int: unsafe extern "C" fn(Ptr, *const c_char, *mut c_int) -> c_int,
    gst_mini_object_unref: unsafe extern "C" fn(Ptr),
    gst_object_ref: unsafe extern "C" fn(Ptr) -> Ptr,
    gst_object_ref_sink: unsafe extern "C" fn(Ptr) -> Ptr,
    gst_object_unref: unsafe extern "C" fn(Ptr),
    gst_caps_from_string: unsafe extern "C" fn(*const c_char) -> Ptr,
    gst_caps_get_structure: unsafe extern "C" fn(Ptr, c_uint) -> Ptr,
    gst_sample_get_buffer: unsafe extern "C" fn(Ptr) -> Ptr,
    gst_sample_get_caps: unsafe extern "C" fn(Ptr) -> Ptr,
    gst_buffer_map: unsafe extern "C" fn(Ptr, *mut MapInfo, c_uint) -> c_int,
    gst_buffer_unmap: unsafe extern "C" fn(Ptr, *mut MapInfo),
    gst_app_sink_try_pull_sample: unsafe extern "C" fn(Ptr, u64) -> Ptr,
    gst_app_sink_try_pull_preroll: unsafe extern "C" fn(Ptr, u64) -> Ptr,
    g_object_set: Variadic,
    g_object_get: Variadic,
    g_error_free: unsafe extern "C" fn(*mut GError),
    g_free: unsafe extern "C" fn(*mut c_void),
    g_quark_to_string: unsafe extern "C" fn(u32) -> *const c_char,
}
// core-names: end

/// The loaded libraries and their functions. Never unloaded: the pointers stay valid for the
/// life of the process.
pub struct Gst {
    f: Fns,
    /// The version `gst_version` reports: major, minor, micro, nano.
    pub version: (u32, u32, u32, u32),
    _libs: Vec<Library>,
}

/// Why GStreamer did not load.
#[derive(Debug)]
pub enum LoadError {
    /// A library or a function is not there, or `gst_init_check` failed: install GStreamer.
    Library(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self::Library(text) = self;
        f.write_str(text)
    }
}

/// The libraries, by the sonames every GStreamer 1.x install has.
const CORE: &str = "libgstreamer-1.0.so.0";
const APP: &str = "libgstapp-1.0.so.0";
const GOBJECT: &str = "libgobject-2.0.so.0";
const GLIB: &str = "libglib-2.0.so.0";

/// GStreamer, loaded on first use. A failure is remembered for the rest of the run.
pub fn load() -> Result<&'static Gst, &'static LoadError> {
    static GST: OnceLock<Result<Gst, LoadError>> = OnceLock::new();
    GST.get_or_init(Gst::open).as_ref()
}

impl Gst {
    fn open() -> Result<Self, LoadError> {
        let open = |name: &str| -> Result<Library, LoadError> {
            // SAFETY: These are GStreamer's and GLib's own libraries. Loading runs their
            // initialisers, which is what a program that links them does at start.
            unsafe { Library::new(name) }.map_err(|e| LoadError::Library(format!("{name}: {e}")))
        };
        let core = open(CORE)?;
        let app = open(APP)?;
        let gobject = open(GOBJECT)?;
        let glib = open(GLIB)?;
        macro_rules! sym {
            ($lib:expr, $name:ident) => {
                symbol(&$lib, concat!(stringify!($name), "\0"))?
            };
        }
        let f = Fns {
            gst_init_check: sym!(core, gst_init_check),
            gst_version: sym!(core, gst_version),
            gst_element_factory_make: sym!(core, gst_element_factory_make),
            gst_parse_launch: sym!(core, gst_parse_launch),
            gst_filename_to_uri: sym!(core, gst_filename_to_uri),
            gst_element_set_state: sym!(core, gst_element_set_state),
            gst_element_get_state: sym!(core, gst_element_get_state),
            gst_element_query_duration: sym!(core, gst_element_query_duration),
            gst_element_query_position: sym!(core, gst_element_query_position),
            gst_element_seek_simple: sym!(core, gst_element_seek_simple),
            gst_element_get_bus: sym!(core, gst_element_get_bus),
            gst_bus_pop_filtered: sym!(core, gst_bus_pop_filtered),
            gst_bus_timed_pop_filtered: sym!(core, gst_bus_timed_pop_filtered),
            gst_message_parse_error: sym!(core, gst_message_parse_error),
            gst_message_get_structure: sym!(core, gst_message_get_structure),
            gst_structure_has_name: sym!(core, gst_structure_has_name),
            gst_structure_get_int: sym!(core, gst_structure_get_int),
            gst_mini_object_unref: sym!(core, gst_mini_object_unref),
            gst_object_ref: sym!(core, gst_object_ref),
            gst_object_ref_sink: sym!(core, gst_object_ref_sink),
            gst_object_unref: sym!(core, gst_object_unref),
            gst_caps_from_string: sym!(core, gst_caps_from_string),
            gst_caps_get_structure: sym!(core, gst_caps_get_structure),
            gst_sample_get_buffer: sym!(core, gst_sample_get_buffer),
            gst_sample_get_caps: sym!(core, gst_sample_get_caps),
            gst_buffer_map: sym!(core, gst_buffer_map),
            gst_buffer_unmap: sym!(core, gst_buffer_unmap),
            gst_app_sink_try_pull_sample: sym!(app, gst_app_sink_try_pull_sample),
            gst_app_sink_try_pull_preroll: sym!(app, gst_app_sink_try_pull_preroll),
            g_object_set: sym!(gobject, g_object_set),
            g_object_get: sym!(gobject, g_object_get),
            g_error_free: sym!(glib, g_error_free),
            g_free: sym!(glib, g_free),
            g_quark_to_string: sym!(glib, g_quark_to_string),
        };
        let mut error: *mut GError = std::ptr::null_mut();
        // SAFETY: Null argc and argv are allowed; `error` is a local out pointer.
        let ok =
            unsafe { (f.gst_init_check)(std::ptr::null_mut(), std::ptr::null_mut(), &mut error) };
        let this_error = take_error(&f, error);
        if ok == 0 {
            return Err(LoadError::Library(format!(
                "GStreamer did not start: {}",
                this_error.map(|e| e.text).unwrap_or_default()
            )));
        }
        let mut v = (0, 0, 0, 0);
        // SAFETY: Four out pointers to locals.
        unsafe { (f.gst_version)(&mut v.0, &mut v.1, &mut v.2, &mut v.3) };
        log::info!("GStreamer {}.{}.{} loaded", v.0, v.1, v.2);
        Ok(Self {
            f,
            version: v,
            _libs: vec![core, app, gobject, glib],
        })
    }
}

/// A `GError`, read and freed.
pub struct ErrorInfo {
    /// The error domain's name, such as `gst-stream-error-quark`.
    pub domain: String,
    pub code: i32,
    pub text: String,
}

impl ErrorInfo {
    /// A plugin or a codec the file needs is missing: `GST_CORE_ERROR_MISSING_PLUGIN`, or
    /// `GST_STREAM_ERROR_TYPE_NOT_FOUND` and `GST_STREAM_ERROR_CODEC_NOT_FOUND`.
    pub fn is_missing_plugin(&self) -> bool {
        match self.domain.as_str() {
            "gst-core-error-quark" => self.code == 12,
            "gst-stream-error-quark" => self.code == 4 || self.code == 6,
            _ => false,
        }
    }
}

/// Reads `error` and frees it. `None` for a null pointer.
fn take_error(f: &Fns, error: *mut GError) -> Option<ErrorInfo> {
    if error.is_null() {
        return None;
    }
    // SAFETY: A non-null `GError` from GStreamer: its domain is a quark and its message a C
    // string (or null). It is freed once, here.
    unsafe {
        let e = &*error;
        let text = if e.message.is_null() {
            String::new()
        } else {
            CStr::from_ptr(e.message).to_string_lossy().into_owned()
        };
        let domain = {
            let name = (f.g_quark_to_string)(e.domain);
            if name.is_null() {
                String::new()
            } else {
                CStr::from_ptr(name).to_string_lossy().into_owned()
            }
        };
        let info = ErrorInfo {
            domain,
            code: e.code,
            text,
        };
        (f.g_error_free)(error);
        Some(info)
    }
}

/// The function `name` (ending in a NUL) of `lib`, as the C prototype `T` the caller declares.
fn symbol<T: Copy>(lib: &Library, name: &str) -> Result<T, LoadError> {
    // SAFETY: `T` is the function pointer type of the C prototype of this symbol, which is the
    // caller's field type.
    unsafe { lib.get::<T>(name.as_bytes()) }
        .map(|symbol| *symbol)
        .map_err(|e| LoadError::Library(format!("{}: {e}", name.trim_end_matches('\0'))))
}

/// A reference to a `GstObject` (element, bus), released on drop.
pub struct Object {
    gst: &'static Gst,
    ptr: Ptr,
}

impl Clone for Object {
    fn clone(&self) -> Self {
        // SAFETY: `ptr` is a live object this value holds a reference to.
        unsafe { (self.gst.f.gst_object_ref)(self.ptr) };
        Self {
            gst: self.gst,
            ptr: self.ptr,
        }
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: Releases the one reference this value holds.
        unsafe { (self.gst.f.gst_object_unref)(self.ptr) };
    }
}

/// A reference to a `GstMiniObject` (sample, buffer, caps, message), released on drop.
pub struct Mini {
    gst: &'static Gst,
    ptr: Ptr,
}

impl Drop for Mini {
    fn drop(&mut self) {
        // SAFETY: Releases the one reference this value holds.
        unsafe { (self.gst.f.gst_mini_object_unref)(self.ptr) };
    }
}

fn cstring(text: &str) -> CString {
    // A NUL inside the text would end it early; GStreamer never needs one.
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// What the video sink delivered: a frame's size and BGRA bytes.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Gst {
    /// A new element of the factory `factory`, or `None` when no plugin has that factory.
    pub fn make(&'static self, factory: &str) -> Option<Object> {
        let factory = cstring(factory);
        // SAFETY: Valid C strings; a null name gets a generated one.
        let ptr = unsafe { (self.f.gst_element_factory_make)(factory.as_ptr(), std::ptr::null()) };
        (!ptr.is_null()).then(|| self.owned(ptr))
    }

    /// A pipeline from `gst-launch` syntax.
    #[allow(dead_code)] // Tests make their sample files with it.
    pub fn parse_launch(&'static self, description: &str) -> Result<Object, String> {
        let description = cstring(description);
        let mut error: *mut GError = std::ptr::null_mut();
        // SAFETY: A valid C string and a local out pointer.
        let ptr = unsafe { (self.f.gst_parse_launch)(description.as_ptr(), &mut error) };
        let error = take_error(&self.f, error);
        if ptr.is_null() {
            return Err(error
                .map(|e| e.text)
                .unwrap_or_else(|| "no pipeline".into()));
        }
        Ok(self.owned(ptr))
    }

    /// Takes the reference of a new element: its floating one becomes a normal one.
    fn owned(&'static self, ptr: Ptr) -> Object {
        // SAFETY: A live object that was just made.
        unsafe { (self.f.gst_object_ref_sink)(ptr) };
        Object { gst: self, ptr }
    }

    /// `file:///...` for an absolute path.
    pub fn file_uri(&self, path: &Path) -> Result<String, String> {
        use std::os::unix::ffi::OsStrExt as _;
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let mut error: *mut GError = std::ptr::null_mut();
        // SAFETY: A valid C string and a local out pointer; the result is freed below.
        let uri = unsafe { (self.f.gst_filename_to_uri)(path.as_ptr(), &mut error) };
        let error = take_error(&self.f, error);
        if uri.is_null() {
            return Err(error.map(|e| e.text).unwrap_or_else(|| "bad path".into()));
        }
        // SAFETY: `uri` is a C string allocated by GLib.
        let text = unsafe { CStr::from_ptr(uri).to_string_lossy().into_owned() };
        // SAFETY: Allocated by GLib's allocator, freed once.
        unsafe { (self.f.g_free)(uri.cast()) };
        Ok(text)
    }

    pub fn set_str(&self, object: &Object, name: &str, value: &str) {
        let (name, value) = (cstring(name), cstring(value));
        // SAFETY: A `gchararray` property takes a C string, and the list ends in null.
        unsafe {
            (self.f.g_object_set)(
                object.ptr,
                name.as_ptr(),
                value.as_ptr(),
                std::ptr::null::<c_char>(),
            )
        };
    }

    pub fn set_bool(&self, object: &Object, name: &str, value: bool) {
        let name = cstring(name);
        // SAFETY: A `gboolean` property takes an int, and the list ends in null.
        unsafe {
            (self.f.g_object_set)(
                object.ptr,
                name.as_ptr(),
                c_int::from(value),
                std::ptr::null::<c_char>(),
            )
        };
    }

    /// A `guint` or flags property.
    pub fn set_uint(&self, object: &Object, name: &str, value: u32) {
        let name = cstring(name);
        // SAFETY: A `guint` property takes an unsigned int, and the list ends in null.
        unsafe {
            (self.f.g_object_set)(
                object.ptr,
                name.as_ptr(),
                value as c_uint,
                std::ptr::null::<c_char>(),
            )
        };
    }

    /// An object property such as `video-sink`. The target takes its own reference.
    pub fn set_object(&self, object: &Object, name: &str, value: &Object) {
        let name = cstring(name);
        // SAFETY: A `GObject` property takes a pointer, and the list ends in null.
        unsafe {
            (self.f.g_object_set)(
                object.ptr,
                name.as_ptr(),
                value.ptr,
                std::ptr::null::<c_char>(),
            )
        };
    }

    /// Sets the `caps` property of an `appsink` to the caps in `text`.
    pub fn set_caps(&'static self, object: &Object, text: &str) -> bool {
        let text = cstring(text);
        // SAFETY: A valid C string.
        let caps = unsafe { (self.f.gst_caps_from_string)(text.as_ptr()) };
        if caps.is_null() {
            return false;
        }
        let caps = Mini {
            gst: self,
            ptr: caps,
        };
        let name = cstring("caps");
        // SAFETY: A `GstCaps` property takes a pointer and copies the caps.
        unsafe {
            (self.f.g_object_set)(
                object.ptr,
                name.as_ptr(),
                caps.ptr,
                std::ptr::null::<c_char>(),
            )
        };
        true
    }

    /// An int property.
    pub fn get_int(&self, object: &Object, name: &str) -> Option<i32> {
        let name = cstring(name);
        let mut value: c_int = -1;
        // SAFETY: A `gint` property writes an int through the pointer, and the list ends in null.
        unsafe {
            (self.f.g_object_get)(
                object.ptr,
                name.as_ptr(),
                &mut value as *mut c_int,
                std::ptr::null::<c_char>(),
            )
        };
        (value >= 0).then_some(value)
    }

    /// A `guint` or flags property.
    pub fn get_uint(&self, object: &Object, name: &str) -> Option<u32> {
        let name = cstring(name);
        let mut value: c_uint = 0;
        // SAFETY: A `guint` property writes an unsigned int through the pointer, and the list
        // ends in null.
        unsafe {
            (self.f.g_object_get)(
                object.ptr,
                name.as_ptr(),
                &mut value as *mut c_uint,
                std::ptr::null::<c_char>(),
            )
        };
        Some(value)
    }

    pub fn set_state(&self, element: &Object, state: c_int) -> c_int {
        // SAFETY: A live element.
        unsafe { (self.f.gst_element_set_state)(element.ptr, state) }
    }

    /// The result of a state change that has been asked for, without waiting.
    pub fn state_change(&self, element: &Object) -> c_int {
        let (mut state, mut pending) = (0, 0);
        // SAFETY: A live element and local out pointers; a zero timeout does not wait.
        unsafe { (self.f.gst_element_get_state)(element.ptr, &mut state, &mut pending, 0) }
    }

    pub fn bus(&'static self, element: &Object) -> Option<Object> {
        // SAFETY: A live element; the bus comes with a reference for the caller.
        let ptr = unsafe { (self.f.gst_element_get_bus)(element.ptr) };
        (!ptr.is_null()).then(|| Object { gst: self, ptr })
    }

    pub fn duration_seconds(&self, element: &Object) -> Option<f64> {
        let mut ns: i64 = -1;
        // SAFETY: A live element and a local out pointer.
        let ok = unsafe { (self.f.gst_element_query_duration)(element.ptr, FORMAT_TIME, &mut ns) };
        (ok != 0 && ns >= 0).then(|| ns as f64 / SECOND as f64)
    }

    pub fn position_seconds(&self, element: &Object) -> Option<f64> {
        let mut ns: i64 = -1;
        // SAFETY: As above.
        let ok = unsafe { (self.f.gst_element_query_position)(element.ptr, FORMAT_TIME, &mut ns) };
        (ok != 0 && ns >= 0).then(|| ns as f64 / SECOND as f64)
    }

    pub fn seek_seconds(&self, element: &Object, seconds: f64) -> bool {
        let ns = (seconds.max(0.) * SECOND as f64) as i64;
        // SAFETY: A live element.
        unsafe {
            (self.f.gst_element_seek_simple)(element.ptr, FORMAT_TIME, SEEK_FLUSH_ACCURATE, ns) != 0
        }
    }

    /// The next message of `mask` types on `bus`, if one is waiting.
    pub fn pop(&'static self, bus: &Object, mask: c_uint) -> Option<Message> {
        // SAFETY: A live bus; the message comes with a reference for the caller.
        let ptr = unsafe { (self.f.gst_bus_pop_filtered)(bus.ptr, mask) };
        (!ptr.is_null()).then(|| Message(Mini { gst: self, ptr }))
    }

    /// Waits up to `seconds` for a message of `mask` types.
    #[allow(dead_code)] // Tests wait for the end of a file they write.
    pub fn pop_timed(&'static self, bus: &Object, seconds: u64, mask: c_uint) -> Option<Message> {
        // SAFETY: As above.
        let ptr =
            unsafe { (self.f.gst_bus_timed_pop_filtered)(bus.ptr, seconds * SECOND as u64, mask) };
        (!ptr.is_null()).then(|| Message(Mini { gst: self, ptr }))
    }

    /// The newest frame an `appsink` has, waiting no time. While paused it is the preroll frame.
    pub fn pull_sample(&'static self, sink: &Object, preroll: bool) -> Option<Sample> {
        // SAFETY: A live appsink; a zero timeout does not wait.
        let ptr = unsafe {
            if preroll {
                (self.f.gst_app_sink_try_pull_preroll)(sink.ptr, 0)
            } else {
                (self.f.gst_app_sink_try_pull_sample)(sink.ptr, 0)
            }
        };
        (!ptr.is_null()).then(|| Sample(Mini { gst: self, ptr }))
    }
}

/// A bus message.
pub struct Message(Mini);

impl Message {
    /// The error and its domain, for an `ERROR` message.
    pub fn error(&self) -> Option<ErrorInfo> {
        let gst = self.0.gst;
        let mut error: *mut GError = std::ptr::null_mut();
        let mut debug: *mut c_char = std::ptr::null_mut();
        // SAFETY: An error message and local out pointers; both results are freed.
        unsafe {
            (gst.f.gst_message_parse_error)(self.0.ptr, &mut error, &mut debug);
            if !debug.is_null() {
                (gst.f.g_free)(debug.cast());
            }
        }
        take_error(&gst.f, error)
    }

    /// What this message is. `gst_bus_pop_filtered` drops the messages its mask does not name,
    /// so the player pops with one mask for all it cares about and sorts them here by their
    /// structure: end of stream has none, an error's is `GstMessageError`, and a request for a
    /// plugin is the element message `missing-plugin`. `ASYNC_DONE` has a structure too, named
    /// `GstMessageAsyncDone`, so it must be matched by that name or it would come out as `Other`.
    pub fn event(&self) -> BusEvent {
        let gst = self.0.gst;
        // SAFETY: The structure belongs to the message and is only read here.
        let (none, error, missing, async_done) = unsafe {
            let structure = (gst.f.gst_message_get_structure)(self.0.ptr);
            if structure.is_null() {
                (true, false, false, false)
            } else {
                (
                    false,
                    (gst.f.gst_structure_has_name)(structure, c"GstMessageError".as_ptr()) != 0,
                    (gst.f.gst_structure_has_name)(structure, c"missing-plugin".as_ptr()) != 0,
                    (gst.f.gst_structure_has_name)(structure, c"GstMessageAsyncDone".as_ptr()) != 0,
                )
            }
        };
        if none {
            BusEvent::EndOfStream
        } else if error {
            BusEvent::Error(self.error())
        } else if missing {
            BusEvent::MissingPlugin
        } else if async_done {
            BusEvent::AsyncDone
        } else {
            BusEvent::Other
        }
    }
}

/// A bus message of the kinds the player reads.
pub enum BusEvent {
    EndOfStream,
    Error(Option<ErrorInfo>),
    MissingPlugin,
    /// A flushing seek finished (also posted by the first preroll).
    AsyncDone,
    Other,
}

/// A `GstSample` from an `appsink`.
pub struct Sample(Mini);

impl Sample {
    fn buffer(&self) -> Ptr {
        // SAFETY: The buffer belongs to the sample.
        unsafe { (self.0.gst.f.gst_sample_get_buffer)(self.0.ptr) }
    }

    /// Identifies the frame's buffer. It stays unique while this sample (or a clone) lives.
    pub fn buffer_id(&self) -> usize {
        self.buffer() as usize
    }

    /// The frame's size from its caps.
    pub fn size(&self) -> Option<(u32, u32)> {
        let gst = self.0.gst;
        // SAFETY: Caps and structure belong to the sample; the out pointers are locals.
        unsafe {
            let caps = (gst.f.gst_sample_get_caps)(self.0.ptr);
            if caps.is_null() {
                return None;
            }
            let structure = (gst.f.gst_caps_get_structure)(caps, 0);
            if structure.is_null() {
                return None;
            }
            let (mut w, mut h): (c_int, c_int) = (0, 0);
            let ok = (gst.f.gst_structure_get_int)(structure, c"width".as_ptr(), &mut w) != 0
                && (gst.f.gst_structure_get_int)(structure, c"height".as_ptr(), &mut h) != 0;
            (ok && w > 0 && h > 0).then_some((w as u32, h as u32))
        }
    }

    /// The pixels, copied into rows of exactly `width * 4` bytes.
    pub fn picture(&self) -> Option<Picture> {
        let gst = self.0.gst;
        let (width, height) = self.size()?;
        let buffer = self.buffer();
        if buffer.is_null() {
            return None;
        }
        let mut map = MapInfo::new();
        // SAFETY: A live buffer, mapped for reading and unmapped below.
        if unsafe { (gst.f.gst_buffer_map)(buffer, &mut map, 1) } == 0 {
            return None;
        }
        let row = width as usize * 4;
        let rows = height as usize;
        let mut bgra = Vec::new();
        if !map.data.is_null() && map.size >= row * rows {
            // SAFETY: The map is `map.size` readable bytes until the unmap.
            let bytes = unsafe { std::slice::from_raw_parts(map.data, map.size) };
            // Rows may be padded; BGRA rows are a multiple of 4 bytes, so they usually are not.
            let stride = if map.size.is_multiple_of(rows) {
                map.size / rows
            } else {
                row
            };
            if stride == row {
                bgra.extend_from_slice(&bytes[..row * rows]);
            } else if stride > row {
                for y in 0..rows {
                    bgra.extend_from_slice(&bytes[y * stride..y * stride + row]);
                }
            }
        }
        // SAFETY: Unmaps the map made above.
        unsafe { (gst.f.gst_buffer_unmap)(buffer, &mut map) };
        (bgra.len() == row * rows).then_some(Picture {
            width,
            height,
            bgra,
        })
    }
}
