param([Parameter(Mandatory = $true)][string]$File)
$ErrorActionPreference = 'Stop'

# Search byte-for-byte, also for UTF-16 strings starting at odd offsets.
$bytes = [IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $File).Path)
$latin = [Text.Encoding]::GetEncoding(28591)
$binary = $latin.GetString($bytes)
$paths = @($PSScriptRoot, $env:USERPROFILE, $env:CARGO_HOME, $env:RUSTUP_HOME, $env:CARGO_TARGET_DIR)
foreach ($path in $paths) {
    if (!$path) { continue }
    $absolute = [IO.Path]::GetFullPath($path)
    foreach ($prefix in @($absolute, $absolute.Replace('\','/'))) {
        foreach ($encoding in @([Text.Encoding]::UTF8, [Text.Encoding]::Unicode)) {
            $needle = $latin.GetString($encoding.GetBytes($prefix))
            if ($binary.IndexOf($needle, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw 'Lokaal pad gevonden. Bouw opnieuw via build_exe.bat en publiceer dit bestand niet.'
            }
        }
    }
}
Write-Host 'Geen lokale profiel- of projectpaden gevonden.'
