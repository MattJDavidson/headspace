//! Lets clicks on the skin's transparent pixels reach the windows behind it.
//!
//! macOS gives a transparent window every click inside its frame. While the
//! pointer is over a see-through pixel, the window ignores the mouse and the app
//! checks the pointer's position until it returns to the skin or leaves the frame.

use std::cell::Cell;
use std::ffi::{CStr, c_char, c_void};

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Rect {
    origin: Point,
    size: Point,
}

#[link(name = "objc")]
unsafe extern "C" {
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn objc_msgSend();
}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

thread_local! {
    static WINDOW: Cell<*mut c_void> = const { Cell::new(std::ptr::null_mut()) };
    static IGNORING: Cell<bool> = const { Cell::new(false) };
}

fn sel(name: &CStr) -> *const c_void {
    // SAFETY: `name` is a NUL-terminated selector name.
    unsafe { sel_registerName(name.as_ptr()) }
}

/// Remembers the NSWindow behind Rune's view. Call on the main thread.
pub fn attach(handle: &rune::WindowHandle) {
    let _ = handle.with_raw_handle(|raw| {
        if let rune::raw_window_handle::RawWindowHandle::AppKit(appkit) = raw.as_raw() {
            // SAFETY: objc_msgSend called with the signature of `-[NSView window]`.
            let send: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void =
                unsafe { std::mem::transmute(objc_msgSend as unsafe extern "C" fn()) };
            let window = unsafe { send(appkit.ns_view.as_ptr(), sel(c"window")) };
            WINDOW.set(window);
            IGNORING.set(false);
        }
    });
}

pub fn detach() {
    WINDOW.set(std::ptr::null_mut());
    IGNORING.set(false);
}

/// The pointer in window points from the top-left, and whether it is inside the frame.
pub fn pointer() -> Option<(f32, f32, bool)> {
    let window = WINDOW.get();
    if window.is_null() {
        return None;
    }
    // SAFETY: objc_msgSend with the signatures of `+[NSEvent mouseLocation]` and
    // `-[NSWindow frame]`; on arm64 both structs return in floating-point registers.
    let (mouse, frame) = unsafe {
        let point: unsafe extern "C" fn(*mut c_void, *const c_void) -> Point =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let rect: unsafe extern "C" fn(*mut c_void, *const c_void) -> Rect =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        (point(objc_getClass(c"NSEvent".as_ptr()), sel(c"mouseLocation")), rect(window, sel(c"frame")))
    };
    let x = mouse.x - frame.origin.x;
    let y = frame.origin.y + frame.size.y - mouse.y;
    let inside = x >= 0.0 && y >= 0.0 && x < frame.size.x && y < frame.size.y;
    Some((x as f32, y as f32, inside))
}

/// Whether the window lets the mouse through. Returns false without a window.
pub fn set_click_through(through: bool) -> bool {
    let window = WINDOW.get();
    if window.is_null() {
        return false;
    }
    if IGNORING.get() != through {
        // SAFETY: objc_msgSend with the signature of `-[NSWindow setIgnoresMouseEvents:]`.
        unsafe {
            let set: unsafe extern "C" fn(*mut c_void, *const c_void, bool) =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            set(window, sel(c"setIgnoresMouseEvents:"), through);
        }
        IGNORING.set(through);
    }
    through
}

/// Floats the window above others (NSFloatingWindowLevel) or returns it to normal.
pub fn set_floating(on: bool) {
    let window = WINDOW.get();
    if window.is_null() {
        return;
    }
    // SAFETY: objc_msgSend with the signature of `-[NSWindow setLevel:]` (NSInteger).
    unsafe {
        let set: unsafe extern "C" fn(*mut c_void, *const c_void, isize) =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        set(window, sel(c"setLevel:"), if on { 3 } else { 0 });
    }
}
