use cidre::{core_audio as ca, os};

use super::DEVICE_IS_RUNNING_SOMEWHERE;
use super::state::SharedContext;

/// The device list on the system object. Watched so devices plugged in later (a USB or
/// Bluetooth microphone) get a running-state listener too.
pub(super) const HW_DEVICES: ca::PropAddr = ca::PropAddr {
    selector: ca::PropSelector::HW_DEVICES,
    scope: ca::PropScope::GLOBAL,
    element: ca::PropElement::MAIN,
};

const DEVICE_INPUT_STREAMS: ca::PropAddr = ca::PropAddr {
    selector: ca::PropSelector::DEVICE_STREAMS,
    scope: ca::PropScope::INPUT,
    element: ca::PropElement::MAIN,
};

pub(super) struct ListenerData {
    pub(super) ctx: SharedContext,
}

pub(super) fn is_mic_running(device: &ca::Device) -> Option<bool> {
    device
        .prop::<u32>(&DEVICE_IS_RUNNING_SOMEWHERE)
        .map(|v| v != 0)
        .ok()
}

fn has_input_streams(device: &ca::Device) -> bool {
    device
        .prop_size(&DEVICE_INPUT_STREAMS)
        .is_ok_and(|size| size > 0)
}

/// Every audio device the system currently lists, input-capable or not.
pub(super) fn all_devices() -> os::Result<Vec<ca::Device>> {
    ca::System::devices()
}

/// Folds per-device running states: running when any device runs, idle when at least one
/// device could be read and none runs, unknown when no device could be read.
pub(super) fn combine_running(states: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
    let mut combined = None;
    for state in states.into_iter().flatten() {
        if state {
            return Some(true);
        }
        combined = Some(false);
    }
    combined
}

/// Whether any input-capable device is running somewhere, not only the default input. Apps
/// such as Microsoft Teams pick their own microphone, so a meeting can run on a USB mic while
/// the default input stays idle.
pub(super) fn any_input_running(devices: &[ca::Device]) -> Option<bool> {
    combine_running(
        devices
            .iter()
            .filter(|device| has_input_streams(device))
            .map(is_mic_running),
    )
}

/// `any_input_running` over a fresh device list.
pub(super) fn any_input_device_running() -> Option<bool> {
    all_devices()
        .ok()
        .and_then(|devices| any_input_running(&devices))
}

/// Running-state changes on any device. The worker thread re-reads every input device, so
/// this callback stays cheap and never touches app lookups on CoreAudio's notification thread.
pub(super) extern "C-unwind" fn device_listener(
    _obj_id: ca::Obj,
    number_addresses: u32,
    addresses: *const ca::PropAddr,
    client_data: *mut (),
) -> os::Status {
    let data = unsafe { &*(client_data as *const ListenerData) };
    if !data.ctx.listener_callbacks_active() {
        return os::Status::NO_ERR;
    }
    let addresses = unsafe { std::slice::from_raw_parts(addresses, number_addresses as usize) };

    if addresses
        .iter()
        .any(|addr| addr.selector == ca::PropSelector::DEVICE_IS_RUNNING_SOMEWHERE)
    {
        data.ctx.request_state_refresh();
    }

    os::Status::NO_ERR
}

/// Device list changes: the worker re-registers device listeners and re-reads the state.
pub(super) extern "C-unwind" fn system_listener(
    _obj_id: ca::Obj,
    number_addresses: u32,
    addresses: *const ca::PropAddr,
    client_data: *mut (),
) -> os::Status {
    let data = unsafe { &*(client_data as *const ListenerData) };
    if !data.ctx.listener_callbacks_active() {
        return os::Status::NO_ERR;
    }
    let addresses = unsafe { std::slice::from_raw_parts(addresses, number_addresses as usize) };

    if addresses
        .iter()
        .any(|addr| addr.selector == ca::PropSelector::HW_DEVICES)
    {
        data.ctx.request_device_resync();
    }

    os::Status::NO_ERR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_running_device_counts_as_mic_in_use() {
        assert_eq!(
            combine_running([Some(false), None, Some(true)]),
            Some(true)
        );
    }

    #[test]
    fn readable_idle_devices_report_idle() {
        assert_eq!(combine_running([Some(false), None]), Some(false));
    }

    #[test]
    fn unreadable_or_missing_devices_report_unknown() {
        assert_eq!(combine_running([None, None]), None);
        assert_eq!(combine_running(std::iter::empty()), None);
    }
}
