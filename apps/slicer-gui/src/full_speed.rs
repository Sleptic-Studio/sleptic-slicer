// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Keeps the app's work at full speed when its window is not in front.
//!
//! Windows 11 slows the threads of a process whose window is behind others
//! or on another screen (power throttling, "EcoQoS": low clocks, efficiency
//! cores). A slice started and left to run behind a browser took twice as
//! long as the same slice from the command line (a 306-part stack: geometry
//! 62 s against 30 s, analysis 55 s against 27 s). The app only uses the CPU
//! while it works, so it opts out: its idle cost is unchanged.

/// Asks Windows not to slow this process down; whether it agreed.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn opt_out_of_power_throttling() -> bool {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
    };
    // Control the execution speed, and turn its throttling off.
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: the pseudo-handle of this process and a state of the size given.
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&state as *const PROCESS_POWER_THROTTLING_STATE).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        ) != 0
    }
}

/// Nothing slows the process on other systems.
#[cfg(not(windows))]
pub(crate) fn opt_out_of_power_throttling() -> bool {
    true
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    #[allow(unsafe_code)]
    fn the_app_asks_windows_not_to_throttle_it() {
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, GetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling,
        };
        assert!(super::opt_out_of_power_throttling());
        let mut state = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: 0, StateMask: 0 };
        // SAFETY: as above, reading into a state of the size given.
        let read = unsafe {
            GetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                (&mut state as *mut PROCESS_POWER_THROTTLING_STATE).cast(),
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        };
        assert_ne!(read, 0, "the throttling state could not be read");
        assert_eq!(state.ControlMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_EXECUTION_SPEED);
        assert_eq!(state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED, 0, "execution speed is still throttled");
    }
}
