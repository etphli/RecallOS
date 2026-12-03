#[cfg(target_os = "macos")]
pub(crate) fn plugged_in() -> bool {
    use core_foundation::{
        base::{CFType, CFTypeRef, TCFType},
        string::{CFString, CFStringRef},
    };

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
        fn IOPSGetProvidingPowerSourceType(snapshot: CFTypeRef) -> CFStringRef;
    }

    unsafe {
        let snapshot = IOPSCopyPowerSourcesInfo();
        if snapshot.is_null() {
            return false;
        }
        let snapshot = CFType::wrap_under_create_rule(snapshot);
        let source = IOPSGetProvidingPowerSourceType(snapshot.as_CFTypeRef());
        !source.is_null() && CFString::wrap_under_get_rule(source).to_string() == "AC Power"
    }
}

#[cfg(windows)]
pub(crate) fn plugged_in() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) != 0 && status.ACLineStatus == 1 }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn plugged_in() -> bool {
    false
}
