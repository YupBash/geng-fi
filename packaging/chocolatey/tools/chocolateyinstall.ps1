$ErrorActionPreference = 'Stop'
$toolsDir = Split-Path -Parent $MyInvocation.MyCommand.Definition
$version = '0.2.4'
$base = "https://github.com/YupBash/geng-fi/releases/download/v$version"

$files = @(
    @{ Name = 'geng-fi.exe'; Sha256 = '108b480d9f84584aa56b9529f04c5e306a7328fd65e3e20aff66407f24622100' },
    @{ Name = 'geng-fi-cli.exe'; Sha256 = '0b9261bdd835f4d7f538f81e5c1ee36361bd8527c5030ce683ac77c266adde29' }
)
foreach ($f in $files) {
    Get-ChocolateyWebFile -PackageName $env:ChocolateyPackageName `
        -FileFullPath (Join-Path $toolsDir $f.Name) `
        -Url64bit "$base/$($f.Name)" -Checksum64 $f.Sha256 -ChecksumType64 'sha256'
}

# geng-fi.exe is a window app: its shim must not wait for it to close.
Set-Content -Path (Join-Path $toolsDir 'geng-fi.exe.gui') -Value '' -Encoding ascii

$programs = [Environment]::GetFolderPath('CommonPrograms')
Install-ChocolateyShortcut -ShortcutFilePath (Join-Path $programs 'Geng-fi.lnk') `
    -TargetPath (Join-Path $toolsDir 'geng-fi.exe') -Description 'Geng-fi'
