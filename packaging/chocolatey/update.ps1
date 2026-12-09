# Writes the version and the SHA-256 of dist\geng-fi.exe and
# dist\geng-fi-cli.exe (left there by scripts\release.ps1) into this package,
# then builds geng-fi.<version>.nupkg.
#
#   powershell -ExecutionPolicy Bypass -File packaging\chocolatey\update.ps1
#   choco push packaging\chocolatey\geng-fi.<version>.nupkg --source https://push.chocolatey.org/
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$root = Split-Path (Split-Path $here -Parent) -Parent
$version = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$hash = @{}
foreach ($exe in 'geng-fi.exe', 'geng-fi-cli.exe') {
    $path = Join-Path $root "dist\$exe"
    if (-not (Test-Path $path)) { throw "$path is missing: run scripts\release.ps1 first." }
    $hash[$exe] = (Get-FileHash -Algorithm SHA256 $path).Hash.ToLowerInvariant()
}

$nuspec = Join-Path $here 'geng-fi.nuspec'
$xml = Get-Content -Raw $nuspec
$xml = $xml -replace '<version>[^<]+</version>', "<version>$version</version>"
$xml = $xml -replace 'releases/tag/v[^<]+</releaseNotes>', "releases/tag/v$version</releaseNotes>"
Set-Content -NoNewline -Encoding utf8 $nuspec $xml

$install = Join-Path $here 'tools\chocolateyinstall.ps1'
$ps = Get-Content -Raw $install
$ps = $ps -replace "\`$version = '[^']+'", "`$`$version = '$version'"
$ps = $ps -replace "(Name = 'geng-fi\.exe'; Sha256 = ')[0-9a-f]+", "`${1}$($hash['geng-fi.exe'])"
$ps = $ps -replace "(Name = 'geng-fi-cli\.exe'; Sha256 = ')[0-9a-f]+", "`${1}$($hash['geng-fi-cli.exe'])"
Set-Content -NoNewline -Encoding utf8 $install $ps

Push-Location $here
try { choco pack } finally { Pop-Location }
Write-Host "Package ready: packaging\chocolatey\geng-fi.$version.nupkg" -ForegroundColor Green
