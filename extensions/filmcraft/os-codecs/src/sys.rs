//! The part of AudioToolbox's `AudioConverter` API this crate calls, declared by hand: plain C types
//! and the seven functions it calls, so no binding crate is needed.

use std::ffi::c_void;

pub type OSStatus = i32;
pub type AudioConverterRef = *mut c_void;

/// `AudioStreamBasicDescription`.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct StreamDescription {
    pub sample_rate: f64,
    pub format_id: u32,
    pub format_flags: u32,
    pub bytes_per_packet: u32,
    pub frames_per_packet: u32,
    pub bytes_per_frame: u32,
    pub channels_per_frame: u32,
    pub bits_per_channel: u32,
    pub reserved: u32,
}

/// `AudioBuffer`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Buffer {
    pub number_channels: u32,
    pub data_byte_size: u32,
    pub data: *mut c_void,
}

/// `AudioBufferList` with exactly one buffer.
#[repr(C)]
pub struct BufferList {
    pub number_buffers: u32,
    pub buffers: [Buffer; 1],
}

/// `AudioStreamPacketDescription`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PacketDescription {
    pub start_offset: i64,
    pub variable_frames_in_packet: u32,
    pub data_byte_size: u32,
}

/// `AudioConverterPrimeInfo`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PrimeInfo {
    pub leading_frames: u32,
    pub trailing_frames: u32,
}

pub type InputProc = unsafe extern "C" fn(
    converter: AudioConverterRef,
    packets: *mut u32,
    data: *mut BufferList,
    descriptions: *mut *mut PacketDescription,
    user: *mut c_void,
) -> OSStatus;

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    pub fn AudioConverterNew(
        source: *const StreamDescription,
        destination: *const StreamDescription,
        converter: *mut AudioConverterRef,
    ) -> OSStatus;
    pub fn AudioConverterDispose(converter: AudioConverterRef) -> OSStatus;
    pub fn AudioConverterReset(converter: AudioConverterRef) -> OSStatus;
    pub fn AudioConverterSetProperty(
        converter: AudioConverterRef,
        property: u32,
        size: u32,
        data: *const c_void,
    ) -> OSStatus;
    pub fn AudioConverterGetProperty(
        converter: AudioConverterRef,
        property: u32,
        size: *mut u32,
        data: *mut c_void,
    ) -> OSStatus;
    pub fn AudioConverterGetPropertyInfo(
        converter: AudioConverterRef,
        property: u32,
        size: *mut u32,
        writable: *mut u8,
    ) -> OSStatus;
    pub fn AudioConverterFillComplexBuffer(
        converter: AudioConverterRef,
        input: InputProc,
        user: *mut c_void,
        packets: *mut u32,
        output: *mut BufferList,
        descriptions: *mut PacketDescription,
    ) -> OSStatus;
}

/// A four-character code.
pub const fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

pub const FORMAT_LINEAR_PCM: u32 = fourcc(b"lpcm");
pub const FORMAT_MPEG4_AAC: u32 = fourcc(b"aac ");
/// `kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked`.
pub const PCM_FLOAT_PACKED: u32 = 1 | 8;

pub const PROP_DECOMPRESSION_COOKIE: u32 = fourcc(b"dmgc");
pub const PROP_COMPRESSION_COOKIE: u32 = fourcc(b"cmgc");
pub const PROP_ENCODE_BIT_RATE: u32 = fourcc(b"brat");
pub const PROP_APPLICABLE_BIT_RATES: u32 = fourcc(b"aebr");
pub const PROP_PRIME_INFO: u32 = fourcc(b"prim");
pub const PROP_MAX_OUTPUT_PACKET_SIZE: u32 = fourcc(b"xops");
pub const PROP_CODEC_QUALITY: u32 = fourcc(b"cdqa");

/// What an input callback answers when it has no more data but the stream goes on.
pub const NO_MORE_DATA: OSStatus = 1;
