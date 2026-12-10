// Shared with gengfi-gui/build.rs: the GUI executable also contains the daemon
// (`geng-fi.exe --service`), so it needs the same link workaround.

/// `(import library, functions)` imported through `raw-dylib` by dependencies.
const IMPORTS: &[(&str, &[&str])] = &[
    (
        "kernel32",
        &[
            "AttachConsole",
            "CloseHandle",
            "CreateEventW",
            "CreateFileW",
            "CreateMutexW",
            "CreateToolhelp32Snapshot",
            "CreateWaitableTimerExW",
            "FormatMessageW",
            "FreeLibrary",
            "GetConsoleMode",
            "GetConsoleScreenBufferInfo",
            "GetCurrentProcess",
            "GetCurrentProcessId",
            "GetCurrentThread",
            "GetCurrentThreadId",
            "GetLastError",
            "GetLocalTime",
            "GetTimeZoneInformation",
            "GetModuleHandleA",
            "GetModuleHandleW",
            "GetProcAddress",
            "GetProcessHeap",
            "GetStdHandle",
            "GetUserDefaultLocaleName",
            "GetUserPreferredUILanguages",
            "HeapAlloc",
            "HeapFree",
            "K32GetProcessMemoryInfo",
            "LoadLibraryExA",
            "LocalFree",
            "OpenProcess",
            "Process32FirstW",
            "Process32NextW",
            "SetConsoleCtrlHandler",
            "SetConsoleMode",
            "SetConsoleTextAttribute",
            "SetLastError",
            "Sleep",
            "TlsGetValue",
            "TlsSetValue",
            "lstrlenW",
        ],
    ),
    // OLE drag and drop: winit in the all-in-one geng-fi.exe.
    ("ole32", &["CoCreateFreeThreadedMarshaler", "CoTaskMemFree", "OleInitialize", "RegisterDragDrop", "RevokeDragDrop"]),
    // Browser sign-in (gengfi-ytm): closing the sign-in window, default browser lookup.
    ("user32", &["EnumWindows", "GetWindowThreadProcessId", "IsWindowVisible", "PostMessageW", "GetWindowTextW"]),
    // Tray icon from the bundled .ico (gengfi-win::tray).
    ("user32", &["CreateIconFromResourceEx", "GetSystemMetrics"]),
    // Per-monitor DPI for the in-game overlay window (gengfi-win::overlay).
    ("user32", &["SetThreadDpiAwarenessContext"]),
    ("advapi32", &["RegCloseKey", "RegOpenKeyExW", "RegQueryValueExW"]),
    // SHQueryUserNotificationState: the Game companion's "any fullscreen app" probe.
    ("shell32", &["SHGetKnownFolderPath", "SHQueryUserNotificationState", "ShellExecuteW", "Shell_NotifyIconW"]),
    ("oleaut32", &["GetErrorInfo", "SetErrorInfo", "SysAllocStringLen", "SysFreeString", "SysStringLen"]),
];
