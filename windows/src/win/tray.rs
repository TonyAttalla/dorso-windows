//! Notification-area (system tray) icon: the Windows stand-in for Dorso's
//! menu bar item.

use super::copy_to_buf;
use crate::art::{self, Glyph};
use std::collections::HashMap;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{CreateBitmap, CreateDIBSection, DeleteObject, GetDC, ReleaseDC};
use windows::Win32::Graphics::Gdi::{BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_WARNING,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO};

pub const WM_APP_TRAY: u32 = 0x8000 + 2; // WM_APP + 2
const TRAY_ID: u32 = 1;

pub struct Tray {
    hwnd: HWND,
    icons: HashMap<Glyph, HICON>,
    glyph: Glyph,
    tip: String,
}

pub fn make_icon(g: Glyph, size: usize) -> Option<HICON> {
    let px = art::render(g, size);
    unsafe {
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let dc = GetDC(None);
        let color = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, None, 0);
        ReleaseDC(None, dc);
        let color = color.ok()?;
        if bits.is_null() {
            let _ = DeleteObject(color);
            return None;
        }
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color);
        let _ = DeleteObject(mask);
        icon
    }
}

impl Tray {
    pub fn new(hwnd: HWND, glyph: Glyph, tip: &str) -> Tray {
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let size = (16 * dpi / 96) as usize;
        let mut icons = HashMap::new();
        for g in [Glyph::Good, Glyph::Bad, Glyph::Away, Glyph::Paused, Glyph::Calibrating] {
            if let Some(i) = make_icon(g, size) {
                icons.insert(g, i);
            }
        }
        let mut t = Tray { hwnd, icons, glyph, tip: tip.to_string() };
        t.add();
        t
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            ..Default::default()
        };
        d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        d
    }

    /// (Re)adds the icon, e.g. after Explorer restarts.
    pub fn add(&mut self) {
        let mut d = self.data();
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = WM_APP_TRAY;
        d.hIcon = self.icons.get(&self.glyph).copied().unwrap_or_default();
        copy_to_buf(&mut d.szTip, &self.tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &d);
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
    }

    pub fn set(&mut self, glyph: Glyph, tip: &str) {
        if glyph == self.glyph && tip == self.tip {
            return;
        }
        self.glyph = glyph;
        self.tip = tip.to_string();
        let mut d = self.data();
        d.uFlags = NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.hIcon = self.icons.get(&glyph).copied().unwrap_or_default();
        copy_to_buf(&mut d.szTip, tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    /// Shows a Windows notification from the tray icon.
    pub fn notify(&self, title: &str, text: &str, warning: bool) {
        let mut d = self.data();
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO };
        copy_to_buf(&mut d.szInfoTitle, title);
        copy_to_buf(&mut d.szInfo, text);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }
}

impl Tray {
    pub fn remove(&mut self) {
        let d = self.data();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        unsafe {
            for (_, i) in self.icons.drain() {
                let _ = DestroyIcon(i);
            }
        }
    }
}
