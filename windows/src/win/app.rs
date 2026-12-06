// The thread_local initialisers below are already const; clippy misfires on
// them when std is built from source for cross-compiling.
#![allow(clippy::missing_const_for_thread_local)]

//! The application: a hidden main window that owns the tray icon, receives
//! camera results and system notifications, and drives the overlays.

use super::calibration::{self, CalibrationUi, CameraLine};
use super::camera::{self, CamEvent, CameraInfo, Tracker, WM_APP_CAMERA};
use super::overlay::{monitor_rects, Overlays};
use super::system;
use super::tray::{Tray, WM_APP_TRAY};
use super::window::{StatusWindow, BTN_CALIBRATE, BTN_MENU, BTN_TOGGLE};
use super::{log, pcwstr, wide};
use crate::art::Glyph;
use crate::config::{
    nearest_preset, parse_hotkey, Config, DetectionMode, WarningStyle, DEAD_ZONE_PRESETS, INTENSITY_PRESETS,
    PAUSE_PRESETS, WARNING_DELAY_PRESETS,
};
use crate::engine::{
    create_calibration, median, AwayTracker, Evaluator, Monitor, MonitorConfig, Ramp, Sample,
};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, COLOR_WINDOW, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
    MOD_WIN, VK_ESCAPE, VK_RETURN, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER_ANIM: usize = 1;
const TIMER_SLOW: usize = 2;
const TIMER_DISPLAY: usize = 3;
const TIMER_PREVIEW: usize = 4;
const HOTKEY_ID: i32 = 1;

const ID_STATUS: u32 = 99;
const ID_ENABLED: u32 = 100;
const ID_RECALIBRATE: u32 = 101;
const ID_PREVIEW: u32 = 102;
const ID_OPEN_CONFIG: u32 = 103;
const ID_QUIT: u32 = 104;
const ID_ABOUT: u32 = 105;
const ID_BLUR_AWAY: u32 = 110;
const ID_PAUSE_BATTERY: u32 = 111;
const ID_PAUSE_GO: u32 = 112;
const ID_AUTOSTART: u32 = 113;
const ID_TASKBAR: u32 = 114;
const ID_STYLE: u32 = 200;
const ID_INTENSITY: u32 = 220;
const ID_DEADZONE: u32 = 240;
const ID_MODE: u32 = 260;
const ID_DELAY: u32 = 280;
const ID_CAMERA: u32 = 300; // up to 64 cameras
const ID_PAUSE: u32 = 500;
const ID_RESUME: u32 = 510;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

/// Runs `f` with the app, unless it is already borrowed (re-entrant message
/// during a modal loop), in which case the message is simply skipped.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut guard) => guard.as_mut().map(f),
        Err(_) => None,
    })
}

#[derive(Clone, Debug, PartialEq)]
enum Status {
    Off,
    Paused(&'static str),
    PausedUntil(String),
    NeedsCalibration,
    Calibrating,
    CameraProblem(String),
    Starting,
    Away,
    Slouching,
    Good,
}

impl Status {
    fn label(&self) -> String {
        match self {
            Status::Off => "Off".into(),
            Status::Paused(why) => format!("Paused ({why})"),
            Status::PausedUntil(time) => format!("Paused until {time}"),
            Status::NeedsCalibration => "Needs calibration".into(),
            Status::Calibrating => "Calibrating".into(),
            Status::CameraProblem(_) => "Camera unavailable".into(),
            Status::Starting => "Starting camera".into(),
            Status::Away => "Away".into(),
            Status::Slouching => "Slouching".into(),
            Status::Good => "Good posture".into(),
        }
    }
    fn glyph(&self) -> Glyph {
        match self {
            Status::Good => Glyph::Good,
            Status::Slouching => Glyph::Bad,
            Status::Away => Glyph::Away,
            Status::Calibrating | Status::Starting => Glyph::Calibrating,
            _ => Glyph::Paused,
        }
    }
}

struct App {
    hwnd: HWND,
    cfg: Config,
    cfg_path: PathBuf,
    cfg_mtime: Option<SystemTime>,
    tray: Tray,
    status_win: StatusWindow,
    overlays: Overlays,
    calib: Option<CalibrationUi>,

    tracker: Option<Tracker>,
    next_generation: u64,
    tx: Sender<camera::CamMsg>,
    rx: Receiver<camera::CamMsg>,
    interval_ms: Arc<AtomicU32>,
    cameras: Vec<CameraInfo>,
    camera_live: Option<(String, String)>, // (id, name) once frames flow
    camera_error: Option<String>,
    camera_retry_at: Option<Instant>,
    mismatch_warned: bool,

    evaluator: Evaluator,
    monitor: Monitor,
    away: AwayTracker,
    recent: VecDeque<(Instant, Sample)>,
    last_face: Option<Instant>,
    last_frame: Option<Instant>,

    blur: Ramp,
    tint: Ramp,
    anim_running: bool,
    preview: bool,

    /// Timed pause: when it ends, and that time formatted for display.
    pause_until: Option<(SystemTime, String)>,
    locked: bool,
    suspended: bool,
    on_battery: bool,
    on_the_go: bool,
    last_system_check: Instant,
    hotkey_registered: bool,
    t0: Instant,
}

pub fn run() {
    let Some(_instance) = system::single_instance() else {
        unsafe {
            MessageBoxW(
                None,
                w!("Dorso is already running. Look for its icon in the system tray (you may need to click the ^ arrow)."),
                w!("Dorso"),
                MB_OK | MB_ICONINFORMATION,
            );
        }
        return;
    };
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let hwnd = match create_main_window() {
        Some(h) => h,
        None => {
            log("could not create main window");
            return;
        }
    };
    calibration::register_class(Some(calib_proc));
    TASKBAR_CREATED.with(|c| c.set(unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }));

    let (app, first_run) = App::new(hwnd);
    APP.with(|a| *a.borrow_mut() = Some(app));

    if first_run {
        unsafe {
            MessageBoxW(
                hwnd,
                w!("Dorso watches your posture with your webcam and blurs your screen when you slouch. \
                    Everything stays on this PC.\n\n\
                    First, a quick calibration: sit up straight and look at a ring in each corner of your screens, \
                    pressing Space at each one.\n\n\
                    Dorso lives in the system tray. Click its icon for settings."),
                w!("Welcome to Dorso"),
                MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
            );
        }
        with_app(|a| a.start_calibration());
    } else {
        with_app(|a| a.refresh());
    }

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    APP.with(|a| a.borrow_mut().take());
}

fn create_main_window() -> Option<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let icon = LoadIconW(hinst, PCWSTR_RESOURCE_1).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(main_proc),
            hInstance: hinst.into(),
            lpszClassName: w!("DorsoMain"),
            hIcon: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH((COLOR_WINDOW.0 + 1) as usize as _),
            ..Default::default()
        };
        RegisterClassW(&wc);
        // A small status window. It lives minimized so Dorso has a taskbar
        // button; StatusWindow::new sizes it to its layout.
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("DorsoMain"),
            w!("Dorso"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            400,
            220,
            None,
            None,
            hinst,
            None,
        )
        .ok()
    }
}

/// MAKEINTRESOURCE(1): the app icon embedded by build.rs.
#[allow(clippy::manual_dangling_ptr)]
const PCWSTR_RESOURCE_1: windows::core::PCWSTR = windows::core::PCWSTR(1 as *const u16);

impl App {
    fn new(hwnd: HWND) -> (App, bool) {
        let cfg_path = Config::default_path();
        let mut notice = None;
        let cfg = match Config::load(&cfg_path) {
            Ok(c) => c,
            Err(e) => {
                let backup = cfg_path.with_extension("toml.broken");
                let _ = std::fs::rename(&cfg_path, &backup);
                log(&format!("config error: {e}"));
                notice = Some(format!(
                    "Your settings file had an error and was saved as {}. Using defaults.",
                    backup.display()
                ));
                Config::default()
            }
        };
        let first_run = cfg.calibration.is_none();
        let tray = Tray::new(hwnd, Glyph::Paused, "Dorso");
        let status_win = StatusWindow::new(hwnd);
        let (tx, rx) = channel();
        let mut app = App {
            hwnd,
            cfg,
            cfg_path,
            cfg_mtime: None,
            tray,
            status_win,
            overlays: Overlays::new(),
            calib: None,
            tracker: None,
            next_generation: 1,
            tx,
            rx,
            interval_ms: Arc::new(AtomicU32::new(100)),
            cameras: Vec::new(),
            camera_live: None,
            camera_error: None,
            camera_retry_at: None,
            mismatch_warned: false,
            evaluator: Evaluator::default(),
            monitor: Monitor::default(),
            away: AwayTracker::default(),
            recent: VecDeque::new(),
            last_face: None,
            last_frame: None,
            blur: Ramp::default(),
            tint: Ramp::default(),
            anim_running: false,
            preview: false,
            pause_until: None,
            locked: false,
            suspended: false,
            on_battery: false,
            on_the_go: false,
            last_system_check: Instant::now(),
            hotkey_registered: false,
            t0: Instant::now(),
        };
        if app.cfg_path.exists() {
            app.cfg_mtime = std::fs::metadata(&app.cfg_path).and_then(|m| m.modified()).ok();
        } else {
            app.save_config();
        }
        app.check_system();
        app.register_hotkey(false);
        unsafe {
            let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
            SetTimer(hwnd, TIMER_SLOW, 1000, None);
        }
        app.update_tray();
        app.status_win.set_in_taskbar(app.cfg.show_in_taskbar);
        if let Some(n) = notice {
            app.tray.notify("Dorso settings reset", &n, true);
        }
        (app, first_run)
    }

    fn now(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }

    // ---------- settings ----------

    fn save_config(&mut self) {
        if let Err(e) = self.cfg.save(&self.cfg_path) {
            log(&format!("could not save config: {e}"));
        }
        self.cfg_mtime = std::fs::metadata(&self.cfg_path).and_then(|m| m.modified()).ok();
    }

    fn reload_config_if_changed(&mut self) {
        let mtime = std::fs::metadata(&self.cfg_path).and_then(|m| m.modified()).ok();
        if mtime.is_none() || mtime == self.cfg_mtime {
            return;
        }
        self.cfg_mtime = mtime;
        match Config::load(&self.cfg_path) {
            Ok(new) => {
                let hotkey_changed = new.toggle_hotkey != self.cfg.toggle_hotkey;
                let taskbar_changed = new.show_in_taskbar != self.cfg.show_in_taskbar;
                self.cfg = new;
                if taskbar_changed {
                    self.status_win.set_in_taskbar(self.cfg.show_in_taskbar);
                }
                if hotkey_changed {
                    self.register_hotkey(true);
                }
                self.apply_detection_interval();
                self.refresh();
                log("settings reloaded from file");
            }
            Err(e) => {
                self.tray.notify(
                    "Dorso couldn't read its settings",
                    &format!("{e}\nKeeping the previous settings until the file is fixed."),
                    true,
                );
            }
        }
    }

    fn register_hotkey(&mut self, announce: bool) {
        unsafe {
            if self.hotkey_registered {
                let _ = UnregisterHotKey(self.hwnd, HOTKEY_ID);
                self.hotkey_registered = false;
            }
        }
        let spec = self.cfg.toggle_hotkey.trim().to_string();
        if spec.is_empty() {
            return;
        }
        let Some(hk) = parse_hotkey(&spec) else {
            self.tray.notify("Dorso", &format!("\"{spec}\" isn't a hotkey Dorso understands."), true);
            return;
        };
        let mut mods = MOD_NOREPEAT;
        if hk.ctrl {
            mods |= MOD_CONTROL;
        }
        if hk.alt {
            mods |= MOD_ALT;
        }
        if hk.shift {
            mods |= MOD_SHIFT;
        }
        if hk.win {
            mods |= MOD_WIN;
        }
        let ok = unsafe { RegisterHotKey(self.hwnd, HOTKEY_ID, HOT_KEY_MODIFIERS(mods.0), hk.vk) }.is_ok();
        self.hotkey_registered = ok;
        if !ok {
            log(&format!("hotkey {spec} unavailable"));
            if announce {
                self.tray.notify("Dorso", &format!("{spec} is already used by another app."), true);
            }
        }
    }

    // ---------- state ----------

    fn pause_reason(&self) -> Option<&'static str> {
        if self.locked {
            Some("screen locked")
        } else if self.suspended {
            Some("sleeping")
        } else if self.cfg.pause_on_battery && self.on_battery {
            Some("on battery")
        } else if self.cfg.pause_on_the_go && self.on_the_go {
            Some("laptop screen only")
        } else {
            None
        }
    }

    fn wants_camera(&self) -> bool {
        if self.calib.is_some() {
            return !self.locked && !self.suspended;
        }
        self.cfg.enabled
            && self.pause_until.is_none()
            && self.pause_reason().is_none()
            && self.cfg.calibration.is_some()
    }

    fn monitoring_active(&self) -> bool {
        self.calib.is_none()
            && self.cfg.enabled
            && self.pause_until.is_none()
            && self.pause_reason().is_none()
            && self.cfg.calibration.is_some()
            && self.camera_live.is_some()
    }

    fn status(&self) -> Status {
        if self.calib.is_some() {
            return Status::Calibrating;
        }
        if !self.cfg.enabled {
            return Status::Off;
        }
        if let Some((_, time)) = &self.pause_until {
            return Status::PausedUntil(time.clone());
        }
        if let Some(r) = self.pause_reason() {
            return Status::Paused(r);
        }
        if self.cfg.calibration.is_none() {
            return Status::NeedsCalibration;
        }
        if let Some(e) = &self.camera_error {
            return Status::CameraProblem(e.clone());
        }
        if self.camera_live.is_none() {
            return Status::Starting;
        }
        if self.away.is_away() {
            return Status::Away;
        }
        if self.monitor.slouching {
            return Status::Slouching;
        }
        Status::Good
    }

    fn check_system(&mut self) {
        self.on_battery = system::on_battery();
        self.on_the_go = system::only_internal_display();
        self.last_system_check = Instant::now();
    }

    fn apply_detection_interval(&self) {
        let ms = if self.calib.is_some() || self.evaluator.is_slouching() {
            100
        } else {
            (1000.0 / self.cfg.detection_mode.fps()) as u32
        };
        self.interval_ms.store(ms, Ordering::Relaxed);
    }

    fn reset_tracking_state(&mut self) {
        self.evaluator.reset();
        self.monitor.reset();
        self.away.reset();
    }

    /// Re-evaluates everything after any change.
    fn refresh(&mut self) {
        // A timed pause ends at its deadline, or when Dorso is turned off or recalibrated.
        let pause_over = self.pause_until.as_ref().map(|(t, _)| SystemTime::now() >= *t).unwrap_or(false);
        if pause_over || !self.cfg.enabled || self.calib.is_some() {
            self.pause_until = None;
        }
        if self.wants_camera() {
            let want_id = self.cfg.camera_id.clone();
            let restart = self.tracker.as_ref().map(|t| t.camera_id != want_id).unwrap_or(false);
            if restart {
                self.stop_camera();
            }
            let retry_ok = self.camera_retry_at.map(|t| Instant::now() >= t).unwrap_or(true);
            if self.tracker.is_none() && retry_ok {
                self.start_camera(want_id);
            }
        } else if self.tracker.is_some() {
            self.stop_camera();
            self.camera_error = None;
        }
        if !self.monitoring_active() && self.calib.is_none() {
            self.monitor.reset();
        }
        self.apply_detection_interval();
        self.update_targets();
        self.update_tray();
    }

    fn start_camera(&mut self, id: String) {
        let generation = self.next_generation;
        self.next_generation += 1;
        self.camera_live = None;
        self.last_frame = None;
        self.apply_detection_interval();
        self.tracker =
            Some(camera::start(self.hwnd, generation, id, self.tx.clone(), self.interval_ms.clone()));
    }

    fn stop_camera(&mut self) {
        self.tracker = None; // dropping signals the thread to stop
        self.camera_live = None;
        self.reset_tracking_state();
    }

    fn update_tray(&mut self) {
        let status = self.status();
        let tip = format!("Dorso: {}", status.label());
        self.tray.set(status.glyph(), &tip);
        let detail = self.status_detail(&status);
        let toggle = if self.pause_until.is_some() {
            "Resume now"
        } else if self.cfg.enabled {
            "Turn off"
        } else {
            "Turn on"
        };
        self.status_win.update(status.glyph(), &status.label(), &detail, toggle);
    }

    fn status_detail(&self, status: &Status) -> String {
        let camera = self.camera_live.as_ref().map(|(_, n)| n.as_str()).unwrap_or("your camera");
        match status {
            Status::Good => format!("Sitting well. Watching with {camera}."),
            Status::Slouching => "Sit up and the screen clears.".into(),
            Status::Away => format!("No one in front of {camera}."),
            Status::Off => "Turned off. Turn it on to start watching your posture.".into(),
            Status::Paused(why) => format!("Paused: {why}. Resumes automatically."),
            Status::PausedUntil(time) => format!("Back on at {time}. Choose Resume now to start sooner."),
            Status::NeedsCalibration => "Calibrate so Dorso knows how you sit.".into(),
            Status::Calibrating => "Follow the instructions on screen.".into(),
            Status::CameraProblem(e) => e.clone(),
            Status::Starting => "Starting the camera...".into(),
        }
    }

    fn update_targets(&mut self) {
        let active = self.monitoring_active();
        let away = active && self.away.is_away();
        let away_blur: f64 = if away && self.cfg.blur_when_away { 1.0 } else { 0.0 };
        let warn = if active && !away { self.monitor.warning } else { 0.0 };
        let preview = if self.preview { 1.0 } else { 0.0 };
        let (b, t) = match self.cfg.warning_style {
            WarningStyle::Blur => (away_blur.max(warn).max(preview), 0.0),
            WarningStyle::Glow | WarningStyle::Solid => (away_blur, warn.max(preview)),
            WarningStyle::None => (away_blur.max(preview), 0.0),
        };
        self.blur.set_target(b);
        self.tint.set_target(t);
        if !self.anim_running
            && (!self.blur.is_settled() || !self.tint.is_settled() || self.blur.level() > 0.0)
        {
            unsafe {
                SetTimer(self.hwnd, TIMER_ANIM, 33, None);
            }
            self.anim_running = true;
        }
    }

    fn animate(&mut self) {
        let changed = self.blur.tick() | self.tint.tick();
        if changed || self.blur.level() > 0.0 {
            let color = self.cfg.warning_rgb();
            self.overlays.render(self.blur.level(), self.tint.level(), self.cfg.warning_style, color);
        }
        if self.blur.is_settled() && self.tint.is_settled() && self.blur.level() == 0.0 {
            if self.tint.level() == 0.0 {
                self.overlays.render(0.0, 0.0, self.cfg.warning_style, (0, 0, 0));
            }
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_ANIM);
            }
            self.anim_running = false;
        }
    }

    // ---------- camera events ----------

    fn on_camera(&mut self) {
        let current = self.tracker.as_ref().map(|t| t.generation);
        let mut changed = false;
        while let Ok(m) = self.rx.try_recv() {
            if let CamEvent::Cameras(list) = m.event {
                self.cameras = list;
                continue;
            }
            if Some(m.generation) != current {
                continue; // stale event from a stopped tracker
            }
            changed = true;
            match m.event {
                CamEvent::Cameras(_) => {}
                CamEvent::Started { id, name } => {
                    log(&format!("camera started: {name}"));
                    self.camera_error = None;
                    self.camera_retry_at = None;
                    if let Some(cal) = &self.cfg.calibration {
                        if !cal.camera_id.is_empty()
                            && cal.camera_id != id
                            && !self.mismatch_warned
                            && self.calib.is_none()
                        {
                            self.mismatch_warned = true;
                            self.tray.notify(
                                "Different camera",
                                &format!("Dorso was calibrated with another camera and is now using {name}. Recalibrate from the tray menu for best results."),
                                false,
                            );
                        }
                    }
                    self.camera_live = Some((id, name));
                }
                CamEvent::Face(sample) => self.on_face(sample),
                CamEvent::NoFace => self.on_no_face(),
                CamEvent::Error(msg) => {
                    let first = self.camera_error.as_deref() != Some(msg.as_str());
                    self.tracker = None;
                    self.camera_live = None;
                    self.camera_retry_at = Some(Instant::now() + Duration::from_secs(10));
                    if first && self.calib.is_none() {
                        self.tray.notify("Dorso can't use the camera", &msg, true);
                    }
                    self.camera_error = Some(msg);
                    self.reset_tracking_state();
                }
            }
        }
        if changed {
            if let Some(ui) = &self.calib {
                ui.invalidate();
            }
            self.apply_detection_interval();
            self.update_targets();
            self.update_tray();
        }
    }

    fn on_face(&mut self, sample: Sample) {
        let now = Instant::now();
        self.last_face = Some(now);
        self.last_frame = Some(now);
        self.recent.push_back((now, sample));
        while self.recent.front().map(|(t, _)| now - *t > Duration::from_secs(2)).unwrap_or(false) {
            self.recent.pop_front();
        }
        self.away.seen();
        if !self.monitoring_active() {
            return;
        }
        let Some(cal) = self.cfg.calibration.clone() else { return };
        let reading = self.evaluator.evaluate(sample.y, sample.face_width, &cal, self.cfg.dead_zone);
        let mcfg = MonitorConfig {
            onset_delay_secs: self.cfg.warning_delay_secs,
            intensity: self.cfg.intensity,
            ..Default::default()
        };
        let now_s = self.now();
        self.monitor.process(reading, now_s, &mcfg);
    }

    fn on_no_face(&mut self) {
        self.last_frame = Some(Instant::now());
        if self.away.missed() {
            // Nobody to warn: drop any slouch warning that was showing.
            self.evaluator.reset();
            self.monitor.reset();
        }
    }

    // ---------- calibration ----------

    fn start_calibration(&mut self) {
        if self.calib.is_some() {
            return;
        }
        self.preview = false;
        self.recent.clear();
        self.calib = Some(CalibrationUi::open(&monitor_rects()));
        self.camera_retry_at = None;
        self.refresh();
    }

    fn camera_line(&self) -> CameraLine {
        if let Some(e) = &self.camera_error {
            return CameraLine { text: e.clone(), ok: false };
        }
        if self.camera_live.is_none() {
            return CameraLine { text: "Starting camera...".into(), ok: false };
        }
        let seen = self.last_face.map(|t| t.elapsed() < Duration::from_millis(1000)).unwrap_or(false);
        if seen {
            CameraLine { text: "\u{2713} Face detected".into(), ok: true }
        } else {
            CameraLine {
                text: "Looking for your face. Make sure it's well lit and the camera can see you.".into(),
                ok: false,
            }
        }
    }

    fn calibration_capture(&mut self) {
        let now = Instant::now();
        let fresh: Vec<Sample> = self
            .recent
            .iter()
            .filter(|(t, _)| now - *t <= Duration::from_millis(700))
            .map(|(_, s)| *s)
            .collect();
        let Some(ui) = self.calib.as_mut() else { return };
        if fresh.is_empty() {
            ui.flash("I can't see your face right now. Check the camera and lighting, then try again.");
            return;
        }
        let mut ys: Vec<f64> = fresh.iter().map(|s| s.y).collect();
        let mut ws: Vec<f64> = fresh.iter().filter_map(|s| s.face_width).collect();
        let sample = Sample { y: median(&mut ys).unwrap_or(0.5), face_width: median(&mut ws) };
        ui.samples.push(sample);
        ui.step += 1;
        if ui.is_done() {
            self.finish_calibration();
        } else {
            ui.invalidate();
        }
    }

    fn finish_calibration(&mut self) {
        let Some(ui) = self.calib.take() else { return };
        let cam_id = self.camera_live.as_ref().map(|(id, _)| id.clone()).unwrap_or_default();
        match create_calibration(&ui.samples, &cam_id) {
            Some(cal) => {
                log(&format!("calibrated: {cal:?}"));
                self.cfg.calibration = Some(cal);
                self.cfg.enabled = true;
                self.mismatch_warned = false;
                self.save_config();
                self.reset_tracking_state();
                self.tray.notify(
                    "Dorso is calibrated",
                    "It's watching your posture now. Slouch and the screen blurs; sit up and it clears.",
                    false,
                );
            }
            None => {
                self.tray.notify(
                    "Calibration failed",
                    "Not enough samples. Try again from the tray menu.",
                    true,
                );
            }
        }
        drop(ui);
        self.refresh();
    }

    fn cancel_calibration(&mut self) {
        if self.calib.take().is_some() {
            self.reset_tracking_state();
            self.refresh();
        }
    }

    fn calibration_key(&mut self, vk: u16) {
        if vk == VK_SPACE.0 || vk == VK_RETURN.0 {
            self.calibration_capture();
        } else if vk == VK_ESCAPE.0 {
            self.cancel_calibration();
        }
    }

    // ---------- timers & system events ----------

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_ANIM => self.animate(),
            TIMER_SLOW => {
                if self.last_system_check.elapsed() > Duration::from_secs(15) {
                    self.check_system();
                }
                self.reload_config_if_changed();
                self.refresh();
            }
            TIMER_DISPLAY => {
                unsafe {
                    let _ = KillTimer(self.hwnd, TIMER_DISPLAY);
                }
                self.overlays.rebuild();
                if self.calib.is_some() {
                    // Screen layout changed under the calibration; start over.
                    self.calib = None;
                    self.start_calibration();
                }
                self.check_system();
                self.refresh();
            }
            TIMER_PREVIEW => {
                unsafe {
                    let _ = KillTimer(self.hwnd, TIMER_PREVIEW);
                }
                self.preview = false;
                self.update_targets();
            }
            _ => {}
        }
    }

    fn pause_for(&mut self, secs: u64) {
        if !self.cfg.enabled || self.calib.is_some() {
            return;
        }
        let until = SystemTime::now() + Duration::from_secs(secs);
        self.pause_until = Some((until, system::local_time_after(secs)));
        self.preview = false;
        self.refresh();
    }

    fn resume(&mut self) {
        if self.pause_until.take().is_some() {
            self.refresh();
        }
    }

    fn toggle_enabled(&mut self) {
        self.cfg.enabled = !self.cfg.enabled;
        self.save_config();
        if self.cfg.enabled && self.cfg.calibration.is_none() {
            self.start_calibration();
        } else {
            self.refresh();
        }
    }

    // ---------- menu ----------

    fn build_menu(&self) -> HMENU {
        unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            let status = self.status();
            let mut header = format!("Dorso: {}", status.label());
            if let Status::CameraProblem(e) = &status {
                header = format!("Dorso: {e}");
            }
            add(menu, ID_STATUS, &header, false, false);
            AppendMenuW(menu, MF_SEPARATOR, 0, None).ok();
            add(menu, ID_ENABLED, "Enabled", self.cfg.enabled, true);
            let pause = CreatePopupMenu().unwrap_or_default();
            for (i, (name, _)) in PAUSE_PRESETS.iter().enumerate() {
                add(pause, ID_PAUSE + i as u32, name, false, true);
            }
            submenu(menu, pause, "Pause for");
            let can_pause = self.cfg.enabled && self.cfg.calibration.is_some() && self.calib.is_none();
            if !can_pause {
                let last = GetMenuItemCount(menu) as u32 - 1;
                let _ = EnableMenuItem(menu, last, MF_BYPOSITION | MF_GRAYED);
            }
            if self.pause_until.is_some() {
                add(menu, ID_RESUME, "Resume now", false, true);
            }
            add(menu, ID_RECALIBRATE, "Recalibrate...", false, true);
            AppendMenuW(menu, MF_SEPARATOR, 0, None).ok();

            let styles = CreatePopupMenu().unwrap_or_default();
            for (i, s) in WarningStyle::ALL.iter().enumerate() {
                add(styles, ID_STYLE + i as u32, s.label(), false, true);
            }
            let cur = WarningStyle::ALL.iter().position(|s| *s == self.cfg.warning_style).unwrap_or(0);
            radio(styles, ID_STYLE, WarningStyle::ALL.len(), cur);
            submenu(menu, styles, "Warning style");

            let intensity = CreatePopupMenu().unwrap_or_default();
            for (i, (name, _)) in INTENSITY_PRESETS.iter().enumerate() {
                add(intensity, ID_INTENSITY + i as u32, name, false, true);
            }
            radio(
                intensity,
                ID_INTENSITY,
                INTENSITY_PRESETS.len(),
                nearest_preset(&INTENSITY_PRESETS, self.cfg.intensity),
            );
            submenu(menu, intensity, "Intensity");

            let dz = CreatePopupMenu().unwrap_or_default();
            for (i, (name, _)) in DEAD_ZONE_PRESETS.iter().enumerate() {
                add(dz, ID_DEADZONE + i as u32, name, false, true);
            }
            radio(
                dz,
                ID_DEADZONE,
                DEAD_ZONE_PRESETS.len(),
                nearest_preset(&DEAD_ZONE_PRESETS, self.cfg.dead_zone),
            );
            submenu(menu, dz, "Dead zone");

            let delay = CreatePopupMenu().unwrap_or_default();
            for (i, (name, _)) in WARNING_DELAY_PRESETS.iter().enumerate() {
                add(delay, ID_DELAY + i as u32, name, false, true);
            }
            radio(
                delay,
                ID_DELAY,
                WARNING_DELAY_PRESETS.len(),
                nearest_preset(&WARNING_DELAY_PRESETS, self.cfg.warning_delay_secs),
            );
            submenu(menu, delay, "Warning delay");

            let modes = CreatePopupMenu().unwrap_or_default();
            for (i, m) in DetectionMode::ALL.iter().enumerate() {
                add(modes, ID_MODE + i as u32, m.label(), false, true);
            }
            let cur = DetectionMode::ALL.iter().position(|m| *m == self.cfg.detection_mode).unwrap_or(0);
            radio(modes, ID_MODE, DetectionMode::ALL.len(), cur);
            submenu(menu, modes, "Detection speed");

            let cams = CreatePopupMenu().unwrap_or_default();
            if self.cameras.is_empty() {
                add(cams, ID_CAMERA, "No cameras found yet", false, false);
            } else {
                let live = self.camera_live.as_ref().map(|(id, _)| id.as_str());
                let selected = self
                    .cameras
                    .iter()
                    .position(|c| c.id == self.cfg.camera_id)
                    .or_else(|| self.cameras.iter().position(|c| Some(c.id.as_str()) == live))
                    .unwrap_or(0);
                for (i, c) in self.cameras.iter().take(64).enumerate() {
                    add(cams, ID_CAMERA + i as u32, &c.name, false, true);
                }
                radio(cams, ID_CAMERA, self.cameras.len().min(64), selected);
            }
            submenu(menu, cams, "Camera");

            AppendMenuW(menu, MF_SEPARATOR, 0, None).ok();
            add(menu, ID_BLUR_AWAY, "Blur when away", self.cfg.blur_when_away, true);
            add(menu, ID_PAUSE_BATTERY, "Pause on battery", self.cfg.pause_on_battery, true);
            add(menu, ID_PAUSE_GO, "Pause on the go (laptop screen only)", self.cfg.pause_on_the_go, true);
            add(menu, ID_AUTOSTART, "Start with Windows", system::autostart_enabled(), true);
            add(menu, ID_TASKBAR, "Show in taskbar", self.cfg.show_in_taskbar, true);
            AppendMenuW(menu, MF_SEPARATOR, 0, None).ok();
            add(menu, ID_PREVIEW, "Preview warning (3 s)", false, true);
            add(menu, ID_OPEN_CONFIG, "Open settings file", false, true);
            add(menu, ID_ABOUT, "About Dorso (original macOS app)", false, true);
            add(menu, ID_QUIT, "Quit", false, true);
            menu
        }
    }

    fn on_command(&mut self, id: u32) {
        match id {
            ID_ENABLED => return self.toggle_enabled(),
            ID_RECALIBRATE => return self.start_calibration(),
            ID_RESUME => return self.resume(),
            x if (ID_PAUSE..ID_PAUSE + PAUSE_PRESETS.len() as u32).contains(&x) => {
                return self.pause_for(PAUSE_PRESETS[(x - ID_PAUSE) as usize].1);
            }
            ID_PREVIEW => {
                self.preview = true;
                unsafe {
                    SetTimer(self.hwnd, TIMER_PREVIEW, 3000, None);
                }
                self.update_targets();
                return;
            }
            ID_OPEN_CONFIG => {
                self.save_config();
                system::open_in_notepad(&self.cfg_path);
                return;
            }
            ID_ABOUT => {
                system::open_url("https://github.com/tldev/dorso");
                return;
            }
            ID_QUIT => {
                self.tray.remove();
                self.calib = None;
                self.stop_camera();
                self.overlays.render(0.0, 0.0, self.cfg.warning_style, (0, 0, 0));
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
                return;
            }
            ID_BLUR_AWAY => self.cfg.blur_when_away = !self.cfg.blur_when_away,
            ID_TASKBAR => {
                self.cfg.show_in_taskbar = !self.cfg.show_in_taskbar;
                self.status_win.set_in_taskbar(self.cfg.show_in_taskbar);
            }
            ID_PAUSE_BATTERY => {
                self.cfg.pause_on_battery = !self.cfg.pause_on_battery;
                self.check_system();
            }
            ID_PAUSE_GO => {
                self.cfg.pause_on_the_go = !self.cfg.pause_on_the_go;
                self.check_system();
            }
            ID_AUTOSTART => {
                let on = !system::autostart_enabled();
                if let Err(e) = system::set_autostart(on) {
                    self.tray.notify("Dorso", &format!("Couldn't change startup setting: {e}"), true);
                }
                return;
            }
            x if (ID_STYLE..ID_STYLE + WarningStyle::ALL.len() as u32).contains(&x) => {
                self.cfg.warning_style = WarningStyle::ALL[(x - ID_STYLE) as usize];
                self.blur.clear();
                self.tint.clear();
                self.overlays.render(0.0, 0.0, self.cfg.warning_style, (0, 0, 0));
            }
            x if (ID_INTENSITY..ID_INTENSITY + INTENSITY_PRESETS.len() as u32).contains(&x) => {
                self.cfg.intensity = INTENSITY_PRESETS[(x - ID_INTENSITY) as usize].1;
            }
            x if (ID_DEADZONE..ID_DEADZONE + DEAD_ZONE_PRESETS.len() as u32).contains(&x) => {
                self.cfg.dead_zone = DEAD_ZONE_PRESETS[(x - ID_DEADZONE) as usize].1;
            }
            x if (ID_DELAY..ID_DELAY + WARNING_DELAY_PRESETS.len() as u32).contains(&x) => {
                self.cfg.warning_delay_secs = WARNING_DELAY_PRESETS[(x - ID_DELAY) as usize].1;
            }
            x if (ID_MODE..ID_MODE + DetectionMode::ALL.len() as u32).contains(&x) => {
                self.cfg.detection_mode = DetectionMode::ALL[(x - ID_MODE) as usize];
            }
            x if (ID_CAMERA..ID_CAMERA + 64).contains(&x) => {
                let Some(cam) = self.cameras.get((x - ID_CAMERA) as usize).cloned() else { return };
                let current = self.camera_live.as_ref().map(|(id, _)| id.clone());
                if Some(&cam.id) == current.as_ref() && self.cfg.camera_id == cam.id {
                    return;
                }
                self.cfg.camera_id = cam.id;
                self.save_config();
                self.camera_error = None;
                self.camera_retry_at = None;
                // A different camera sees you from a different angle.
                self.start_calibration();
                return;
            }
            _ => return,
        }
        self.save_config();
        self.refresh();
    }
}

unsafe fn add(menu: HMENU, id: u32, text: &str, checked: bool, enabled: bool) {
    let w = wide(text);
    let mut flags = MF_STRING;
    if checked {
        flags |= MF_CHECKED;
    }
    if !enabled {
        flags |= MF_GRAYED;
    }
    let _ = AppendMenuW(menu, flags, id as usize, pcwstr(&w));
}

unsafe fn submenu(menu: HMENU, sub: HMENU, text: &str) {
    let w = wide(text);
    let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, pcwstr(&w));
}

unsafe fn radio(menu: HMENU, first: u32, count: usize, selected: usize) {
    if count == 0 {
        return;
    }
    let _ = CheckMenuRadioItem(
        menu,
        first,
        first + count as u32 - 1,
        first + selected.min(count - 1) as u32,
        MF_BYCOMMAND.0,
    );
}

fn show_menu(hwnd: HWND) {
    let Some(menu) = with_app(|a| a.build_menu()) else { return };
    let cmd = unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd =
            TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, None);
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    };
    if cmd != 0 {
        with_app(|a| a.on_command(cmd));
    }
}

const NIN_SELECT: u32 = 0x0400; // WM_USER
const NIN_KEYSELECT: u32 = 0x0401;
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WTS_SESSION_LOCK: usize = 0x7;
const WTS_SESSION_UNLOCK: usize = 0x8;
const PBT_APMSUSPEND: usize = 0x4;
const PBT_APMRESUMESUSPEND: usize = 0x7;
const PBT_APMPOWERSTATUSCHANGE: usize = 0xA;
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let taskbar_created = TASKBAR_CREATED.with(|c| c.get());
    match msg {
        WM_APP_CAMERA => {
            with_app(|a| a.on_camera());
            LRESULT(0)
        }
        WM_APP_TRAY => {
            let event = (lp.0 as u32) & 0xFFFF;
            if event == WM_CONTEXTMENU || event == NIN_SELECT || event == NIN_KEYSELECT {
                show_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            with_app(|a| a.on_timer(wp.0));
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wp.0 as i32 == HOTKEY_ID {
                with_app(|a| {
                    a.toggle_enabled();
                    let text = if a.cfg.enabled { "Dorso is on." } else { "Dorso is off." };
                    a.tray.notify("Dorso", text, false);
                });
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            with_app(|a| {
                match wp.0 {
                    PBT_APMSUSPEND => a.suspended = true,
                    PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC => {
                        a.suspended = false;
                        a.camera_retry_at = None;
                    }
                    PBT_APMPOWERSTATUSCHANGE => {}
                    _ => {}
                }
                a.check_system();
                a.refresh();
            });
            LRESULT(1)
        }
        WM_DISPLAYCHANGE => {
            SetTimer(hwnd, TIMER_DISPLAY, 700, None);
            LRESULT(0)
        }
        WM_WTSSESSION_CHANGE => {
            with_app(|a| {
                match wp.0 {
                    WTS_SESSION_LOCK => a.locked = true,
                    WTS_SESSION_UNLOCK => {
                        a.locked = false;
                        a.camera_retry_at = None;
                    }
                    _ => {}
                }
                a.refresh();
            });
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            with_app(|a| a.status_win.paint(hdc));
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_CTLCOLORBTN => LRESULT(windows::Win32::Graphics::Gdi::GetSysColorBrush(COLOR_WINDOW).0 as isize),
        WM_COMMAND => {
            let id = (wp.0 & 0xFFFF) as u32;
            match id {
                BTN_TOGGLE => {
                    with_app(|a| {
                        if a.pause_until.is_some() {
                            a.resume();
                        } else {
                            a.toggle_enabled();
                        }
                    });
                }
                BTN_CALIBRATE => {
                    with_app(|a| a.start_calibration());
                }
                BTN_MENU => show_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // Closing the status window keeps Dorso running.
            let in_taskbar = with_app(|a| a.cfg.show_in_taskbar).unwrap_or(true);
            let _ = ShowWindow(hwnd, if in_taskbar { SW_MINIMIZE } else { SW_HIDE });
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = WTSUnRegisterSessionNotification(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        m if taskbar_created != 0 && m == taskbar_created => {
            with_app(|a| a.tray.add());
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn calib_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            with_app(|a| {
                let line = a.camera_line();
                if let Some(ui) = &a.calib {
                    ui.paint(hwnd, hdc, &line);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_KEYDOWN => {
            with_app(|a| a.calibration_key(wp.0 as u16));
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            with_app(|a| {
                if a.calib.as_ref().map(|u| u.owns(hwnd)).unwrap_or(false) {
                    a.calibration_capture();
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            with_app(|a| a.cancel_calibration());
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
