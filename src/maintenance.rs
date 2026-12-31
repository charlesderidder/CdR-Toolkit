use std::fs;
use std::path::{Path, PathBuf};

use crate::logger::{LogLevel, Logger};
use crate::process::{run_powershell, run_quiet, run_stream};

pub const TOP_APPS: [(&str, &str); 25] = [
    ("7-Zip", "7zip.7zip"),
    ("Adobe Acrobat Reader", "Adobe.Acrobat.Reader.64-bit"),
    ("AnyDesk", "AnyDeskSoftwareGmbH.AnyDesk"),
    ("Discord", "Discord.Discord"),
    ("Everything", "voidtools.Everything"),
    ("GIMP", "GIMP.GIMP"),
    ("Git", "Git.Git"),
    ("Google Chrome", "Google.Chrome"),
    ("KeePassXC", "KeePassXCTeam.KeePassXC"),
    ("Microsoft PowerToys", "Microsoft.PowerToys"),
    ("Microsoft Teams", "Microsoft.Teams"),
    ("Mozilla Firefox", "Mozilla.Firefox"),
    ("Node.js LTS", "OpenJS.NodeJS.LTS"),
    ("Notepad++", "Notepad++.Notepad++"),
    ("OBS Studio", "OBSProject.OBSStudio"),
    ("Python 3.13", "Python.Python.3.13"),
    ("qBittorrent", "qBittorrent.qBittorrent"),
    ("Spotify", "Spotify.Spotify"),
    ("Steam", "Valve.Steam"),
    ("TeamViewer", "TeamViewer.TeamViewer"),
    ("Visual Studio Code", "Microsoft.VisualStudioCode"),
    ("VLC media player", "VideoLAN.VLC"),
    ("Windows Terminal", "Microsoft.WindowsTerminal"),
    ("WinRAR", "RARLab.WinRAR"),
    ("Zoom", "Zoom.Zoom"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Winget,
    Windows,
    Drivers,
    Cleanup,
}

impl Task {
    pub fn label(self) -> &'static str {
        match self {
            Self::Winget => "App-updates (Winget)",
            Self::Windows => "Windows Update",
            Self::Drivers => "Drivers & firmware",
            Self::Cleanup => "Cleanup (opschonen)",
        }
    }
}

pub fn run_task(task: Task, auto_reboot: bool, log: &Logger) -> bool {
    match task {
        Task::Winget => winget_upgrade(log),
        Task::Windows => windows_update(log, auto_reboot),
        Task::Drivers => drivers(log),
        Task::Cleanup => cleanup(log),
    }
}

fn accepted_winget_code(code: i32) -> bool {
    matches!(code, 0 | -1_978_335_212 | -1_978_335_189)
}

fn run_winget(log: &Logger, args: &[&str]) -> (i32, Vec<String>) {
    let mut lines = Vec::new();
    let mut previous = String::new();
    let result = run_stream("winget", args, |line| {
        let stripped = line.trim();
        if stripped.is_empty()
            || previous == stripped
            || stripped.chars().all(|c| "-\\|/".contains(c))
            || "█▓▒░■"
                .chars()
                .map(|c| stripped.matches(c).count())
                .sum::<usize>()
                > 3
        {
            return;
        }
        previous = stripped.to_owned();
        lines.push(stripped.to_lowercase());
        log.log(stripped, LogLevel::Info);
    })
    .unwrap_or_else(|error| {
        log.log(error.to_string(), LogLevel::Error);
        -1
    });
    (result, lines)
}

pub fn winget_upgrade(log: &Logger) -> bool {
    log.log("=== App-updates (Winget) ===", LogLevel::Step);
    if run_quiet("winget", &["--version"]) != 0 {
        log.log("Winget is niet gevonden op dit systeem.", LogLevel::Error);
        log.log(
            "Installeer 'App Installer' via de Microsoft Store en probeer opnieuw.",
            LogLevel::Info,
        );
        return false;
    }
    let args = [
        "upgrade",
        "--all",
        "--silent",
        "--accept-source-agreements",
        "--accept-package-agreements",
    ];
    let mut result = run_winget(log, &args).0;
    if !accepted_winget_code(result) {
        log.log(
            "Winget gaf een fout. Bronnen herstellen en opnieuw proberen...",
            LogLevel::Warning,
        );
        repair_winget(log);
        result = run_winget(log, &args).0;
    }
    let ok = accepted_winget_code(result);
    log.log(
        if ok {
            "Winget-updates voltooid."
        } else {
            "Winget-updates zijn mislukt."
        },
        if ok {
            LogLevel::Success
        } else {
            LogLevel::Error
        },
    );
    ok
}

pub fn winget_search(log: &Logger, term: &str) -> bool {
    let term = term.trim();
    if term.is_empty() {
        log.log("Geen zoekterm ingevuld.", LogLevel::Error);
        return false;
    }
    log.log(format!("=== Winget zoeken: '{term}' ==="), LogLevel::Step);
    let code = run_winget(log, &["search", term, "--accept-source-agreements"]).0;
    let ok = code == 0;
    log.log(
        if ok {
            "Zoeken voltooid. Gebruik de kolom 'Id' om te installeren."
        } else {
            "Winget zoeken is mislukt."
        },
        if ok {
            LogLevel::Success
        } else {
            LogLevel::Error
        },
    );
    ok
}

pub fn winget_install(log: &Logger, package_id: &str) -> bool {
    let package_id = package_id.trim();
    if package_id.is_empty() {
        log.log("Geen pakket-ID ingevuld.", LogLevel::Error);
        return false;
    }
    log.log(format!("=== Installeren: {package_id} ==="), LogLevel::Step);
    let (code, lines) = run_winget(
        log,
        &[
            "install",
            "--id",
            package_id,
            "-e",
            "--silent",
            "--accept-source-agreements",
            "--accept-package-agreements",
        ],
    );
    let ok = code == 0
        || lines
            .iter()
            .any(|line| line.contains("successfully installed"))
        || lines.iter().any(|line| {
            line.contains("already installed") || line.contains("no applicable upgrade")
        });
    log.log(
        format!(
            "'{package_id}' is {}.",
            if ok {
                "geïnstalleerd of al actueel"
            } else {
                "niet geïnstalleerd"
            }
        ),
        if ok {
            LogLevel::Success
        } else {
            LogLevel::Error
        },
    );
    ok
}

pub fn repair_winget(log: &Logger) -> bool {
    log.log("--- Winget-herstel gestart ---", LogLevel::Step);
    let first = run_winget(log, &["source", "reset", "--force"]).0;
    let second = run_winget(log, &["source", "update"]).0;
    let ok = first == 0 && second == 0;
    log.log(
        if ok {
            "Winget-herstel voltooid."
        } else {
            "Winget-herstel mogelijk onvolledig."
        },
        if ok {
            LogLevel::Success
        } else {
            LogLevel::Warning
        },
    );
    ok
}

const WINDOWS_UPDATE_SCRIPT: &str = r#"
Write-Output "[WU] Zoeken naar beschikbare updates..."
try {
    $session = New-Object -ComObject Microsoft.Update.Session
    $searcher = $session.CreateUpdateSearcher()
    $result = $searcher.Search("IsInstalled=0 and IsHidden=0")
} catch { Write-Output "[WU-FOUT] Zoeken mislukt: $($_.Exception.Message)"; exit 1 }
Write-Output "[WU] $($result.Updates.Count) update(s) gevonden."
if ($result.Updates.Count -eq 0) { exit 0 }
$downloadColl = New-Object -ComObject Microsoft.Update.UpdateColl
foreach ($u in $result.Updates) {
    Write-Output "[WU] Gevonden: $($u.Title)"
    try { $u.AcceptEula() } catch {}
    if (-not $u.IsDownloaded) { [void]$downloadColl.Add($u) }
}
if ($downloadColl.Count -gt 0) {
    $downloader = $session.CreateUpdateDownloader(); $downloader.Updates = $downloadColl
    $dres = $downloader.Download(); Write-Output "[WU] Downloadresultaat: $($dres.ResultCode)"
}
$installColl = New-Object -ComObject Microsoft.Update.UpdateColl
foreach ($u in $result.Updates) { if ($u.IsDownloaded) { [void]$installColl.Add($u) } }
if ($installColl.Count -eq 0) { exit 2 }
$installer = $session.CreateUpdateInstaller(); $installer.Updates = $installColl
$ires = $installer.Install(); Write-Output "[WU] Resultaatcode: $($ires.ResultCode)"
Write-Output "[WU] RebootRequired=$($ires.RebootRequired)"
if ($ires.ResultCode -le 3) { exit 0 } else { exit 3 }
"#;

pub fn windows_update(log: &Logger, auto_reboot: bool) -> bool {
    log.log("=== Windows Update ===", LogLevel::Step);
    let _ = run_quiet("cmd", &["/c", "UsoClient", "StartScan"]);
    let mut reboot = false;
    let code = run_powershell(WINDOWS_UPDATE_SCRIPT, |line| {
        log.log(line, LogLevel::Info);
        reboot |= line.contains("RebootRequired=True");
    })
    .unwrap_or(-1);
    if reboot {
        if auto_reboot {
            log.log(
                "Herstart vereist: pc start over 2 minuten opnieuw op.",
                LogLevel::Warning,
            );
            let _ = run_quiet(
                "shutdown",
                &["/r", "/t", "120", "/c", "Herstart voor Windows updates"],
            );
        } else {
            log.log(
                "Herstart vereist om updates af te ronden (auto-reboot staat uit).",
                LogLevel::Warning,
            );
        }
    }
    let ok = code == 0;
    log.log(
        if ok {
            "Windows Update voltooid."
        } else {
            "Windows Update eindigde met een fout."
        },
        if ok {
            LogLevel::Success
        } else {
            LogLevel::Error
        },
    );
    ok
}

const DRIVER_SCRIPT: &str = r#"
Write-Output "[DRV] Zoeken naar driver-updates via Windows Update..."
try {
 $session=New-Object -ComObject Microsoft.Update.Session
 $searcher=$session.CreateUpdateSearcher()
 $result=$searcher.Search("IsInstalled=0 and IsHidden=0 and Type='Driver'")
} catch { exit 1 }
Write-Output "[DRV] $($result.Updates.Count) driver-update(s) gevonden."
if ($result.Updates.Count -eq 0) { exit 0 }
$coll=New-Object -ComObject Microsoft.Update.UpdateColl
foreach ($u in $result.Updates) { try { $u.AcceptEula() } catch {}; [void]$coll.Add($u) }
$downloader=$session.CreateUpdateDownloader(); $downloader.Updates=$coll; [void]$downloader.Download()
$installColl=New-Object -ComObject Microsoft.Update.UpdateColl
foreach ($u in $result.Updates) { if ($u.IsDownloaded) { [void]$installColl.Add($u) } }
if ($installColl.Count -eq 0) { exit 0 }
$installer=$session.CreateUpdateInstaller(); $installer.Updates=$installColl
$ires=$installer.Install(); Write-Output "[DRV] Resultaatcode: $($ires.ResultCode)"
Write-Output "[DRV] RebootRequired=$($ires.RebootRequired)"
if ($ires.ResultCode -le 3) { exit 0 } else { exit 3 }
"#;

pub fn drivers(log: &Logger) -> bool {
    log.log("=== Drivers & firmware ===", LogLevel::Step);
    let tools = [
        (
            "Dell Command Update",
            r"C:\Program Files\Dell\CommandUpdate\dcu-cli.exe",
            vec!["/applyUpdates", "-silent", "-reboot=disable"],
        ),
        (
            "HP Image Assistant",
            r"C:\Program Files\HP\HP Image Assistant\HPImageAssistant.exe",
            vec![
                "/Operation:Analyze",
                "/Category:All",
                "/Selection:All",
                "/Action:Install",
                "/Silent",
                "/ReportFolder:C:\\HPIA\\Reports",
            ],
        ),
    ];
    if let Some((name, exe, args)) = tools
        .into_iter()
        .find(|(_, path, _)| Path::new(path).exists())
    {
        log.log(
            format!("OEM-tool gevonden: {name}. Updates worden gestart..."),
            LogLevel::Info,
        );
        let code = run_stream(exe, &args, |line| log.log(line, LogLevel::Info)).unwrap_or(-1);
        if matches!(code, 0 | 2) {
            log.log(format!("{name} voltooid."), LogLevel::Success);
            return true;
        }
    } else {
        log.log(
            "Geen OEM-update-tool gevonden. Windows Update wordt gebruikt.",
            LogLevel::Info,
        );
    }
    let code = run_powershell(DRIVER_SCRIPT, |line| log.log(line, LogLevel::Info)).unwrap_or(-1);
    let ok = code == 0;
    log.log(
        if ok {
            "Driver-updates voltooid."
        } else {
            "Driver-updates mislukt."
        },
        if ok {
            LogLevel::Success
        } else {
            LogLevel::Error
        },
    );
    ok
}

fn directory_size(path: &Path) -> u64 {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                directory_size(&path)
            } else {
                fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
            }
        })
        .sum()
}

fn empty_dir(path: &Path, log: &Logger) -> u64 {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) => {
            log.log(
                format!("Kan {} niet lezen: {error}", path.display()),
                LogLevel::Warning,
            );
            return 0;
        }
    };
    let mut freed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let size = directory_size(&path);
        let result = if path.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        if result.is_ok() {
            freed += if path.is_dir() {
                size
            } else {
                fs::metadata(path).map(|meta| meta.len()).unwrap_or(size)
            };
        }
    }
    freed
}

fn format_bytes(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb >= 1024.0 {
        format!("{:.2} GB", mb / 1024.0)
    } else {
        format!("{mb:.1} MB")
    }
}

pub fn cleanup(log: &Logger) -> bool {
    log.log("=== Cleanup (opschonen) ===", LogLevel::Step);
    let system_root =
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()));
    let mut total = 0;
    for (name, path) in [
        ("Gebruikers-temp", std::env::temp_dir()),
        ("Windows-temp", system_root.join("Temp")),
    ] {
        if path.is_dir() {
            let freed = empty_dir(&path, log);
            total += freed;
            log.log(
                format!("{name}: {} vrijgemaakt.", format_bytes(freed)),
                LogLevel::Info,
            );
        }
    }
    log.log("Windows Update-cache opschonen...", LogLevel::Info);
    let _ = run_quiet("net", &["stop", "wuauserv"]);
    let cache = system_root.join("SoftwareDistribution").join("Download");
    if cache.is_dir() {
        total += empty_dir(&cache, log);
    }
    let _ = run_quiet("net", &["start", "wuauserv"]);
    unsafe {
        SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), 7);
    }
    log.log("Prullenbak geleegd.", LogLevel::Info);
    log.log(
        format!("Totaal vrijgemaakt: {}", format_bytes(total)),
        LogLevel::Success,
    );
    true
}

pub fn repair_windows_update(log: &Logger) -> bool {
    const SCRIPT: &str = r#"
$ErrorActionPreference='SilentlyContinue'
Stop-Service -Name wuauserv,cryptSvc,bits,msiserver -Force
Start-Sleep -Seconds 2
$stamp=Get-Date -Format 'yyyyMMddHHmmss'
$sd=Join-Path $env:SystemRoot 'SoftwareDistribution'
$cr=Join-Path $env:SystemRoot 'System32\catroot2'
if(Test-Path $sd){Rename-Item $sd "SoftwareDistribution.bak.$stamp"}
if(Test-Path $cr){Rename-Item $cr "catroot2.bak.$stamp"}
Start-Service -Name bits,cryptSvc,wuauserv
"#;
    log.log("--- Windows Update-herstel gestart ---", LogLevel::Step);
    let ok = run_powershell(SCRIPT, |line| log.log(line, LogLevel::Info)).unwrap_or(-1) == 0;
    log.log(
        if ok {
            "Windows Update-herstel voltooid."
        } else {
            "Windows Update-herstel mislukt."
        },
        if ok {
            LogLevel::Success
        } else {
            LogLevel::Error
        },
    );
    ok
}

unsafe extern "system" {
    #[link_name = "SHEmptyRecycleBinW"]
    fn SHEmptyRecycleBinW(hwnd: *mut std::ffi::c_void, root: *const u16, flags: u32) -> i32;
}

#[link(name = "Shell32")]
unsafe extern "system" {}

#[cfg(test)]
mod tests {
    use super::format_bytes;

    #[test]
    fn formats_cleanup_sizes() {
        assert_eq!(format_bytes(1_572_864), "1.5 MB");
        assert_eq!(format_bytes(1_610_612_736), "1.50 GB");
    }
}
