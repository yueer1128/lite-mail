# Run with PowerShell 7 after cargo build --example qq_check.
$ErrorActionPreference = 'Stop'
$exe = Join-Path $PSScriptRoot '../backend/target/debug/examples/qq_check.exe'
if (!(Test-Path -LiteralPath $exe)) { throw 'Build qq_check first.' }
$Host.UI.RawUI.WindowTitle = 'Lite-Mail | QQ email verification'
Write-Host 'Lite-Mail | QQ 邮箱验证'
Write-Host '直连 imap.qq.com:993 和 smtp.qq.com:465。只读打开收件箱，不下载邮件、不发信、不保存凭据。'
$address = Read-Host 'QQ 邮箱地址（含 @qq.com）'
if ($address -notmatch '^[!-~]+@qq\.com$') { Write-Host 'Invalid QQ address'; exit 1 }
$secret = Read-Host 'QQ 邮箱客户端授权码（非 QQ 密码）' -AsSecureString
$process = [System.Diagnostics.Process]::new()
try {
    $process.StartInfo.FileName = $exe
    $process.StartInfo.UseShellExecute = $false
    $process.StartInfo.RedirectStandardInput = $true
    $process.StartInfo.StandardInputEncoding = [System.Text.UTF8Encoding]::new($false)
    Write-Host '正在验证…'
    $null = $process.Start()
    $process.StandardInput.WriteLine($address)
    $ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secret)
    try {
        for ($i = 0; $i -lt $secret.Length; $i++) {
            $process.StandardInput.Write([char][Runtime.InteropServices.Marshal]::ReadInt16($ptr, 2 * $i))
        }
        $process.StandardInput.WriteLine()
    } finally {
        [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr)
        $process.StandardInput.Close()
    }
    $process.WaitForExit()
    $status = $process.ExitCode
} finally {
    $secret.Dispose()
    $process.Dispose()
}
Start-Sleep -Seconds 5
exit $status
