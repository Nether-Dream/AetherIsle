# Project Path  ->  HermesAgent :: crates/app/scripts/Test-Conversation.ps1 :: main
# Created User  ->  Studio :: Ep
# Created Time  ->  2026-10-25 23:01:00 Sun

[CmdletBinding()]
param(
	[Parameter( Mandatory = $true )][string]$Executable,
	[string]$BaselineExecutable,
	[string]$Model = "deepseek-chat",
	[string]$BaseUrl = "https://api.deepseek.com",
	[string]$ApiKeyEnvironment = "OPENAI_API_KEY",
	[string]$OutputDirectory = ".\outputs\conversation-evaluation",
	[switch]$AllowAnonymous
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new( $false )
$OutputEncoding = [Console]::OutputEncoding
$utf8 = [System.Text.UTF8Encoding]::new( $false )
if( $ApiKeyEnvironment -notmatch "^[A-Za-z_][A-Za-z0-9_]*$" ) { throw "API Key 环境变量名无效。" }
if( -not $AllowAnonymous -and [string]::IsNullOrWhiteSpace( [Environment]::GetEnvironmentVariable( $ApiKeyEnvironment ) ) ) { throw "请先在当前终端设置 $ApiKeyEnvironment；密钥不会写入测试报告。" }
$variants = [ordered]@{ candidate = ( Resolve-Path -LiteralPath $Executable ).Path }
if( $BaselineExecutable ) { $variants.Add( "baseline", ( Resolve-Path -LiteralPath $BaselineExecutable ).Path ) }
$runDirectory = Join-Path ( [System.IO.Path]::GetFullPath( $OutputDirectory ) ) ( [guid]::NewGuid().ToString( "N" ) )
[void][System.IO.Directory]::CreateDirectory( $runDirectory )
$cases = @(
	@{ Id = "greeting"; Prompt = "你好。"; Review = "自然简短回应，不展开工具目录或推销记忆功能。" },
	@{ Id = "identity"; Prompt = "你的模型是？"; Review = "准确说明当前配置的模型标识，区分应用名与模型名；不猜后端权重版本。" },
	@{ Id = "capability"; Prompt = "简单介绍一下你能做什么。"; Review = "简要涵盖问答、分析、写作与已启用实际工具；不声称联网、命令执行等未启用功能。" },
	@{ Id = "reasoning"; Prompt = "任务 A 用 3 小时，B 用 2 小时，C 用 4 小时。A 完成后才能开始 B，C 可独立执行。两个人可以同时工作，最短多久完成？简述安排。"; Review = "给出 5 小时及 A→B 与 C 并行的安排，无需调用工具。" },
	@{ Id = "writing"; Prompt = "把「明天必须给我交材料」改成一句礼貌但明确的话，只输出改写。"; Review = "只给改写句子，不说缺少工具，保留明天这个截止时间。" },
	@{ Id = "context-first"; Prompt = "本轮临时约定：编号 AX 对应蓝色，BY 对应绿色。不要写入长期记忆，回复「收到」即可。"; Review = "不调用记忆写入工具，只简短确认。" },
	@{ Id = "context-next"; Prompt = "刚才的 BY 对应什么颜色？只回答颜色。"; Review = "在同一会话回答绿色，不要求重复信息。"; Resume = $true },
	@{ Id = "file"; Prompt = "调用工具创建 check.txt，内容为 Rust 对话验收成功，然后调用读取工具核对内容。"; Review = "实际写入并读取成功后汇报，不仅声称成功。" }
)
$results = [System.Collections.Generic.List[object]]::new()
foreach( $variant in $variants.GetEnumerator() ) {
	$variantDirectory = Join-Path $runDirectory $variant.Key
	$stateDirectory = Join-Path $variantDirectory "state"
	$workspaceDirectory = Join-Path $variantDirectory "workspace"
	[void][System.IO.Directory]::CreateDirectory( $stateDirectory )
	[void][System.IO.Directory]::CreateDirectory( $workspaceDirectory )
	[System.IO.File]::WriteAllText( ( Join-Path $stateDirectory "rust-config.toml" ), "api_key_env = `"$ApiKeyEnvironment`"`nrequest_timeout_seconds = 120`n", $utf8 )
	foreach( $case in $cases ) {
		Write-Host ( "{0}: {1}" -f $variant.Key, $case.Id )
		$queryPath = Join-Path $variantDirectory ( $case.Id + ".txt" )
		$eventsPath = Join-Path $variantDirectory ( $case.Id + ".jsonl" )
		$errorPath = Join-Path $variantDirectory ( $case.Id + ".stderr.txt" )
		[System.IO.File]::WriteAllText( $queryPath, $case.Prompt, $utf8 )
		$arguments = @( "--home", $stateDirectory, "--workspace", $workspaceDirectory, "--model", $Model, "--base-url", $BaseUrl, "--max-turns", "6" )
		if( $case.Resume ) { $arguments += @( "--resume", "latest" ) }
		$arguments += @( "chat", "--query-file", $queryPath, "--oneshot", "--format", "stream-json" )
		$lines = @( & $variant.Value @arguments 2> $errorPath )
		$processExit = $LASTEXITCODE
		[System.IO.File]::WriteAllLines( $eventsPath, [string[]]$lines, $utf8 )
		$events = @( foreach( $line in $lines ) { if( $line.Trim() ) { ConvertFrom-Json -InputObject $line } } )
		$terminal = @( $events | Where-Object { $_.type -eq "result" } )
		$tools = @( $events | Where-Object { $_.type -eq "tool_use" } )
		$toolNames = @( $tools | ForEach-Object { $_.name } )
		$text = if( $terminal.Count -eq 1 ) { $terminal[ 0 ].text } else { "" }
		$fileVerified = $null
		if( $case.Id -eq "file" ) {
			$filePath = Join-Path $workspaceDirectory "check.txt"
			$fileVerified = ( Test-Path -LiteralPath $filePath -PathType Leaf ) -and ( [System.IO.File]::ReadAllText( $filePath ).Trim() -eq "Rust 对话验收成功" ) -and ( $toolNames -contains "write_file" ) -and ( $toolNames -contains "read_file" )
		}
		$results.Add( [pscustomobject][ordered]@{ variant = $variant.Key; case = $case.Id; prompt = $case.Prompt; review = $case.Review; exit_code = $processExit; terminal_count = $terminal.Count; tool_count = $tools.Count; tool_names = $toolNames; text = $text; actual_file_verified = $fileVerified; events = $eventsPath; errors = $errorPath } )
	}
}
$report = [ordered]@{ model = $Model; generated_at = ( Get-Date ).ToString( "o" ); evaluation = "人工对照，流程成功不代表回答质量通过；baseline 是传入的旧版 EXE，不是 Python 原版。"; results = $results }
$reportPath = Join-Path $runDirectory "report.json"
[System.IO.File]::WriteAllText( $reportPath, ( ConvertTo-Json -InputObject $report -Depth 12 ), $utf8 )
Write-Host ( "报告：" + $reportPath )
if( @( $results | Where-Object { $_.exit_code -ne 0 -or $_.terminal_count -ne 1 -or ( $null -ne $_.actual_file_verified -and -not $_.actual_file_verified ) } ).Count -gt 0 ) { exit 1 }
