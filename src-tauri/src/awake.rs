//! macOS puts an app to sleep that has no visible window ("App Nap"): all its threads get the lowest
//! priority there is, below every process its agents start. This app is a server, for phones, other
//! hosts and agents, whether somebody looks at it or not.

use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

/// No App Nap for the life of the process. The Mac itself may still go to sleep.
pub fn stay() {
    // `LatencyCritical` is what counts: without it the hidden app does not nap, but still ranks
    // below ordinary processes (28 instead of 31 and more, macOS 26), and beside busy ones it stood
    // still for a minute.
    let options = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep | NSActivityOptions::LatencyCritical;
    let reason = NSString::from_str("Coocoo serves its agents and other devices");
    let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &reason);
    // It lasts as long as the object.
    std::mem::forget(activity);
}
