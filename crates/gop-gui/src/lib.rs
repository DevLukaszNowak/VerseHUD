//! C interface between the VerseHUD desktop application and the engine.
//! Three calls: JSON commands, one HUD picture, one chart line.
mod data;
mod jpeg;
mod parts;
#[allow(dead_code)]
#[path = "../../gop-capture/src/sensors.rs"]
mod sensors;
mod studio;

use serde_json::{json, Value};
use std::{
    ffi::{c_char, CStr, CString},
    panic::{catch_unwind, AssertUnwindSafe},
};
use studio::Studio;

#[repr(C)]
#[derive(Default)]
pub struct Picture {
    data: *const u8,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
}

#[no_mangle]
pub extern "C" fn gui_new() -> *mut Studio {
    match catch_unwind(Studio::new) {
        Ok(Ok(s)) => Box::into_raw(Box::new(s)),
        _ => std::ptr::null_mut(),
    }
}

/// # Safety
/// s comes from gui_new and is released once.
#[no_mangle]
pub unsafe extern "C" fn gui_drop(s: *mut Studio) {
    if !s.is_null() {
        drop(Box::from_raw(s))
    }
}

/// # Safety
/// s is live, text is a terminated UTF-8 string. The reply is released with gui_free.
#[no_mangle]
pub unsafe extern "C" fn gui_call(s: *mut Studio, text: *const c_char) -> *mut c_char {
    let s = &mut *s;
    let text = CStr::from_ptr(text).to_bytes();
    let reply = catch_unwind(AssertUnwindSafe(|| {
        let command: Value = serde_json::from_slice(text).map_err(|e| e.to_string())?;
        s.call(&command)
    }));
    let reply = match reply {
        Ok(Ok(v)) => json!({"ok": v}),
        Ok(Err(e)) => json!({"error": e}),
        Err(_) => json!({"error": "internal error"}),
    };
    CString::new(reply.to_string())
        .unwrap_or_default()
        .into_raw()
}

/// # Safety
/// p comes from gui_call and is released once.
#[no_mangle]
pub unsafe extern "C" fn gui_free(p: *mut c_char) {
    if !p.is_null() {
        drop(CString::from_raw(p))
    }
}

/// Draws the composition on a surface of w x h. Returns 1 for a new picture, 0 when the last
/// one is still right, -1 on error. `whole` keeps the empty margins of the surface.
/// The pixels stay valid until the next call.
///
/// # Safety
/// s and out are live.
#[no_mangle]
pub unsafe extern "C" fn gui_draw(
    s: *mut Studio,
    w: u32,
    h: u32,
    whole: bool,
    out: *mut Picture,
) -> i32 {
    let s = &mut *s;
    match catch_unwind(AssertUnwindSafe(|| s.draw([w, h], whole))) {
        Ok(Ok(Some((at, size)))) => {
            *out = Picture {
                data: s.pixels.as_ptr(),
                x: at[0],
                y: at[1],
                w: size[0],
                h: size[1],
            };
            1
        }
        Ok(Ok(None)) => 0,
        _ => -1,
    }
}

/// Draws one chart line described by a JSON object. Returns 1 or -1, pixels as in gui_draw.
///
/// # Safety
/// s and out are live, text is a terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn gui_plot(s: *mut Studio, text: *const c_char, out: *mut Picture) -> i32 {
    let s = &mut *s;
    let text = CStr::from_ptr(text).to_bytes();
    let drawn = catch_unwind(AssertUnwindSafe(|| {
        s.plot(&serde_json::from_slice(text).map_err(|e| e.to_string())?)
    }));
    let Ok(Ok([w, h])) = drawn else { return -1 };
    let data = s.pixels.as_ptr();
    *out = Picture {
        data,
        x: 0,
        y: 0,
        w,
        h,
    };
    1
}
