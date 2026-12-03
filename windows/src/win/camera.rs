//! Webcam face tracking on a background thread, using only built-in Windows
//! APIs: `MediaCapture` + `MediaFrameReader` for frames and
//! `Windows.Media.FaceAnalysis.FaceDetector` for the face box. No ML models
//! or extra DLLs to ship.
//!
//! This mirrors Dorso's face-detection path: head height is the face box's
//! vertical centre and distance-to-screen is the face box width.

use crate::engine::Sample;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{Interface, HSTRING};
use windows::Foundation::IClosable;
use windows::Graphics::Imaging::{BitmapPixelFormat, BitmapSize, SoftwareBitmap};
use windows::Media::Capture::Frames::{
    MediaFrameReader, MediaFrameReaderAcquisitionMode, MediaFrameReaderStartStatus, MediaFrameReference,
    MediaFrameSourceGroup, MediaFrameSourceInfo, MediaFrameSourceKind,
};
use windows::Media::Capture::{
    MediaCapture, MediaCaptureInitializationSettings, MediaCaptureMemoryPreference, MediaCaptureSharingMode,
    StreamingCaptureMode,
};
use windows::Media::FaceAnalysis::FaceDetector;
use windows::Media::MediaProperties::MediaEncodingSubtypes;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_CAMERA: u32 = 0x8000 + 1; // WM_APP + 1

#[derive(Clone, Debug)]
pub struct CameraInfo {
    pub id: String,
    pub name: String,
}

#[derive(Debug)]
pub enum CamEvent {
    Cameras(Vec<CameraInfo>),
    Started { id: String, name: String },
    Face(Sample),
    NoFace,
    Error(String),
}

pub struct CamMsg {
    pub generation: u64,
    pub event: CamEvent,
}

/// Handle to a running tracker thread. Dropping it asks the thread to stop.
pub struct Tracker {
    pub generation: u64,
    pub camera_id: String,
    stop: Arc<AtomicBool>,
}

impl Drop for Tracker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Starts tracking on a new thread. `interval_ms` is read every frame so the
/// app can speed sampling up while the user is slouched.
pub fn start(
    notify: HWND,
    generation: u64,
    camera_id: String,
    tx: Sender<CamMsg>,
    interval_ms: Arc<AtomicU32>,
) -> Tracker {
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let hwnd = notify.0 as isize;
    let id2 = camera_id.clone();
    std::thread::Builder::new()
        .name("dorso-camera".into())
        .spawn(move || {
            let send = |event: CamEvent| {
                let _ = tx.send(CamMsg { generation, event });
                unsafe {
                    let _ = PostMessageW(HWND(hwnd as _), WM_APP_CAMERA, WPARAM(0), LPARAM(0));
                }
            };
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            if let Err(e) = run(&id2, &stop2, &interval_ms, &send) {
                if !stop2.load(Ordering::SeqCst) {
                    super::log(&format!("camera error: {e:?}"));
                    send(CamEvent::Error(friendly_error(&e)));
                }
            }
            unsafe { RoUninitialize() };
        })
        .expect("spawn camera thread");
    Tracker { generation, camera_id, stop }
}

fn friendly_error(e: &windows::core::Error) -> String {
    match e.code().0 as u32 {
        0x8007_0005 => "Camera access is blocked. Turn on Settings > Privacy & security > Camera > \
                        \"Let desktop apps access your camera\"."
            .into(),
        0xC00D_3704 | 0xC00D_ABE4 | 0x8007_00AA | 0xA00F_4243 => {
            "The camera is busy or was disconnected. Dorso will retry.".into()
        }
        0x8007_0491 | 0xC00D_36D5 => "No camera found.".into(),
        _ => {
            let m = e.message().to_string();
            let m = m.trim();
            if m.is_empty() {
                format!("Camera error 0x{:08X}", e.code().0)
            } else {
                format!("Camera error: {m}")
            }
        }
    }
}

struct Source {
    group: MediaFrameSourceGroup,
    info: MediaFrameSourceInfo,
    id: String,
    name: String,
}

fn color_sources() -> windows::core::Result<Vec<Source>> {
    let groups = MediaFrameSourceGroup::FindAllAsync()?.get()?;
    let mut out = Vec::new();
    for group in groups {
        let infos = group.SourceInfos()?;
        let color = infos
            .into_iter()
            .find(|i| i.SourceKind().map(|k| k == MediaFrameSourceKind::Color).unwrap_or(false));
        if let Some(info) = color {
            out.push(Source {
                id: group.Id()?.to_string(),
                name: group.DisplayName()?.to_string(),
                group,
                info,
            });
        }
    }
    Ok(out)
}

fn init_capture(src: &Source, sharing: MediaCaptureSharingMode) -> windows::core::Result<MediaCapture> {
    let mc = MediaCapture::new()?;
    let settings = MediaCaptureInitializationSettings::new()?;
    settings.SetSourceGroup(&src.group)?;
    settings.SetSharingMode(sharing)?;
    settings.SetMemoryPreference(MediaCaptureMemoryPreference::Cpu)?;
    settings.SetStreamingCaptureMode(StreamingCaptureMode::Video)?;
    mc.InitializeWithSettingsAsync(&settings)?.get()?;
    Ok(mc)
}

/// When we control the camera, pick a small format (≥480 px tall) to save CPU.
fn prefer_small_format(source: &windows::Media::Capture::Frames::MediaFrameSource) {
    let Ok(formats) = source.SupportedFormats() else { return };
    let mut best = None;
    let mut best_h = u32::MAX;
    for f in formats {
        let Ok(vf) = f.VideoFormat() else { continue };
        let h = vf.Height().unwrap_or(0);
        if h >= 480 && h < best_h {
            best_h = h;
            best = Some(f);
        }
    }
    if let Some(f) = best {
        if let Ok(op) = source.SetFormatAsync(&f) {
            let _ = op.get();
        }
    }
}

fn run(
    wanted_id: &str,
    stop: &AtomicBool,
    interval_ms: &AtomicU32,
    send: &dyn Fn(CamEvent),
) -> windows::core::Result<()> {
    let sources = color_sources()?;
    send(CamEvent::Cameras(
        sources.iter().map(|s| CameraInfo { id: s.id.clone(), name: s.name.clone() }).collect(),
    ));
    let src = sources
        .iter()
        .find(|s| !wanted_id.is_empty() && s.id == wanted_id)
        .or_else(|| sources.first())
        .ok_or_else(|| {
            windows::core::Error::new(windows::core::HRESULT(0x8007_0491u32 as i32), "No camera found")
        })?;

    let detector = FaceDetector::CreateAsync()?.get()?;
    let gray_ok = FaceDetector::IsBitmapPixelFormatSupported(BitmapPixelFormat::Gray8).unwrap_or(false);
    let nv12_ok = FaceDetector::IsBitmapPixelFormatSupported(BitmapPixelFormat::Nv12).unwrap_or(false);

    // Shared mode lets video-call apps keep using the camera at the same time.
    // If it can't start, or delivers frames we can't read, use exclusive mode.
    let modes = [MediaCaptureSharingMode::SharedReadOnly, MediaCaptureSharingMode::ExclusiveControl];
    let mut started = false;
    let mut last_err = None;
    for (i, mode) in modes.into_iter().enumerate() {
        let can_fall_back = i + 1 < modes.len();
        let (mc, reader) = match open(src, mode) {
            Ok(x) => x,
            Err(e) => {
                super::log(&format!("camera open ({mode:?}) failed: {e:?}"));
                last_err = Some(e);
                continue;
            }
        };
        if !started {
            send(CamEvent::Started { id: src.id.clone(), name: src.name.clone() });
            started = true;
        }
        let result = stream(&reader, &detector, gray_ok, nv12_ok, stop, interval_ms, send);
        if let Ok(op) = reader.StopAsync() {
            let _ = op.get();
        }
        close(&reader);
        let _ = mc.Close();
        match result {
            Err(e) if can_fall_back && !stop.load(Ordering::SeqCst) => {
                super::log(&format!("camera stream ({mode:?}) unusable: {e:?}"));
                last_err = Some(e);
            }
            other => return other,
        }
    }
    Err(last_err.unwrap_or_else(|| {
        windows::core::Error::new(
            windows::core::HRESULT(0xC00D_3704u32 as i32),
            "The camera could not start.",
        )
    }))
}

/// Samples frames until stopped. Errors if no usable frame arrives for 8 s.
fn stream(
    reader: &MediaFrameReader,
    detector: &FaceDetector,
    gray_ok: bool,
    nv12_ok: bool,
    stop: &AtomicBool,
    interval_ms: &AtomicU32,
    send: &dyn Fn(CamEvent),
) -> windows::core::Result<()> {
    let stall = |msg: &str| windows::core::Error::new(windows::core::HRESULT(0xC00D_3704u32 as i32), msg);
    let mut last_ok = Instant::now();
    let mut next = Instant::now();
    let mut min_size_set = false;
    while !stop.load(Ordering::SeqCst) {
        // Sleep in short slices so stop requests are honoured quickly.
        let now = Instant::now();
        if now < next {
            std::thread::sleep((next - now).min(Duration::from_millis(50)));
            continue;
        }
        let interval = interval_ms.load(Ordering::Relaxed).clamp(50, 5000);
        next = now + Duration::from_millis(interval as u64);

        let outcome = match reader.TryAcquireLatestFrame() {
            Ok(frame) => {
                let r = analyze(&frame, detector, gray_ok, nv12_ok, &mut min_size_set);
                close(&frame);
                Some(r)
            }
            Err(_) => None, // no new frame yet
        };
        match outcome {
            Some(Ok(sample)) => {
                last_ok = Instant::now();
                send(match sample {
                    Some(s) => CamEvent::Face(s),
                    None => CamEvent::NoFace,
                });
            }
            Some(Err(e)) => {
                super::log(&format!("frame analysis failed: {e:?}"));
                if last_ok.elapsed() > Duration::from_secs(8) {
                    return Err(e);
                }
            }
            None => {
                if last_ok.elapsed() > Duration::from_secs(8) {
                    return Err(stall("The camera stopped sending frames."));
                }
            }
        }
    }
    Ok(())
}

fn open(
    src: &Source,
    mode: MediaCaptureSharingMode,
) -> windows::core::Result<(MediaCapture, MediaFrameReader)> {
    let mc = init_capture(src, mode)?;
    let source = mc.FrameSources()?.Lookup(&src.info.Id()?)?;
    if mode == MediaCaptureSharingMode::ExclusiveControl {
        prefer_small_format(&source);
    }
    let reader = create_reader(&mc, &source)?;
    reader.SetAcquisitionMode(MediaFrameReaderAcquisitionMode::Realtime)?;
    let status = reader.StartAsync()?.get()?;
    if status != MediaFrameReaderStartStatus::Success {
        close(&reader);
        let _ = mc.Close();
        let msg = match status {
            MediaFrameReaderStartStatus::ExclusiveControlNotAvailable
            | MediaFrameReaderStartStatus::DeviceNotAvailable => {
                "The camera is busy or was disconnected. Dorso will retry."
            }
            _ => "The camera could not start.",
        };
        return Err(windows::core::Error::new(windows::core::HRESULT(0xC00D_3704u32 as i32), msg));
    }
    Ok((mc, reader))
}

fn create_reader(
    mc: &MediaCapture,
    source: &windows::Media::Capture::Frames::MediaFrameSource,
) -> windows::core::Result<MediaFrameReader> {
    // Ask the reader to decode/convert to a CPU format the face detector can
    // use. MJPEG webcams otherwise deliver frames without a SoftwareBitmap.
    let subtypes: [fn() -> windows::core::Result<HSTRING>; 2] =
        [MediaEncodingSubtypes::Nv12, MediaEncodingSubtypes::Bgra8];
    for st in subtypes {
        if let Ok(st) = st() {
            if let Ok(op) = mc.CreateFrameReaderWithSubtypeAsync(source, &st) {
                if let Ok(r) = op.get() {
                    return Ok(r);
                }
            }
        }
    }
    mc.CreateFrameReaderAsync(source)?.get()
}

fn close<T: Interface>(obj: &T) {
    if let Ok(c) = obj.cast::<IClosable>() {
        let _ = c.Close();
    }
}

fn analyze(
    frame: &MediaFrameReference,
    detector: &FaceDetector,
    gray_ok: bool,
    nv12_ok: bool,
    min_size_set: &mut bool,
) -> windows::core::Result<Option<Sample>> {
    let vf = frame.VideoMediaFrame()?;
    let bmp = match vf.SoftwareBitmap() {
        Ok(b) => b,
        Err(_) => SoftwareBitmap::CreateCopyFromSurfaceAsync(&vf.Direct3DSurface()?)?.get()?,
    };
    let w = bmp.PixelWidth()? as f64;
    let h = bmp.PixelHeight()? as f64;
    if w <= 0.0 || h <= 0.0 {
        let _ = bmp.Close();
        return Ok(None);
    }
    if !*min_size_set {
        // Ignore tiny background faces: at least ~8% of the frame height.
        let min = ((h * 0.08) as u32).max(24);
        let _ = detector.SetMinDetectableFaceSize(BitmapSize { Width: min, Height: min });
        *min_size_set = true;
    }
    let fmt = bmp.BitmapPixelFormat()?;
    let usable = (fmt == BitmapPixelFormat::Gray8 && gray_ok) || (fmt == BitmapPixelFormat::Nv12 && nv12_ok);
    let input = if usable {
        bmp.clone()
    } else {
        let target = if gray_ok { BitmapPixelFormat::Gray8 } else { BitmapPixelFormat::Nv12 };
        SoftwareBitmap::Convert(&bmp, target)?
    };
    let faces = detector.DetectFacesAsync(&input)?.get();
    if !usable {
        let _ = input.Close();
    }
    let _ = bmp.Close();
    let faces = faces?;

    let mut best: Option<(u64, windows::Graphics::Imaging::BitmapBounds)> = None;
    for f in faces {
        let b = f.FaceBox()?;
        let area = b.Width as u64 * b.Height as u64;
        if best.map(|(a, _)| area > a).unwrap_or(true) {
            best = Some((area, b));
        }
    }
    Ok(best.map(|(_, b)| {
        let cy = (b.Y as f64 + b.Height as f64 / 2.0) / h;
        Sample { y: 1.0 - cy, face_width: Some(b.Width as f64 / w) }
    }))
}
