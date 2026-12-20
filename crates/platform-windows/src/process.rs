//! Process information and thread scheduling.

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, FILETIME, GetLastError, HANDLE, HWND, LPARAM, STILL_ACTIVE,
};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Power::{
    PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired, PowerSetRequest,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::SystemInformation::{GetSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO};
use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentThread, GetExitCodeProcess, GetProcessTimes, GetSystemTimes, OpenProcess,
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW, REASON_CONTEXT, REASON_CONTEXT_0, SetThreadPriority, THREAD_PRIORITY,
    THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_NORMAL, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE,
    SetForegroundWindow, ShowWindow,
};
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR, w};

/// Marks the running app with a named mutex so a second launch can tell it is
/// not the first. Dropping it frees the name; Windows also frees it when the
/// process ends, crash included.
pub struct SingleInstance(Option<HANDLE>);

// SAFETY: a mutex handle is a kernel handle; any thread may close it.
unsafe impl Send for SingleInstance {}
unsafe impl Sync for SingleInstance {}

impl SingleInstance {
    /// Claims `name` for this process. Returns `None` when another holder
    /// already has it. If Windows refuses to create the mutex, the claim is
    /// granted without one: a failed check must not stop the app from opening.
    pub fn acquire(name: &str) -> Option<Self> {
        let name = HSTRING::from(format!(r"Local\{name}"));
        // SAFETY: `name` lives until the call returns.
        match unsafe { CreateMutexW(None, false, &name) } {
            // The handle is valid even when the mutex already existed; close it.
            Ok(handle) if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS => {
                // SAFETY: `handle` was just opened and is closed once.
                let _ = unsafe { CloseHandle(handle) };
                None
            }
            Ok(handle) => Some(Self(Some(handle))),
            Err(e) => {
                log::warn!("Could not create the single instance mutex: {e}");
                Some(Self(None))
            }
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            // SAFETY: `handle` was created in `acquire` and is closed once.
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}

/// Restores and brings forward the main window of another running process of
/// this same executable (by file name). Returns whether it found one.
///
/// A process the user just launched may take the foreground, so the second
/// launch hands it to the first instance before it exits.
pub fn activate_other_instance() -> bool {
    let Some(own) = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_ascii_lowercase())) else {
        return false;
    };
    struct Search {
        own: std::ffi::OsString,
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` is the `Search` borrowed by `EnumWindows` below.
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        // SAFETY: plain queries on a window handle Windows gave us.
        let main = unsafe { IsWindowVisible(hwnd).as_bool() && GetWindow(hwnd, GW_OWNER).is_err() };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if main && pid != search.pid && image_file_name(pid).is_some_and(|name| name == search.own) {
            search.found = Some(hwnd);
            return false.into();
        }
        true.into()
    }
    let mut search = Search { own, pid: std::process::id(), found: None };
    // SAFETY: `search` outlives the enumeration, which runs synchronously.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut search as *mut Search as isize)) };
    let Some(hwnd) = search.found else {
        return false;
    };
    // SAFETY: `hwnd` is a top-level window found above; a stale handle only makes these fail.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
    true
}

/// Keeps the PC from going to sleep by itself, or lets it again. Windows ties it
/// to the calling thread: always call it from the same one. The screen may still
/// turn off.
pub fn keep_awake(on: bool) -> bool {
    use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
    let state = if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
    // SAFETY: plain call; it returns 0 when it fails.
    unsafe { SetThreadExecutionState(state) }.0 != 0
}

/// Keeps a window of this process out of every screen capture (or lets it back
/// in): what is behind it shows instead. `hwnd` is the raw window handle.
pub fn exclude_from_capture(hwnd: isize, on: bool) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    };
    let affinity = if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    // SAFETY: plain call; with a handle that is not a window of ours it fails.
    let result = unsafe { SetWindowDisplayAffinity(HWND(hwnd as *mut _), affinity) };
    if let Err(e) = &result {
        log::warn!("Could not change whether the window is captured: {e}");
    }
    result.is_ok()
}

/// Sends a file or folder to the Recycle Bin, without asking anything.
pub fn recycle(path: &std::path::Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NO_UI, SHFILEOPSTRUCTW, SHFileOperationW};
    if !path.is_absolute() {
        return Err("the path is not absolute".into());
    }
    // A list of paths: each ends in a zero, and the list in another.
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: windows::core::PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NO_UI).0 as u16,
        ..Default::default()
    };
    // SAFETY: `from` outlives the call and is doubly terminated.
    match unsafe { SHFileOperationW(&mut operation) } {
        0 if !operation.fAnyOperationsAborted.as_bool() => Ok(()),
        code => Err(format!("Windows could not move it to the Recycle Bin ({code})")),
    }
}

/// Whether the main mouse button is down now, also while Windows itself moves
/// a window and the app gets no mouse events.
pub fn mouse_button_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    // SAFETY: plain queries. The key state is the physical button, so it
    // depends on whether the user swapped them.
    unsafe {
        let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
        GetAsyncKeyState(button.0.into()) < 0
    }
}

/// Where the pointer is inside `hwnd` (a raw window handle), in physical pixels
/// from its client corner. It may be outside.
pub fn pointer_in_window(hwnd: isize) -> Option<(i32, i32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut point = POINT::default();
    // SAFETY: valid out pointer; a stale handle only makes the call fail.
    unsafe {
        GetCursorPos(&mut point).ok()?;
        ScreenToClient(HWND(hwnd as *mut _), &mut point).as_bool().then_some((point.x, point.y))
    }
}

/// Makes `owner` the owner of `hwnd` (raw handles of windows of this process):
/// it stays above it and hides with it when it is minimized.
pub fn set_window_owner(hwnd: isize, owner: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{GWLP_HWNDPARENT, SetWindowLongPtrW};
    // SAFETY: plain call; with a stale handle it fails and changes nothing.
    unsafe { SetWindowLongPtrW(HWND(hwnd as *mut _), GWLP_HWNDPARENT, owner) };
}

/// Lower-case file name of the executable of process `pid`.
fn image_file_name(pid: u32) -> Option<std::ffi::OsString> {
    // SAFETY: limited query access; the handle is closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: `buffer` holds `len` wide characters.
    let read = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut len) };
    let _ = unsafe { CloseHandle(process) };
    read.ok()?;
    let path = std::path::PathBuf::from(String::from_utf16_lossy(&buffer[..len as usize]));
    path.file_name().map(|n| n.to_ascii_lowercase())
}

/// Sends the output of a GUI build (no console of its own) to the console of
/// the process that started it, if it has one. Used by the command line modes.
pub fn attach_parent_console() {
    // Fails harmlessly when there is no parent console.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Whether process `pid` is still running (also when it belongs to another user).
pub fn is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: the handle is only used while open and is closed below.
    unsafe {
        let process = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(process) => process,
            Err(e) => return e.code() == ERROR_ACCESS_DENIED.to_hresult(),
        };
        let mut code = 0u32;
        let running = GetExitCodeProcess(process, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let _ = CloseHandle(process);
        running
    }
}

/// Runs `work` on its own thread named `name`, catching panics.
pub fn spawn_detached(name: &str, work: impl FnOnce() + Send + 'static) {
    let clean: String = name.chars().filter(|&c| c != '\0').collect();
    let spawned = std::thread::Builder::new().name(clean).spawn(move || {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
            log::error!("A detached thread panicked");
        }
    });
    if let Err(e) = spawned {
        log::error!("Could not create thread {name}: {e}");
    }
}

/// CPU seconds (user + kernel) consumed by the process.
pub fn cpu_time_secs() -> f64 {
    let (mut creation, mut exit, mut kernel, mut user) = Default::default();
    // SAFETY: the pseudo handle is always valid and the four out pointers are live.
    if unsafe { GetProcessTimes(GetCurrentProcess(), &mut creation, &mut exit, &mut kernel, &mut user) }.is_err() {
        return 0.0;
    }
    let secs = |t: FILETIME| ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) as f64 / 1e7;
    secs(kernel) + secs(user)
}

/// CPU seconds of the whole PC, added up over every core: (busy, total).
pub fn system_cpu_secs() -> Option<(f64, f64)> {
    let (mut idle, mut kernel, mut user) = Default::default();
    // SAFETY: the three out pointers are live.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    let secs = |t: FILETIME| ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) as f64 / 1e7;
    // Kernel time includes idle time.
    let total = secs(kernel) + secs(user);
    Some((total - secs(idle), total))
}

/// Thread quality-of-service class (mapped to Windows thread priorities).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadQos {
    /// Per-frame or per-audio-block deadlines.
    UserInteractive,
    /// Work someone is waiting for (decoding, network).
    UserInitiated,
    /// Background work with no strict deadline.
    Utility,
}

/// Sets the priority of the calling thread. Returns `false` if Windows rejects it.
pub fn set_thread_qos(qos: ThreadQos) -> bool {
    let priority: THREAD_PRIORITY = match qos {
        ThreadQos::UserInteractive => THREAD_PRIORITY_TIME_CRITICAL,
        ThreadQos::UserInitiated => THREAD_PRIORITY_ABOVE_NORMAL,
        ThreadQos::Utility => THREAD_PRIORITY_NORMAL,
    };
    // SAFETY: only changes the priority of the calling thread's pseudo handle.
    unsafe { SetThreadPriority(GetCurrentThread(), priority) }.is_ok()
}

/// Physical memory of the process (working set), in bytes.
pub fn phys_footprint() -> Option<u64> {
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: `counters` has the size passed in `cb`.
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) }.ok()?;
    Some(counters.WorkingSetSize as u64)
}

/// Whether the app runs from a package (Microsoft Store), which Windows updates.
pub fn is_packaged() -> bool {
    use windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE;
    use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
    let mut length = 0;
    // SAFETY: without a buffer it only says how long the name is.
    unsafe { GetCurrentPackageFullName(&mut length, None) != APPMODEL_ERROR_NO_PACKAGE }
}

/// Text value of a macOS `sysctl` key. Windows equivalents are answered where they exist.
pub fn sysctl_string(name: &str) -> Option<String> {
    match name {
        "machdep.cpu.brand_string" => std::env::var("PROCESSOR_IDENTIFIER").ok(),
        "kern.osproductversion" => windows_version(),
        _ => None,
    }
}

/// Windows release, as "24H2", build 26100, revision 2894.
pub struct WindowsBuild {
    pub release: Option<String>,
    pub build: u32,
    pub revision: u32,
}

pub fn windows_build() -> Option<WindowsBuild> {
    Some(WindowsBuild {
        release: registry_string(w!("DisplayVersion")),
        build: registry_string(w!("CurrentBuildNumber"))?.parse().ok()?,
        revision: registry_dword(w!("UBR")).unwrap_or(0),
    })
}

/// Physical cores of the processor.
fn physical_cores() -> Option<u64> {
    use windows::Win32::System::SystemInformation::{
        GetLogicalProcessorInformation, RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION,
    };
    let entry = size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>();
    let mut bytes = 0u32;
    // SAFETY: the first call only asks for the size; the second gets a buffer of it.
    let entries = unsafe {
        let _ = GetLogicalProcessorInformation(None, &mut bytes);
        let mut entries = vec![SYSTEM_LOGICAL_PROCESSOR_INFORMATION::default(); (bytes as usize).div_ceil(entry)];
        GetLogicalProcessorInformation(Some(entries.as_mut_ptr()), &mut bytes).ok()?;
        entries.truncate(bytes as usize / entry);
        entries
    };
    Some(entries.iter().filter(|e| e.Relationship == RelationProcessorCore).count() as u64).filter(|n| *n > 0)
}

/// "11 24H2 (build 26100.2894)". Read from the registry: without a manifest,
/// `GetVersionEx` reports Windows 8.
fn windows_version() -> Option<String> {
    let build: u32 = registry_string(w!("CurrentBuildNumber"))?.parse().ok()?;
    // Windows 11 kept the major version 10; the build tells them apart.
    let product = if build >= 22000 { "11" } else { "10" };
    let release = registry_string(w!("DisplayVersion")).or_else(|| registry_string(w!("ReleaseId")));
    let update = registry_dword(w!("UBR")).map(|ubr| format!(".{ubr}")).unwrap_or_default();
    Some(match release {
        Some(release) => format!("{product} {release} (build {build}{update})"),
        None => format!("{product} (build {build}{update})"),
    })
}

const CURRENT_VERSION: PCWSTR = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");

fn registry_string(value: PCWSTR) -> Option<String> {
    let mut buffer = [0u16; 128];
    let mut size = size_of_val(&buffer) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            CURRENT_VERSION,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status.is_err() {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len])).filter(|s| !s.is_empty())
}

fn registry_dword(value: PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            CURRENT_VERSION,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut data).cast()),
            Some(&mut size),
        )
    };
    status.is_ok().then_some(data)
}

/// Numeric value of a macOS `sysctl` key. Windows equivalents are answered where they exist.
pub fn sysctl_u64(name: &str) -> Option<u64> {
    match name {
        "hw.ncpu" | "hw.logicalcpu" => std::thread::available_parallelism().ok().map(|n| n.get() as u64),
        "hw.physicalcpu" => physical_cores(),
        "hw.memsize" => memory_status().map(|m| m.ullTotalPhys),
        "hw.pagesize" => Some(page_size()),
        "vm.page_free_count" => memory_status().map(|m| m.ullAvailPhys / page_size()),
        _ => None,
    }
}

/// Memory of the whole PC that is still free, in bytes: physical, and what
/// Windows can still promise (physical plus page file). Programs fail when
/// either runs out.
pub fn free_memory() -> Option<(u64, u64)> {
    memory_status().map(|m| (m.ullAvailPhys, m.ullAvailPageFile))
}

/// The `n` programs that use the most memory, adding up the processes of each
/// one: its file name without «.exe» and its bytes. Those of other users or of
/// Windows itself can't be read and are left out.
pub fn biggest_programs(n: usize) -> Vec<(String, u64)> {
    let mut used = std::collections::HashMap::<String, u64>::new();
    for (pid, process) in crate::wasapi::processes().unwrap_or_default() {
        // SAFETY: the handle is closed below and `counters` has the size passed.
        let bytes = unsafe {
            let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { continue };
            let mut counters = PROCESS_MEMORY_COUNTERS::default();
            let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let read = GetProcessMemoryInfo(handle, &mut counters, size);
            let _ = CloseHandle(handle);
            if read.is_err() {
                continue;
            }
            counters.PagefileUsage as u64
        };
        let name = process.exe.strip_suffix(".exe").unwrap_or(&process.exe).to_string();
        *used.entry(name).or_default() += bytes;
    }
    let mut used: Vec<_> = used.into_iter().collect();
    used.sort_by(|a, b| b.1.cmp(&a.1));
    used.truncate(n);
    used
}

fn memory_status() -> Option<MEMORYSTATUSEX> {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok().map(|()| status)
}

fn page_size() -> u64 {
    let mut info = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut info) };
    u64::from(info.dwPageSize).max(1)
}

/// Keeps the system (and, if asked, the display) awake while it lives.
///
/// Holds a Windows power request: the system does not go to idle sleep while
/// it is set, and with `keep_display` the display stays on too. Dropping it
/// clears the request. If Windows refuses the request, the activity holds
/// nothing and the failure is logged.
pub struct Activity {
    request: Option<HANDLE>,
    system: bool,
    display: bool,
}

// SAFETY: a power request handle is a kernel handle; any thread may set,
// clear or close it.
unsafe impl Send for Activity {}
unsafe impl Sync for Activity {}

impl Activity {
    pub fn begin(keep_display: bool, reason: &str) -> Self {
        let mut text: Vec<u16> = reason.encode_utf16().chain(std::iter::once(0)).collect();
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: PWSTR(text.as_mut_ptr()) },
        };
        // SAFETY: `context` and the string it points to live until the call returns;
        // Windows copies the reason.
        let request = match unsafe { PowerCreateRequest(&context) } {
            Ok(handle) => handle,
            Err(e) => {
                log::warn!("Could not create a power request: {e}");
                return Self { request: None, system: false, display: false };
            }
        };
        // SAFETY: `request` is the live handle created above.
        let set = |kind| match unsafe { PowerSetRequest(request, kind) } {
            Ok(()) => true,
            Err(e) => {
                log::warn!("Could not set power request {kind:?}: {e}");
                false
            }
        };
        let system = set(PowerRequestSystemRequired);
        let display = keep_display && set(PowerRequestDisplayRequired);
        Self { request: Some(request), system, display }
    }

    /// Whether the system is kept out of idle sleep.
    pub fn keeps_system(&self) -> bool {
        self.system
    }

    /// Whether the display is kept on.
    pub fn keeps_display(&self) -> bool {
        self.display
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        let Some(request) = self.request.take() else {
            return;
        };
        // SAFETY: `request` is the handle created in `begin`; it is cleared and closed once.
        unsafe {
            if self.display {
                let _ = PowerClearRequest(request, PowerRequestDisplayRequired);
            }
            if self.system {
                let _ = PowerClearRequest(request, PowerRequestSystemRequired);
            }
            let _ = CloseHandle(request);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pc_is_kept_awake_and_let_go() {
        assert!(keep_awake(true) && keep_awake(false));
    }

    #[test]
    fn the_current_process_is_alive() {
        assert!(is_alive(std::process::id()));
        assert!(!is_alive(0));
    }

    #[test]
    fn only_the_first_holder_claims_the_instance() {
        let name = format!("Midulive.Test.{}", std::process::id());
        let first = SingleInstance::acquire(&name).expect("first instance");
        assert!(SingleInstance::acquire(&name).is_none(), "a second claim must fail while the first lives");
        drop(first);
        assert!(SingleInstance::acquire(&name).is_some(), "the name is free again once the first is dropped");
    }

    #[test]
    fn no_other_instance_window_to_activate() {
        // The test binary opens no windows, so there is nothing to bring forward.
        assert!(!activate_other_instance());
    }

    #[test]
    fn reports_the_windows_version() {
        let version = sysctl_string("kern.osproductversion").expect("Windows version");
        assert!(version.starts_with("10 ") || version.starts_with("11 "), "{version}");
        assert!(version.contains("(build "), "{version}");
    }

    #[test]
    fn reports_the_physical_memory() {
        let total = sysctl_u64("hw.memsize").expect("total memory");
        let free = sysctl_u64("vm.page_free_count").unwrap() * sysctl_u64("hw.pagesize").unwrap();
        assert!(total > 0 && free > 0 && free <= total);
    }

    #[test]
    fn activity_keeps_the_system_awake_and_the_display_only_when_asked() {
        let system_only = Activity::begin(false, "test: system only");
        assert!(system_only.keeps_system());
        assert!(!system_only.keeps_display());

        let with_display = Activity::begin(true, "test: system and display");
        assert!(with_display.keeps_system());
        assert!(with_display.keeps_display());
    }
}
