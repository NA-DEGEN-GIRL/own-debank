use std::ptr::{null, without_provenance};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, TRUE, WAIT_ABANDONED, WAIT_OBJECT_0},
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{CreateMutexW, GetCurrentThreadId, WaitForSingleObject},
        },
        UI::WindowsAndMessaging::{
            EnumThreadWindows, FindWindowW, GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsIconic, LR_SHARED, LoadImageW,
            SM_CXICON, SM_CXSMICON, SW_RESTORE, SendMessageW, SetForegroundWindow, ShowWindow, WM_SETICON,
        },
    },
    core::{BOOL, w},
};

/// Two processes would overwrite each other's files. False when another one runs; its window comes to the front.
pub fn claim_instance() -> bool {
    // Safety: plain Win32 calls with static strings. The handle stays open until the process ends.
    unsafe {
        let mutex = CreateMutexW(null(), TRUE, w!("own-debank"));
        if mutex.is_null() || GetLastError() != ERROR_ALREADY_EXISTS {
            return true;
        }
        // The class name of winit; the title alone would also match a folder window.
        let window = FindWindowW(w!("Window Class"), w!("own-debank"));
        if window.is_null() {
            // The other one is either closing, or starting and about to show its window.
            return matches!(WaitForSingleObject(mutex, 3000), WAIT_OBJECT_0 | WAIT_ABANDONED);
        }
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
        false
    }
}

/// Gives the windows of this thread the icon of the exe (resource 1). Call after they were created.
pub fn set_icon() {
    unsafe extern "system" fn each(window: HWND, _: LPARAM) -> BOOL {
        // Safety: `window` is valid during the call; shared icons are never freed.
        unsafe {
            for (kind, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
                let size = GetSystemMetrics(metric);
                let icon = LoadImageW(GetModuleHandleW(null()), without_provenance(1), IMAGE_ICON, size, size, LR_SHARED);
                if !icon.is_null() {
                    SendMessageW(window, WM_SETICON, kind as usize, icon as isize);
                }
            }
        }
        TRUE
    }
    // Safety: the callback has the right signature and keeps nothing.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), 0) };
}
