//! Platform-independent posture logic.
//!
//! This is a direct port of the camera path of Dorso's `CameraPostureDetector`
//! and `PostureEngine` (Swift), so thresholds and behaviour match the macOS app:
//!
//! * Calibration: the user looks at the four corners of every screen while
//!   sitting well. The *lowest* head position seen becomes the "bad posture"
//!   line, the largest face size becomes the neutral face size.
//! * Evaluation: the head position is smoothed over 5 frames. Dropping below the
//!   calibrated line by more than the dead zone is slouching; the face growing
//!   bigger than neutral (leaning toward the screen) is forward-head posture.
//! * Engine: 8 bad frames in a row before warning, 5 good frames to clear, an
//!   optional onset delay, and an intensity curve `severity^(1/intensity)`.
//!
//! Coordinates use Vision's convention: `y` is normalised to 0..1 with 0 at the
//! *bottom* of the camera frame, so a slouching head has a smaller `y`.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const SMOOTHING_WINDOW: usize = 5;
pub const AWAY_FRAME_THRESHOLD: u32 = 15;
pub const FORWARD_HEAD_BASE_THRESHOLD: f64 = 0.05;
pub const FORWARD_HEAD_SEVERITY_RANGE: f64 = 0.15;
pub const FORWARD_HEAD_MIN_SEVERITY: f64 = 0.5;
pub const BAD_FRAME_THRESHOLD: u32 = 8;
pub const GOOD_FRAME_THRESHOLD: u32 = 5;
/// Minimum vertical range a calibration may have. Dorso has no floor here; a
/// near-zero range makes the dead zone vanish, so we keep a small one.
pub const MIN_POSTURE_RANGE: f64 = 0.02;

/// Blur ramp resolution, matching Dorso's 0...64 blur radius.
pub const RAMP_MAX: i32 = 64;
pub const RAMP_STEP_UP: i32 = 1;
pub const RAMP_STEP_DOWN: i32 = 3;

/// One face observation from the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Vertical head position, 0 = bottom of frame, 1 = top.
    pub y: f64,
    /// Face width as a fraction of the frame width.
    pub face_width: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    pub good_y: f64,
    pub bad_y: f64,
    pub neutral_y: f64,
    pub range: f64,
    pub neutral_face_width: f64,
    #[serde(default)]
    pub camera_id: String,
}

/// Builds a calibration from the corner samples. Needs at least 4 samples.
pub fn create_calibration(samples: &[Sample], camera_id: &str) -> Option<Calibration> {
    if samples.len() < 4 {
        return None;
    }
    let ys: Vec<f64> = samples.iter().map(|s| s.y).collect();
    let max_y = ys.iter().cloned().fold(f64::MIN, f64::max);
    let min_y = ys.iter().cloned().fold(f64::MAX, f64::min);
    let avg_y = ys.iter().sum::<f64>() / ys.len() as f64;
    // Max face width as the baseline prevents false positives when the user's
    // resting position is closer to the screen than the calibration average.
    let neutral_face_width = samples.iter().filter_map(|s| s.face_width).fold(0.0, f64::max);
    Some(Calibration {
        good_y: max_y,
        bad_y: min_y,
        neutral_y: avg_y,
        range: (max_y - min_y).abs().max(MIN_POSTURE_RANGE),
        neutral_face_width,
        camera_id: camera_id.to_string(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub is_bad: bool,
    pub severity: f64,
}

/// Per-frame posture evaluation (Dorso's `evaluatePosture`).
#[derive(Default, Debug)]
pub struct Evaluator {
    history: VecDeque<f64>,
    slouching: bool,
}

impl Evaluator {
    pub fn reset(&mut self) {
        self.history.clear();
        self.slouching = false;
    }

    /// True while the evaluator considers the user slouched; the camera samples
    /// faster in that state so recovery is noticed quickly.
    pub fn is_slouching(&self) -> bool {
        self.slouching
    }

    fn smooth(&mut self, y: f64) -> f64 {
        self.history.push_back(y);
        while self.history.len() > SMOOTHING_WINDOW {
            self.history.pop_front();
        }
        self.history.iter().sum::<f64>() / self.history.len() as f64
    }

    pub fn evaluate(
        &mut self,
        y: f64,
        face_width: Option<f64>,
        cal: &Calibration,
        dead_zone: f64,
    ) -> Reading {
        let smoothed = self.smooth(y);

        // Vertical position (slouching down)
        let slouch_amount = cal.bad_y - smoothed;
        let dead_zone_threshold = dead_zone * cal.range;
        let enter = dead_zone_threshold;
        let exit = dead_zone_threshold * 0.7;
        let threshold = if self.slouching { exit } else { enter };
        let mut is_bad = slouch_amount > threshold;

        // Forward head (moving closer to the screen)
        let forward_threshold = 1.0 + FORWARD_HEAD_BASE_THRESHOLD.max(dead_zone);
        let mut forward_severity = 0.0;
        let width = face_width.unwrap_or(0.0);
        if cal.neutral_face_width > 0.0 && width > 0.0 {
            let ratio = width / cal.neutral_face_width;
            if ratio > forward_threshold {
                is_bad = true;
                forward_severity =
                    ((ratio - forward_threshold) / FORWARD_HEAD_SEVERITY_RANGE).clamp(0.0, 1.0);
            }
        }

        let mut severity = 0.0;
        if is_bad {
            let past = slouch_amount - dead_zone_threshold;
            let remaining = (cal.range - dead_zone_threshold).max(0.01);
            let vertical = (past / remaining).clamp(0.0, 1.0);
            severity = vertical.max(forward_severity);
            if forward_severity > 0.0 && severity < FORWARD_HEAD_MIN_SEVERITY {
                severity = FORWARD_HEAD_MIN_SEVERITY;
            }
        }

        if is_bad {
            self.slouching = true;
        } else if severity == 0.0 {
            self.slouching = false;
        }

        Reading { is_bad, severity }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonitorConfig {
    pub frame_threshold: u32,
    pub good_frame_threshold: u32,
    pub onset_delay_secs: f64,
    pub intensity: f64,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        MonitorConfig {
            frame_threshold: BAD_FRAME_THRESHOLD,
            good_frame_threshold: GOOD_FRAME_THRESHOLD,
            onset_delay_secs: 0.0,
            intensity: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    None,
    StartedSlouching,
    StoppedSlouching,
}

/// Debounced slouch state and warning intensity (Dorso's `PostureEngine`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Monitor {
    pub bad_frames: u32,
    pub good_frames: u32,
    pub slouching: bool,
    pub bad_since: Option<f64>,
    /// 0...1, how strongly to warn right now.
    pub warning: f64,
}

impl Monitor {
    pub fn reset(&mut self) {
        *self = Monitor::default();
    }

    /// `now` is any monotonic clock in seconds.
    pub fn process(&mut self, r: Reading, now: f64, cfg: &MonitorConfig) -> Transition {
        let mut t = Transition::None;
        if r.is_bad {
            self.bad_frames += 1;
            self.good_frames = 0;
            if self.bad_frames >= cfg.frame_threshold {
                let since = *self.bad_since.get_or_insert(now);
                if now - since >= cfg.onset_delay_secs.max(0.0) {
                    if !self.slouching {
                        self.slouching = true;
                        t = Transition::StartedSlouching;
                    }
                    self.warning = warning_intensity(r.severity, cfg.intensity);
                }
            }
        } else {
            self.good_frames += 1;
            self.bad_frames = 0;
            self.bad_since = None;
            self.warning = 0.0;
            if self.good_frames >= cfg.good_frame_threshold && self.slouching {
                self.slouching = false;
                t = Transition::StoppedSlouching;
            }
        }
        t
    }
}

/// `severity^(1/intensity)`: higher intensity warns harder for the same slouch.
pub fn warning_intensity(severity: f64, intensity: f64) -> f64 {
    let i = if intensity > 0.0 { intensity } else { 1.0 };
    severity.clamp(0.0, 1.0).powf(1.0 / i)
}

/// Counts frames without a face to decide when the user has left.
#[derive(Clone, Debug, Default)]
pub struct AwayTracker {
    misses: u32,
    away: bool,
}

impl AwayTracker {
    pub fn is_away(&self) -> bool {
        self.away
    }
    pub fn reset(&mut self) {
        *self = AwayTracker::default();
    }
    /// Returns true when the away state changed.
    pub fn seen(&mut self) -> bool {
        self.misses = 0;
        std::mem::replace(&mut self.away, false)
    }
    /// Returns true when the away state changed.
    pub fn missed(&mut self) -> bool {
        self.misses = self.misses.saturating_add(1);
        if self.misses >= AWAY_FRAME_THRESHOLD && !self.away {
            self.away = true;
            return true;
        }
        false
    }
}

/// Smooth ramp toward a target level: rises slowly, falls three times faster,
/// stepped every ~33 ms like Dorso's blur timer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ramp {
    current: i32,
    target: i32,
}

impl Ramp {
    pub fn set_target(&mut self, level: f64) {
        self.target = (level.clamp(0.0, 1.0) * RAMP_MAX as f64).round() as i32;
    }
    pub fn target(&self) -> f64 {
        self.target as f64 / RAMP_MAX as f64
    }
    pub fn level(&self) -> f64 {
        self.current as f64 / RAMP_MAX as f64
    }
    pub fn is_settled(&self) -> bool {
        self.current == self.target
    }
    pub fn clear(&mut self) {
        self.current = 0;
        self.target = 0;
    }
    /// Advances one step; returns true if the level changed.
    pub fn tick(&mut self) -> bool {
        let before = self.current;
        if self.current < self.target {
            self.current = (self.current + RAMP_STEP_UP).min(self.target);
        } else if self.current > self.target {
            self.current = (self.current - RAMP_STEP_DOWN).max(self.target);
        }
        before != self.current
    }
}

/// Opacity of the blur layer for a ramp level (Dorso's compatibility formula).
pub fn blur_opacity(level: f64) -> f64 {
    (level.clamp(0.0, 1.0).sqrt() * 1.2).min(1.0)
}

/// Median of a non-empty slice of floats.
pub fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = values.len();
    Some(if n % 2 == 1 { values[n / 2] } else { (values[n / 2 - 1] + values[n / 2]) / 2.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(y: f64, w: f64) -> Sample {
        Sample { y, face_width: Some(w) }
    }

    fn cal() -> Calibration {
        // Corners seen between y=0.50 and 0.60, face up to 0.20 wide.
        create_calibration(&[s(0.60, 0.19), s(0.58, 0.20), s(0.50, 0.18), s(0.52, 0.19)], "cam").unwrap()
    }

    #[test]
    fn calibration_uses_extremes() {
        let c = cal();
        assert!((c.good_y - 0.60).abs() < 1e-9);
        assert!((c.bad_y - 0.50).abs() < 1e-9);
        assert!((c.range - 0.10).abs() < 1e-9);
        assert!((c.neutral_face_width - 0.20).abs() < 1e-9);
        assert_eq!(c.camera_id, "cam");
    }

    #[test]
    fn calibration_needs_four_samples() {
        assert!(create_calibration(&[s(0.5, 0.2); 3], "").is_none());
    }

    #[test]
    fn calibration_range_has_floor() {
        let c = create_calibration(&[s(0.5, 0.2); 4], "").unwrap();
        assert_eq!(c.range, MIN_POSTURE_RANGE);
    }

    #[test]
    fn upright_is_good() {
        let mut e = Evaluator::default();
        let r = e.evaluate(0.55, Some(0.19), &cal(), 0.03);
        assert!(!r.is_bad);
        assert_eq!(r.severity, 0.0);
    }

    #[test]
    fn slouch_below_dead_zone_is_bad_and_severity_grows() {
        let c = cal();
        let mut e = Evaluator::default();
        let mut last = 0.0;
        for _ in 0..SMOOTHING_WINDOW {
            last = e.evaluate(0.45, Some(0.19), &c, 0.03).severity;
        }
        assert!(e.is_slouching());
        // slouch 0.05 past bad line, dz 0.003 → (0.047)/(0.097)
        assert!((last - 0.047 / 0.097).abs() < 1e-6, "{last}");
        let mut e2 = Evaluator::default();
        let mut deeper = 0.0;
        for _ in 0..SMOOTHING_WINDOW {
            deeper = e2.evaluate(0.40, Some(0.19), &c, 0.03).severity;
        }
        assert!(deeper > last);
    }

    #[test]
    fn hysteresis_uses_lower_exit_threshold() {
        let c = cal();
        let dz = 0.5; // threshold 0.05, exit 0.035
        let mut e = Evaluator::default();
        for _ in 0..SMOOTHING_WINDOW {
            e.evaluate(0.44, None, &c, dz); // 0.06 below → bad
        }
        assert!(e.is_slouching());
        // 0.04 below: above exit threshold (0.035) → still bad while slouching
        for _ in 0..SMOOTHING_WINDOW {
            assert!(e.evaluate(0.46, None, &c, dz).is_bad);
        }
        // A fresh evaluator would not enter at 0.04 below.
        let mut fresh = Evaluator::default();
        assert!(!fresh.evaluate(0.46, None, &c, dz).is_bad);
    }

    #[test]
    fn forward_head_detected_with_min_severity() {
        let c = cal();
        let mut e = Evaluator::default();
        // ratio 1.1 > 1.05 → bad; severity (0.05/0.15)=0.33 → raised to 0.5
        let r = e.evaluate(0.55, Some(0.22), &c, 0.03);
        assert!(r.is_bad);
        assert!((r.severity - FORWARD_HEAD_MIN_SEVERITY).abs() < 1e-9);
    }

    #[test]
    fn monitor_waits_for_frame_threshold_then_clears() {
        let cfg = MonitorConfig::default();
        let mut m = Monitor::default();
        let bad = Reading { is_bad: true, severity: 1.0 };
        let good = Reading { is_bad: false, severity: 0.0 };
        for i in 0..BAD_FRAME_THRESHOLD - 1 {
            assert_eq!(m.process(bad, i as f64, &cfg), Transition::None);
        }
        assert_eq!(m.process(bad, 8.0, &cfg), Transition::StartedSlouching);
        assert_eq!(m.warning, 1.0);
        for i in 0..GOOD_FRAME_THRESHOLD - 1 {
            assert_eq!(m.process(good, 9.0 + i as f64, &cfg), Transition::None);
            assert_eq!(m.warning, 0.0);
        }
        assert_eq!(m.process(good, 20.0, &cfg), Transition::StoppedSlouching);
    }

    #[test]
    fn monitor_respects_onset_delay() {
        let cfg = MonitorConfig { onset_delay_secs: 5.0, ..Default::default() };
        let mut m = Monitor::default();
        let bad = Reading { is_bad: true, severity: 0.5 };
        for i in 0..20 {
            m.process(bad, i as f64 * 0.1, &cfg);
        }
        assert!(!m.slouching, "should still be waiting for onset delay");
        assert_eq!(m.process(bad, 10.0, &cfg), Transition::StartedSlouching);
    }

    #[test]
    fn intensity_curve() {
        assert!((warning_intensity(0.25, 1.0) - 0.25).abs() < 1e-9);
        assert!(warning_intensity(0.25, 0.08) < 0.01); // gentle
        assert!(warning_intensity(0.25, 1.2) > 0.25); // aggressive
        assert_eq!(warning_intensity(2.0, 1.0), 1.0);
        assert!((warning_intensity(0.25, 0.0) - 0.25).abs() < 1e-9);
    }

    #[test]
    fn away_after_threshold_misses() {
        let mut a = AwayTracker::default();
        for _ in 0..AWAY_FRAME_THRESHOLD - 1 {
            assert!(!a.missed());
        }
        assert!(a.missed());
        assert!(a.is_away());
        assert!(!a.missed());
        assert!(a.seen());
        assert!(!a.is_away());
    }

    #[test]
    fn ramp_rises_slowly_and_falls_fast() {
        let mut r = Ramp::default();
        r.set_target(1.0);
        let mut steps = 0;
        while r.tick() {
            steps += 1;
        }
        assert_eq!(steps, RAMP_MAX);
        r.set_target(0.0);
        steps = 0;
        while r.tick() {
            steps += 1;
        }
        assert_eq!(steps, (RAMP_MAX + 2) / 3);
        assert_eq!(r.level(), 0.0);
    }

    #[test]
    fn opacity_curve() {
        assert_eq!(blur_opacity(0.0), 0.0);
        assert_eq!(blur_opacity(1.0), 1.0);
        assert!(blur_opacity(0.25) > 0.5);
    }

    #[test]
    fn median_works() {
        assert_eq!(median(&mut []), None);
        assert_eq!(median(&mut [3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&mut [4.0, 1.0, 2.0, 3.0]), Some(2.5));
    }
}
