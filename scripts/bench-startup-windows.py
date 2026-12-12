#!/usr/bin/env python3
"""
Windows startup performance benchmark pipeline for goatty (with Windows Terminal,
WezTerm, and Alacritty comparisons).

Safety:
  Every goatty/goattyd measurement runs inside an isolated temporary sandbox
  with its own USERPROFILE, HOME, APPDATA, LOCALAPPDATA, and GOATTY_SOCKET
  (with XDG_* stripped). It NEVER touches the user's live goattyd or dotfiles.

Metrics (all in milliseconds, median across N runs, all measured on the same
Win32 QueryPerformanceCounter clock):
  - win_ms:   Launch -> Win32 EVENT_OBJECT_SHOW for the new top-level window.
  - init_ms:  Launch -> PowerShell enters its first prompt() call (pwsh + init.ps1 done).
  - shell_ms: Launch -> PowerShell finishes its first prompt() call (Starship/prompt ready).
  - exit_ms:  For CLI handoff scenarios, time for the invoking CLI process to exit.
  - focus_ok: Fraction of runs where the newly opened window became foreground.

Usage:
  python scripts/bench-startup-windows.py --goatty ./target/release/goatty.exe --runs 5 --out baseline-win.json
  python scripts/bench-startup-windows.py --goatty ./target/release/goatty.exe --runs 5 --compare baseline-win.json
"""

from __future__ import annotations

import argparse
import ctypes
import ctypes.wintypes as wt
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

if sys.platform != "win32":
    sys.exit("bench-startup-windows.py must be run on Windows.")


# ---- Win32 QPC clock & Window Event Hook ------------------------------------

kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
user32 = ctypes.WinDLL("user32", use_last_error=True)

_qpf = ctypes.c_int64()
kernel32.QueryPerformanceFrequency(ctypes.byref(_qpf))
QPF = float(_qpf.value)


def qpc_now() -> int:
    c = ctypes.c_int64()
    kernel32.QueryPerformanceCounter(ctypes.byref(c))
    return c.value


def qpc_ms(start: int, end: int) -> float:
    return (end - start) * 1000.0 / QPF


EVENT_SYSTEM_FOREGROUND = 0x0003
EVENT_OBJECT_SHOW = 0x8002
WINEVENT_OUTOFCONTEXT = 0x0000
OBJID_WINDOW = 0
CHILDID_SELF = 0
GA_ROOT = 2
WM_CLOSE = 0x0010
WM_QUIT = 0x0012
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000

WINEVENTPROC = ctypes.WINFUNCTYPE(
    None,
    wt.HANDLE,
    wt.DWORD,
    wt.HWND,
    wt.LONG,
    wt.LONG,
    wt.DWORD,
    wt.DWORD,
)

user32.SetWinEventHook.argtypes = [
    wt.DWORD,
    wt.DWORD,
    wt.HMODULE,
    WINEVENTPROC,
    wt.DWORD,
    wt.DWORD,
    wt.DWORD,
]
user32.SetWinEventHook.restype = wt.HANDLE
user32.UnhookWinEvent.argtypes = [wt.HANDLE]
user32.UnhookWinEvent.restype = wt.BOOL
user32.GetWindowThreadProcessId.argtypes = [wt.HWND, ctypes.POINTER(wt.DWORD)]
user32.GetWindowThreadProcessId.restype = wt.DWORD
user32.GetAncestor.argtypes = [wt.HWND, wt.UINT]
user32.GetAncestor.restype = wt.HWND
user32.IsWindow.argtypes = [wt.HWND]
user32.IsWindow.restype = wt.BOOL
user32.IsWindowVisible.argtypes = [wt.HWND]
user32.IsWindowVisible.restype = wt.BOOL
user32.GetForegroundWindow.argtypes = []
user32.GetForegroundWindow.restype = wt.HWND
user32.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
user32.PostMessageW.restype = wt.BOOL
user32.PostThreadMessageW.argtypes = [wt.DWORD, wt.UINT, wt.WPARAM, wt.LPARAM]
user32.PostThreadMessageW.restype = wt.BOOL
user32.GetClassNameW.argtypes = [wt.HWND, wt.LPWSTR, ctypes.c_int]
user32.GetClassNameW.restype = ctypes.c_int
user32.GetWindowTextW.argtypes = [wt.HWND, wt.LPWSTR, ctypes.c_int]
user32.GetWindowTextW.restype = ctypes.c_int
user32.GetMessageW.argtypes = [ctypes.POINTER(wt.MSG), wt.HWND, wt.UINT, wt.UINT]
user32.GetMessageW.restype = wt.BOOL
user32.TranslateMessage.argtypes = [ctypes.POINTER(wt.MSG)]
user32.DispatchMessageW.argtypes = [ctypes.POINTER(wt.MSG)]

WNDENUMPROC = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
user32.EnumWindows.argtypes = [WNDENUMPROC, wt.LPARAM]
user32.EnumWindows.restype = wt.BOOL

kernel32.OpenProcess.argtypes = [wt.DWORD, wt.BOOL, wt.DWORD]
kernel32.OpenProcess.restype = wt.HANDLE
kernel32.CloseHandle.argtypes = [wt.HANDLE]
kernel32.CloseHandle.restype = wt.BOOL
kernel32.QueryFullProcessImageNameW.argtypes = [
    wt.HANDLE,
    wt.DWORD,
    wt.LPWSTR,
    ctypes.POINTER(wt.DWORD),
]
kernel32.QueryFullProcessImageNameW.restype = wt.BOOL
kernel32.GetCurrentThreadId.argtypes = []
kernel32.GetCurrentThreadId.restype = wt.DWORD


def pid_image_name(pid: int) -> str:
    if pid <= 0:
        return ""
    h = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not h:
        return ""
    try:
        buf = ctypes.create_unicode_buffer(512)
        size = wt.DWORD(len(buf))
        if kernel32.QueryFullProcessImageNameW(h, 0, buf, ctypes.byref(size)):
            return os.path.basename(buf.value).lower()
        return ""
    finally:
        kernel32.CloseHandle(h)


def hwnd_info(hwnd: int) -> dict:
    pid = wt.DWORD(0)
    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    cls_buf = ctypes.create_unicode_buffer(256)
    user32.GetClassNameW(hwnd, cls_buf, 256)
    title_buf = ctypes.create_unicode_buffer(256)
    user32.GetWindowTextW(hwnd, title_buf, 256)
    return {
        "hwnd": int(hwnd),
        "pid": int(pid.value),
        "exe": pid_image_name(int(pid.value)),
        "class": cls_buf.value,
        "title": title_buf.value,
    }


def visible_top_hwnds() -> set[int]:
    out: set[int] = set()

    @WNDENUMPROC
    def cb(hwnd, _lparam):
        if user32.IsWindowVisible(hwnd):
            out.add(int(hwnd))
        return True

    user32.EnumWindows(cb, 0)
    return out


def close_hwnd(hwnd: int, timeout: float = 5.0) -> None:
    if not hwnd or not user32.IsWindow(hwnd):
        return
    user32.PostMessageW(hwnd, WM_CLOSE, 0, 0)
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if not user32.IsWindow(hwnd) or not user32.IsWindowVisible(hwnd):
            return
        time.sleep(0.015)


class WinEventWatcher:
    """Listens for EVENT_OBJECT_SHOW on a dedicated Win32 message-loop thread."""

    def __init__(self, known_hwnds: set[int], match_fn) -> None:
        self.known = set(known_hwnds)
        self.match_fn = match_fn
        self.found_qpc: int | None = None
        self.found_hwnd: int | None = None
        self.found_info: dict | None = None
        self._ready = threading.Event()
        self._found = threading.Event()
        self._tid: int = 0
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()
        self._ready.wait(timeout=3.0)

    def _run(self) -> None:
        self._tid = int(kernel32.GetCurrentThreadId())

        def on_event(hook, event, hwnd, id_object, id_child, _thread, _time):
            if self._found.is_set():
                return
            if event != EVENT_OBJECT_SHOW:
                return
            if id_object != OBJID_WINDOW or id_child != CHILDID_SELF or not hwnd:
                return
            ts = qpc_now()
            root = user32.GetAncestor(hwnd, GA_ROOT)
            if root and int(root) != int(hwnd):
                return
            h_int = int(hwnd)
            if h_int in self.known:
                return
            if not user32.IsWindowVisible(hwnd):
                return
            info = hwnd_info(h_int)
            if self.match_fn(info):
                self.found_qpc = ts
                self.found_hwnd = h_int
                self.found_info = info
                self._found.set()

        cb = WINEVENTPROC(on_event)
        hook = user32.SetWinEventHook(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_SHOW,
            0,
            cb,
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
        # Ensure message queue exists before signaling ready.
        msg = wt.MSG()
        user32.PeekMessageW(ctypes.byref(msg), 0, 0, 0, 0)
        self._ready.set()
        try:
            while user32.GetMessageW(ctypes.byref(msg), 0, 0, 0) > 0:
                user32.TranslateMessage(ctypes.byref(msg))
                user32.DispatchMessageW(ctypes.byref(msg))
        finally:
            if hook:
                user32.UnhookWinEvent(hook)
        # Keep callback alive until unhooked.
        del cb

    def wait(self, timeout: float = 15.0) -> tuple[int | None, int | None, dict | None]:
        if self._found.wait(timeout=timeout):
            return self.found_qpc, self.found_hwnd, self.found_info
        return None, None, None

    def close(self) -> None:
        if self._tid:
            user32.PostThreadMessageW(self._tid, WM_QUIT, 0, 0)
        self._thread.join(timeout=2.0)


def check_foreground(hwnd: int | None, timeout: float = 0.5) -> bool:
    if not hwnd:
        return False
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if int(user32.GetForegroundWindow()) == int(hwnd):
            return True
        time.sleep(0.01)
    return False


# ---- Sandbox helpers --------------------------------------------------------


def make_sandbox() -> tuple[str, dict[str, str], str]:
    sb = tempfile.mkdtemp(prefix="gb-win-")
    home = os.path.join(sb, "home")
    appdata = os.path.join(home, "AppData", "Roaming")
    localappdata = os.path.join(home, "AppData", "Local")
    run_dir = os.path.join(localappdata, "goatty", "run")
    os.makedirs(appdata, exist_ok=True)
    os.makedirs(run_dir, exist_ok=True)

    env = os.environ.copy()
    for xdg in (
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
        "XDG_RUNTIME_DIR",
        "GOATTY_SOCKET",
        "GOATTY_SHELL",
        "GOATTY_SHELL_MANAGED",
    ):
        env.pop(xdg, None)

    env.update(
        {
            "USERPROFILE": home,
            "HOME": home,
            "APPDATA": appdata,
            "LOCALAPPDATA": localappdata,
            "GOATTY_SOCKET": os.path.join(run_dir, "goattyd.sock"),
        }
    )
    marker = os.path.join(sb, "prompt_ready.txt")
    return sb, env, marker


def dismiss_welcome(env: dict[str, str]) -> None:
    state_dir = os.path.join(env["LOCALAPPDATA"], "goatty", "state")
    os.makedirs(state_dir, exist_ok=True)
    Path(os.path.join(state_dir, "welcome-shown")).write_text("", encoding="utf-8")
    # Also suppress first-run tool-install hint spam so bench output stays clean.
    Path(os.path.join(state_dir, "shell-hint-dismissed")).write_text("", encoding="utf-8")
    cfg_dir = os.path.join(env["APPDATA"], "goatty")
    os.makedirs(cfg_dir, exist_ok=True)
    settings_file = os.path.join(cfg_dir, "settings.json")
    if not os.path.exists(settings_file):
        Path(settings_file).write_text("{}\n", encoding="utf-8")


def install_prompt_hook(env: dict[str, str], marker: str) -> None:
    """
    Wrap `prompt` in sandbox %APPDATA%\\goatty\\profile.ps1 (sourced near the end
    of init.ps1). Records two QPC timestamps on the very first prompt call:
      line 1: entry into prompt() (pwsh + all of init.ps1 finished)
      line 2: right after inner prompt() returns (Starship/prompt string ready)
    """
    cfg_dir = os.path.join(env["APPDATA"], "goatty")
    os.makedirs(cfg_dir, exist_ok=True)
    prof = os.path.join(cfg_dir, "profile.ps1")
    m_q = marker.replace("'", "''")
    script = (
        "$global:_goatty_bench_marker = '" + m_q + "'\n"
        "$global:_goatty_bench_done = $false\n"
        "$global:_goatty_bench_orig_prompt = $function:prompt\n"
        "function global:prompt {\n"
        "    if (-not $global:_goatty_bench_done) {\n"
        "        $global:_goatty_bench_done = $true\n"
        "        $t_enter = [System.Diagnostics.Stopwatch]::GetTimestamp()\n"
        "        $out = if ($global:_goatty_bench_orig_prompt) { & $global:_goatty_bench_orig_prompt } else { 'PS> ' }\n"
        "        $t_done = [System.Diagnostics.Stopwatch]::GetTimestamp()\n"
        "        if (-not [System.IO.File]::Exists($global:_goatty_bench_marker)) {\n"
        "            [System.IO.File]::WriteAllText($global:_goatty_bench_marker, \"$t_enter`n$t_done\")\n"
        "        }\n"
        "        return $out\n"
        "    }\n"
        "    if ($global:_goatty_bench_orig_prompt) { return (& $global:_goatty_bench_orig_prompt) }\n"
        "    return 'PS> '\n"
        "}\n"
    )
    Path(prof).write_text(script, encoding="utf-8-sig")


def wait_marker(marker: str, timeout: float = 15.0) -> tuple[int | None, int | None]:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if os.path.exists(marker) and os.path.getsize(marker) > 0:
            try:
                lines = Path(marker).read_text(encoding="utf-8").strip().splitlines()
                if len(lines) >= 2:
                    return int(lines[0]), int(lines[1])
                if len(lines) == 1:
                    v = int(lines[0])
                    return v, v
            except (ValueError, OSError):
                pass
        time.sleep(0.002)
    return None, None


def stop_sandbox_daemon(goattyd: str, env: dict[str, str]) -> None:
    try:
        subprocess.run(
            [goattyd, "stop"],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=10,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
    except Exception:
        pass
    time.sleep(0.05)


def kill_procs(procs: list[subprocess.Popen]) -> None:
    for p in procs:
        if p.poll() is None:
            try:
                p.terminate()
                p.wait(timeout=2)
            except Exception:
                try:
                    p.kill()
                except Exception:
                    pass


def is_goatty_window(info: dict) -> bool:
    return info["exe"] == "goatty.exe" and info["class"] != "MSCTFIME UI" and info["class"] != "IME"


def warm_sandbox_once(goatty: str, goattyd: str, env: dict[str, str], marker: str) -> subprocess.Popen:
    if os.path.exists(marker):
        os.remove(marker)
    known = visible_top_hwnds()
    watcher = WinEventWatcher(known, is_goatty_window)
    p = subprocess.Popen([goatty], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        _, hwnd, _ = watcher.wait(timeout=15.0)
        wait_marker(marker, timeout=15.0)
        time.sleep(0.25)
        if hwnd is not None:
            close_hwnd(hwnd)
    finally:
        watcher.close()
        try:
            p.wait(timeout=0.4)
        except subprocess.TimeoutExpired:
            pass
    if os.path.exists(marker):
        os.remove(marker)
    return p


def summarize(samples: list[float]) -> dict:
    clean = [s for s in samples if s >= 0]
    if not clean:
        return {"median": -1.0, "min": -1.0, "max": -1.0, "mean": -1.0, "n": 0}
    return {
        "median": round(statistics.median(clean), 1),
        "min": round(min(clean), 1),
        "max": round(max(clean), 1),
        "mean": round(statistics.mean(clean), 1),
        "n": len(clean),
        "samples": [round(x, 1) for x in clean],
    }


# ---- Scenarios --------------------------------------------------------------


def bench_cold_first_run(goatty: str, goattyd: str, runs: int) -> dict:
    win_s, init_s, sh_s = [], [], []
    for _ in range(runs):
        sb, env, marker = make_sandbox()
        procs = []
        try:
            dismiss_welcome(env)
            install_prompt_hook(env, marker)
            known = visible_top_hwnds()
            watcher = WinEventWatcher(known, is_goatty_window)
            t0 = qpc_now()
            p = subprocess.Popen([goatty], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            procs.append(p)
            t_win, hwnd, _ = watcher.wait(timeout=20.0)
            t_init, t_sh = wait_marker(marker, timeout=20.0)
            watcher.close()
            win_s.append(qpc_ms(t0, t_win) if t_win else -1)
            init_s.append(qpc_ms(t0, t_init) if t_init else -1)
            sh_s.append(qpc_ms(t0, t_sh) if t_sh else -1)
            if hwnd is not None:
                close_hwnd(hwnd)
            time.sleep(0.1)
        finally:
            kill_procs(procs)
            stop_sandbox_daemon(goattyd, env)
            shutil.rmtree(sb, ignore_errors=True)
            time.sleep(0.15)
    return {"win_ms": summarize(win_s), "init_ms": summarize(init_s), "shell_ms": summarize(sh_s)}


def bench_cold_no_daemon(goatty: str, goattyd: str, runs: int) -> dict:
    win_s, init_s, sh_s = [], [], []
    sb, env, marker = make_sandbox()
    try:
        dismiss_welcome(env)
        install_prompt_hook(env, marker)
        p_init = warm_sandbox_once(goatty, goattyd, env, marker)
        kill_procs([p_init])
        stop_sandbox_daemon(goattyd, env)
        time.sleep(0.2)

        for _ in range(runs):
            if os.path.exists(marker):
                os.remove(marker)
            known = visible_top_hwnds()
            watcher = WinEventWatcher(known, is_goatty_window)
            t0 = qpc_now()
            p = subprocess.Popen([goatty], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            t_win, hwnd, _ = watcher.wait(timeout=20.0)
            t_init, t_sh = wait_marker(marker, timeout=20.0)
            watcher.close()
            win_s.append(qpc_ms(t0, t_win) if t_win else -1)
            init_s.append(qpc_ms(t0, t_init) if t_init else -1)
            sh_s.append(qpc_ms(t0, t_sh) if t_sh else -1)
            if hwnd is not None:
                close_hwnd(hwnd)
            kill_procs([p])
            stop_sandbox_daemon(goattyd, env)
            time.sleep(0.2)
    finally:
        stop_sandbox_daemon(goattyd, env)
        shutil.rmtree(sb, ignore_errors=True)
    return {"win_ms": summarize(win_s), "init_ms": summarize(init_s), "shell_ms": summarize(sh_s)}


def bench_warm_reopen(goatty: str, goattyd: str, runs: int) -> dict:
    win_s, exit_s = [], []
    focus_hits = 0
    sb, env, marker = make_sandbox()
    procs = []
    try:
        dismiss_welcome(env)
        install_prompt_hook(env, marker)
        p_init = warm_sandbox_once(goatty, goattyd, env, marker)
        procs.append(p_init)
        time.sleep(0.3)

        for _ in range(runs):
            known = visible_top_hwnds()
            watcher = WinEventWatcher(known, is_goatty_window)
            t0 = qpc_now()
            p = subprocess.Popen([goatty], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            procs.append(p)
            t_win, hwnd, _ = watcher.wait(timeout=15.0)
            watcher.close()
            try:
                p.wait(timeout=2.0)
                t_exit = qpc_now()
                exit_s.append(qpc_ms(t0, t_exit))
            except subprocess.TimeoutExpired:
                exit_s.append(-1)
            win_s.append(qpc_ms(t0, t_win) if t_win else -1)
            if check_foreground(hwnd, timeout=0.35):
                focus_hits += 1
            time.sleep(0.15)
            if hwnd is not None:
                close_hwnd(hwnd)
            time.sleep(0.25)
    finally:
        kill_procs(procs)
        stop_sandbox_daemon(goattyd, env)
        shutil.rmtree(sb, ignore_errors=True)
    return {
        "win_ms": summarize(win_s),
        "exit_ms": summarize(exit_s),
        "focus_ok": {"median": round(focus_hits / max(runs, 1) * 100.0, 1), "min": focus_hits, "max": runs, "mean": round(focus_hits / max(runs, 1) * 100.0, 1), "n": runs},
    }


def bench_new_window(goatty: str, goattyd: str, runs: int, fresh_shell: bool) -> dict:
    win_s, init_s, sh_s, exit_s = [], [], [], []
    focus_hits = 0
    sb, env, marker = make_sandbox()
    procs = []
    try:
        dismiss_welcome(env)
        install_prompt_hook(env, marker)
        known = visible_top_hwnds()
        w0 = WinEventWatcher(known, is_goatty_window)
        p_base = subprocess.Popen([goatty], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        procs.append(p_base)
        _, base_hwnd, _ = w0.wait(timeout=20.0)
        wait_marker(marker, timeout=20.0)
        w0.close()
        time.sleep(0.25)

        cmd = [goatty, "--new"] if fresh_shell else [goatty]
        for _ in range(runs):
            if os.path.exists(marker):
                os.remove(marker)
            known = visible_top_hwnds()
            watcher = WinEventWatcher(known, is_goatty_window)
            t0 = qpc_now()
            p = subprocess.Popen(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            procs.append(p)
            exit_qpc: list[int | None] = [None]

            def _wait_cli() -> None:
                try:
                    p.wait(timeout=5.0)
                    exit_qpc[0] = qpc_now()
                except subprocess.TimeoutExpired:
                    pass

            exit_t = threading.Thread(target=_wait_cli, daemon=True)
            exit_t.start()
            t_win, hwnd, _ = watcher.wait(timeout=15.0)
            t_init, t_sh = wait_marker(marker, timeout=15.0) if fresh_shell else (None, None)
            watcher.close()
            exit_t.join(timeout=2.0)
            exit_s.append(qpc_ms(t0, exit_qpc[0]) if exit_qpc[0] else -1)
            win_s.append(qpc_ms(t0, t_win) if t_win else -1)
            if fresh_shell:
                init_s.append(qpc_ms(t0, t_init) if t_init else -1)
                sh_s.append(qpc_ms(t0, t_sh) if t_sh else -1)
            if check_foreground(hwnd, timeout=0.35):
                focus_hits += 1
            time.sleep(0.15)
            if hwnd is not None:
                close_hwnd(hwnd)
            time.sleep(0.2)

        if base_hwnd is not None:
            close_hwnd(base_hwnd)
    finally:
        kill_procs(procs)
        stop_sandbox_daemon(goattyd, env)
        shutil.rmtree(sb, ignore_errors=True)
    res = {
        "win_ms": summarize(win_s),
        "exit_ms": summarize(exit_s),
        "focus_ok": {"median": round(focus_hits / max(runs, 1) * 100.0, 1), "min": focus_hits, "max": runs, "mean": round(focus_hits / max(runs, 1) * 100.0, 1), "n": runs},
    }
    if fresh_shell:
        res["init_ms"] = summarize(init_s)
        res["shell_ms"] = summarize(sh_s)
    return res


def bench_local_mode(goatty: str, runs: int) -> dict:
    win_s, init_s, sh_s = [], [], []
    sb, env, marker = make_sandbox()
    try:
        dismiss_welcome(env)
        install_prompt_hook(env, marker)
        # Warm once so generation exists
        known = visible_top_hwnds()
        w0 = WinEventWatcher(known, is_goatty_window)
        p0 = subprocess.Popen([goatty, "--local"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        _, h0, _ = w0.wait(timeout=20.0)
        wait_marker(marker, timeout=20.0)
        w0.close()
        if h0 is not None:
            close_hwnd(h0)
        kill_procs([p0])
        time.sleep(0.2)

        for _ in range(runs):
            if os.path.exists(marker):
                os.remove(marker)
            known = visible_top_hwnds()
            watcher = WinEventWatcher(known, is_goatty_window)
            t0 = qpc_now()
            p = subprocess.Popen([goatty, "--local"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            t_win, hwnd, _ = watcher.wait(timeout=20.0)
            t_init, t_sh = wait_marker(marker, timeout=20.0)
            watcher.close()
            win_s.append(qpc_ms(t0, t_win) if t_win else -1)
            init_s.append(qpc_ms(t0, t_init) if t_init else -1)
            sh_s.append(qpc_ms(t0, t_sh) if t_sh else -1)
            if hwnd is not None:
                close_hwnd(hwnd)
            kill_procs([p])
            time.sleep(0.2)
    finally:
        shutil.rmtree(sb, ignore_errors=True)
    return {"win_ms": summarize(win_s), "init_ms": summarize(init_s), "shell_ms": summarize(sh_s)}


def bench_pwsh_direct(goatty: str, goattyd: str, runs: int) -> dict:
    """
    Directly measure pwsh.exe startup with goatty's generated init.ps1 vs
    bare `pwsh -NoLogo -NoProfile` (isolates PowerShell cost from GUI/ConPTY).
    """
    pwsh = shutil.which("pwsh")
    if not pwsh:
        return {}
    sb, env, marker = make_sandbox()
    managed_init_s, managed_sh_s, bare_s = [], [], []
    try:
        dismiss_welcome(env)
        install_prompt_hook(env, marker)
        # Generate the managed pwsh config via one warm launch
        p0 = warm_sandbox_once(goatty, goattyd, env, marker)
        kill_procs([p0])
        stop_sandbox_daemon(goattyd, env)

        init_ps1 = os.path.join(env["LOCALAPPDATA"], "goatty", "current", "pwsh", "init.ps1")
        if not os.path.isfile(init_ps1):
            return {}

        for _ in range(runs):
            # 1) Bare pwsh -NoLogo -NoProfile
            m_bare = os.path.join(sb, "bare.txt")
            if os.path.exists(m_bare):
                os.remove(m_bare)
            cmd_bare = (
                f"[System.IO.File]::WriteAllText('{m_bare}', "
                "[System.Diagnostics.Stopwatch]::GetTimestamp().ToString()); exit"
            )
            t0 = qpc_now()
            subprocess.run(
                [pwsh, "-NoLogo", "-NoProfile", "-Command", cmd_bare],
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                creationflags=subprocess.CREATE_NO_WINDOW,
            )
            tb, _ = wait_marker(m_bare, timeout=5.0)
            bare_s.append(qpc_ms(t0, tb) if tb else -1)

            # 2) Managed init.ps1 + first prompt() call
            if os.path.exists(marker):
                os.remove(marker)
            init_q = init_ps1.replace("'", "''")
            cmd_managed = f". '{init_q}'; $null = prompt; exit"
            env_m = env.copy()
            env_m["TERM_PROGRAM"] = "goatty"
            t0 = qpc_now()
            subprocess.run(
                [pwsh, "-NoLogo", "-NoProfile", "-ExecutionPolicy", "RemoteSigned", "-Command", cmd_managed],
                env=env_m,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                creationflags=subprocess.CREATE_NO_WINDOW,
            )
            ti, ts = wait_marker(marker, timeout=15.0)
            managed_init_s.append(qpc_ms(t0, ti) if ti else -1)
            managed_sh_s.append(qpc_ms(t0, ts) if ts else -1)
    finally:
        shutil.rmtree(sb, ignore_errors=True)
    return {
        "bare_pwsh_ms": summarize(bare_s),
        "managed_init_ms": summarize(managed_init_s),
        "managed_prompt_ms": summarize(managed_sh_s),
    }


def bench_competitors(runs: int) -> dict:
    out = {}
    pwsh = shutil.which("pwsh") or shutil.which("powershell")
    if not pwsh:
        return out

    wt_exe = shutil.which("wt")
    if wt_exe:
        win_s, sh_s = [], []
        for _ in range(runs):
            with tempfile.TemporaryDirectory() as tmp:
                m = os.path.join(tmp, "ready.txt")
                m_q = m.replace("'", "''")
                ps_cmd = (
                    f"[System.IO.File]::WriteAllText('{m_q}', "
                    "[System.Diagnostics.Stopwatch]::GetTimestamp().ToString()); Start-Sleep -Milliseconds 300"
                )
                known = visible_top_hwnds()
                watcher = WinEventWatcher(known, lambda i: i["exe"] == "windowsterminal.exe")
                t0 = qpc_now()
                p = subprocess.Popen(
                    [wt_exe, "-w", "new", pwsh, "-NoLogo", "-NoProfile", "-Command", ps_cmd],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                t_win, hwnd, _ = watcher.wait(timeout=15.0)
                _, t_sh = wait_marker(m, timeout=15.0)
                watcher.close()
                win_s.append(qpc_ms(t0, t_win) if t_win else -1)
                sh_s.append(qpc_ms(t0, t_sh) if t_sh else -1)
                if hwnd is not None:
                    close_hwnd(hwnd)
                kill_procs([p])
                time.sleep(0.25)
        out["wt_pwsh_noprofile"] = {"win_ms": summarize(win_s), "shell_ms": summarize(sh_s)}

    wez = shutil.which("wezterm-gui") or shutil.which("wezterm")
    if wez:
        win_s, sh_s = [], []
        for _ in range(runs):
            with tempfile.TemporaryDirectory() as tmp:
                m = os.path.join(tmp, "ready.txt")
                m_q = m.replace("'", "''")
                ps_cmd = (
                    f"[System.IO.File]::WriteAllText('{m_q}', "
                    "[System.Diagnostics.Stopwatch]::GetTimestamp().ToString()); Start-Sleep -Milliseconds 300"
                )
                known = visible_top_hwnds()
                watcher = WinEventWatcher(known, lambda i: i["exe"] == "wezterm-gui.exe")
                t0 = qpc_now()
                args = (
                    [wez, "-n", "start", "--always-new-process", "--", pwsh, "-NoLogo", "-NoProfile", "-Command", ps_cmd]
                    if os.path.basename(wez).lower() == "wezterm.exe"
                    else [wez, "-n", "start", "--always-new-process", "--", pwsh, "-NoLogo", "-NoProfile", "-Command", ps_cmd]
                )
                p = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                t_win, hwnd, _ = watcher.wait(timeout=15.0)
                _, t_sh = wait_marker(m, timeout=15.0)
                watcher.close()
                win_s.append(qpc_ms(t0, t_win) if t_win else -1)
                sh_s.append(qpc_ms(t0, t_sh) if t_sh else -1)
                if hwnd is not None:
                    close_hwnd(hwnd)
                kill_procs([p])
                time.sleep(0.25)
        out["wezterm_pwsh_noprofile"] = {"win_ms": summarize(win_s), "shell_ms": summarize(sh_s)}

    alac = shutil.which("alacritty")
    if alac:
        win_s, sh_s = [], []
        for _ in range(runs):
            with tempfile.TemporaryDirectory() as tmp:
                m = os.path.join(tmp, "ready.txt")
                m_q = m.replace("'", "''")
                ps_cmd = (
                    f"[System.IO.File]::WriteAllText('{m_q}', "
                    "[System.Diagnostics.Stopwatch]::GetTimestamp().ToString()); Start-Sleep -Milliseconds 300"
                )
                known = visible_top_hwnds()
                watcher = WinEventWatcher(known, lambda i: i["exe"] == "alacritty.exe")
                t0 = qpc_now()
                p = subprocess.Popen(
                    [alac, "-e", pwsh, "-NoLogo", "-NoProfile", "-Command", ps_cmd],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                t_win, hwnd, _ = watcher.wait(timeout=15.0)
                _, t_sh = wait_marker(m, timeout=15.0)
                watcher.close()
                win_s.append(qpc_ms(t0, t_win) if t_win else -1)
                sh_s.append(qpc_ms(t0, t_sh) if t_sh else -1)
                if hwnd is not None:
                    close_hwnd(hwnd)
                kill_procs([p])
                time.sleep(0.25)
        out["alacritty_pwsh_noprofile"] = {"win_ms": summarize(win_s), "shell_ms": summarize(sh_s)}

    return out


def print_table(results: dict, baseline: dict | None = None) -> None:
    print("\n| Scenario | Metric | Current (ms) | Range (ms) |" + (" Baseline (ms) | Delta |" if baseline else ""))
    print("|---|---|---:|---:|" + ("---:|---:|" if baseline else ""))
    for scen, metrics in results.items():
        for mname, stats in metrics.items():
            med = stats["median"]
            rng = f"{stats['min']}–{stats['max']}"
            if baseline and scen in baseline and mname in baseline[scen]:
                bmed = baseline[scen][mname]["median"]
                if bmed > 0 and med >= 0 and mname != "focus_ok":
                    pct = (med - bmed) / bmed * 100.0
                    delta = f"{pct:+.1f}%"
                else:
                    delta = "n/a"
                print(f"| {scen} | {mname} | **{med}** | {rng} | {bmed} | **{delta}** |")
            else:
                print(f"| {scen} | {mname} | **{med}** | {rng} |" + (" n/a | n/a |" if baseline else ""))


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--goatty", default="./target/release/goatty.exe")
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--out", help="Write JSON results to this file")
    ap.add_argument("--compare", help="Compare against a previous JSON baseline")
    ap.add_argument("--skip-competitors", action="store_true")
    ap.add_argument("--only", help="Comma-separated list of scenarios to run")
    args = ap.parse_args()

    goatty = os.path.abspath(args.goatty)
    goattyd = os.path.join(os.path.dirname(goatty), "goattyd.exe")
    if not os.path.isfile(goatty) or not os.path.isfile(goattyd):
        sys.exit(f"Missing binary: {goatty} or {goattyd}")

    only = set(args.only.split(",")) if args.only else None

    def want(name: str) -> bool:
        return only is None or name in only

    results: dict = {}
    if want("pwsh_direct"):
        print("Running pwsh_direct...", flush=True)
        results["pwsh_direct"] = bench_pwsh_direct(goatty, goattyd, args.runs)
    if want("cold_first_run"):
        print("Running cold_first_run...", flush=True)
        results["cold_first_run"] = bench_cold_first_run(goatty, goattyd, args.runs)
    if want("cold_no_daemon"):
        print("Running cold_no_daemon...", flush=True)
        results["cold_no_daemon"] = bench_cold_no_daemon(goatty, goattyd, args.runs)
    if want("warm_reopen"):
        print("Running warm_reopen...", flush=True)
        results["warm_reopen"] = bench_warm_reopen(goatty, goattyd, args.runs)
    if want("new_window_join"):
        print("Running new_window_join...", flush=True)
        results["new_window_join"] = bench_new_window(goatty, goattyd, args.runs, fresh_shell=False)
    if want("new_window_fresh"):
        print("Running new_window_fresh...", flush=True)
        results["new_window_fresh"] = bench_new_window(goatty, goattyd, args.runs, fresh_shell=True)
    if want("local_mode"):
        print("Running local_mode...", flush=True)
        results["local_mode"] = bench_local_mode(goatty, args.runs)
    if not args.skip_competitors and (only is None or "competitors" in only):
        print("Running competitors (wt, wezterm, alacritty)...", flush=True)
        results.update(bench_competitors(args.runs))

    baseline = None
    if args.compare and os.path.exists(args.compare):
        baseline = json.loads(Path(args.compare).read_text(encoding="utf-8"))

    print_table(results, baseline)

    if args.out:
        Path(args.out).write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
        print(f"\nSaved results to {args.out}")


if __name__ == "__main__":
    main()
