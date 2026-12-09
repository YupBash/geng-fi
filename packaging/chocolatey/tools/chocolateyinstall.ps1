$ErrorActionPreference = 'Stop'
$toolsDir = Split-Path -Parent $MyInvocation.MyCommand.Definition
$version = '0.2.12'
$base = "https://github.com/YupBash/geng-fi/releases/download/v$version"

$files = @(
    @{ Name = 'geng-fi.exe'; Sha256 = 'd536e2da3672941b6c8392a1a2334024faecf87cbba95f071fbc670dbac8ebb2' },
    @{ Name = 'geng-fi-cli.exe'; Sha256 = '09155116f0480167071376e3a3172eeaa4c4961e5ba80adee509f2bf35ccc6e7' }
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
