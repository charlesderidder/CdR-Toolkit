$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath $PSScriptRoot
$previous = $env:CARGO_ENCODED_RUSTFLAGS
try {
    $roots = [ordered]@{
        'profile' = $env:USERPROFILE
        'cargo' = $env:CARGO_HOME
        'rustup' = $env:RUSTUP_HOME
        'project' = $PSScriptRoot
        'output' = $env:CARGO_TARGET_DIR
    }
    $flags = @()
    if ($previous) {
        $flags += $previous
    } elseif ($env:RUSTFLAGS) {
        $flags += $env:RUSTFLAGS -split '\s+' | Where-Object { $_ }
    }
    foreach ($entry in $roots.GetEnumerator()) {
        if (!$entry.Value) { continue }
        $path = [IO.Path]::GetFullPath($entry.Value)
        $flags += "--remap-path-prefix=$path=/$($entry.Key)"
        $flags += "--remap-path-prefix=$($path.Replace('\','/'))=/$($entry.Key)"
    }
    # Cargo uses the unit separator so paths containing spaces stay intact.
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'Release-build mislukt.' }
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    & "$PSScriptRoot\check_release.ps1" -File (Join-Path $target 'release\cdr-toolkit.exe')
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previous
    Pop-Location
}
