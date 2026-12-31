use std::io::Read;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use base64::Engine;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn run_stream<F>(program: &str, args: &[impl AsRef<str>], mut on_line: F) -> Result<i32>
where
    F: FnMut(&str),
{
    let mut command = hidden_command(program);
    command.args(args.iter().map(AsRef::as_ref));
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
        .with_context(|| format!("starten van {program} is mislukt"))?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let mut buffer = Vec::new();
    if let Some(pipe) = &mut stdout {
        stream_bytes(pipe, &mut buffer, &mut on_line);
    }
    buffer.clear();
    if let Some(pipe) = &mut stderr {
        stream_bytes(pipe, &mut buffer, &mut on_line);
    }
    let status = child.wait()?;
    Ok(status.code().unwrap_or(-1))
}

fn stream_bytes<R, F>(reader: &mut R, buffer: &mut Vec<u8>, on_line: &mut F)
where
    R: Read,
    F: FnMut(&str),
{
    let mut byte = [0_u8; 1];
    loop {
        match reader.read(&mut byte) {
            Ok(0) => break,
            Ok(_) if byte[0] == b'\n' => {
                emit_line(buffer, on_line);
            }
            Ok(_) if byte[0] != b'\r' => buffer.push(byte[0]),
            Ok(_) => {}
            Err(error) => {
                on_line(&format!("Uitvoer lezen mislukt: {error}"));
                break;
            }
        }
    }
    emit_line(buffer, on_line);
}

fn emit_line<F>(buffer: &mut Vec<u8>, on_line: &mut F)
where
    F: FnMut(&str),
{
    if buffer.is_empty() {
        return;
    }
    let line = String::from_utf8_lossy(buffer);
    if !line.trim().is_empty() {
        on_line(line.trim());
    }
    buffer.clear();
}

pub fn run_powershell<F>(script: &str, on_line: F) -> Result<i32>
where
    F: FnMut(&str),
{
    let full = format!(
        "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\n$ProgressPreference = 'SilentlyContinue'\n{script}"
    );
    let encoded: Vec<u8> = full.encode_utf16().flat_map(u16::to_le_bytes).collect();
    run_stream(
        "powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &base64::engine::general_purpose::STANDARD.encode(encoded),
        ],
        on_line,
    )
}

pub fn run_quiet(program: &str, args: &[impl AsRef<str>]) -> i32 {
    run_stream(program, args, |_| {}).unwrap_or(-1)
}

pub fn capture(program: &str, args: &[impl AsRef<str>]) -> Result<String> {
    let mut command = hidden_command(program);
    command.args(args.iter().map(AsRef::as_ref));
    let output = command
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("starten van {program} is mislukt"))?;
    let mut text = Vec::new();
    text.extend_from_slice(&output.stdout);
    text.extend_from_slice(&output.stderr);
    Ok(String::from_utf8_lossy(&text).into_owned())
}

pub fn write_encoded_script(script: &str, path: &std::path::Path) -> Result<()> {
    std::fs::write(path, format!("\u{feff}{script}"))
        .context("PowerShell-script opslaan is mislukt")
}

pub fn hidden_command(program: &str) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}
