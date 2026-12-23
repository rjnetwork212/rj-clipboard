//! C ABI over the clipboard core, used by the macOS app.
mod api;

use std::ffi::{CStr, CString, OsStr, c_char};
use std::os::unix::ffi::OsStrExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Mutex;

pub struct RjCore(Mutex<api::State>);

/// Open the history in `dir`. Returns null when it cannot be opened.
///
/// # Safety
/// `dir` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rj_open(dir: *const c_char) -> *mut RjCore {
    if dir.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the caller passes a NUL-terminated string
    let dir = Path::new(OsStr::from_bytes(unsafe { CStr::from_ptr(dir) }.to_bytes()));
    match catch_unwind(|| api::State::open(dir)) {
        Ok(Ok(state)) => Box::into_raw(Box::new(RjCore(Mutex::new(state)))),
        Ok(Err(error)) => {
            eprintln!("rj-clipboard: {error}");
            std::ptr::null_mut()
        }
        Err(_) => std::ptr::null_mut(),
    }
}

/// # Safety
/// `core` must come from `rj_open` and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rj_close(core: *mut RjCore) {
    if !core.is_null() {
        // SAFETY: created by Box::into_raw in rj_open
        drop(unsafe { Box::from_raw(core) });
    }
}

/// Run one JSON request. Free the answer with `rj_free`.
///
/// # Safety
/// `core` must be live and `request` a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rj_call(core: *mut RjCore, request: *const c_char) -> *mut c_char {
    let failed = |message: &str| format!(r#"{{"ok":false,"error":"{message}"}}"#);
    // SAFETY: the caller guarantees both pointers
    let answer = match unsafe { (core.as_ref(), request.as_ref()) } {
        (Some(core), Some(_)) => {
            let request = unsafe { CStr::from_ptr(request) }.to_string_lossy();
            catch_unwind(AssertUnwindSafe(|| {
                let mut state = core.0.lock().unwrap_or_else(|e| e.into_inner());
                state.call(&request)
            }))
            .unwrap_or_else(|_| failed("galat internal"))
        }
        _ => failed("inti belum dibuka"),
    };
    // serde_json escapes NUL, so this cannot fail
    CString::new(answer).map_or(std::ptr::null_mut(), CString::into_raw)
}

/// # Safety
/// `text` must come from `rj_call` and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rj_free(text: *mut c_char) {
    if !text.is_null() {
        // SAFETY: created by CString::into_raw in rj_call
        drop(unsafe { CString::from_raw(text) });
    }
}
