# Publishes a Geng-fi release on GitHub: every installed copy picks it up at
# its next start (automatic updates).
#
#   1. Bump `version` in Cargo.toml (e.g. 0.1.0 -> 0.2.0) and commit.
#   2. Close Geng-fi (the build replaces target\release\geng-fi.exe).
#   3. Run:  powershell -ExecutionPolicy Bypass -File scripts\release.ps1
#
# Needs the GitHub CLI signed in (`gh auth login`).

$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$tag = "v$version"
Write-Host "Releasing Geng-fi $tag" -ForegroundColor Magenta

if (git status --porcelain) { throw 'Commit your changes first (the release is built from the last commit).' }
git fetch --tags --quiet
if (git tag --list $tag) { throw "Tag $tag already exists: bump the version in Cargo.toml." }

# Keep local folder names (user name, project path, cargo cache) out of the
# executables: source paths are embedded for error messages.
$repo = (Get-Location).Path
$userDir = $env:USERPROFILE
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $userDir '.cargo' }
$triple = (rustc -vV | Select-String '^host: (.+)$').Matches[0].Groups[1].Value
$remap = "target.$triple.rustflags=['--remap-path-prefix=$userDir=~','--remap-path-prefix=$cargoHome=cargo','--remap-path-prefix=$repo=geng-fi']"

# Address of the anonymous usage count server (docs/USAGE-STATS.md), built
# into geng-fi.exe. Set GENGFI_STATS_URL to override it, or to '' for none.
if ($null -eq $env:GENGFI_STATS_URL) { $env:GENGFI_STATS_URL = 'https://geng-fi.nasofbm.eu/ping' }
if (-not $env:GENGFI_STATS_URL) { Write-Host 'GENGFI_STATS_URL is empty: this release will not report the usage count.' -ForegroundColor Yellow }
# Last.fm API account (https://www.last.fm/api/account/create), built into
# geng-fi.exe for the "Connect Last.fm" button. Without it, users must put
# their own key in config.toml; ListenBrainz works either way.
if (-not $env:GENGFI_LASTFM_KEY -or -not $env:GENGFI_LASTFM_SECRET) {
    Write-Host 'GENGFI_LASTFM_KEY / GENGFI_LASTFM_SECRET are not set: Last.fm scrobbling needs a key in config.toml.' -ForegroundColor Yellow
}

cargo build --release --config $remap
if ($LASTEXITCODE -ne 0) { throw 'Build failed.' }
foreach ($exe in 'geng-fi.exe', 'geng-fi-cli.exe') {
    $bytes = [System.IO.File]::ReadAllBytes((Join-Path 'target\release' $exe))
    $text = [System.Text.Encoding]::ASCII.GetString($bytes)
    if ($text.Contains($env:USERNAME)) { throw "$exe still contains the local user name: release stopped." }
}

New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item target\release\geng-fi.exe dist\geng-fi.exe -Force
Copy-Item target\release\geng-fi-cli.exe dist\geng-fi-cli.exe -Force

git tag -a $tag -m "Geng-fi $version"
git push origin HEAD --follow-tags
if ($LASTEXITCODE -ne 0) { throw 'Push failed.' }

$notes = @"
**Download [geng-fi.exe](https://github.com/$((gh repo view --json nameWithOwner -q .nameWithOwner))/releases/download/$tag/geng-fi.exe)** and run it. Already installed? Geng-fi updates itself at its next start.

``geng-fi-cli.exe`` is the optional command-line remote (put it next to geng-fi.exe).
"@
gh release create $tag dist\geng-fi.exe dist\geng-fi-cli.exe --title "Geng-fi $version" --notes $notes --generate-notes
if ($LASTEXITCODE -ne 0) { throw 'Creating the GitHub release failed.' }
Write-Host "Done: $tag is live." -ForegroundColor Green
