<#
Open the Freefall app window built from this checkout on Windows.

  powershell -ExecutionPolicy Bypass -File scripts\app.ps1 [-EnvFile C:\path\.env] [-Fake]

Keys come from the app's own settings (Windows Credential Manager), from the
environment, or from -EnvFile (only the names below). They go to the app this
starts and are never printed. -Fake opens it with a pretend screen and
microphone. Build it first: see clients\app\README.md.
#>
param(
    [string[]]$EnvFile = @(),
    [switch]$Fake
)
$ErrorActionPreference = 'Stop'

$KeyNames = 'MINIMAX_API_KEY', 'ANTHROPIC_API_KEY', 'OPENAI_API_KEY', 'GEMINI_API_KEY', 'OPENROUTER_API_KEY', 'DEEPSEEK_API_KEY'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).ProviderPath
$Python = Join-Path $Root '.venv\Scripts\python.exe'
$App = @('release', 'debug') |
    ForEach-Object { Join-Path $Root "clients\app\shell\target\$_\freefall-app.exe" } |
    Where-Object { Test-Path -LiteralPath $_ } |
    Select-Object -First 1
if (-not $App) { throw 'The app is not built yet. See clients\app\README.md.' }
if (-not (Test-Path -LiteralPath $Python)) { throw "Freefall is not installed in .venv. See the README, 'From source'." }

foreach ($file in $EnvFile) {
    foreach ($line in [IO.File]::ReadLines((Resolve-Path -LiteralPath $file).ProviderPath)) {
        if ($line -notmatch '^\s*(?:export\s+)?([A-Z0-9_]+)\s*=\s*(.+?)\s*$') { continue }
        $name = $Matches[1]; $value = $Matches[2].Trim('"', "'")
        if ($KeyNames -contains $name -and -not [Environment]::GetEnvironmentVariable($name)) {
            [Environment]::SetEnvironmentVariable($name, $value, 'Process')
        }
    }
}

$env:FREEFALL_BRAIN_PYTHON = $Python
$options = @{ FilePath = $App; WorkingDirectory = $Root; PassThru = $true }
if ($Fake) { $options.ArgumentList = '--fake' }
$process = Start-Process @options
Write-Host "Freefall is open (process $($process.Id))."
