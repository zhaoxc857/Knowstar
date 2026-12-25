"""Opaque-box sidecar verification that `export_anki` RPC has been pruned in favor of pure-Rust `knowstar_lib::export::anki`."""

from __future__ import annotations

from pathlib import Path

import pytest

from sidecar_e2e.rpc_client import SidecarClient


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.sidecar
@pytest.mark.tier1
def test_t1_m3b_sidecar_export_anki_rpc_pruned_cleanly(sidecar: SidecarClient, tmp_path: Path) -> None:
    """`export_anki` returns JSON-RPC -32601 Method not found on slimmed sidecar without crashing the worker."""
    resp = sidecar.call(
        "export_anki",
        {
            "title": "Pruned RPC Check",
            "cards": [{"front": "Q", "back": "A"}],
            "output_path": str(tmp_path / "unused.apkg"),
        },
    )
    assert "error" in resp
    assert resp["error"]["code"] == -32601
    ping = sidecar.call("ping")
    assert "result" in ping
    assert sidecar.shutdown() == 0


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.sidecar
@pytest.mark.tier2
def test_t2_m3b_sidecar_export_anki_invalid_params_still_pruned(sidecar: SidecarClient) -> None:
    response = sidecar.call("export_anki", {"cards": "malformed", "output_path": None})
    assert response["error"]["code"] == -32601
    assert "result" in sidecar.call("ping")
    assert sidecar.shutdown() == 0
