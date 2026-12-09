$ErrorActionPreference = 'Stop'
$shortcut = Join-Path ([Environment]::GetFolderPath('CommonPrograms')) 'Geng-fi.lnk'
if (Test-Path $shortcut) { Remove-Item $shortcut -Force }
