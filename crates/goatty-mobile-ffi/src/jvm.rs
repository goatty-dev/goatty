//! `dev.goatty.mobile.core.Native`: frames, images and line shapes for the
//! Android view. Panics never cross into the VM: `with_env` catches them.

use goatty_mobile_core::{pane, render};
use jni::errors::{Error, LogErrorAndDefault};
use jni::objects::{JByteBuffer, JClass, JFloatArray};
use jni::sys::{jboolean, jfloat, jint, jlong};
use jni::{Env, EnvUnowned};

/// The bytes behind a direct buffer.
///
/// # Safety
/// The buffer must not be used elsewhere while the slice lives. The view
/// pulls frames and images on its own thread only and reads them afterwards.
#[expect(clippy::mut_from_ref, reason = "the memory belongs to the VM, not to `buffer`")]
unsafe fn bytes<'a>(env: &Env<'_>, buffer: &'a JByteBuffer<'_>) -> Result<&'a mut [u8], Error> {
    let (data, len) = (env.get_direct_buffer_address(buffer)?, env.get_direct_buffer_capacity(buffer)?);
    // SAFETY: the VM vouches for `len` bytes at `data` while `buffer` lives,
    // and the caller for nobody else using them.
    Ok(unsafe { std::slice::from_raw_parts_mut(data, len) })
}

/// The layout both sides must agree on, checked when the app starts.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_goatty_mobile_core_Native_layoutVersion(_env: EnvUnowned<'_>, _class: JClass<'_>) -> jint {
    render::LAYOUT_VERSION
}

/// Write pane `pane`'s frame into `buffer` (direct, native order). Returns
/// its size; `-n` when it needs `n` bytes; 0 when the pane is gone.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_goatty_mobile_core_Native_frame<'a>(
    mut env: EnvUnowned<'a>,
    _class: JClass<'a>,
    pane: jlong,
    buffer: JByteBuffer<'a>,
    forget: jboolean,
) -> jint {
    env.with_env(|env| -> Result<jint, Error> {
        let Some(pane) = pane::by_id(pane as u64) else { return Ok(0) };
        // SAFETY: see `bytes`.
        let out = unsafe { bytes(env, &buffer)? };
        Ok(match pane.frame(out, forget) {
            Ok(n) => n as jint,
            Err(n) => -(n as jint),
        })
    })
    .resolve::<LogErrorAndDefault>()
}

/// Copy an image of the last frame into `buffer` as RGBA, premultiplied as
/// Android's bitmaps want it. False when it's
/// gone or the buffer has another size.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_goatty_mobile_core_Native_image<'a>(
    mut env: EnvUnowned<'a>,
    _class: JClass<'a>,
    pane: jlong,
    id: jlong,
    buffer: JByteBuffer<'a>,
) -> jboolean {
    env.with_env(|env| -> Result<jboolean, Error> {
        let Some(image) = pane::by_id(pane as u64).and_then(|p| p.image(id as u64)) else { return Ok(false) };
        // SAFETY: see `bytes`.
        let out = unsafe { bytes(env, &buffer)? };
        let fits = out.len() == image.rgba.len();
        if fits {
            for (to, from) in out.as_chunks_mut::<4>().0.iter_mut().zip(image.rgba.as_chunks::<4>().0) {
                let [r, g, b, a] = *from;
                let mul = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
                *to = if a == 255 { *from } else { [mul(r), mul(g), mul(b), a] };
            }
        }
        Ok(fits)
    })
    .resolve::<LogErrorAndDefault>()
}

/// The lines and blocks of a character that joins its neighbours, for a cell
/// of `width` × `height` pixels: see `goatty_mobile_core::shapes`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_goatty_mobile_core_Native_shape<'a>(
    mut env: EnvUnowned<'a>,
    _class: JClass<'a>,
    character: jint,
    width: jfloat,
    height: jfloat,
    font_size: jfloat,
) -> JFloatArray<'a> {
    env.with_env(|env| -> Result<JFloatArray<'a>, Error> {
        let data = u32::try_from(character)
            .ok()
            .and_then(char::from_u32)
            .map(|c| goatty_mobile_core::shapes::encode(c, width, height, font_size))
            .unwrap_or_default();
        let array = env.new_float_array(data.len())?;
        array.set_region(env, 0, &data)?;
        Ok(array)
    })
    .resolve::<LogErrorAndDefault>()
}

/// Send the core's log to Android's.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_goatty_mobile_core_Native_startLog(_env: EnvUnowned<'_>, _class: JClass<'_>, verbose: jboolean) {
    let level = if verbose { log::LevelFilter::Debug } else { log::LevelFilter::Info };
    #[cfg(target_os = "android")]
    {
        // The SSH library logs every packet, and that this phone doesn't let it lock memory.
        let filter = android_logger::FilterBuilder::new()
            .filter_level(level)
            .filter_module("russh", log::LevelFilter::Warn)
            .filter_module("russh_cryptovec", log::LevelFilter::Error)
            .build();
        android_logger::init_once(android_logger::Config::default().with_max_level(level).with_tag("goatty").with_filter(filter));
    }
    #[cfg(not(target_os = "android"))]
    log::set_max_level(level);
}
