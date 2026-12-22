//! Moves a web page that floats over the window with the element it belongs to, in the frame that painted the element.
//! `layout_observer` calls this on the UI thread; without it the page moves only once JS has heard the new bounds, and
//! trails its row whenever JS is busy.
//!
//! The companion library exports `koko_web_follow(key, geometry, clips, count)`: `geometry` is nine doubles (the
//! element's x, y, width, height, its visible part's x, y, width, height, and device pixels per unit) or null when the
//! element is no longer followed; `clips` is `count` rounded ancestor clips of eight floats each. A visible part of
//! zero size means the element is off screen. `koko_web_root(hwnd)` lends the visual its pages hang from in a window
//! (`Window::set_composition_root`).
use std::ffi::c_void;

type Export = unsafe extern "C" fn(u32, *const f64, *const f32, u32);
type Root = unsafe extern "C" fn(isize) -> *mut c_void;

pub(crate) struct Follower {
    key: u32,
    export: Export,
    root: Option<Root>,
    last: Option<([f64; 9], Vec<[f32; 8]>)>,
}

impl Follower {
    pub(crate) fn open(key: u32, library: &str) -> Result<Self, String> {
        let (export, root) = load(library)?;
        Ok(Self {
            key,
            export,
            root,
            last: None,
        })
    }

    /// The visual the companion's pages hang from in `window`, lent for this turn of the UI thread.
    pub(crate) fn root(&self, window: &gpui::Window) -> Option<*mut c_void> {
        #[cfg(target_os = "windows")]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(RawWindowHandle::Win32(handle)) =
                HasWindowHandle::window_handle(window).map(|handle| handle.as_raw())
            {
                return Some(unsafe { (self.root?)(handle.hwnd.get()) })
                    .filter(|root| !root.is_null());
            }
        }
        let _ = (window, self.root);
        None
    }

    /// Whether the element was on screen when it last moved.
    pub(crate) fn visible(&self) -> bool {
        self.last
            .as_ref()
            .is_some_and(|(geometry, _)| geometry[6] > 0. && geometry[7] > 0.)
    }

    pub(crate) fn moved(
        &mut self,
        page: [f64; 4],
        visible: Option<[f64; 4]>,
        scale: f64,
        clips: &[[f32; 8]],
    ) {
        let v = visible.unwrap_or_default();
        let geometry = [
            page[0], page[1], page[2], page[3], v[0], v[1], v[2], v[3], scale,
        ];
        if self
            .last
            .as_ref()
            .is_some_and(|(g, c)| *g == geometry && c == clips)
        {
            return;
        }
        // SAFETY: both pointers are valid for the call, which copies what it keeps.
        unsafe {
            (self.export)(
                self.key,
                geometry.as_ptr(),
                clips.as_ptr().cast(),
                clips.len() as u32,
            )
        };
        self.last = Some((geometry, clips.to_vec()));
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        // SAFETY: null geometry ends the follow.
        unsafe { (self.export)(self.key, std::ptr::null(), std::ptr::null(), 0) };
    }
}

#[cfg(target_os = "windows")]
fn load(library: &str) -> Result<(Export, Option<Root>), String> {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    // JS has the library loaded already: this only adds a reference to it, kept for the life of the process.
    let module = unsafe { LoadLibraryW(&windows::core::HSTRING::from(library)) }
        .map_err(|e| format!("{library}: {e}"))?;
    let follow = unsafe { GetProcAddress(module, windows::core::s!("koko_web_follow")) }
        .ok_or_else(|| format!("{library} has no koko_web_follow"))?;
    let root = unsafe { GetProcAddress(module, windows::core::s!("koko_web_root")) };
    // SAFETY: the companion declares both exports with exactly these signatures.
    Ok(unsafe {
        (
            std::mem::transmute::<_, Export>(follow),
            root.map(|root| std::mem::transmute::<_, Root>(root)),
        )
    })
}

#[cfg(not(target_os = "windows"))]
fn load(_library: &str) -> Result<(Export, Option<Root>), String> {
    Err("Web pages follow their element on Windows only".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local!(static CALLS: RefCell<Vec<(u32, Option<Vec<f64>>, u32)>> = const { RefCell::new(Vec::new()) });
    unsafe extern "C" fn record(key: u32, geometry: *const f64, _clips: *const f32, count: u32) {
        let geometry = (!geometry.is_null())
            .then(|| unsafe { std::slice::from_raw_parts(geometry, 9) }.to_vec());
        CALLS.with(|calls| calls.borrow_mut().push((key, geometry, count)));
    }

    #[test]
    fn sends_each_change_once_then_ends() {
        let mut follower = Follower {
            key: 7,
            export: record,
            root: None,
            last: None,
        };
        let page = [10., 20., 300., 200.];
        follower.moved(page, Some([10., 20., 300., 180.]), 1.5, &[[0.; 8]]);
        follower.moved(page, Some([10., 20., 300., 180.]), 1.5, &[[0.; 8]]);
        follower.moved(page, None, 1.5, &[]);
        drop(follower);
        let calls = CALLS.with(|calls| calls.take());
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls[0],
            (
                7,
                Some(vec![10., 20., 300., 200., 10., 20., 300., 180., 1.5]),
                1
            )
        );
        assert_eq!(calls[1].1.as_ref().unwrap()[6..8], [0., 0.]);
        assert_eq!(calls[2], (7, None, 0));
    }
}
