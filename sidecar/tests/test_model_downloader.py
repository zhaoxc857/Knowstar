from __future__ import annotations

import hashlib
import http.server
import socketserver
import threading
from pathlib import Path
from typing import Any

import pytest

from ks_sidecar import model_downloader as md


class _RangeFixtureHandler(http.server.BaseHTTPRequestHandler):
    routes: dict[str, bytes] = {}
    fail_paths: set[str] = set()
    corrupt_paths: set[str] = set()
    truncate_once_paths: dict[str, int] = {}
    requests_seen: list[tuple[str, str | None]] = []

    def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
        return

    def do_GET(self) -> None:  # noqa: N802
        range_hdr = self.headers.get("Range")
        self.requests_seen.append((self.path, range_hdr))

        if self.path in self.fail_paths:
            self.send_response(503)
            self.end_headers()
            self.wfile.write(b"Service Unavailable")
            return

        if self.path in self.corrupt_paths:
            body = b"<!DOCTYPE html><html><body>502 Bad Gateway</body></html>" * 4
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return

        payload = self.routes.get(self.path)
        if payload is None:
            self.send_response(404)
            self.end_headers()
            return

        total = len(payload)
        if self.path in self.truncate_once_paths:
            cut = self.truncate_once_paths.pop(self.path)
            self.send_response(200)
            self.send_header("Content-Length", str(total))
            self.end_headers()
            self.wfile.write(payload[:cut])
            return

        if range_hdr and range_hdr.startswith("bytes="):
            start_str = range_hdr[len("bytes=") :].split("-", 1)[0]
            start = int(start_str)
            if start >= total:
                self.send_response(416)
                self.send_header("Content-Range", f"bytes */{total}")
                self.end_headers()
                return
            chunk = payload[start:]
            self.send_response(206)
            self.send_header("Content-Range", f"bytes {start}-{total - 1}/{total}")
            self.send_header("Content-Length", str(len(chunk)))
            self.end_headers()
            self.wfile.write(chunk)
            return

        self.send_response(200)
        self.send_header("Content-Length", str(total))
        self.end_headers()
        self.wfile.write(payload)


class _ReusableThreadingServer(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True


def _start_server() -> tuple[socketserver.ThreadingTCPServer, str]:
    server = _ReusableThreadingServer(("127.0.0.1", 0), _RangeFixtureHandler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, f"http://127.0.0.1:{port}"


def _make_valid_onnx(size: int = 2048) -> bytes:
    header = b"\x08\x09\x12\x0etest-model-bin"
    return header + (b"\xab" * max(64, size - len(header)))


def test_download_url_atomic_resumes_partial_and_handles_416(tmp_path: Path) -> None:
    payload = _make_valid_onnx(4096)
    expected_sha = hashlib.sha256(payload).hexdigest()

    _RangeFixtureHandler.routes = {"/model.onnx": payload}
    _RangeFixtureHandler.fail_paths = set()
    _RangeFixtureHandler.corrupt_paths = set()
    _RangeFixtureHandler.truncate_once_paths = {"/model.onnx": 1500}
    _RangeFixtureHandler.requests_seen = []

    server, base = _start_server()
    try:
        dest = tmp_path / "model.onnx"
        part = tmp_path / ".model.onnx.part"

        # 1. First attempt drops mid-stream -> raises OSError and keeps .part for resume
        with pytest.raises(OSError, match="Incomplete download"):
            md.download_url_atomic(
                f"{base}/model.onnx",
                dest,
                expected_sha256=expected_sha,
                min_bytes=1024,
                kind="onnx",
                resumable=True,
            )
        assert not dest.exists()
        assert part.is_file() and part.stat().st_size == 1500

        # 2. Retry resumes from byte 1500 using Range header and swaps atomically
        progress_events: list[tuple[int, int | None]] = []
        md.download_url_atomic(
            f"{base}/model.onnx",
            dest,
            expected_sha256=expected_sha,
            min_bytes=1024,
            kind="onnx",
            resumable=True,
            on_progress=lambda done, total: progress_events.append((done, total)),
        )
        assert dest.read_bytes() == payload
        assert not part.exists()
        assert any(hdr == "bytes=1500-" for _, hdr in _RangeFixtureHandler.requests_seen)
        assert progress_events and progress_events[-1] == (len(payload), len(payload))

        # 3. Pre-existing complete .part receiving 416 validates and promotes immediately
        dest2 = tmp_path / "already_full.onnx"
        part2 = tmp_path / ".already_full.onnx.part"
        part2.write_bytes(payload)
        md.download_url_atomic(
            f"{base}/model.onnx",
            dest2,
            expected_sha256=expected_sha,
            min_bytes=1024,
            kind="onnx",
            resumable=True,
        )
        assert dest2.read_bytes() == payload
        assert not part2.exists()
    finally:
        server.shutdown()
        server.server_close()


def test_download_models_bundle_mirror_fallback_and_monotonic_progress(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    det_bytes = _make_valid_onnx(1024)
    rec_bytes = _make_valid_onnx(2048)
    bge_onnx = _make_valid_onnx(4096)
    tok_json = b'{"version":"1.0","model":{"type":"Unigram","vocab":[]}}'

    _RangeFixtureHandler.routes = {
        "/mirror/det.onnx": det_bytes,
        "/mirror/rec.onnx": rec_bytes,
        f"/mirror/{md.BGE_M3_REPO}/resolve/main/onnx/model_int8.onnx": bge_onnx,
        f"/mirror/{md.BGE_M3_REPO}/resolve/main/tokenizer.json": tok_json,
    }
    _RangeFixtureHandler.fail_paths = {
        "/primary/det.onnx",
        f"/primary/{md.BGE_M3_REPO}/resolve/main/onnx/model_int8.onnx",
    }
    _RangeFixtureHandler.corrupt_paths = {
        "/primary/rec.onnx",
    }
    _RangeFixtureHandler.truncate_once_paths = {}
    _RangeFixtureHandler.requests_seen = []

    server, base = _start_server()
    try:
        monkeypatch.setattr(
            md,
            "RAPIDOCR_MODELS",
            [
                {
                    "filename": "ch_PP-OCRv4_det_mobile.onnx",
                    "sha256": hashlib.sha256(det_bytes).hexdigest(),
                    "min_bytes": 512,
                    "urls": f"{base}/primary/det.onnx",
                    "fallback_urls": f"{base}/mirror/det.onnx",
                    "mirror_urls": f"{base}/mirror/det.onnx",
                },
                {
                    "filename": "ch_PP-OCRv4_rec_mobile.onnx",
                    "sha256": hashlib.sha256(rec_bytes).hexdigest(),
                    "min_bytes": 512,
                    "urls": f"{base}/primary/rec.onnx",
                    "fallback_urls": f"{base}/mirror/rec.onnx",
                    "mirror_urls": f"{base}/mirror/rec.onnx",
                },
            ],
        )
        monkeypatch.setattr(
            md,
            "BGE_M3_FILES",
            [
                ("onnx/model_int8.onnx", "model_int8.onnx"),
                ("tokenizer.json", "tokenizer.json"),
            ],
        )
        monkeypatch.setattr(
            md,
            "BGE_M3_FILE_SPECS",
            {
                "model_int8.onnx": (1024, "onnx"),
                "tokenizer.json": (16, "json"),
            },
        )
        monkeypatch.setattr(
            md,
            "_ordered_bge_endpoints",
            lambda: [f"{base}/primary", f"{base}/mirror"],
        )
        monkeypatch.delenv("GITHUB_ACTIONS", raising=False)

        progress: list[tuple[str, int, int]] = []
        result = md.download_models_bundle(
            models_dir=tmp_path,
            only="all",
            force=False,
            emit_progress=lambda stage, done, total: progress.append((stage, done, total)),
        )

        assert result["bge_m3_ready"] is True
        assert result["rapidocr_ready"] is True
        assert len(result["files"]) == 4
        assert (tmp_path / "rapidocr" / "ch_PP-OCRv4_det_mobile.onnx").read_bytes() == det_bytes
        assert (tmp_path / "rapidocr" / "ch_PP-OCRv4_rec_mobile.onnx").read_bytes() == rec_bytes
        assert (tmp_path / "bge-m3" / "model_int8.onnx").read_bytes() == bge_onnx
        assert (tmp_path / "bge-m3" / "tokenizer.json").read_bytes() == tok_json

        # Corrupt primary response for rec.onnx must not leave a stale .part file behind
        assert not (tmp_path / "rapidocr" / ".ch_PP-OCRv4_rec_mobile.onnx.part").exists()

        # Progress must start at 0/100, be monotonically non-decreasing, and finish at 100/100
        assert progress[0] == ("download_models", 0, 100)
        assert progress[-1] == ("download_models", 100, 100)
        pcts = [done for _, done, total in progress if total == 100]
        assert pcts == sorted(pcts)
    finally:
        server.shutdown()
        server.server_close()
