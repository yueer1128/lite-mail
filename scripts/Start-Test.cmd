@echo off
setlocal
set "BIN=%~dp0lite-mail-desktop.exe"
if not exist "%BIN%" set "BIN=%~dp0..\desktop\target\release\lite-mail-desktop.exe"
if not exist "%BIN%" (
  echo Build the desktop release first.
  pause
  exit /b 1
)
if not defined LOCALAPPDATA exit /b 1
set "LOCALAPPDATA=%LOCALAPPDATA%\Lite-Mail-Test"
set "WEBVIEW2_USER_DATA_FOLDER=%LOCALAPPDATA%\WebView2"
start "Lite Mail Test" "%BIN%"
endlocal
