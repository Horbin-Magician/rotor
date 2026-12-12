use super::{Keys, Modifier, Sample};
use ::windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO, VIRTUAL_KEY, VK_LBUTTON, VK_LCONTROL,
    VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MBUTTON, VK_RBUTTON, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
    VK_RWIN, VK_XBUTTON1, VK_XBUTTON2,
};

fn last_input() -> Option<u32> {
    let mut input = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetLastInputInfo(&mut input) }
        .as_bool()
        .then_some(input.dwTime)
}

fn down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

pub(super) fn sample() -> Sample {
    let mut keys = Keys::Released;
    for (key, modifier) in [
        (VK_LCONTROL, Modifier::Control),
        (VK_RCONTROL, Modifier::Control),
        (VK_LSHIFT, Modifier::Shift),
        (VK_RSHIFT, Modifier::Shift),
        (VK_LMENU, Modifier::Alt),
        (VK_RMENU, Modifier::Alt),
        (VK_LWIN, Modifier::Platform),
        (VK_RWIN, Modifier::Platform),
    ] {
        if down(key) {
            if keys != Keys::Released {
                keys = Keys::Blocked;
                break;
            }
            keys = Keys::Single(modifier);
        }
    }
    let activity = last_input();
    if activity.is_none()
        || (keys != Keys::Released
            && [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
                .into_iter()
                .any(down))
    {
        keys = Keys::Blocked;
    }
    Sample {
        keys,
        activity: activity.unwrap_or_default(),
    }
}

pub(super) fn interrupted(previous: Sample, next: Sample) -> bool {
    // Reject any additional input while held or between taps. Windows also
    // timestamps pointer motion, so err on the side of cancelling the gesture.
    previous.keys == next.keys && previous.activity != next.activity
}
