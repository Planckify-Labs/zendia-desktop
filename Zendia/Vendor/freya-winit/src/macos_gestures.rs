//! macOS touchpad swipe gesture hooks (`NSEventTypeSwipe` three-finger vertical swipes to top/bottom,
//! plus Zen's `override-system-swipe-gestures` support).
//!
//! On macOS, winit already forwards `WindowEvent::PinchGesture` and `WindowEvent::DoubleTapGesture`
//! (two-finger smart magnify), and delivers two-finger horizontal scroll wheel phases for history
//! navigation. Three-finger swipe up/down (`NSEventMaskSwipe`) is not exposed by winit, so we
//! install a lightweight local `NSEvent` monitor when running on macOS.

/// Classification of a macOS `NSEventTypeSwipe` delta vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacOsSwipeAxis {
    /// Three-finger swipe upward (`deltaY > 0`): scroll to top (`browser.gesture.swipe.up`).
    VerticalUp,
    /// Three-finger swipe downward (`deltaY < 0`): scroll to bottom (`browser.gesture.swipe.down`).
    VerticalDown,
    /// Horizontal swipe (`|deltaX| >= |deltaY|`): handled by Zendia's swipe tracker.
    Horizontal { right: bool },
}

/// Classify an `NSEventTypeSwipe` `(delta_x, delta_y)` pair into a discrete swipe axis.
/// Returns `None` if both deltas are zero or NaN.
pub fn classify_macos_swipe_delta(delta_x: f64, delta_y: f64) -> Option<MacOsSwipeAxis> {
    if !delta_x.is_finite() || !delta_y.is_finite() {
        return None;
    }
    let ax = delta_x.abs();
    let ay = delta_y.abs();
    if ax < f64::EPSILON && ay < f64::EPSILON {
        return None;
    }
    if ay > ax {
        if delta_y > 0.0 {
            Some(MacOsSwipeAxis::VerticalUp)
        } else {
            Some(MacOsSwipeAxis::VerticalDown)
        }
    } else {
        Some(MacOsSwipeAxis::Horizontal { right: delta_x > 0.0 })
    }
}

/// Handle returned by [`install_macos_swipe_monitor`]; dropping it removes the `NSEvent` monitor.
#[cfg(target_os = "macos")]
pub struct MacOsGestureMonitor {
    monitor: *mut objc2::runtime::AnyObject,
}

#[cfg(target_os = "macos")]
impl Drop for MacOsGestureMonitor {
    fn drop(&mut self) {
        if !self.monitor.is_null() {
            unsafe {
                let _: () = objc2::msg_send![objc2::class!(NSEvent), removeMonitor: self.monitor];
            }
            self.monitor = std::ptr::null_mut();
        }
    }
}

/// Whether Zendia should consume macOS horizontal swipe events so its own back/forward and space
/// swipes take precedence over system swipe gestures (`zen.widget.macos.override-system-swipe-gestures`).
pub fn override_system_swipe_gestures() -> bool {
    std::env::var("ZENDIA_MACOS_OVERRIDE_SWIPE")
        .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_vertical_and_horizontal_swipes() {
        assert_eq!(
            classify_macos_swipe_delta(0.0, 1.0),
            Some(MacOsSwipeAxis::VerticalUp)
        );
        assert_eq!(
            classify_macos_swipe_delta(0.0, -1.0),
            Some(MacOsSwipeAxis::VerticalDown)
        );
        assert_eq!(
            classify_macos_swipe_delta(1.0, 0.2),
            Some(MacOsSwipeAxis::Horizontal { right: true })
        );
        assert_eq!(
            classify_macos_swipe_delta(-1.0, 0.2),
            Some(MacOsSwipeAxis::Horizontal { right: false })
        );
        assert_eq!(classify_macos_swipe_delta(0.0, 0.0), None);
        assert_eq!(classify_macos_swipe_delta(f64::NAN, 1.0), None);
    }
}
