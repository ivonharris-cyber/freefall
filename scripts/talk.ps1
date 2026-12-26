<#
Talk or type to Freefall on Windows and switch models between requests.

  powershell -ExecutionPolicy Bypass -File scripts\talk.ps1 [-Model minimax|chatgpt|claude]
      [-EnvFile C:\path\.env] [-Display N] [-Live]

Dry run by default: it says where it would click and clicks nothing. -Live
moves the real mouse and keyboard, after Freefall's own confirmation. Either
way the selected screen is sent to the model. Speech goes to MiniMax with every
model. Keys come from the environment or -EnvFile (only the names below), stay
in this window, and are never printed.
#>
param(
    [ValidateSet('minimax', 'chatgpt', 'claude')][string]$Model = 'minimax',
    [string[]]$EnvFile = @(),
    [int]$Display = 0,
    [switch]$Live
)
$ErrorActionPreference = 'Stop'

$Specs = @{ minimax = 'minimax:MiniMax-M3'; chatgpt = 'chatgpt:default'; claude = 'anthropic:claude-haiku-5-5' }
$KeyNames = 'MINIMAX_API_KEY', 'ANTHROPIC_API_KEY'
$Freefall = Join-Path $PSScriptRoot '..\.venv\Scripts\freefall.exe'
if (-not (Test-Path -LiteralPath $Freefall)) { throw "Freefall is not installed in .venv. See the README, 'From source'." }

foreach ($file in $EnvFile) {
    foreach ($line in [IO.File]::ReadLines((Resolve-Path -LiteralPath $file).ProviderPath)) {
        if ($line -notmatch '^\s*(?:export\s+)?([A-Z0-9_]+)\s*=\s*(.+?)\s*$') { continue }
        $name = $Matches[1]; $value = $Matches[2].Trim('"', "'")
        if ($KeyNames -contains $name -and -not [Environment]::GetEnvironmentVariable($name)) {
            [Environment]::SetEnvironmentVariable($name, $value, 'Process')
        }
    }
}

function Invoke-Request([string]$Text) {
    $options = @('run', '--provider', $Specs[$Model], '--decider', 'local', '--stt', 'minimax:asr-1.0', '--display', $Display, '--quiet')
    if ($Text) { $options += @('--text', $Text) } else { $options += '--voice' }
    if ($Live) { $options += '--live' }
    & $Freefall @options
}

$mode = if ($Live) { 'LIVE: it will use your mouse and keyboard' } else { 'dry run: nothing is clicked' }
Write-Host "Freefall, $mode. Your screen is sent to the model you pick."
while ($true) {
    $answer = (Read-Host "[$Model] Enter = talk, or type a request; /minimax /chatgpt /claude switch; /quit").Trim()
    if ($answer -eq '/quit') { break }
    if ($answer -match '^/(minimax|chatgpt|claude)$') { $Model = $Matches[1].ToLower(); continue }
    if ($answer.StartsWith('/')) { Write-Host "Unknown command $answer"; continue }
    Invoke-Request $answer
}
