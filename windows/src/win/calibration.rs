//! Full-screen calibration: like Dorso, you sit up straight and look at a ring
//! in each corner of every screen, pressing Space (or clicking) at each one.

use crate::engine::Sample;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush, DeleteDC,
    DeleteObject, DrawTextW, Ellipse, FillRect, GetStockObject, InvalidateRect, SelectObject, SetBkMode,
    SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER,
    DT_NOPREFIX, DT_WORDBREAK, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HDC, HFONT, NULL_BRUSH,
    OUT_DEFAULT_PRECIS, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetClientRect, LoadCursorW, RegisterClassW, SetForegroundWindow,
    SetLayeredWindowAttributes, ShowWindow, IDC_ARROW, LWA_ALPHA, SW_SHOW, WNDCLASSW, WNDPROC, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

impl Corner {
    fn name(self) -> &'static str {
        match self {
            Corner::TopLeft => "top-left",
            Corner::TopRight => "top-right",
            Corner::BottomRight => "bottom-right",
            Corner::BottomLeft => "bottom-left",
        }
    }
}

pub struct Step {
    monitor: usize,
    corner: Corner,
}

pub struct CameraLine {
    pub text: String,
    pub ok: bool,
}

pub struct CalibrationUi {
    windows: Vec<HWND>,
    steps: Vec<Step>,
    pub step: usize,
    pub samples: Vec<Sample>,
    flash: Option<(String, Instant)>,
}

const BG: COLORREF = rgb(0x14, 0x1C, 0x30);
const RING: COLORREF = rgb(0x3F, 0xD0, 0xE8);
const TEXT: COLORREF = rgb(0xF2, 0xF4, 0xF8);
const MUTED: COLORREF = rgb(0x9A, 0xA6, 0xBC);
const OK: COLORREF = rgb(0x4C, 0xD9, 0x8A);
const WARN: COLORREF = rgb(0xFF, 0xB0, 0x4A);

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

pub fn register_class(proc: WNDPROC) {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: proc,
            hInstance: hinst.into(),
            lpszClassName: w!("DorsoCalibration"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
    }
}

impl CalibrationUi {
    pub fn open(monitors: &[RECT]) -> CalibrationUi {
        let mut steps = Vec::new();
        for m in 0..monitors.len().max(1) {
            for corner in [Corner::TopLeft, Corner::TopRight, Corner::BottomRight, Corner::BottomLeft] {
                steps.push(Step { monitor: m, corner });
            }
        }
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let mut windows = Vec::new();
        for r in monitors {
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW,
                    w!("DorsoCalibration"),
                    w!("Dorso calibration"),
                    WS_POPUP,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    None,
                    None,
                    hinst,
                    None,
                )
            };
            if let Ok(h) = hwnd {
                unsafe {
                    let _ = SetLayeredWindowAttributes(h, COLORREF(0), 238, LWA_ALPHA);
                    let _ = ShowWindow(h, SW_SHOW);
                }
                windows.push(h);
            }
        }
        if let Some(&first) = windows.first() {
            unsafe {
                let _ = SetForegroundWindow(first);
                let _ = SetFocus(first);
            }
        }
        CalibrationUi { windows, steps, step: 0, samples: Vec::new(), flash: None }
    }

    pub fn owns(&self, hwnd: HWND) -> bool {
        self.windows.contains(&hwnd)
    }

    pub fn is_done(&self) -> bool {
        self.step >= self.steps.len()
    }

    pub fn flash(&mut self, msg: &str) {
        self.flash = Some((msg.to_string(), Instant::now()));
        self.invalidate();
    }

    pub fn invalidate(&self) {
        for &h in &self.windows {
            unsafe {
                let _ = InvalidateRect(h, None, false);
            }
        }
    }

    pub fn paint(&self, hwnd: HWND, hdc: HDC, camera: &CameraLine) {
        let Some(index) = self.windows.iter().position(|&h| h == hwnd) else { return };
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
            let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
            let px = |v: f32| (v * scale).round() as i32;

            let mem = CreateCompatibleDC(hdc);
            let bmp = CreateCompatibleBitmap(hdc, w, h);
            let old_bmp = SelectObject(mem, bmp);

            let bg = CreateSolidBrush(BG);
            FillRect(mem, &rc, bg);
            let _ = DeleteObject(bg);
            SetBkMode(mem, TRANSPARENT);

            let title_font = font(px(34.0), true);
            let body_font = font(px(20.0), false);
            let small_font = font(px(16.0), false);

            let current = self.steps.get(self.step);
            let here = current.map(|s| s.monitor == index).unwrap_or(false);
            let mut y = h / 2 - px(150.0);

            if here {
                let step = current.unwrap();
                // Target ring in the corner.
                let margin = px(110.0);
                let (cx, cy) = match step.corner {
                    Corner::TopLeft => (margin, margin),
                    Corner::TopRight => (w - margin, margin),
                    Corner::BottomRight => (w - margin, h - margin),
                    Corner::BottomLeft => (margin, h - margin),
                };
                let pen = CreatePen(PS_SOLID, px(6.0), RING);
                let old_pen = SelectObject(mem, pen);
                let old_brush = SelectObject(mem, GetStockObject(NULL_BRUSH));
                let r = px(38.0);
                let _ = Ellipse(mem, cx - r, cy - r, cx + r, cy + r);
                SelectObject(mem, old_brush);
                let dot = CreateSolidBrush(RING);
                let old_brush = SelectObject(mem, dot);
                let d = px(9.0);
                let _ = Ellipse(mem, cx - d, cy - d, cx + d, cy + d);
                SelectObject(mem, old_brush);
                SelectObject(mem, old_pen);
                let _ = DeleteObject(dot);
                let _ = DeleteObject(pen);

                text(mem, title_font, TEXT, "Calibrating Dorso", w, &mut y, px(56.0));
                text(
                    mem,
                    body_font,
                    TEXT,
                    "Sit up straight, the way you want to sit while you work.",
                    w,
                    &mut y,
                    px(34.0),
                );
                text(
                    mem,
                    body_font,
                    TEXT,
                    &format!(
                        "Look at the ring in the {} corner, then press Space or click.",
                        step.corner.name()
                    ),
                    w,
                    &mut y,
                    px(48.0),
                );
                text(
                    mem,
                    small_font,
                    MUTED,
                    &format!("Step {} of {}", self.step + 1, self.steps.len()),
                    w,
                    &mut y,
                    px(36.0),
                );
                text(mem, small_font, if camera.ok { OK } else { WARN }, &camera.text, w, &mut y, px(30.0));
                if let Some((msg, at)) = &self.flash {
                    if at.elapsed() < Duration::from_secs(4) {
                        text(mem, small_font, WARN, msg, w, &mut y, px(30.0));
                    }
                }
                let mut yb = h - px(70.0);
                text(mem, small_font, MUTED, "Esc to cancel", w, &mut yb, 0);
            } else {
                text(mem, title_font, TEXT, "Calibrating Dorso", w, &mut y, px(56.0));
                text(mem, body_font, MUTED, "Look at the ring on your other screen.", w, &mut y, 0);
            }

            let _ = DeleteObject(title_font);
            let _ = DeleteObject(body_font);
            let _ = DeleteObject(small_font);

            let _ = BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old_bmp);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mem);
        }
    }
}

impl Drop for CalibrationUi {
    fn drop(&mut self) {
        for h in self.windows.drain(..) {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
    }
}

unsafe fn font(height: i32, bold: bool) -> HFONT {
    CreateFontW(
        -height,
        0,
        0,
        0,
        if bold { FW_SEMIBOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
        w!("Segoe UI"),
    )
}

/// Draws one centred, word-wrapped line block and advances `y`.
unsafe fn text(dc: HDC, f: HFONT, color: COLORREF, s: &str, width: i32, y: &mut i32, advance: i32) {
    let old = SelectObject(dc, f);
    SetTextColor(dc, color);
    let mut buf: Vec<u16> = s.encode_utf16().collect();
    let pad = width / 8;
    let mut rc = RECT { left: pad, top: *y, right: width - pad, bottom: *y + advance.max(40) * 2 };
    DrawTextW(dc, &mut buf, &mut rc, DT_CENTER | DT_WORDBREAK | DT_NOPREFIX);
    SelectObject(dc, old);
    *y += advance;
}
