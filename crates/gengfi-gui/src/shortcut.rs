//! "Geng-fi" shortcut on the desktop, pointing at the running executable.

use crate::i18n::tr;
use std::path::Path;

/// The PowerShell script creating the shortcut: Windows' own shortcut
/// object, and the real desktop folder (it may live in OneDrive).
fn script(exe: &Path) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let exe = exe.display().to_string();
    let dir = Path::new(&exe).parent().map(|p| p.display().to_string()).unwrap_or_default();
    format!(
        "$d=[Environment]::GetFolderPath('Desktop');$s=(New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $d 'Geng-fi.lnk'));$s.TargetPath={exe};$s.WorkingDirectory={dir};$s.IconLocation={icon};$s.Description='Geng-fi';$s.Save();Write-Output (Join-Path $d 'Geng-fi.lnk')",
        exe = quote(&exe),
        dir = quote(&dir),
        icon = quote(&format!("{exe},0")),
    )
}

/// The PowerShell script pointing back at `exe` every shortcut (desktop,
/// Start menu, taskbar) that leads to `old`.
fn repair_script(exe: &Path, old: &Path) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let exe = exe.display().to_string();
    format!(
        "$w=New-Object -ComObject WScript.Shell;$a=[Environment]::GetFolderPath('ApplicationData');foreach($d in @([Environment]::GetFolderPath('Desktop'),[Environment]::GetFolderPath('Programs'),(Join-Path $a 'Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar'),(Join-Path $a 'Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\StartMenu'))){{if(Test-Path -LiteralPath $d){{Get-ChildItem -LiteralPath $d -Filter *.lnk -Recurse -ErrorAction SilentlyContinue|ForEach-Object{{$s=$w.CreateShortcut($_.FullName);if($s.TargetPath -ieq {old}){{$s.TargetPath={exe};$s.IconLocation={icon};$s.Save()}}}}}}}}",
        old = quote(&old.display().to_string()),
        exe = quote(&exe),
        icon = quote(&format!("{exe},0")),
    )
}

/// After an update: the running file was renamed to `.old` and Windows let
/// the shortcuts follow it; they would break once it is deleted.
pub fn repair(exe: &Path, old: &Path) {
    let _ = run(&repair_script(exe, old));
}

/// Creates (or refreshes) the desktop shortcut; returns a sentence for a toast.
pub fn create_on_desktop() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    run(&script(&exe))?;
    Ok(tr("Shortcut created on the desktop.").to_owned())
}

#[cfg(windows)]
fn run(script: &str) -> Result<(), String> {
    use crate::i18n::trf;
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| trf("couldn't create the shortcut ({error})", &[("error", &e.to_string())]))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(trf("couldn't create the shortcut ({error})", &[("error", err.lines().next().unwrap_or("").trim())]))
    }
}

#[cfg(not(windows))]
fn run(_script: &str) -> Result<(), String> {
    Err(tr("Desktop shortcuts are made on Windows only.").to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_quotes_paths() {
        let s = script(Path::new("/Users/O'Neil/geng-fi.exe"));
        assert!(s.contains("$s.TargetPath='/Users/O''Neil/geng-fi.exe'"), "{s}");
        assert!(s.contains("$s.IconLocation='/Users/O''Neil/geng-fi.exe,0'"));
        assert!(s.contains("GetFolderPath('Desktop')"));
    }

    #[test]
    fn the_repair_script_points_old_shortcuts_at_the_new_file() {
        let s = repair_script(Path::new(r"C:\Apps\geng-fi.exe"), Path::new(r"C:\Apps\geng-fi.exe.old"));
        assert!(
            s.contains(r"if($s.TargetPath -ieq 'C:\Apps\geng-fi.exe.old'){$s.TargetPath='C:\Apps\geng-fi.exe'"),
            "{s}"
        );
        assert!(s.contains(r"Quick Launch\User Pinned\TaskBar"), "{s}");
    }
}
