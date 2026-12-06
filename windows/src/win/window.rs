//! The small status window behind Dorso's taskbar button (the Windows take on
//! Dorso's "Show in Dock"). It normally sits minimized, so the taskbar always
//! shows that Dorso is running and, through its icon, how your posture is.

use super::tray::make_icon;
use super::wide;
use crate::art::Glyph;
use std::collections::HashMap;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, DrawTextW, GetSysColor, InvalidateRect, SelectObject, SetBkMode, SetTextColor,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_GRAYTEXT, COLOR_WINDOWTEXT, DEFAULT_CHARSET, DEFAULT_PITCH,
    DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_WORDBREAK, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HDC,
    HFONT, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DestroyIcon, DrawIconEx, GetWindowLongW, SendMessageW, SetWindowPos,
    SetWindowTextW, ShowWindow, BS_PUSHBUTTON, DI_NORMAL, GWL_EXSTYLE, GWL_STYLE, HICON, HMENU, ICON_BIG,
    ICON_SMALL, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_HIDE, SW_SHOWMINNOACTIVE, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_SETFONT, WM_SETICON, WS_CHILD, WS_TABSTOP, WS_VISIBLE,
};

pub const BTN_TOGGLE: u32 = 400;
pub const BTN_CALIBRATE: u32 = 401;
pub const BTN_MENU: u32 = 402;

const CLIENT_W: f32 = 440.0;
const CLIENT_H: f32 = 196.0;
const PAD: f32 = 22.0;
const ICON: f32 = 56.0;
const BTN_W: f32 = 122.0;
const BTN_H: f32 = 32.0;
const BTN_GAP: f32 = 10.0;

pub struct StatusWindow {
    hwnd: HWND,
    toggle: HWND,
    scale: f32,
    icons: HashMap<(Glyph, i32), HICON>,
    fonts: [HFONT; 3], // title, body, ui
    shown: Option<(Glyph, String, String, String)>,
}

unsafe fn font(px: i32, bold: bool) -> HFONT {
    CreateFontW(
        -px,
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

impl StatusWindow {
    pub fn new(hwnd: HWND) -> StatusWindow {
        let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
        let px = |v: f32| (v * scale).round() as i32;
        let fonts = unsafe { [font(px(20.0), true), font(px(14.0), false), font(px(13.0), false)] };

        // Size the window so its client area is exactly our layout.
        unsafe {
            let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
            let ex = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
            let mut rc = RECT { left: 0, top: 0, right: px(CLIENT_W), bottom: px(CLIENT_H) };
            let _ = AdjustWindowRectEx(&mut rc, style, false, ex);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                rc.right - rc.left,
                rc.bottom - rc.top,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }

        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let y = px(CLIENT_H - PAD - BTN_H);
        let mut buttons = Vec::new();
        for (i, (id, text)) in
            [(BTN_TOGGLE, "Turn off"), (BTN_CALIBRATE, "Recalibrate"), (BTN_MENU, "Settings...")]
                .into_iter()
                .enumerate()
        {
            let label = wide(text);
            let x = px(PAD + i as f32 * (BTN_W + BTN_GAP));
            let b = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("BUTTON"),
                    windows::core::PCWSTR(label.as_ptr()),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                    x,
                    y,
                    px(BTN_W),
                    px(BTN_H),
                    hwnd,
                    HMENU(id as usize as _),
                    hinst,
                    None,
                )
            }
            .unwrap_or_default();
            unsafe {
                SendMessageW(b, WM_SETFONT, WPARAM(fonts[2].0 as usize), LPARAM(1));
            }
            buttons.push(b);
        }

        StatusWindow { hwnd, toggle: buttons[0], scale, icons: HashMap::new(), fonts, shown: None }
    }

    fn icon(&mut self, g: Glyph, size: i32) -> HICON {
        *self.icons.entry((g, size)).or_insert_with(|| make_icon(g, size as usize).unwrap_or_default())
    }

    /// Shows the taskbar button (minimized window) or hides it entirely.
    pub fn set_in_taskbar(&self, on: bool) {
        unsafe {
            let _ = ShowWindow(self.hwnd, if on { SW_SHOWMINNOACTIVE } else { SW_HIDE });
        }
    }

    /// Updates title, taskbar icon, button label and text if anything changed.
    /// `toggle_label` is the first button's text ("Turn off", "Turn on", "Resume now").
    pub fn update(&mut self, glyph: Glyph, title: &str, detail: &str, toggle_label: &str) {
        let next = (glyph, title.to_string(), detail.to_string(), toggle_label.to_string());
        if self.shown.as_ref() == Some(&next) {
            return;
        }
        let glyph_changed = self.shown.as_ref().map(|s| s.0 != glyph).unwrap_or(true);
        self.shown = Some(next);
        unsafe {
            let caption = wide(&format!("Dorso: {title}"));
            let _ = SetWindowTextW(self.hwnd, windows::core::PCWSTR(caption.as_ptr()));
            let label = wide(toggle_label);
            let _ = SetWindowTextW(self.toggle, windows::core::PCWSTR(label.as_ptr()));
            if glyph_changed {
                let small = self.icon(glyph, (16.0 * self.scale).round() as i32);
                let big = self.icon(glyph, (32.0 * self.scale).round() as i32);
                SendMessageW(self.hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(small.0 as isize));
                SendMessageW(self.hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(big.0 as isize));
            }
            let _ = InvalidateRect(self.hwnd, None, true);
        }
    }

    pub fn paint(&mut self, hdc: HDC) {
        let Some((glyph, title, detail, _)) = self.shown.clone() else { return };
        let s = self.scale;
        let px = |v: f32| (v * s).round() as i32;
        let icon = self.icon(glyph, px(ICON));
        unsafe {
            let _ = DrawIconEx(hdc, px(PAD), px(PAD), icon, px(ICON), px(ICON), 0, None, DI_NORMAL);
            SetBkMode(hdc, TRANSPARENT);
            let left = px(PAD + ICON + 16.0);
            let right = px(CLIENT_W - PAD);
            draw(
                hdc,
                self.fonts[0],
                GetSysColor(COLOR_WINDOWTEXT),
                &title,
                left,
                px(PAD),
                right,
                px(PAD + 30.0),
                true,
            );
            draw(
                hdc,
                self.fonts[1],
                GetSysColor(COLOR_WINDOWTEXT),
                &detail,
                left,
                px(PAD + 34.0),
                right,
                px(PAD + 96.0),
                false,
            );
            draw(
                hdc,
                self.fonts[2],
                GetSysColor(COLOR_GRAYTEXT),
                "Closing this window keeps Dorso running. Quit from Settings.",
                px(PAD),
                px(CLIENT_H - PAD - BTN_H - 30.0),
                right,
                px(CLIENT_H - PAD - BTN_H - 6.0),
                true,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw(hdc: HDC, f: HFONT, color: u32, s: &str, l: i32, t: i32, r: i32, b: i32, single: bool) {
    let old = SelectObject(hdc, f);
    SetTextColor(hdc, COLORREF(color));
    let mut buf: Vec<u16> = s.encode_utf16().collect();
    let mut rc = RECT { left: l, top: t, right: r, bottom: b };
    let flags = if single { DT_SINGLELINE | DT_END_ELLIPSIS } else { DT_WORDBREAK | DT_END_ELLIPSIS };
    DrawTextW(hdc, &mut buf, &mut rc, flags | DT_NOPREFIX);
    SelectObject(hdc, old);
}

impl Drop for StatusWindow {
    fn drop(&mut self) {
        unsafe {
            for (_, i) in self.icons.drain() {
                let _ = DestroyIcon(i);
            }
            for f in self.fonts {
                let _ = DeleteObject(f);
            }
        }
    }
}
