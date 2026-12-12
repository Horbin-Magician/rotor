use super::{Keys, Modifier, Sample};
use core_graphics::{
    event::{CGEventFlags, CGEventType},
    event_source::CGEventSourceStateID,
};

const SESSION: CGEventSourceStateID = CGEventSourceStateID::CombinedSessionState;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceFlagsState(source: CGEventSourceStateID) -> CGEventFlags;
    fn CGEventSourceCounterForEventType(source: CGEventSourceStateID, kind: CGEventType) -> u32;
    fn CGEventSourceButtonState(source: CGEventSourceStateID, button: u32) -> bool;
}

fn count(kind: CGEventType) -> u32 {
    unsafe { CGEventSourceCounterForEventType(SESSION, kind) }
}

/// Quartz counts non-modifier key presses, excluding auto-repeat.
pub fn key_down_count() -> u32 {
    count(CGEventType::KeyDown)
}

pub(super) fn sample() -> Sample {
    use CGEventType::*;
    let flags = unsafe { CGEventSourceFlagsState(SESSION) };
    let held = flags
        & (CGEventFlags::CGEventFlagShift
            | CGEventFlags::CGEventFlagControl
            | CGEventFlags::CGEventFlagAlternate
            | CGEventFlags::CGEventFlagCommand
            | CGEventFlags::CGEventFlagSecondaryFn);
    let keys = if held.is_empty() {
        Keys::Released
    } else if (0..5).any(|button| unsafe { CGEventSourceButtonState(SESSION, button) }) {
        Keys::Blocked
    } else {
        match held {
            CGEventFlags::CGEventFlagShift => Keys::Single(Modifier::Shift),
            CGEventFlags::CGEventFlagControl => Keys::Single(Modifier::Control),
            CGEventFlags::CGEventFlagAlternate => Keys::Single(Modifier::Alt),
            CGEventFlags::CGEventFlagCommand => Keys::Single(Modifier::Platform),
            _ => Keys::Blocked,
        }
    };
    let activity = [
        FlagsChanged,
        KeyDown,
        KeyUp,
        LeftMouseDown,
        RightMouseDown,
        OtherMouseDown,
        ScrollWheel,
    ]
    .into_iter()
    .map(count)
    .fold(0, u32::wrapping_add);
    Sample { keys, activity }
}

pub(super) fn interrupted(previous: Sample, next: Sample) -> bool {
    // A press or release should account for exactly one flags-changed event.
    next.activity.wrapping_sub(previous.activity) != u32::from(previous.keys != next.keys)
}
