use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::sync::OnceLock;

use anyhow::{Context, Result};
use zip::ZipArchive;

use crate::config::data_dir;
use crate::process::hidden_command;

const FFMPEG_ARCHIVE: &[u8] = include_bytes!("../resources/ffmpeg-win64.zip");
const FFMPEG_VERSION: &str = "9.1";
static PATH: OnceLock<PathBuf> = OnceLock::new();

pub fn path() -> Result<&'static PathBuf> {
    if let Some(path) = PATH.get() {
        return Ok(path);
    }

    let path = extracted_path();
    if !is_usable(&path)? {
        extract(&path)?;
    }

    PATH.set(path.clone())
        .map_err(|_| anyhow::anyhow!("ingebouwde FFmpeg kon niet worden geregistreerd"))?;
    PATH.get().context("uitgepakte FFmpeg is niet beschikbaar")
}

fn extracted_path() -> PathBuf {
    data_dir()
        .join("bin")
        .join("ffmpeg-bundled")
        .join(FFMPEG_VERSION)
        .join("ffmpeg.exe")
}

fn is_usable(path: &PathBuf) -> Result<bool> {
    if !path.is_file() || fs::metadata(path)?.len() < 10_000_000 {
        return Ok(false);
    }
    Ok(hidden_command(&path.display().to_string())
        .arg("-version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false))
}

fn extract(destination: &PathBuf) -> Result<()> {
    let parent = destination
        .parent()
        .context("FFmpeg-doelmap heeft geen bovenliggende map")?;
    fs::create_dir_all(parent)?;

    let temporary = destination.with_extension("exe.tmp");
    let _ = fs::remove_file(&temporary);
    let mut archive = ZipArchive::new(Cursor::new(FFMPEG_ARCHIVE))
        .context("ingebouwd FFmpeg-archief openen is mislukt")?;
    let mut source = archive
        .by_index(0)
        .context("ingebouwde ffmpeg.exe ontbreekt in het archief")?;
    if !source.name()?.to_ascii_lowercase().ends_with("ffmpeg.exe") {
        anyhow::bail!("ingebouwd archief bevat geen ffmpeg.exe");
    }

    let mut output = File::create(&temporary)
        .with_context(|| format!("{} aanmaken is mislukt", temporary.display()))?;
    let mut buffer = [0_u8; 256 * 1024];
    loop {
        let count = source.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
    }
    output.sync_all()?;
    drop(output);
    drop(source);

    if fs::rename(&temporary, destination).is_err() {
        let _ = fs::remove_file(destination);
        fs::rename(&temporary, destination)?;
    }
    if !is_usable(destination)? {
        let _ = fs::remove_file(destination);
        anyhow::bail!("ingebouwde FFmpeg kon niet worden uitgepakt of gestart");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::FFMPEG_ARCHIVE;

    #[test]
    fn archive_contains_ffmpeg_payload() {
        assert_eq!(&FFMPEG_ARCHIVE[..2], b"PK");
        assert!(FFMPEG_ARCHIVE.len() > 30_000_000);
    }
}
