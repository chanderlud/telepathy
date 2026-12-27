// Rust 1.99 overflows the default limit of 128 while computing the layout of
// the deeply nested call and session futures.
#![recursion_limit = "256"]

#[cfg(feature = "flutter")]
pub mod flutter;
#[cfg(feature = "flutter")]
// The generated decoder of the accept callback spells out its whole type, and the
// generator chooses the order of its items.
#[allow(clippy::type_complexity, clippy::arbitrary_source_item_ordering)]
mod frb_generated;
/// flutter_rust_bridge:ignore
pub mod internal;
pub mod overlay;
pub mod player;
pub mod types;

use telepathy_audio::devices::AudioDeviceInfo;

pub struct AudioDevice {
    pub name: String,
    pub id: String,
}

impl From<AudioDeviceInfo> for AudioDevice {
    fn from(value: AudioDeviceInfo) -> Self {
        Self {
            name: value.name,
            id: value.id,
        }
    }
}

// https://github.com/RustAudio/cpal/issues/720#issuecomment-1311813294
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
extern "system" fn JNI_OnLoad(
    vm: *mut jni::sys::JavaVM,
    reserved: *mut std::os::raw::c_void,
) -> jni::sys::jint {
    unsafe {
        ndk_context::initialize_android_context(vm.cast(), reserved);
    }
    // Android ART rejects JNI versions newer than 1.6
    jni::JNIVersion::V1_6.into()
}
