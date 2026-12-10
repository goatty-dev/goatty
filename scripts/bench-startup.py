#!/usr/bin/env python3
"""
Startup performance benchmark pipeline for goatty (with kitty & alacritty comparisons).

Safety:
  Every goatty/goattyd measurement runs inside an isolated temporary sandbox
  with its own HOME, XDG_*_HOME, XDG_RUNTIME_DIR (with only the Wayland socket
  symlinked in), and GOATTY_SOCKET. It NEVER touches the user's live goattyd
  or dotfiles.

Metrics (all in milliseconds, median across N runs):
  - win_ms:   Launch -> Wayland compositor (niri) reports the window mapped
              (after the app commits its first presented GPU frame).
  - shell_ms: Launch -> interactive shell reaches its first precmd (prompt ready),
              measured via zsh/datetime EPOCHREALTIME (zero-fork) or date +%s.%N.
  - exit_ms:  For CLI handoff scenarios, time for the invoking CLI process to exit.

Usage:
  scripts/bench-startup.py --goatty ./target/release/goatty --runs 5 --out baseline.json
  scripts/bench-startup.py --goatty ./target/release/goatty --runs 5 --compare baseline.json
"""

import argparse
import json
import os
import select
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def fadvise_dontneed(path: str) -> None:
    """Evict a file's clean pages from the Linux page cache (no root needed)."""
    if not hasattr(os, "posix_fadvise") or not hasattr(os, "POSIX_FADV_DONTNEED"):
        return
    try:
        fd = os.open(path, os.O_RDONLY)
        try:
            os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
        finally:
            os.close(fd)
    except OSError:
        pass


class NiriEvents:
    """Unbuffered listener on `niri msg -j event-stream`."""

    def __init__(self) -> None:
        self.p = subprocess.Popen(
            ["niri", "msg", "-j", "event-stream"],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            bufsize=0,
        )
        assert self.p.stdout is not None
        self.fd = self.p.stdout.fileno()
        self.buf = b""
        # Drain initial compositor state snapshot.
        time.sleep(0.05)
        while True:
            r, _, _ = select.select([self.fd], [], [], 0.02)
            if not r:
                break
            chunk = os.read(self.fd, 65536)
            if not chunk:
                break
        self.buf = b""

    def wait_new_window(self, known_ids: set[int], match_fn, timeout: float = 15.0):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            while b"\n" in self.buf:
                line, self.buf = self.buf.split(b"\n", 1)
                if not line:
                    continue
                try:
                    obj = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if "WindowOpenedOrChanged" in obj:
                    w = obj["WindowOpenedOrChanged"]["window"]
                    wid = w.get("id")
                    if wid is not None and wid not in known_ids and match_fn(w):
                        return time.monotonic_ns(), wid, w
            r, _, _ = select.select([self.fd], [], [], 0.005)
            if r:
                chunk = os.read(self.fd, 65536)
                if not chunk:
                    break
                self.buf += chunk
        return None, None, None

    def close(self) -> None:
        self.p.terminate()
        try:
            self.p.wait(timeout=1)
        except subprocess.TimeoutExpired:
            self.p.kill()


def niri_window_ids() -> set[int]:
    out = subprocess.check_output(["niri", "msg", "-j", "windows"], text=True)
    return {w["id"] for w in json.loads(out)}


def niri_close_window(wid: int) -> None:
    subprocess.run(
        ["niri", "msg", "action", "close-window", "--id", str(wid)],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def wait_window_gone(wid: int, timeout: float = 5.0) -> None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if wid not in niri_window_ids():
            return
        time.sleep(0.02)


def make_sandbox() -> tuple[str, dict[str, str], str]:
    """Create an isolated sandbox dir, env dict, and prompt-ready marker path."""
    # Use /tmp so Unix domain socket paths stay well under the 108-byte sun_path limit.
    sb = tempfile.mkdtemp(prefix="gb-", dir="/tmp")
    home = os.path.join(sb, "home")
    run_dir = os.path.join(sb, "run")
    os.makedirs(home, exist_ok=True)
    os.makedirs(run_dir, mode=0o700, exist_ok=True)

    # Symlink the real Wayland display socket into our sandbox XDG_RUNTIME_DIR
    # so libwayland connects to the compositor while all goatty sockets stay sandboxed.
    real_xdg = os.environ.get("XDG_RUNTIME_DIR", "")
    wl = os.environ.get("WAYLAND_DISPLAY", "")
    if real_xdg and wl and not os.path.isabs(wl):
        src = os.path.join(real_xdg, wl)
        dst = os.path.join(run_dir, wl)
        if os.path.exists(src) and not os.path.exists(dst):
            os.symlink(src, dst)

    env = os.environ.copy()
    env.update(
        {
            "HOME": home,
            "XDG_CONFIG_HOME": os.path.join(home, ".config"),
            "XDG_DATA_HOME": os.path.join(home, ".local", "share"),
            "XDG_STATE_HOME": os.path.join(home, ".local", "state"),
            "XDG_CACHE_HOME": os.path.join(home, ".cache"),
            "XDG_RUNTIME_DIR": run_dir,
            "GOATTY_SOCKET": os.path.join(run_dir, "goattyd.sock"),
        }
    )
    marker = os.path.join(sb, "prompt_ready")
    return sb, env, marker


def install_prompt_hook(env: dict[str, str], marker: str) -> None:
    """Install a zero-fork zsh precmd hook in sandbox's ~/.config/goatty/zshrc."""
    cfg_dir = os.path.join(env["XDG_CONFIG_HOME"], "goatty")
    os.makedirs(cfg_dir, exist_ok=True)
    zshrc = os.path.join(cfg_dir, "zshrc")
    with open(zshrc, "w", encoding="utf-8") as f:
        f.write(
            f"""builtin zmodload -F zsh/datetime p:EPOCHREALTIME 2>/dev/null
_goatty_bench_ready() {{
  precmd_functions=(${{precmd_functions:#_goatty_bench_ready}})
  [[ ! -e {marker!r} ]] && builtin print -r -- "$EPOCHREALTIME" >| {marker!r}
}}
precmd_functions+=(_goatty_bench_ready)
"""
        )


def dismiss_welcome(env: dict[str, str]) -> None:
    """Mark first-run onboarding as already completed (simulates normal user after first run)."""
    state_dir = os.path.join(env["XDG_STATE_HOME"], "goatty")
    os.makedirs(state_dir, exist_ok=True)
    Path(os.path.join(state_dir, "welcome-shown")).write_text("")
    cfg_dir = os.path.join(env["XDG_CONFIG_HOME"], "goatty")
    os.makedirs(cfg_dir, exist_ok=True)
    settings_file = os.path.join(cfg_dir, "settings.json")
    if not os.path.exists(settings_file):
        Path(settings_file).write_text("{}\n")


def stop_sandbox_daemon(goattyd: str, env: dict[str, str]) -> None:
    subprocess.run([goattyd, "stop"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    # Wait briefly for socket to disappear.
    sock = env["GOATTY_SOCKET"]
    deadline = time.monotonic() + 3.0
    while time.monotonic() < deadline and os.path.exists(sock):
        time.sleep(0.02)


def kill_sandbox_processes(procs: list[subprocess.Popen]) -> None:
    for p in procs:
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(timeout=2)
            except subprocess.TimeoutExpired:
                p.kill()


def wait_marker(marker: str, timeout: float = 10.0) -> float | None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if os.path.exists(marker) and os.path.getsize(marker) > 0:
            try:
                return float(Path(marker).read_text().strip())
            except ValueError:
                pass
        time.sleep(0.002)
    return None


def is_goatty_window(w: dict) -> bool:
    return w.get("app_id") == "dev.goatty.goatty"


def warm_sandbox_once(goatty: str, goattyd: str, env: dict[str, str], marker: str) -> None:
    """Run goatty once in sandbox so shell generation/zcompdump/cache exist, then close window."""
    if os.path.exists(marker):
        os.remove(marker)
    known = niri_window_ids()
    ev = NiriEvents()
    p = subprocess.Popen([goatty], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        _, wid, _ = ev.wait_new_window(known, is_goatty_window, timeout=15.0)
        wait_marker(marker, timeout=10.0)
        time.sleep(0.15)
        if wid is not None:
            niri_close_window(wid)
            wait_window_gone(wid, timeout=5.0)
    finally:
        ev.close()
        # Wait briefly if goatty exits on last window close; don't force kill if it stays resident!
        try:
            p.wait(timeout=0.5)
        except subprocess.TimeoutExpired:
            pass
    if os.path.exists(marker):
        os.remove(marker)
    return p


def summarize(samples: list[float]) -> dict[str, float]:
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
    """Completely fresh sandbox, no daemon, first-ever start (welcome dismissed so shell runs)."""
    win_samples, sh_samples = [], []
    for _ in range(runs):
        sb, env, marker = make_sandbox()
        procs = []
        try:
            dismiss_welcome(env)
            install_prompt_hook(env, marker)
            known = niri_window_ids()
            ev = NiriEvents()
            t0 = time.monotonic_ns()
            t0_wall = time.time()
            p = subprocess.Popen([goatty], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            procs.append(p)
            t_win, wid, _ = ev.wait_new_window(known, is_goatty_window)
            sh_ts = wait_marker(marker)
            ev.close()
            win_samples.append((t_win - t0) / 1e6 if t_win else -1)
            sh_samples.append((sh_ts - t0_wall) * 1000 if sh_ts else -1)
            if wid is not None:
                niri_close_window(wid)
                wait_window_gone(wid)
            time.sleep(0.1)
        finally:
            kill_sandbox_processes(procs)
            stop_sandbox_daemon(goattyd, env)
            shutil.rmtree(sb, ignore_errors=True)
            time.sleep(0.15)
    return {"win_ms": summarize(win_samples), "shell_ms": summarize(sh_samples)}


def bench_cold_post_boot(goatty: str, goattyd: str, runs: int, evict_cache: bool) -> dict:
    """
    Post-boot cold start: config/generation/zcompdump already exist from a prior
    session, but neither goatty nor goattyd is running.
    If evict_cache=True, evicts goatty & goattyd binaries from OS page cache first.
    """
    win_samples, sh_samples = [], []
    sb, env, marker = make_sandbox()
    try:
        dismiss_welcome(env)
        install_prompt_hook(env, marker)
        p_init = warm_sandbox_once(goatty, goattyd, env, marker)
        kill_sandbox_processes([p_init])
        stop_sandbox_daemon(goattyd, env)
        time.sleep(0.15)

        for _ in range(runs):
            if os.path.exists(marker):
                os.remove(marker)
            if evict_cache:
                fadvise_dontneed(goatty)
                fadvise_dontneed(goattyd)
            known = niri_window_ids()
            ev = NiriEvents()
            t0 = time.monotonic_ns()
            t0_wall = time.time()
            p = subprocess.Popen([goatty], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            t_win, wid, _ = ev.wait_new_window(known, is_goatty_window)
            sh_ts = wait_marker(marker)
            ev.close()
            win_samples.append((t_win - t0) / 1e6 if t_win else -1)
            sh_samples.append((sh_ts - t0_wall) * 1000 if sh_ts else -1)
            if wid is not None:
                niri_close_window(wid)
                wait_window_gone(wid)
            kill_sandbox_processes([p])
            stop_sandbox_daemon(goattyd, env)
            time.sleep(0.15)
    finally:
        stop_sandbox_daemon(goattyd, env)
        shutil.rmtree(sb, ignore_errors=True)
    return {"win_ms": summarize(win_samples), "shell_ms": summarize(sh_samples)}


def bench_warm_reopen(goatty: str, goattyd: str, runs: int) -> dict:
    """
    User had goatty open, closed its window, and opens goatty again while
    goattyd is still running with the user's active session.
    """
    win_samples = []
    sb, env, marker = make_sandbox()
    procs = []
    try:
        dismiss_welcome(env)
        install_prompt_hook(env, marker)
        p_init = warm_sandbox_once(goatty, goattyd, env, marker)
        procs.append(p_init)
        time.sleep(0.25)

        for _ in range(runs):
            known = niri_window_ids()
            ev = NiriEvents()
            t0 = time.monotonic_ns()
            p = subprocess.Popen([goatty], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            procs.append(p)
            t_win, wid, _ = ev.wait_new_window(known, is_goatty_window)
            ev.close()
            win_samples.append((t_win - t0) / 1e6 if t_win else -1)
            time.sleep(0.15)
            if wid is not None:
                niri_close_window(wid)
                wait_window_gone(wid)
            time.sleep(0.25)
    finally:
        kill_sandbox_processes(procs)
        stop_sandbox_daemon(goattyd, env)
        shutil.rmtree(sb, ignore_errors=True)
    return {"win_ms": summarize(win_samples)}


def bench_new_window(goatty: str, goattyd: str, runs: int, fresh_shell: bool) -> dict:
    """
    One goatty window is already open. User launches `goatty` (or `goatty --new`)
    to open another window.
    """
    win_samples, sh_samples, exit_samples = [], [], []
    sb, env, marker = make_sandbox()
    procs = []
    try:
        dismiss_welcome(env)
        install_prompt_hook(env, marker)
        known = niri_window_ids()
        ev0 = NiriEvents()
        p_base = subprocess.Popen([goatty], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        procs.append(p_base)
        _, base_wid, _ = ev0.wait_new_window(known, is_goatty_window)
        wait_marker(marker)
        ev0.close()
        time.sleep(0.2)

        cmd = [goatty, "--new"] if fresh_shell else [goatty]
        for _ in range(runs):
            if os.path.exists(marker):
                os.remove(marker)
            known = niri_window_ids()
            ev = NiriEvents()
            t0 = time.monotonic_ns()
            t0_wall = time.time()
            p = subprocess.Popen(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            procs.append(p)
            t_win, wid, _ = ev.wait_new_window(known, is_goatty_window)
            sh_ts = wait_marker(marker, timeout=8.0) if fresh_shell else None
            ev.close()
            try:
                p.wait(timeout=2.0)
                t_exit = time.monotonic_ns()
                exit_samples.append((t_exit - t0) / 1e6)
            except subprocess.TimeoutExpired:
                exit_samples.append(-1)
            win_samples.append((t_win - t0) / 1e6 if t_win else -1)
            if fresh_shell:
                sh_samples.append((sh_ts - t0_wall) * 1000 if sh_ts else -1)
            time.sleep(0.1)
            if wid is not None:
                niri_close_window(wid)
                wait_window_gone(wid)
            time.sleep(0.15)

        if base_wid is not None:
            niri_close_window(base_wid)
            wait_window_gone(base_wid)
    finally:
        kill_sandbox_processes(procs)
        stop_sandbox_daemon(goattyd, env)
        shutil.rmtree(sb, ignore_errors=True)
    res = {"win_ms": summarize(win_samples), "exit_ms": summarize(exit_samples)}
    if fresh_shell:
        res["shell_ms"] = summarize(sh_samples)
    return res


def bench_local_mode(goatty: str, runs: int) -> dict:
    """`goatty --local` (direct local PTY, no daemon)."""
    win_samples, sh_samples = [], []
    sb, env, marker = make_sandbox()
    try:
        dismiss_welcome(env)
        install_prompt_hook(env, marker)
        # Pre-warm once so generation exists
        known = niri_window_ids()
        ev = NiriEvents()
        p = subprocess.Popen([goatty, "--local"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        _, wid, _ = ev.wait_new_window(known, is_goatty_window)
        wait_marker(marker)
        ev.close()
        if wid is not None:
            niri_close_window(wid)
            wait_window_gone(wid)
        kill_sandbox_processes([p])
        time.sleep(0.15)

        for _ in range(runs):
            if os.path.exists(marker):
                os.remove(marker)
            known = niri_window_ids()
            ev = NiriEvents()
            t0 = time.monotonic_ns()
            t0_wall = time.time()
            p = subprocess.Popen([goatty, "--local"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            t_win, wid, _ = ev.wait_new_window(known, is_goatty_window)
            sh_ts = wait_marker(marker)
            ev.close()
            win_samples.append((t_win - t0) / 1e6 if t_win else -1)
            sh_samples.append((sh_ts - t0_wall) * 1000 if sh_ts else -1)
            if wid is not None:
                niri_close_window(wid)
                wait_window_gone(wid)
            kill_sandbox_processes([p])
            time.sleep(0.15)
    finally:
        shutil.rmtree(sb, ignore_errors=True)
    return {"win_ms": summarize(win_samples), "shell_ms": summarize(sh_samples)}


def bench_competitors(runs: int) -> dict:
    out = {}

    if shutil.which("kitty"):
        # 1. kitty fresh process
        win_s, sh_s = [], []
        for _ in range(runs):
            with tempfile.TemporaryDirectory() as tmp:
                m = os.path.join(tmp, "ready")
                known = niri_window_ids()
                ev = NiriEvents()
                t0 = time.monotonic_ns()
                t0_wall = time.time()
                p = subprocess.Popen(
                    ["kitty", "--config", "NONE", "--title", "bench-kitty", "sh", "-c", f"date +%s.%N > {m}; sleep 2"],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                t_win, wid, _ = ev.wait_new_window(known, lambda w: w.get("title") == "bench-kitty" or w.get("app_id") == "kitty")
                sh_ts = wait_marker(m)
                ev.close()
                win_s.append((t_win - t0) / 1e6 if t_win else -1)
                sh_s.append((sh_ts - t0_wall) * 1000 if sh_ts else -1)
                if wid is not None:
                    niri_close_window(wid)
                    wait_window_gone(wid)
                kill_sandbox_processes([p])
                time.sleep(0.1)
        out["kitty_fresh"] = {"win_ms": summarize(win_s), "shell_ms": summarize(sh_s)}

        # 2. kitty --single-instance new window
        win_s, sh_s = [], []
        with tempfile.TemporaryDirectory() as tmp:
            group = f"goatty-bench-{os.getpid()}"
            known = niri_window_ids()
            ev0 = NiriEvents()
            p_base = subprocess.Popen(
                ["kitty", "-1", "--instance-group", group, "--config", "NONE", "--title", "bench-kitty-base", "sh", "-c", "sleep 30"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            _, base_wid, _ = ev0.wait_new_window(known, lambda w: w.get("title") == "bench-kitty-base" or w.get("app_id") == "kitty")
            ev0.close()
            time.sleep(0.2)
            try:
                for i in range(runs):
                    m = os.path.join(tmp, f"ready-{i}")
                    known = niri_window_ids()
                    ev = NiriEvents()
                    t0 = time.monotonic_ns()
                    t0_wall = time.time()
                    p = subprocess.Popen(
                        ["kitty", "-1", "--instance-group", group, "--config", "NONE", "--title", f"bench-kitty-{i}", "sh", "-c", f"date +%s.%N > {m}; sleep 2"],
                        stdout=subprocess.DEVNULL,
                        stderr=subprocess.DEVNULL,
                    )
                    t_win, wid, _ = ev.wait_new_window(known, lambda w: w.get("app_id") == "kitty")
                    sh_ts = wait_marker(m)
                    ev.close()
                    win_s.append((t_win - t0) / 1e6 if t_win else -1)
                    sh_s.append((sh_ts - t0_wall) * 1000 if sh_ts else -1)
                    try:
                        p.wait(timeout=2)
                    except subprocess.TimeoutExpired:
                        pass
                    if wid is not None:
                        niri_close_window(wid)
                        wait_window_gone(wid)
                    time.sleep(0.1)
            finally:
                if base_wid is not None:
                    niri_close_window(base_wid)
                    wait_window_gone(base_wid)
                kill_sandbox_processes([p_base])
        out["kitty_single_instance_new_window"] = {"win_ms": summarize(win_s), "shell_ms": summarize(sh_s)}

    if shutil.which("alacritty"):
        win_s, sh_s = [], []
        for _ in range(runs):
            with tempfile.TemporaryDirectory() as tmp:
                m = os.path.join(tmp, "ready")
                known = niri_window_ids()
                ev = NiriEvents()
                t0 = time.monotonic_ns()
                t0_wall = time.time()
                p = subprocess.Popen(
                    ["alacritty", "--config-file", "/dev/null", "--title", "bench-alac", "-e", "sh", "-c", f"date +%s.%N > {m}; sleep 2"],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                t_win, wid, _ = ev.wait_new_window(known, lambda w: w.get("title") == "bench-alac" or w.get("app_id") == "Alacritty")
                sh_ts = wait_marker(m)
                ev.close()
                win_s.append((t_win - t0) / 1e6 if t_win else -1)
                sh_s.append((sh_ts - t0_wall) * 1000 if sh_ts else -1)
                if wid is not None:
                    niri_close_window(wid)
                    wait_window_gone(wid)
                kill_sandbox_processes([p])
                time.sleep(0.1)
        out["alacritty_fresh"] = {"win_ms": summarize(win_s), "shell_ms": summarize(sh_s)}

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
                if bmed > 0 and med >= 0:
                    pct = (med - bmed) / bmed * 100.0
                    delta = f"{pct:+.1f}%"
                else:
                    delta = "n/a"
                print(f"| {scen} | {mname} | **{med}** | {rng} | {bmed} | **{delta}** |")
            else:
                print(f"| {scen} | {mname} | **{med}** | {rng} |" + (" n/a | n/a |" if baseline else ""))


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--goatty", default="./target/release/goatty")
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--out", help="Write JSON results to this file")
    ap.add_argument("--compare", help="Compare against a previous JSON baseline")
    ap.add_argument("--skip-competitors", action="store_true")
    ap.add_argument("--only", help="Comma-separated list of scenarios to run")
    args = ap.parse_args()

    goatty = os.path.abspath(args.goatty)
    goattyd = os.path.join(os.path.dirname(goatty), "goattyd")
    if not os.path.isfile(goatty) or not os.path.isfile(goattyd):
        sys.exit(f"Missing binary: {goatty} or {goattyd}")

    only = set(args.only.split(",")) if args.only else None

    def want(name: str) -> bool:
        return only is None or name in only

    results: dict = {}
    if want("cold_first_run"):
        print("Running cold_first_run...", flush=True)
        results["cold_first_run"] = bench_cold_first_run(goatty, goattyd, args.runs)
    if want("cold_post_boot_evicted"):
        print("Running cold_post_boot_evicted...", flush=True)
        results["cold_post_boot_evicted"] = bench_cold_post_boot(goatty, goattyd, args.runs, evict_cache=True)
    if want("cold_no_daemon"):
        print("Running cold_no_daemon...", flush=True)
        results["cold_no_daemon"] = bench_cold_post_boot(goatty, goattyd, args.runs, evict_cache=False)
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
        print("Running competitors (kitty, alacritty)...", flush=True)
        results.update(bench_competitors(args.runs))

    baseline = None
    if args.compare and os.path.exists(args.compare):
        baseline = json.loads(Path(args.compare).read_text())

    print_table(results, baseline)

    if args.out:
        Path(args.out).write_text(json.dumps(results, indent=2) + "\n")
        print(f"\nSaved results to {args.out}")


if __name__ == "__main__":
    main()
