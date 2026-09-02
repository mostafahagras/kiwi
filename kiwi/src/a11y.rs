use objc2_application_services::AXIsProcessTrusted;

pub fn is_process_trusted() -> bool {
    // The generated binding mirrors Apple's AXIsProcessTrusted API.
    unsafe { AXIsProcessTrusted() }
}
