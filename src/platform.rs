//! What a Windows program without a console window needs to talk to the user.
//! Elsewhere the console and the log are already there.

/// A Windows release has no console of its own; started from one, it writes there.
pub fn attach_console() {
    #[cfg(windows)]
    // SAFETY: no arguments to get wrong; failing (no parent console) changes nothing.
    unsafe {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// Started from the menu, a failed start is otherwise seen nowhere.
pub fn tell_failure(error: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let text = wide(&format!("Maptorium could not start:\n\n{error}"));
        let caption = wide("Maptorium");
        // SAFETY: both strings end in a zero and outlive the call.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                caption.as_ptr(),
                MB_ICONERROR | MB_OK,
            );
        }
    }
    #[cfg(not(windows))]
    let _ = error;
}
