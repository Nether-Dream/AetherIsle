# ND-Astralan · 每次构建到新目录，保留已有测试成品。
param([string]$Destination,[string]$Engine)
$ErrorActionPreference='Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$target = Join-Path $root 'target/ui-compare'
if (!$Destination) {
    $Destination = Join-Path $root ('outputs/experiments/AetherIsle-UI-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))
}
if (Test-Path -LiteralPath $Destination) {throw 'Output already exists'}
$asset = Join-Path $root 'assets/backgrounds/N90-FHD.jpg'
if (!$Engine) {
    $mainManifest=Join-Path $root 'Cargo.toml'
    $bin = (& cargo +stable-x86_64-pc-windows-msvc build --locked --message-format=json --manifest-path $mainManifest --target x86_64-pc-windows-msvc -p app --no-default-features | ForEach-Object {$_ | ConvertFrom-Json} | Where-Object {$_.target.name -eq 'app' -and $_.executable} | Select-Object -Last 1)
    if ($LASTEXITCODE -ne 0 -or !$bin) {throw 'Build AetherIsle CLI failed'}
    $Engine=$bin.executable
}
if (!(Test-Path -LiteralPath $Engine -PathType Leaf)) {throw 'Missing AetherIsle CLI executable'}
if (!(Test-Path -LiteralPath $asset)) {throw "Missing N90 photo: $asset"}
$manifest = Join-Path $PSScriptRoot 'Cargo.toml'
$arch = 'x86_64-pc-windows-msvc'
cargo +stable-x86_64-pc-windows-msvc build --manifest-path $manifest --target-dir $target --target $arch --release --workspace --locked -j 6
if ($LASTEXITCODE -ne 0) {throw 'Build failed'}
New-Item -ItemType Directory -Path $Destination | Out-Null
foreach ($name in 'aetherisle-wry.exe','aetherisle-slint.exe') {
    Copy-Item -LiteralPath (Join-Path $target "$arch/release/$name") -Destination $Destination
}
# 不复制便携模式标记、旧档案、用户配置或密钥。
Copy-Item -LiteralPath $engine -Destination (Join-Path $Destination 'aetherisle-chat.exe')
Copy-Item -LiteralPath $asset,(Join-Path $PSScriptRoot 'Compare.ps1'),(Join-Path $PSScriptRoot 'README.md') -Destination $Destination
Write-Output $Destination
