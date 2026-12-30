"""Measure a Windows release with the synthetic mailbox and no attached debugger."""
import argparse
import ctypes as c
from ctypes import wintypes as w
import os
from pathlib import Path
import subprocess
import tempfile
import time

import psutil


user = c.WinDLL("user32", use_last_error=True)
kernel = c.WinDLL("kernel32", use_last_error=True)
user.GetWindowThreadProcessId.argtypes = [w.HWND, c.POINTER(w.DWORD)]
user.ShowWindowAsync.argtypes = [w.HWND, c.c_int]
user.IsIconic.argtypes = [w.HWND]
user.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
kernel.OpenProcess.restype = w.HANDLE
kernel.CloseHandle.argtypes = [w.HANDLE]

class Counters(c.Structure):
    _fields_ = [('size', w.DWORD), ('faults', w.DWORD),
                ('peak', c.c_size_t), ('rss', c.c_size_t),
                ('pool_and_pagefile', c.c_size_t * 6),
                ('commit', c.c_size_t), ('private_ws', c.c_size_t),
                ('shared_commit', c.c_ulonglong)]

kernel.K32GetProcessMemoryInfo.argtypes = [w.HANDLE, c.POINTER(Counters), w.DWORD]

def memory(p):
    data = Counters()
    data.size = c.sizeof(data)
    handle = kernel.OpenProcess(0x410, False, p.pid)
    if not handle:
        raise c.WinError(c.get_last_error())
    try:
        if not kernel.K32GetProcessMemoryInfo(handle, c.byref(data), data.size):
            raise c.WinError(c.get_last_error())
    finally:
        kernel.CloseHandle(handle)
    if not data.private_ws:
        raise RuntimeError('PROCESS_MEMORY_COUNTERS_EX2 requires Windows 10 22H2 or newer')
    return data.private_ws, data.rss, data.commit

def sample(app, label):
    values = []
    for p in [app] + app.children(recursive=True):
        try:
            kind = next((s[7:] for s in p.cmdline() if s.startswith('--type=')), p.name())
            values.append(memory(p))
            print(kind, *(round(x/2**20, 2) for x in values[-1]))
        except psutil.NoSuchProcess:
            continue
    print(label, 'private_ws rss commit MiB', *(round(sum(x)/2**20, 2) for x in zip(*values)), flush=True)

def window(pid):
    result = []
    @c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    def visit(hwnd, _):
        owner = w.DWORD()
        user.GetWindowThreadProcessId(hwnd, c.byref(owner))
        if owner.value == pid:
            title = c.create_unicode_buffer(128)
            user.GetWindowTextW(w.HWND(hwnd), title, 128)
            if title.value == "Lite Mail":
                result.append(hwnd)
        return True
    user.EnumWindows(visit, 0)
    return result[0] if result else None

def measure(folder, path, seconds):
    from smoke import seed, exit_from_tray
    seed(folder/'Lite-Mail-Test/Lite-Mail')
    env = dict(os.environ, LOCALAPPDATA=str(folder), WEBVIEW2_USER_DATA_FOLDER=str(folder/'webview'))
    with subprocess.Popen([path], env=env) as proc:
        app = psutil.Process(proc.pid)
        hwnd = None
        try:
            for _ in range(150):
                hwnd = window(proc.pid)
                if hwnd:
                    break
                time.sleep(.1)
            if not hwnd:
                raise RuntimeError('No application window')
            time.sleep(12)
            sample(app, 'visible 12s')
            user.ShowWindowAsync(hwnd, 6)
            time.sleep(1)
            assert user.IsIconic(hwnd)
            time.sleep(9)
            sample(app, 'minimized 10s')
            if seconds > 10:
                time.sleep(seconds-10)
                assert user.IsIconic(hwnd)
                sample(app, f'minimized {seconds}s')
            user.ShowWindowAsync(hwnd, 9)
            time.sleep(2)
            assert not user.IsIconic(hwnd)
            sample(app, 'restored 2s')
        finally:
            if hwnd and not exit_from_tray(proc):
                user.PostMessageW(hwnd, 16, 0, 0)
            try:
                proc.wait(8)
            except subprocess.TimeoutExpired:
                proc.kill()
                raise

if __name__ == '__main__':
    from smoke import exe
    parser = argparse.ArgumentParser()
    parser.add_argument('--exe', type=Path, default=exe)
    parser.add_argument('--seconds', type=int, default=300)
    args = parser.parse_args()
    if args.seconds < 10:
        parser.error('--seconds must be at least 10')
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as temp:
        measure(Path(temp), args.exe.resolve(), args.seconds)
