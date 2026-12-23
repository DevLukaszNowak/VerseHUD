use gop_core::{compare::compare, export::Format, metrics::Thresholds, Session};
use serde_json::Value;
use std::cell::RefCell;
use std::ffi::{c_char, CStr, CString, OsStr};
use std::io::{self, Error, Result};
use std::os::unix::ffi::OsStrExt;
use std::panic::{catch_unwind, UnwindSafe};
use std::path::PathBuf;

thread_local! {static ERROR:RefCell<CString>=RefCell::default();}

fn guard<T: Default>(f: impl FnOnce() -> Result<T> + UnwindSafe) -> T {
    catch_unwind(|| {
        let error = match catch_unwind(f) {
            Ok(Ok(value)) => return value,
            Ok(Err(err)) => err.to_string(),
            Err(_) => "internal error".to_owned(),
        };
        ERROR.with(|e| e.replace(CString::new(error.replace('\0', "?")).unwrap_or_default()));
        T::default()
    })
    .unwrap_or_default()
}

unsafe fn path(p: *const c_char) -> Result<PathBuf> {
    if p.is_null() {
        return Err(Error::other("null path"));
    }
    Ok(OsStr::from_bytes(CStr::from_ptr(p).to_bytes()).into())
}
unsafe fn session<'a>(s: *const Session) -> Result<&'a Session> {
    s.as_ref().ok_or_else(|| Error::other("null session"))
}
fn string(v: Value) -> Result<*mut c_char> {
    Ok(CString::new(serde_json::to_vec(&v)?)?.into_raw())
}

#[no_mangle]
pub extern "C" fn gop_abi_version() -> u32 {
    guard(|| Ok(1))
}
#[no_mangle]
pub extern "C" fn gop_last_error() -> *const c_char {
    guard(|| Ok(ERROR.with(|e| e.borrow().as_ptr())))
}

/// # Safety
/// path must be null or a terminated file name.
#[no_mangle]
pub unsafe extern "C" fn gop_open(p: *const c_char) -> *mut Session {
    guard(|| Ok(Box::into_raw(Box::new(Session::open(path(p)?)?))))
}

/// # Safety
/// s must be null or a live handle with no active readers, released once.
#[no_mangle]
pub unsafe extern "C" fn gop_close(s: *mut Session) {
    guard(|| {
        if !s.is_null() {
            drop(Box::from_raw(s))
        }
        Ok(())
    })
}

/// # Safety
/// p must be null or an unchanged result string, released once.
#[no_mangle]
pub unsafe extern "C" fn gop_free(p: *mut c_char) {
    guard(|| {
        if !p.is_null() {
            drop(CString::from_raw(p))
        }
        Ok(())
    })
}

/// # Safety
/// s must be null or live for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn gop_metrics(
    s: *const Session,
    start: u64,
    end: u64,
    factor: f64,
    excess_ms: f64,
) -> *mut c_char {
    guard(|| {
        let s = session(s)?;
        if start > end
            || !factor.is_finite()
            || factor <= 0.
            || !excess_ms.is_finite()
            || excess_ms < 0.
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        string(s.stats(start..=end, Thresholds { factor, excess_ms }))
    })
}

/// # Safety
/// s must be null or live for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn gop_chart(
    s: *const Session,
    start: u64,
    end: u64,
    columns: usize,
) -> *mut c_char {
    guard(|| string(session(s)?.chart(start..=end, columns)?))
}

/// # Safety
/// s must stay live and strings must be terminated. null is accepted.
#[no_mangle]
pub unsafe extern "C" fn gop_export(
    s: *const Session,
    format: *const c_char,
    p: *const c_char,
) -> i32 {
    guard(|| {
        if format.is_null() {
            return Err(Error::other("null format"));
        }
        let format = Format::parse(CStr::from_ptr(format).to_str().map_err(Error::other)?)?;
        session(s)?.export(path(p)?, format)?;
        Ok(1)
    })
}

unsafe fn runs(ptr: *const *const Session, len: usize) -> Result<Vec<Value>> {
    if ptr.is_null() || !(1..=4096).contains(&len) {
        return Err(Error::other("invalid group"));
    }
    std::slice::from_raw_parts(ptr, len)
        .iter()
        .map(|&s| Ok(session(s)?.summary()))
        .collect()
}

/// # Safety
/// arrays must be null or readable for the stated lengths. handles must stay live.
#[no_mangle]
pub unsafe extern "C" fn gop_compare(
    a: *const *const Session,
    na: usize,
    b: *const *const Session,
    nb: usize,
) -> *mut c_char {
    guard(|| string(compare(&runs(a, na)?, &runs(b, nb)?)))
}

unsafe fn optional_text<'a>(p: *const c_char) -> Result<Option<&'a str>> {
    if p.is_null() {
        Ok(None)
    } else {
        CStr::from_ptr(p).to_str().map(Some).map_err(Error::other)
    }
}

/// # Safety
/// Keep the session live and pass terminated strings or null.
#[no_mangle]
pub unsafe extern "C" fn gop_render(
    s: *const Session,
    scene: *const c_char,
    p: *const c_char,
    width: u32,
    title: *const c_char,
    subtitle: *const c_char,
    author: *const c_char,
) -> i32 {
    guard(|| {
        let labels = gop_render::Labels {
            title: optional_text(title)?,
            subtitle: optional_text(subtitle)?,
            author: optional_text(author)?,
        };
        gop_render::render(
            gop_render::Source::Single(session(s)?),
            &path(scene)?,
            &path(p)?,
            width,
            labels,
        )?;
        Ok(1)
    })
}
