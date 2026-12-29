# Run manually from a Windows checkout. This script never submits real mail.
[CmdletBinding()]
param(
    [switch]$SkipDesktop,
    [ValidateRange(1,1000)][int]$Cycles = 5,
    [ValidateRange(0,86400)][int]$IdleSeconds = 300
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$logDir = Join-Path $root '.local/acceptance'
New-Item -ItemType Directory -Path $logDir -Force | Out-Null
$log = Join-Path $logDir ("run-{0:yyyyMMdd-HHmmss}.log" -f (Get-Date))
function Invoke-MailCheck {
    param([string]$Tool, [string[]]$Arguments)
    "Running $Tool $Arguments" | Tee-Object -FilePath $log -Append
    & $Tool @Arguments 2>&1 | ForEach-Object { "$_" } | Tee-Object -FilePath $log -Append
    if ($LASTEXITCODE -ne 0) { throw "Check failed. See $log" }
}
$original = @{}
foreach ($key in 'PATH','CARGO_HOME','RUSTUP_HOME','RUSTFLAGS','LITE_MAIL_SOAK_CYCLES','LITE_MAIL_IDLE_SECONDS') {
    $original[$key] = [Environment]::GetEnvironmentVariable($key,'Process')
}
Push-Location $root
try {
    if (Test-Path '.local/cargo/bin/cargo.exe') {
        $env:CARGO_HOME = Join-Path $root '.local/cargo'
        $env:RUSTUP_HOME = Join-Path $root '.local/rustup'
        $env:PATH = "$env:CARGO_HOME\bin;$env:PATH"
    }
    if ((rustc -vV) -match '^host: .*windows-gnu$') {
        $env:RUSTFLAGS = '-C link-self-contained=yes'
    }
    $env:LITE_MAIL_SOAK_CYCLES = "$Cycles"
    $env:LITE_MAIL_IDLE_SECONDS = "$IdleSeconds"
    foreach ($project in 'backend','desktop') {
        Set-Location (Join-Path $root $project)
        Invoke-MailCheck cargo @('fmt','--all','--','--check')
        Invoke-MailCheck cargo @('test','--locked','--offline')
    }
    Set-Location (Join-Path $root 'backend')
    foreach ($measure in 'baseline','large_mailbox_soak') {
        Invoke-MailCheck cargo @('test','--release','--lib','--locked','--offline',$measure,'--','--ignored','--nocapture')
    }
    if (!$SkipDesktop) {
        Set-Location (Join-Path $root 'desktop')
        Invoke-MailCheck cargo @('build','--release','--locked','--offline')
        Set-Location $root
        $options = @('desktop/tests/smoke.py','--operations','--layout')
        if ($IdleSeconds -gt 0) { $options += '--idle' }
        Invoke-MailCheck python $options
    }
    "Selected checks passed. Log $log" | Tee-Object -FilePath $log -Append
} finally {
    Pop-Location
    foreach ($key in $original.Keys) { [Environment]::SetEnvironmentVariable($key,$original[$key],'Process') }
}
