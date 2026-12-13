//! Android power-monitor stubs.

use futures::channel::mpsc::UnboundedSender;

use super::PowerEvent;

pub fn system_idle_time() -> u64 {
    0
}

pub(super) fn screen_locked() -> bool {
    false
}

pub fn thermal_state() -> &'static str {
    "nominal"
}

pub fn on_battery_power() -> bool {
    false
}

pub(super) type Assertion = ();

pub(super) fn create_assertion(_blocker_type: &str) -> Option<Assertion> {
    Some(())
}

pub(super) fn release_assertion(_assertion: Assertion) {}

pub fn watch(_events: UnboundedSender<PowerEvent>) {}

pub fn animations_disabled() -> bool {
    false
}

pub fn watch_accessibility_display(_changed: UnboundedSender<()>) {}
