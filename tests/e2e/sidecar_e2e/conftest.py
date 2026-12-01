"""Sidecar client fixture for opaque-box stdio JSON-RPC E2E tests."""

from __future__ import annotations

import pytest

from sidecar_e2e.rpc_client import SidecarClient


@pytest.fixture()
def sidecar() -> SidecarClient:
    with SidecarClient() as client:
        yield client
