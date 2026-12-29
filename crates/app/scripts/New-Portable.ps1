# AetherIsle · ND-Astralan · 2026-12-16
# 从干净的目录组装便携版。只复制程序、说明和公开示例，不从现有档案提取内容。
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$Destination,
    [string]$Desktop
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../../..')).Path
$binary = Get-Item -LiteralPath $Executable
$manual = Get-Item -LiteralPath (Join-Path $repo 'docs/portable.md')
$example = Get-Item -LiteralPath (Join-Path $repo 'docs/examples/star-note/plugin.json')
if ($binary.PSIsContainer -or $binary.Extension -ne '.exe') { throw 'Expected a Windows executable.' }
if ($Desktop) {
    $window = Get-Item -LiteralPath $Desktop
    if ($window.PSIsContainer -or $window.Extension -ne '.exe') { throw 'Expected a desktop executable.' }
}
if (Test-Path -LiteralPath $Destination) { throw 'Destination already exists. Choose a new folder to preserve all profiles.' }
$root = (New-Item -ItemType Directory -Path $Destination).FullName
foreach ($subdir in @('config', 'profiles/default', 'plugins')) {
    [void][IO.Directory]::CreateDirectory((Join-Path $root $subdir))
}
$exe = Join-Path $root 'AetherIsle.exe'
[IO.File]::Copy($binary.FullName, $exe, $false)
if ((Get-FileHash -LiteralPath $exe).Hash -ne (Get-FileHash -LiteralPath $binary.FullName).Hash) { throw 'Executable checksum mismatch.' }
if ($Desktop) {
    [IO.File]::Copy($window.FullName, (Join-Path $root 'AetherIsle-Desktop.exe'), $false)
    $photo = Join-Path $repo '测试成品/AiWS-Figma/N90-FHD.jpg'
    if (Test-Path -LiteralPath $photo -PathType Leaf) {
        [IO.File]::Copy($photo, (Join-Path $root 'config/N90-FHD.jpg'), $false)
    }
}
[IO.File]::Copy($manual.FullName, (Join-Path $root 'README.md'), $false)
[IO.File]::WriteAllText((Join-Path $root 'AetherIsle.portable'), "AetherIsle portable mode. Keep this file beside AetherIsle.exe. See README.md.")
# 直接从仓库安装，发行目录只保留 plugins 中的一份，初始状态为停用。
& $exe --portable plugins install $example.DirectoryName
if ($LASTEXITCODE -ne 0) { throw 'Could not install the example plugin.' }
Write-Output $root
