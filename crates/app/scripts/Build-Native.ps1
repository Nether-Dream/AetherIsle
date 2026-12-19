# ::  Project Path  ->  HermesAgent :: crates/app/scripts/Build-Native.ps1 :: main
# ::  Created User  ->  Studio :: Ep
# ::  Created Time  ->  2026-10-26 13:03:49 Mon

param(
	[ ValidateSet( "check", "build", "test", "clippy", "release" ) ][ string ] $Action = "check",
	[ switch ] $PrepareToolchain,
	[ switch ] $Light,
	[ ValidateRange( 1, 64 ) ][ int ] $Jobs = 2,
	[ string ] $TestFilter = ""
)

$ErrorActionPreference = "Stop"
[ Console ]::OutputEncoding = [ Text.UTF8Encoding ]::new( $false )
$projectRoot = [ IO.Path ]::GetFullPath( ( Join-Path $PSScriptRoot "../../.." ) )
$toolchainRoot = Join-Path $projectRoot "outputs/verification/native-toolchain"
$clangRoot = Join-Path $toolchainRoot "libclang-22.1.8"
$clangPath = Join-Path $clangRoot "runtimes/win-x64/native"

# 精简版不编译本地语音推理库，也无需下载对应的 LLVM 工具。
$featureArgs = @()
if( $Light ) { $featureArgs = @( "--no-default-features" ) }
if( !$Light -and $PrepareToolchain -and !( Test-Path -LiteralPath ( Join-Path $clangPath "libclang.dll" ) ) ) {
	New-Item -ItemType Directory -Path $toolchainRoot -Force | Out-Null
	$packagePath = Join-Path $toolchainRoot "libclang.runtime.win-x64.22.1.8.nupkg"
	Invoke-WebRequest "https://api.nuget.org/v3-flatcontainer/libclang.runtime.win-x64/22.1.8/libclang.runtime.win-x64.22.1.8.nupkg" -OutFile $packagePath
	if( ( Get-FileHash -LiteralPath $packagePath -Algorithm SHA256 ).Hash -ne "676B4AA346BC793AF2FA05D80A9933825202BA65F71230417D5F0BB191DC3662" ) { throw "Clang package checksum mismatch." }
	[ IO.Compression.ZipFile ]::ExtractToDirectory( $packagePath, $clangRoot )
}

$previousClang = $env:LIBCLANG_PATH
$previousArguments = $env:BINDGEN_EXTRA_CLANG_ARGS
$previousLocation = Get-Location
try {
	if( !$Light -and !$env:LIBCLANG_PATH -and ( Test-Path -LiteralPath ( Join-Path $clangPath "libclang.dll" ) ) ) { $env:LIBCLANG_PATH = $clangPath }
	if( !$Light -and !$env:LIBCLANG_PATH ) { throw "Set LIBCLANG_PATH to your LLVM folder, or run this script with -PrepareToolchain. Files stay inside this project." }
	if( !$Light -and !$env:BINDGEN_EXTRA_CLANG_ARGS ) {
		$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio/Installer/vswhere.exe"
		if( !( Test-Path -LiteralPath $vswhere ) ) { throw "Visual Studio C++ build tools are required." }
		$visualStudio = & $vswhere -latest -products "*" -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
		if( !$visualStudio ) { throw "Visual Studio C++ build tools were not found." }
		$msvc = Get-ChildItem -LiteralPath ( Join-Path $visualStudio "VC/Tools/MSVC" ) -Directory | Sort-Object Name -Descending | Select-Object -First 1
		$kits = Get-ChildItem -LiteralPath ( Join-Path ${env:ProgramFiles(x86)} "Windows Kits/10/Include" ) -Directory | Where-Object { Test-Path -LiteralPath ( Join-Path $_.FullName "ucrt/stddef.h" ) } | Sort-Object Name -Descending | Select-Object -First 1
		if( !$msvc -or !$kits ) { throw "MSVC and Windows SDK headers are required." }
		$env:BINDGEN_EXTRA_CLANG_ARGS = '-I"' + ( Join-Path $msvc.FullName "include" ) + '" -I"' + ( Join-Path $kits.FullName "ucrt" ) + '"'
	}
	Set-Location -LiteralPath $projectRoot
	switch( $Action ) {
		"check" { & cargo check --bin app --jobs $Jobs @featureArgs }
		"build" { & cargo build --bin app --jobs $Jobs @featureArgs }
		"test" { if( $TestFilter ) { & cargo test --workspace --jobs $Jobs @featureArgs -- $TestFilter } else { & cargo test --workspace --jobs $Jobs @featureArgs } }
		"clippy" { & cargo clippy --workspace --all-targets --jobs $Jobs @featureArgs -- -D warnings }
		"release" { & cargo build --release --bin app --jobs $Jobs @featureArgs }
	}
	$buildExitCode = $LASTEXITCODE
} finally {
	$env:LIBCLANG_PATH = $previousClang
	$env:BINDGEN_EXTRA_CLANG_ARGS = $previousArguments
	Set-Location -LiteralPath $previousLocation
}
exit $buildExitCode
