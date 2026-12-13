//! The window an automatic scroll drives: the deepest one under the region's centre, which
//! gets posted wheel messages, so no focus moves and no cursor does.

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Window classes of the session's own windows, which are never the target.
pub(super) const OWN_CLASSES: [&str; 3] = ["glint_mark", "glint_scroll_pill", "glint_scroll_view"];

pub(super) struct Target {
    leaf: HWND,
    root: HWND,
    rect: RECT,
    at: (i32, i32),
}

fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn rect_of(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    r
}

fn holds(r: &RECT, (x, y): (i32, i32)) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// The window at `at` that isn't one of ours.
fn window_at(at: (i32, i32)) -> Option<HWND> {
    let mut hit = unsafe { WindowFromPoint(POINT { x: at.0, y: at.1 }) };
    if hit.0.is_null() {
        return None;
    }
    let mut guard = 0;
    while OWN_CLASSES.contains(&class_of(hit).as_str()) {
        hit = unsafe { GetWindow(hit, GW_HWNDNEXT) }.ok()?;
        while unsafe { !IsWindowVisible(hit).as_bool() || !holds(&rect_of(hit), at) } {
            hit = unsafe { GetWindow(hit, GW_HWNDNEXT) }.ok()?;
            guard += 1;
            if guard > 200 {
                return None;
            }
        }
    }
    let top = unsafe { GetAncestor(hit, GA_ROOT) };
    if top == hit || top.0.is_null() {
        Some(hit)
    } else {
        let mut leaf = top;
        loop {
            let mut client = POINT { x: at.0, y: at.1 };
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(leaf, &mut client);
            }
            let child = unsafe { RealChildWindowFromPoint(leaf, client) };
            if child.0.is_null() || child == leaf {
                return Some(leaf);
            }
            leaf = child;
        }
    }
}

impl Target {
    pub fn aim(at: (i32, i32)) -> Option<Target> {
        let leaf = window_at(at)?;
        let root = unsafe { GetAncestor(leaf, GA_ROOT) };
        let root = if root.0.is_null() { leaf } else { root };
        Some(Target { leaf, root, rect: rect_of(root), at })
    }

    /// The window is still there, shown, where it was and the same size, and still what the
    /// region's centre shows.
    pub fn holds(&self) -> bool {
        unsafe {
            if !IsWindow(Some(self.root)).as_bool() || !IsWindowVisible(self.root).as_bool() || IsIconic(self.root).as_bool() {
                return false;
            }
        }
        let now = rect_of(self.root);
        let same = (now.left, now.top, now.right, now.bottom) == (self.rect.left, self.rect.top, self.rect.right, self.rect.bottom);
        same && window_at(self.at).is_some_and(|w| unsafe { GetAncestor(w, GA_ROOT) } == self.root || w == self.root)
    }

    /// Scrolls down by `notches` wheel notches.
    pub fn wheel(&self, notches: i32) {
        let delta = (-120 * notches) as i16 as u16 as usize;
        let at = ((self.at.1 as i16 as u16 as isize) << 16) | (self.at.0 as i16 as u16 as isize);
        unsafe {
            let _ = PostMessageW(Some(self.leaf), WM_MOUSEWHEEL, WPARAM(delta << 16), LPARAM(at));
        }
    }
}
