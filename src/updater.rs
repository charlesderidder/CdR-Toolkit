use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

use crate::logger::{LogLevel, Logger};
use crate::{VERSION, config::data_dir, process::hidden_command};

pub const VERSION_URL: &str = "https://charlesderidder.nl/toolkit/version.txt";
pub const EXE_URL: &str = "https://charlesderidder.nl/toolkit/CdR-Toolkit.exe";

pub fn check(log: &Logger) -> Result<Option<(String, Option<String>)>> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let text = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("CdRToolkit-Updater")
        .build()?
        .get(format!("{VERSION_URL}?t={stamp}"))
        .send()?
        .error_for_status()?
        .text()?;
    let mut lines = text.lines();
    let Some(version) = lines.next().map(str::trim) else {
        return Ok(None);
    };
    let Some(parsed) = parse_version(version) else {
        log.log(
            "Updatecontrole: ongeldige versieinfo op de server.",
            LogLevel::Warning,
        );
        return Ok(None);
    };
    if parsed > parse_version(VERSION).unwrap_or_default() {
        let checksum = lines
            .next()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_lowercase);
        return Ok(Some((version.to_owned(), checksum)));
    }
    Ok(None)
}

fn parse_version(version: &str) -> Option<Vec<u64>> {
    version
        .trim()
        .split('.')
        .map(|part| part.parse().ok())
        .collect()
}

pub fn download(log: &Logger, expected_sha: Option<&str>) -> Result<Option<PathBuf>> {
    let destination = std::env::temp_dir().join("CdR-Toolkit_update.exe");
    log.log(
        format!("Update downloaden van {EXE_URL} ..."),
        LogLevel::Info,
    );
    let mut response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(90))
        .user_agent("CdRToolkit-Updater")
        .build()?
        .get(EXE_URL)
        .send()?
        .error_for_status()?;
    let mut file = File::create(&destination)?;
    let mut buffer = [0; 256 * 1024];
    let total = response.content_length().unwrap_or(0);
    let mut read = 0;
    let mut reported = 0;
    loop {
        let count = response.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        std::io::Write::write_all(&mut file, &buffer[..count])?;
        read += count as u64;
        if total > 0 && read * 10 / total > reported {
            reported = read * 10 / total;
            log.log(format!("Downloaden: {}%", reported * 10), LogLevel::Info);
        }
    }
    drop(file);
    if let Some(expected) = expected_sha {
        let actual = sha256(&destination)?;
        if !actual.eq_ignore_ascii_case(expected) {
            fs::remove_file(&destination)?;
            log.log(
                "Update verwijderd: checksum komt niet overeen!",
                LogLevel::Error,
            );
            log.log(format!("verwacht: {expected}"), LogLevel::Info);
            log.log(format!("gedownload: {actual}"), LogLevel::Info);
            return Ok(None);
        }
        log.log("Checksum geverifieerd.", LogLevel::Success);
    }
    Ok(Some(destination))
}

fn sha256(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest)?;
    Ok(hex::encode(digest.finalize()))
}

pub fn apply_and_restart(log: &Logger, new_file: &Path) -> Result<bool> {
    let target = std::env::current_exe()?;
    let logs = data_dir().join("logs");
    fs::create_dir_all(&logs)?;
    let updater_log = logs.join("updater.log");
    let script_path = std::env::temp_dir().join("cdr_toolkit_updater.ps1");
    let script = format!(
        r#"$ErrorActionPreference='Continue'
$src='{}'
$dst='{}'
$log='{}'
function WL($m) {{ Add-Content -LiteralPath $log -Value "$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')  $m" -Encoding UTF8 }}
WL '--- update-helper gestart ---'
Start-Sleep -Seconds 1
for($i=0;$i -lt 120;$i++){{try{{$f=[IO.File]::Open($dst,'Open','ReadWrite','None');$f.Close();break}}catch{{Start-Sleep -Milliseconds 500}}}}
try{{Copy-Item -LiteralPath $src -Destination $dst -Force -ErrorAction Stop;WL 'nieuwe versie gekopieerd'}}catch{{WL $_.Exception.Message}}
Start-Process -FilePath $dst -WorkingDirectory (Split-Path -LiteralPath $dst)
Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force -ErrorAction SilentlyContinue
"#,
        ps_escape(&new_file.display().to_string()),
        ps_escape(&target.display().to_string()),
        ps_escape(&updater_log.display().to_string())
    );
    fs::write(&script_path, format!("\u{feff}{script}"))?;
    let mut command = hidden_command("powershell.exe");
    command.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-WindowStyle",
        "Hidden",
        "-File",
        &script_path.display().to_string(),
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0000_0008 | 0x0800_0000);
    }
    command.spawn().context("update-helper starten")?;
    log.log(
        format!(
            "De app sluit nu; update-helperlog: {}",
            updater_log.display()
        ),
        LogLevel::Step,
    );
    Ok(true)
}

fn ps_escape(value: &str) -> String {
    value.replace('\'', "''")
}
