//! Full-screen, click-through warning layers, one per monitor.
//!
//! Blur works like this: the overlay window is excluded from screen capture
//! (`WDA_EXCLUDEFROMCAPTURE`), so it can grab the screen *underneath itself*,
//! shrink it 8× (GDI halftone averaging), box-blur the small copy, scale it
//! back up bilinearly and show it with `UpdateLayeredWindow`. Only documented
//! APIs are used. The blurred copy refreshes ~15 times a second while shown,
//! so it costs nothing while you sit up straight.

use crate::config::WarningStyle;
use crate::engine::blur_opacity;
use crate::pixels;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, SIZE, TRUE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC,
    ReleaseDC, SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt, AC_SRC_ALPHA, AC_SRC_OVER,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HALFTONE, HBITMAP, HDC, HGDIOBJ,
    HMONITOR, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SetWindowDisplayAffinity, SetWindowPos,
    ShowWindow, UpdateLayeredWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SW_HIDE, ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const SCALE: i32 = 8;
const DIM_FALLBACK: (u8, u8, u8) = (0x1E, 0x1F, 0x24);

#[derive(Clone, Copy, PartialEq)]
enum Content {
    Empty,
    Blur,
    Glow((u8, u8, u8)),
    Solid((u8, u8, u8)),
}

struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Dib {
    fn new(w: i32, h: i32) -> Option<Dib> {
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(screen);
            ReleaseDC(None, screen);
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            if bits.is_null() {
                let _ = DeleteObject(bmp);
                let _ = DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp);
            Some(Dib { dc, bmp, old, bits: bits as *mut u8, w, h })
        }
    }

    fn pixels(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp);
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Overlay {
    hwnd: HWND,
    rect: RECT,
    full: Option<Dib>,
    small: Option<Dib>,
    tmp: Vec<u8>,
    content: Content,
    visible: bool,
    last_capture: Option<Instant>,
    /// Alpha last sent to the window; None forces the next present.
    shown_alpha: Option<u8>,
}

impl Overlay {
    fn w(&self) -> i32 {
        self.rect.right - self.rect.left
    }
    fn h(&self) -> i32 {
        self.rect.bottom - self.rect.top
    }

    fn ensure_buffers(&mut self) -> bool {
        if self.full.is_none() {
            self.full = Dib::new(self.w(), self.h());
        }
        self.full.is_some()
    }

    fn release_buffers(&mut self) {
        self.full = None;
        self.small = None;
        self.tmp = Vec::new();
        self.content = Content::Empty;
    }

    fn capture_blur(&mut self, level: f64) -> bool {
        let (w, h) = (self.w(), self.h());
        let (sw, sh) = ((w + SCALE - 1) / SCALE, (h + SCALE - 1) / SCALE);
        if self.small.is_none() {
            self.small = Dib::new(sw, sh);
        }
        let Some(small) = self.small.as_mut() else { return false };
        unsafe {
            let screen = GetDC(None);
            SetStretchBltMode(small.dc, HALFTONE);
            let _ = SetBrushOrgEx(small.dc, 0, 0, None);
            let ok = StretchBlt(small.dc, 0, 0, sw, sh, screen, self.rect.left, self.rect.top, w, h, SRCCOPY);
            ReleaseDC(None, screen);
            let _ = GdiFlush();
            if !ok.as_bool() {
                return false;
            }
        }
        let radius = 1 + (level * 5.0).round() as usize;
        pixels::box_blur(small.pixels(), sw as usize, sh as usize, radius, 3, &mut self.tmp);
        let small_px: &[u8] = unsafe { std::slice::from_raw_parts(small.bits, (sw * sh * 4) as usize) };
        let Some(full) = self.full.as_mut() else { return false };
        pixels::resize_bilinear(small_px, sw as usize, sh as usize, full.pixels(), w as usize, h as usize);
        true
    }

    /// Pushes the bitmap to the screen. Skipped when neither the pixels
    /// (`dirty`) nor the opacity changed, so a steady overlay costs nothing.
    fn present(&mut self, alpha: f64, per_pixel: bool, dirty: bool) {
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        if !dirty && self.visible && self.shown_alpha == Some(a) {
            return;
        }
        self.shown_alpha = Some(a);
        let Some(full) = self.full.as_ref() else { return };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: a,
            AlphaFormat: if per_pixel { AC_SRC_ALPHA as u8 } else { 0 },
        };
        let pos = POINT { x: self.rect.left, y: self.rect.top };
        let size = SIZE { cx: self.w(), cy: self.h() };
        let src = POINT { x: 0, y: 0 };
        unsafe {
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&pos),
                Some(&size),
                full.dc,
                Some(&src),
                windows::Win32::Foundation::COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            if !self.visible {
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                self.visible = true;
            }
        }
    }

    fn hide(&mut self) {
        if self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
        }
        self.shown_alpha = None;
        // Free the (large) bitmaps while nothing is shown.
        self.release_buffers();
        self.last_capture = None;
    }
}

pub struct Overlays {
    list: Vec<Overlay>,
    /// False if this Windows build can't exclude windows from capture
    /// (older than 10 2004); we dim instead of blurring then.
    pub blur_supported: bool,
}

unsafe extern "system" fn overlay_proc(
    hwnd: HWND,
    msg: u32,
    wp: windows::Win32::Foundation::WPARAM,
    lp: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn collect_monitor(_m: HMONITOR, _dc: HDC, rect: *mut RECT, data: LPARAM) -> BOOL {
    let v = &mut *(data.0 as *mut Vec<RECT>);
    v.push(*rect);
    TRUE
}

pub fn monitor_rects() -> Vec<RECT> {
    let mut rects: Vec<RECT> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect_monitor), LPARAM(&mut rects as *mut _ as isize));
    }
    rects
}

impl Overlays {
    pub fn new() -> Overlays {
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(overlay_proc),
                hInstance: hinst.into(),
                lpszClassName: w!("DorsoOverlay"),
                ..Default::default()
            };
            RegisterClassW(&wc);
        }
        let mut o = Overlays { list: Vec::new(), blur_supported: true };
        o.rebuild();
        o
    }

    pub fn rebuild(&mut self) {
        self.destroy();
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        for rect in monitor_rects() {
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("DorsoOverlay"),
                    w!("Dorso"),
                    WS_POPUP,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    None,
                    None,
                    hinst,
                    None,
                )
            };
            let Ok(hwnd) = hwnd else { continue };
            if unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_err() {
                if self.blur_supported {
                    super::log("WDA_EXCLUDEFROMCAPTURE unavailable; blur falls back to dimming");
                }
                self.blur_supported = false;
            }
            self.list.push(Overlay {
                hwnd,
                rect,
                full: None,
                small: None,
                tmp: Vec::new(),
                content: Content::Empty,
                visible: false,
                last_capture: None,
                shown_alpha: None,
            });
        }
    }

    fn destroy(&mut self) {
        for o in self.list.drain(..) {
            unsafe {
                let _ = DestroyWindow(o.hwnd);
            }
        }
    }

    /// Draws the current state. `blur` and `tint` are ramp levels (0...1);
    /// blur wins when both are non-zero.
    pub fn render(&mut self, blur: f64, tint: f64, style: WarningStyle, color: (u8, u8, u8)) {
        let blur_ok = self.blur_supported;
        for o in &mut self.list {
            let pixels_count = (o.w() as i64) * (o.h() as i64);
            // Bigger screens refresh their blurred copy less often.
            let refresh =
                if pixels_count > 4_000_000 { Duration::from_millis(125) } else { Duration::from_millis(66) };
            if blur > 0.0 {
                if !o.ensure_buffers() {
                    continue;
                }
                if blur_ok {
                    let stale = o.content != Content::Blur
                        || o.last_capture.map(|t| t.elapsed() >= refresh).unwrap_or(true);
                    let mut dirty = false;
                    if stale {
                        if o.capture_blur(blur) {
                            o.content = Content::Blur;
                            dirty = true;
                        }
                        o.last_capture = Some(Instant::now());
                    }
                    if o.content == Content::Blur {
                        o.present(blur_opacity(blur), false, dirty);
                    }
                } else {
                    let dirty = o.content != Content::Solid(DIM_FALLBACK);
                    if dirty {
                        if let Some(f) = o.full.as_mut() {
                            pixels::fill_solid(f.pixels(), DIM_FALLBACK);
                        }
                        o.content = Content::Solid(DIM_FALLBACK);
                    }
                    o.present(blur_opacity(blur) * 0.85, false, dirty);
                }
            } else if tint > 0.0 && matches!(style, WarningStyle::Glow | WarningStyle::Solid) {
                if !o.ensure_buffers() {
                    continue;
                }
                let (w, h) = (o.w() as usize, o.h() as usize);
                match style {
                    WarningStyle::Glow => {
                        let dirty = o.content != Content::Glow(color);
                        if dirty {
                            if let Some(f) = o.full.as_mut() {
                                pixels::fill_glow(f.pixels(), w, h, color);
                            }
                            o.content = Content::Glow(color);
                        }
                        o.present(tint, true, dirty);
                    }
                    _ => {
                        let dirty = o.content != Content::Solid(color);
                        if dirty {
                            if let Some(f) = o.full.as_mut() {
                                pixels::fill_solid(f.pixels(), color);
                            }
                            o.content = Content::Solid(color);
                        }
                        o.present(tint * 0.95, false, dirty);
                    }
                }
            } else {
                o.hide();
            }
        }
    }
}

impl Drop for Overlays {
    fn drop(&mut self) {
        self.destroy();
    }
}
