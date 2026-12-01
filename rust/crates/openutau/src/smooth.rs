//! Port of `Controls/SmoothViewport.cs`: wheel steps glide to their target along a
//! jerk-free quartic that comes to rest after `DURATION`, and steps arriving mid-glide
//! continue from the current position and speed.
//!
//! The owner keeps the values (scroll offsets, zoom); glides only say what to set.

use std::time::Instant;

pub const DURATION: f64 = 0.18;

/// Whether a wheel delta comes from a notched wheel rather than a precision touchpad.
pub fn is_wheel_step(delta: f64) -> bool {
    delta != 0.0 && (delta - delta.round()).abs() < 1e-6
}

#[derive(Clone, Copy)]
struct Motion {
    p0: f64,
    distance: f64,
    v0: f64,
    start: Instant,
}

impl Motion {
    fn ease_out(from: f64, target: f64, now: Instant) -> Self {
        Motion { p0: from, distance: target - from, v0: 3.0 * (target - from) / DURATION, start: now }
    }

    fn target(&self) -> f64 {
        self.p0 + self.distance
    }

    fn retarget(&self, target: f64, now: Instant) -> Self {
        let p = self.position(now);
        let mut v = self.velocity(now);
        let d = target - p;
        // Starting faster than this would overshoot the target.
        if v * d > 0.0 && v.abs() > 4.0 * d.abs() / DURATION {
            v = 4.0 * d / DURATION;
        }
        Motion { p0: p, distance: d, v0: v, start: now }
    }

    fn progress(&self, now: Instant) -> f64 {
        (now.duration_since(self.start).as_secs_f64() / DURATION).clamp(0.0, 1.0)
    }

    fn done(&self, now: Instant) -> bool {
        self.progress(now) >= 1.0
    }

    fn position(&self, now: Instant) -> f64 {
        let s = self.progress(now);
        let (d, v) = (self.distance, self.v0 * DURATION);
        self.p0 + (((3.0 * d - v) * s + (3.0 * v - 8.0 * d)) * s + (6.0 * d - 3.0 * v)) * s * s + v * s
    }

    fn velocity(&self, now: Instant) -> f64 {
        let s = self.progress(now);
        let (d, v) = (self.distance, self.v0 * DURATION);
        (((4.0 * (3.0 * d - v) * s + 3.0 * (3.0 * v - 8.0 * d)) * s + 2.0 * (6.0 * d - 3.0 * v)) * s + v) / DURATION
    }
}

/// A scroll offset or another value of the view gliding to its target.
#[derive(Default)]
pub struct ValueGlide {
    motion: Option<Motion>,
    last_set: f64,
    active: bool,
}

impl ValueGlide {
    fn moved_elsewhere(&self, current: f64) -> bool {
        (current - self.last_set).abs() > 1e-6
    }

    /// Returns the value to set now when not animating.
    pub fn by(&mut self, current: f64, amount: f64, min: f64, max: f64, animate: bool) -> Option<f64> {
        let now = Instant::now();
        let continuing = self.active && !self.moved_elsewhere(current);
        let base = match (continuing, self.motion) {
            (true, Some(motion)) => motion.target(),
            _ => current,
        };
        let target = crate::state::clamp(base + amount, min, max);
        if !animate {
            self.active = false;
            self.last_set = target;
            return Some(target);
        }
        self.motion = Some(match (continuing, self.motion) {
            (true, Some(motion)) => motion.retarget(target, now),
            _ => Motion::ease_out(current, target, now),
        });
        self.last_set = current;
        self.active = true;
        None
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// The value for this frame, or `None` when the glide has ended or was taken over
    /// (thumb drag, auto-scroll, a jump).
    pub fn step(&mut self, now: Instant, current: f64, min: f64, max: f64) -> Option<f64> {
        if !self.active {
            return None;
        }
        if self.moved_elsewhere(current) {
            self.active = false;
            return None;
        }
        let motion = self.motion?;
        let value = crate::state::clamp(motion.position(now), min, max);
        self.active = !motion.done(now);
        Some(value)
    }

    /// Records what the owner actually set, after its own clamping.
    pub fn set_applied(&mut self, value: f64) {
        self.last_set = value;
    }

    pub fn cancel(&mut self) {
        self.active = false;
    }
}

/// Zooms in log scale, applied to the view in steps of `(1 + 2 * delta)` like
/// `OnXZoomed`.
#[derive(Default)]
pub struct ZoomGlide {
    motion: Option<Motion>,
    applied: f64,
    pub anchor: (f64, f64),
    active: bool,
}

const MIN_FACTOR: f64 = 0.01;

impl ZoomGlide {
    /// Returns the delta to zoom by now when not animating.
    pub fn by(&mut self, anchor: (f64, f64), delta: f64, animate: bool) -> Vec<f64> {
        if !animate {
            let mut deltas = self.finish();
            deltas.push(delta);
            return deltas;
        }
        self.anchor = anchor;
        let now = Instant::now();
        let step = (1.0 + 2.0 * delta).max(MIN_FACTOR).ln();
        match (self.active, self.motion) {
            (true, Some(motion)) => self.motion = Some(motion.retarget(motion.target() + step, now)),
            _ => {
                self.applied = 0.0;
                self.motion = Some(Motion::ease_out(0.0, step, now));
            }
        }
        self.active = true;
        Vec::new()
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn step(&mut self, now: Instant) -> Option<f64> {
        if !self.active {
            return None;
        }
        let motion = self.motion?;
        let delta = self.apply_up_to(motion.position(now));
        self.active = !motion.done(now);
        delta
    }

    /// Jumps to the end of the glide; returns the remaining zoom to apply.
    pub fn finish(&mut self) -> Vec<f64> {
        let mut deltas = Vec::new();
        if self.active {
            if let Some(motion) = self.motion {
                deltas.extend(self.apply_up_to(motion.target()));
            }
        }
        self.active = false;
        deltas
    }

    fn apply_up_to(&mut self, next: f64) -> Option<f64> {
        let step = next - self.applied;
        if step == 0.0 {
            return None;
        }
        self.applied = next;
        Some((step.exp() - 1.0) / 2.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_notches_are_wheel_steps_and_fractions_are_not() {
        assert!(is_wheel_step(1.0));
        assert!(is_wheel_step(-2.0));
        assert!(!is_wheel_step(0.25));
        assert!(!is_wheel_step(0.0));
    }

    #[test]
    fn immediate_scroll_is_clamped_to_the_range() {
        let mut glide = ValueGlide::default();

        let value = glide.by(10.0, -50.0, 0.0, 100.0, false);

        assert_eq!(value, Some(0.0));
    }

    #[test]
    fn glide_ends_on_its_target() {
        let mut glide = ValueGlide::default();
        glide.by(0.0, 30.0, 0.0, 100.0, true);
        let later = Instant::now() + std::time::Duration::from_secs(1);

        let value = glide.step(later, 0.0, 0.0, 100.0);

        assert_eq!(value, Some(30.0));
        assert!(!glide.is_active());
    }
}
