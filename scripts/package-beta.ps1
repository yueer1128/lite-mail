# Package a Windows x64 build after Tauri generates both installers.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$release = Join-Path $root 'desktop/target/release'
$config = Get-Content -LiteralPath (Join-Path $root 'desktop/tauri.conf.json') -Raw | ConvertFrom-Json
$prefix = "$($config.productName)_$($config.version)_x64"
$dist = New-Item -ItemType Directory -Force -Path (Join-Path $root "dist/$($config.version)")
$stem = "Lite-Mail-$($config.version)-x64"
$setup = Join-Path $dist.FullName "$stem-Setup.exe"
$msi = Join-Path $dist.FullName "$stem.msi"
$zip = Join-Path $dist.FullName "$stem.zip"
Copy-Item -LiteralPath "$release/bundle/nsis/$prefix-setup.exe" -Destination $setup
Copy-Item -LiteralPath "$release/bundle/msi/${prefix}_zh-CN.msi" -Destination $msi
$files = @("$release/lite-mail-desktop.exe", "$release/WebView2Loader.dll")
Compress-Archive -LiteralPath $files -DestinationPath $zip -Force
$checksums = foreach ($file in $setup, $msi, $zip) {
    $hash = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $(Split-Path -Leaf $file)"
}
Set-Content -LiteralPath "$dist/SHA256SUMS.txt" -Value $checksums -Encoding ascii
Get-ChildItem -LiteralPath $dist.FullName
