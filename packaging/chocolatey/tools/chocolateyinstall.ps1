$ErrorActionPreference = 'Stop'
$toolsDir = Split-Path -Parent $MyInvocation.MyCommand.Definition
$version = '0.1.6'
$base = "https://github.com/YupBash/geng-fi/releases/download/v$version"

$files = @(
    @{ Name = 'geng-fi.exe'; Sha256 = '0d495fa09b043c5cde38185aa4bdfe1c9a4a314591ed9252f127d10b33dcbb0f' },
    @{ Name = 'geng-fi-cli.exe'; Sha256 = '4ad068961bf7557236dfadf1a54cdb7c2f9ee74a6300d9b521739e147a9a16ee' }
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
