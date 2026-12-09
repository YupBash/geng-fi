$ErrorActionPreference = 'Stop'
$toolsDir = Split-Path -Parent $MyInvocation.MyCommand.Definition
$version = '0.2.7'
$base = "https://github.com/YupBash/geng-fi/releases/download/v$version"

$files = @(
    @{ Name = 'geng-fi.exe'; Sha256 = '07d2daa18cfe9e2f6e6085c57369cf5488de6d7cbbda75f6346e033e79bfeff0' },
    @{ Name = 'geng-fi-cli.exe'; Sha256 = 'c7d0f3a7183315cb994bcd4bfd45728e2a4b1013092e7d7f6f755c0bd1271ea2' }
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
