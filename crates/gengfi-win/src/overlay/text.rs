//! Text rasterisation. On Windows, GDI draws white anti-aliased text into an
//! offscreen 32-bpp DIB (a memory DC, no window); the green channel is then used
//! as coverage to blend the requested color into the premultiplied canvas. GDI
//! never writes a usable alpha channel, hence the mask detour. Elsewhere text
//! is skipped.

use super::raster::{Pixmap, Rect, Rgba};

/// Horizontal alignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Align {
    Left,
    Right,
}

/// Text style.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct TextStyle {
    pub px: f32,
    pub bold: bool,
    pub color: Rgba,
    pub align: Align,
}

#[cfg(windows)]
pub(crate) use imp::Dib;
pub(crate) use imp::TextRenderer;

#[cfg(windows)]
mod imp {
    use super::{Align, Pixmap, Rect, TextStyle};
    use crate::util::wide;
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::*;

    /// A memory DC with a selected top-down 32-bpp DIB section.
    pub(crate) struct Dib {
        pub dc: HDC,
        bmp: HBITMAP,
        old: HGDIOBJ,
        bits: *mut u8,
        pub w: usize,
        pub h: usize,
    }

    impl Dib {
        /// Creates a `w` x `h` DIB (no window involved). `None` on GDI failure.
        pub(crate) fn new(w: usize, h: usize) -> Option<Dib> {
            let (w, h) = (w.max(1), h.max(1));
            // SAFETY: standard GDI object creation; every object is released in Drop.
            unsafe {
                let dc = CreateCompatibleDC(std::ptr::null_mut());
                if dc.is_null() {
                    return None;
                }
                let mut bmi: BITMAPINFO = std::mem::zeroed();
                bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
                bmi.bmiHeader.biWidth = w as i32;
                bmi.bmiHeader.biHeight = -(h as i32); // top-down
                bmi.bmiHeader.biPlanes = 1;
                bmi.bmiHeader.biBitCount = 32;
                bmi.bmiHeader.biCompression = BI_RGB;
                let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
                let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
                if bmp.is_null() || bits.is_null() {
                    DeleteDC(dc);
                    return None;
                }
                let old = SelectObject(dc, bmp);
                Some(Dib { dc, bmp, old, bits: bits.cast(), w, h })
            }
        }

        /// The pixels (BGRA, top-down). Call `GdiFlush` first if GDI drew into it.
        pub(crate) fn pixels_mut(&mut self) -> &mut [u8] {
            // SAFETY: the DIB section owns w*h*4 bytes that live as long as `self`.
            unsafe { std::slice::from_raw_parts_mut(self.bits, self.w * self.h * 4) }
        }
    }

    impl Drop for Dib {
        fn drop(&mut self) {
            // SAFETY: objects created in `new`, deselected before deletion.
            unsafe {
                SelectObject(self.dc, self.old);
                DeleteObject(self.bmp);
                DeleteDC(self.dc);
            }
        }
    }

    /// GDI text renderer with a reusable mask DIB and a small font cache.
    pub(crate) struct TextRenderer {
        mask: Option<Dib>,
        fonts: Vec<((i32, bool), HFONT)>,
    }

    impl TextRenderer {
        pub(crate) fn new() -> Self {
            Self { mask: None, fonts: Vec::new() }
        }

        fn font(&mut self, px: i32, bold: bool) -> HFONT {
            if let Some((_, f)) = self.fonts.iter().find(|(k, _)| *k == (px, bold)) {
                return *f;
            }
            let face = wide(if bold { "Segoe UI Semibold" } else { "Segoe UI" });
            // SAFETY: valid NUL-terminated face name; the font is deleted in Drop.
            let font = unsafe {
                CreateFontW(
                    -px,
                    0,
                    0,
                    0,
                    if bold { FW_SEMIBOLD as i32 } else { FW_NORMAL as i32 },
                    0,
                    0,
                    0,
                    u32::from(DEFAULT_CHARSET),
                    u32::from(OUT_DEFAULT_PRECIS),
                    u32::from(CLIP_DEFAULT_PRECIS),
                    u32::from(ANTIALIASED_QUALITY),
                    u32::from(DEFAULT_PITCH | FF_DONTCARE),
                    face.as_ptr(),
                )
            };
            // Bounded cache: a handful of sizes are used at once.
            if self.fonts.len() >= 8 {
                let (_, old) = self.fonts.remove(0);
                // SAFETY: the font is not selected anywhere (selection is restored after each draw).
                unsafe {
                    DeleteObject(old);
                }
            }
            self.fonts.push(((px, bold), font));
            font
        }

        /// Draws single-line `text` (ellipsised) vertically centred in `rect`.
        pub(crate) fn draw(&mut self, pix: &mut Pixmap, text: &str, rect: Rect, style: TextStyle) {
            if text.is_empty() || rect.w < 1.0 || rect.h < 1.0 || style.color.a == 0 {
                return;
            }
            let need_new = self.mask.as_ref().is_none_or(|m| m.w < pix.w || m.h < pix.h);
            if need_new {
                self.mask = Dib::new(pix.w, pix.h);
            }
            let font = self.font(style.px.round().max(6.0) as i32, style.bold);
            let Some(mask) = self.mask.as_mut() else { return };
            let x0 = rect.x.floor().max(0.0) as usize;
            let y0 = rect.y.floor().max(0.0) as usize;
            let x1 = ((rect.x + rect.w).ceil() as usize).min(pix.w);
            let y1 = ((rect.y + rect.h).ceil() as usize).min(pix.h);
            if x0 >= x1 || y0 >= y1 {
                return;
            }
            let mw = mask.w;
            {
                let px = mask.pixels_mut();
                for y in y0..y1 {
                    px[(y * mw + x0) * 4..(y * mw + x1) * 4].fill(0);
                }
            }
            let mut r = RECT { left: x0 as i32, top: y0 as i32, right: x1 as i32, bottom: y1 as i32 };
            let align = match style.align {
                Align::Left => DT_LEFT,
                Align::Right => DT_RIGHT,
            };
            let w: Vec<u16> = text.encode_utf16().collect();
            // SAFETY: the DC and font are valid; `w` holds `w.len()` UTF-16 units.
            unsafe {
                let old_font = SelectObject(mask.dc, font);
                SetTextColor(mask.dc, 0x00FF_FFFF);
                SetBkMode(mask.dc, TRANSPARENT as i32);
                DrawTextW(
                    mask.dc,
                    w.as_ptr(),
                    w.len() as i32,
                    &mut r,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX | align,
                );
                SelectObject(mask.dc, old_font);
                GdiFlush();
            }
            let px = mask.pixels_mut();
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y * mw + x) * 4;
                    let cov = f32::from(px[i + 1].max(px[i]).max(px[i + 2])) / 255.0;
                    if cov > 0.0 {
                        pix.blend(x, y, style.color, cov);
                    }
                }
            }
        }
    }

    impl Drop for TextRenderer {
        fn drop(&mut self) {
            for (_, f) in self.fonts.drain(..) {
                // SAFETY: fonts created by us, not selected anywhere.
                unsafe {
                    DeleteObject(f);
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{Pixmap, Rect, TextStyle};

    /// Portable stub: text is not rendered.
    pub(crate) struct TextRenderer;

    impl TextRenderer {
        pub(crate) fn new() -> Self {
            TextRenderer
        }
        pub(crate) fn draw(&mut self, _pix: &mut Pixmap, _text: &str, _rect: Rect, _style: TextStyle) {}
    }
}
