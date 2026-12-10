$ErrorActionPreference = 'Stop'
$toolsDir = Split-Path -Parent $MyInvocation.MyCommand.Definition
$version = '0.2.15'
$base = "https://github.com/YupBash/geng-fi/releases/download/v$version"

$files = @(
    @{ Name = 'geng-fi.exe'; Sha256 = '07529d5cb0fd71f75d2697cb12067055db6b6696ea351d68acf95c2d6e97f56c' },
    @{ Name = 'geng-fi-cli.exe'; Sha256 = 'ab7df52bc8b7e99dae9945a87ae6be35bde36d07ca23de869d77c511a22f79ff' }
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
