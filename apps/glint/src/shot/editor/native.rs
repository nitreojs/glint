use std::time::Duration;

use glint_core::geom::rect::Rect;

#[cfg(windows)]
pub(super) use glint_shell::gfx::{Canvas, Dib as Surface, Painter, ease_out, rgba};
#[cfg(windows)]
pub(super) use glint_shell::paste::Image;
#[cfg(windows)]
pub(super) use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F as PaintColor;
#[cfg(windows)]
pub(super) use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat as UiFont;

#[cfg(target_os = "linux")]
use glint_shell::linux as graphics;
#[cfg(target_os = "macos")]
use glint_shell::macos::graphics;
#[cfg(unix)]
pub(super) use graphics::{Canvas, Image, PaintColor, Painter, Surface, TextLayout, UiFont, ease_out, font_families, rgba};

#[cfg(target_os = "linux")]
pub(super) const UI_FONT: &str = "Sans";
#[cfg(target_os = "linux")]
pub(super) fn double_click_time() -> Duration {
    Duration::from_millis(500)
}

#[cfg(windows)]
pub(super) const UI_FONT: &str = "Segoe UI";
#[cfg(target_os = "macos")]
pub(super) const UI_FONT: &str = "Helvetica Neue";

#[derive(Clone, Copy)]
#[repr(u32)]
pub(crate) enum Cursor {
    Arrow,
    Cross,
    Hand,
    Text,
    Move,
    Horizontal,
    Vertical,
    DownRight,
    UpRight,
}

#[cfg(windows)]
impl Cursor {
    pub(crate) fn windows(self) -> windows::core::PCWSTR {
        use windows::Win32::UI::WindowsAndMessaging::{
            IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE,
        };

        match self {
            Self::Arrow => IDC_ARROW,
            Self::Cross => IDC_CROSS,
            Self::Hand => IDC_HAND,
            Self::Text => IDC_IBEAM,
            Self::Move => IDC_SIZEALL,
            Self::Horizontal => IDC_SIZEWE,
            Self::Vertical => IDC_SIZENS,
            Self::DownRight => IDC_SIZENWSE,
            Self::UpRight => IDC_SIZENESW,
        }
    }
}

#[cfg(windows)]
pub(super) fn double_click_time() -> Duration {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    Duration::from_millis(unsafe { GetDoubleClickTime() }.into())
}

#[cfg(target_os = "macos")]
pub(super) fn double_click_time() -> Duration {
    glint_shell::macos::graphics::double_click_time()
}

pub(super) fn ring(outer: Rect, inner: Rect) -> [Rect; 4] {
    let rect = |x, y, right, bottom| Rect { x, y, w: right - x, h: bottom - y };
    [
        rect(outer.x, outer.y, outer.right(), inner.y),
        rect(outer.x, inner.bottom(), outer.right(), outer.bottom()),
        rect(outer.x, inner.y, inner.x, inner.bottom()),
        rect(inner.right(), inner.y, outer.right(), inner.bottom()),
    ]
}

#[cfg(all(windows, not(test)))]
pub(super) fn read_picture() -> Option<Image> {
    glint_shell::paste::read_image()
}

#[cfg(all(windows, not(test)))]
pub(super) fn read_text() -> Option<String> {
    glint_shell::paste::read_text()
}

#[cfg(all(windows, not(test)))]
pub(super) fn copy_text(text: &str) -> Result<(), String> {
    glint_shell::clipboard::copy_text(None, text)
}

#[cfg(all(target_os = "macos", not(test)))]
pub(super) use glint_shell::macos::graphics::{copy_text, read_picture, read_text};

#[cfg(windows)]
pub(super) fn copy_area(out: &mut Surface, src: &Surface, at: (i32, i32), from: Rect) {
    use windows::Win32::Graphics::Gdi::{BitBlt, GdiFlush, SRCCOPY};
    unsafe {
        let _ = BitBlt(out.dc, at.0, at.1, from.w, from.h, Some(src.dc), from.x, from.y, SRCCOPY);
        let _ = GdiFlush();
    }
}

#[cfg(windows)]
pub(super) fn draw_area(
    painter: &Painter, out: &mut Surface, rect: Rect, draw: impl FnOnce(&Canvas),
) -> Result<(), String> {
    use glint_media::rect::WinRect;
    use windows::Win32::Graphics::Gdi::GdiFlush;
    painter.draw_on(out.dc, rect.to_win(), draw)?;
    unsafe { let _ = GdiFlush(); }
    Ok(())
}

#[cfg(unix)]
pub(super) use graphics::{copy_area, draw_area};
