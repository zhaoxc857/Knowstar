"""Install the candidate on a disposable Windows runner and check its packaged UI."""

import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
from urllib.error import URLError
from urllib.request import urlopen

from playwright.sync_api import sync_playwright


def check_app(folder: Path, profile: Path, version: str) -> None:
    for name in ("knowstar.exe", "sidecar/ks-sidecar.exe"):
        if not (folder / name).is_file():
            raise FileNotFoundError(folder / name)

    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    data = profile / "workspace"
    env = dict(
        os.environ,
        KNOWSTAR_DATA_DIR=str(data),
        KNOWSTAR_DISABLE_SINGLE_INSTANCE="1",
        WEBVIEW2_USER_DATA_FOLDER=str(profile / "webview"),
        WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f"--remote-debugging-port={port}",
    )
    app = subprocess.Popen([folder / "knowstar.exe"], cwd=folder, env=env)
    try:
        endpoint = f"http://127.0.0.1:{port}"
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            if app.poll() is not None:
                raise RuntimeError(f"KnowStar exited during startup ({app.returncode})")
            try:
                with urlopen(f"{endpoint}/json/list", timeout=2) as response:
                    if any("tauri.localhost" in tab["url"] for tab in json.load(response)):
                        break
            except (URLError, TimeoutError):
                pass
            time.sleep(0.5)
        else:
            raise TimeoutError("The installed WebView2 did not open the bundled frontend")

        with sync_playwright() as pw:
            browser = pw.chromium.connect_over_cdp(endpoint, timeout=15000)
            page = next(
                p for ctx in browser.contexts for p in ctx.pages if "tauri.localhost" in p.url
            )
            page.locator("button:visible").first.wait_for()
            info = page.evaluate("() => window.__TAURI_INTERNALS__.invoke('app_info')")
            if info["version"] != version or Path(info["dataDir"]) != data:
                raise RuntimeError("Unexpected installed version or workspace")
            tasks = page.evaluate("() => window.__TAURI_INTERNALS__.invoke('task_list')")
            if not isinstance(tasks, list):
                raise RuntimeError("Cannot read tasks from the new workspace")
            skills = page.evaluate("() => window.__TAURI_INTERNALS__.invoke('skill_list')")
            if not any(s["id"] == "ks.preview.guide" for s in skills):
                raise RuntimeError("Missing course preview skill")
            if any(s["stage"] == "research" or s["id"].startswith("ks.research.") for s in skills):
                raise RuntimeError("Unexpected research skills in the learning edition")
            if page.locator('a[href*="/research"]').count():
                raise RuntimeError("Unexpected research navigation in the learning edition")
            print(f"KnowStar {version} rendered the learning UI and answered all three IPC calls")
    finally:
        if app.poll() is None:
            app.terminate()
            app.wait(timeout=15)


def main() -> None:
    if os.name != "nt" or os.environ.get("KNOWSTAR_RUNNER") != "github-hosted":
        raise SystemExit("NSIS writes per-user settings. Use a disposable GitHub Windows runner.")
    version = json.loads(Path("apps/desktop/package.json").read_text(encoding="utf-8"))["version"]
    installer = Path("target/release/bundle/nsis") / f"KnowStar_{version}_x64-setup.exe"
    profile = Path(tempfile.mkdtemp(prefix="knowstar-smoke-"))
    folder = profile / "install"
    subprocess.run([installer.resolve(), "/S", f"/D={folder}"], timeout=180, check=True)
    if not (folder / "uninstall.exe").is_file():
        raise RuntimeError("NSIS did not finish installing into the requested directory")
    check_app(folder, profile, version)


if __name__ == "__main__":
    main()
