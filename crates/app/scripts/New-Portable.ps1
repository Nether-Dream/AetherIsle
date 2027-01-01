# AetherIsle · ND-Astralan · 2026-12-16
# 在新目录中打包 AetherIsle。只复制程序、说明和公开示例，不从现有档案提取内容。
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$Destination,
    [string]$Desktop
)
$ErrorActionPreference = 'Stop'

# 每份随包分发的文件在写入后重新读取校验。拒绝覆盖已有文件，避免误碰档案。
function Copy-PortableFile {
    param([string]$Source, [string]$Target)
    [IO.File]::Copy($Source, $Target, $false)
    if ((Get-FileHash -LiteralPath $Target).Hash -ne (Get-FileHash -LiteralPath $Source).Hash) {
        throw "Checksum mismatch: $Target"
    }
}

$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../../..')).Path
$binary = Get-Item -LiteralPath $Executable
$manual = Get-Item -LiteralPath (Join-Path $repo 'docs/portable.md')
$examples = @('star-note','lab-notes') | ForEach-Object {
    Get-Item -LiteralPath (Join-Path $repo "docs/examples/$_/plugin.json")
}
if ($binary.PSIsContainer -or $binary.Extension -ne '.exe') { throw 'Expected a Windows executable.' }
if ($Desktop) {
    $window = Get-Item -LiteralPath $Desktop
    $photo = Get-Item -LiteralPath (Join-Path $repo 'assets/backgrounds/N90-FHD.jpg')
    if ($window.PSIsContainer -or $window.Extension -ne '.exe') { throw 'Expected a desktop executable.' }
}
if (Test-Path -LiteralPath $Destination) { throw 'Destination already exists. Choose a new folder to preserve all profiles.' }
$root = (New-Item -ItemType Directory -Path $Destination).FullName
foreach ($subdir in @('config', 'config/icons', 'profiles/default', 'plugins')) {
    [void][IO.Directory]::CreateDirectory((Join-Path $root $subdir))
}
$exe = Join-Path $root 'AetherIsle.exe'
Copy-PortableFile $binary.FullName $exe
if ($Desktop) {
    Copy-PortableFile $window.FullName (Join-Path $root 'AetherIsle-Desktop.exe')
    Copy-PortableFile $photo.FullName (Join-Path $root 'config/N90-FHD.jpg')
}
Copy-PortableFile $manual.FullName (Join-Path $root 'README.md')
Copy-PortableFile (Join-Path $repo 'LICENSE') (Join-Path $root 'LICENSE')
Copy-PortableFile (Join-Path $repo 'THIRD_PARTY_NOTICES.md') (Join-Path $root 'THIRD_PARTY_NOTICES.md')
Copy-PortableFile (Join-Path $repo 'assets/web/markdown-it.LICENSE') (Join-Path $root 'markdown-it.LICENSE')
[IO.File]::WriteAllText((Join-Path $root 'AetherIsle.portable'), "Keep this file beside AetherIsle.exe to use the data in this folder. See README.md.")
# 直接从仓库安装，发行目录只保留 plugins 中的一份，初始状态为停用。
$versions = [ordered]@{}
foreach ($example in $examples) {
    & $exe --portable plugins install $example.DirectoryName
    if ($LASTEXITCODE -ne 0) { throw "Could not install $($example.Directory.Name)." }
    $installed = Join-Path $root "plugins/$($example.Directory.Name)/plugin.json"
    $versions[$example.Directory.Name] = (Get-FileHash -LiteralPath $installed -Algorithm SHA256).Hash
}
# 仅记录本包中示例清单的版本，用户更换后同名插件不会被误判为随包版本。
[IO.File]::WriteAllText((Join-Path $root 'config/bundled-plugins.json'), ($versions | ConvertTo-Json))
# 可选渠道插件由 Hermes 加载。逐个复制发行文件，绝不打包本机账号或 config.json。
$channel = Join-Path $root 'integrations/aetherisle_channel'
[void][IO.Directory]::CreateDirectory($channel)
foreach ($name in @('plugin.yaml', '__init__.py', 'bridge.py', 'config.example.json')) {
    Copy-PortableFile (Join-Path $PSScriptRoot "aetherisle_channel/$name") (Join-Path $channel $name)
}
Copy-PortableFile (Join-Path $PSScriptRoot 'Channel-Task.py') (Join-Path $root 'integrations/Channel-Task.py')
Copy-PortableFile (Join-Path $repo 'docs/work-panels.md') (Join-Path $root 'integrations/README.md')
Write-Output $root
