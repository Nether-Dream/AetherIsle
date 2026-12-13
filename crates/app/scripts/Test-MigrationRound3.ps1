# Project Path  ->  HermesAgent :: crates/app/scripts/Test-MigrationRound3.ps1 :: main
# Created User  ->  Studio :: Ep
# Created Time  ->  2026-10-26 02:31:00 Mon

[CmdletBinding()]
param(
	[Parameter( Mandatory = $true )][string]$Executable,
	[string]$OutputDirectory = ".\outputs\verification\migration-3-live",
	[string]$ApiKeyEnvironment = "OPENAI_API_KEY"
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new( $false )
$OutputEncoding = [Console]::OutputEncoding
$utf8 = [System.Text.UTF8Encoding]::new( $false )
if( $ApiKeyEnvironment -notmatch "^[A-Za-z_][A-Za-z0-9_]*$" ) { throw "密钥环境变量名称无效" }
$previous = [Environment]::GetEnvironmentVariable( $ApiKeyEnvironment )
try {
	if( [string]::IsNullOrWhiteSpace( $previous ) ) {
		$secureKey = Read-Host "Test API key (hidden)" -AsSecureString
		$credential = [System.Net.NetworkCredential]::new( "", $secureKey )
		[Environment]::SetEnvironmentVariable( $ApiKeyEnvironment, $credential.Password )
	}
	$runDirectory = [System.IO.Path]::GetFullPath( $OutputDirectory )
	if( Test-Path -LiteralPath $runDirectory ) { throw "验收目录已存在，拒绝覆盖：$runDirectory" }
	$stateDirectory = Join-Path $runDirectory "state"
	$workspaceDirectory = Join-Path $runDirectory "workspace"
	[void][System.IO.Directory]::CreateDirectory( $stateDirectory )
	[void][System.IO.Directory]::CreateDirectory( $workspaceDirectory )
	[System.IO.File]::WriteAllText( ( Join-Path $stateDirectory "rust-config.toml" ), "api_key_env = `"$ApiKeyEnvironment`"`nrequest_timeout_seconds = 120`n[provider]`nmax_retries = 0`nmax_output_tokens = 512`n", $utf8 )
	$fixture = Join-Path $workspaceDirectory "record.txt"
	[System.IO.File]::WriteAllText( $fixture, "marker-73=oldvalue`n", $utf8 )
	$query = "本次只在当前工作区做这一项验收：先调用 search_files 查找 marker-73，然后使用 edit_file 将所在文件中的 oldvalue 精确替换为 newvalue，最后调用 read_file 读回核对。不要调用终端、联网、记忆或其他工具。完成后用一句中文报告实际结果。"
	$queryFile = Join-Path $runDirectory "query.txt"
	[System.IO.File]::WriteAllText( $queryFile, $query, $utf8 )
	$lines = @( & $Executable --home $stateDirectory --workspace $workspaceDirectory --model deepseek-chat --base-url https://api.deepseek.com --max-turns 6 chat --query-file $queryFile --oneshot --format stream-json 2> ( Join-Path $runDirectory "stderr.txt" ) )
	$exitCode = $LASTEXITCODE
	[System.IO.File]::WriteAllLines( ( Join-Path $runDirectory "events.jsonl" ), [string[]]$lines, $utf8 )
	$events = @( foreach( $line in $lines ) { if( $line.Trim() ) { ConvertFrom-Json -InputObject $line } } )
	$terminal = @( $events | Where-Object { $_.type -eq "result" } )
	$toolNames = @( $events | Where-Object { $_.type -eq "tool_use" } | ForEach-Object { $_.name } )
	$usageCount = @( $events | Where-Object { $_.type -eq "usage" } ).Count
	$verified = [System.IO.File]::ReadAllText( $fixture ) -ceq "marker-73=newvalue`n"
	$result = if( $terminal.Count -eq 1 ) { $terminal[ 0 ] } else { $null }
	$report = [ordered]@{ generated_at = ( Get-Date ).ToString( "o" ); service = "https://api.deepseek.com"; model = "deepseek-chat"; user_prompts = 1; http_request_count = $null; requests_returning_usage = $usageCount; exit_code = $exitCode; tool_names = $toolNames; file_verified = $verified; result = $result; scope = "单题真实服务测试；HTTP次数未另行记录，无重试，不代表原Python全量等价或整体智能提高。密钥只保留在本进程环境中。" }
	[System.IO.File]::WriteAllText( ( Join-Path $runDirectory "report.json" ), ( ConvertTo-Json -InputObject $report -Depth 10 ), $utf8 )
	Write-Output ( ConvertTo-Json -InputObject $report -Depth 10 )
	if( $exitCode -ne 0 -or -not $verified -or $terminal.Count -ne 1 -or $toolNames -notcontains "search_files" -or $toolNames -notcontains "edit_file" -or $toolNames -notcontains "read_file" ) { exit 1 }
} finally {
	[Environment]::SetEnvironmentVariable( $ApiKeyEnvironment, $previous )
	if( $null -ne $secureKey ) { $secureKey.Dispose() }
	$credential = $null
}
