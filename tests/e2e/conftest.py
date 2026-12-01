"""Root pytest configuration and shared fixtures for KnowStar E2E suites."""

from __future__ import annotations

import os
import sys
from pathlib import Path
from typing import Dict, Iterator

import pytest

E2E_ROOT = Path(__file__).resolve().parent
if str(E2E_ROOT) not in sys.path:
    sys.path.insert(0, str(E2E_ROOT))

from fixtures.generate_fixtures import generate_all_fixtures
from sidecar_e2e.rpc_client import SidecarClient


def pytest_addoption(parser: pytest.Parser) -> None:
    parser.addoption(
        "--include-build",
        action="store_true",
        default=False,
        help="Also execute PyInstaller sidecar bundle smoke test",
    )


@pytest.fixture(scope="session")
def e2e_fixtures(tmp_path_factory: pytest.TempPathFactory) -> Dict[str, Path]:
    out_dir = tmp_path_factory.mktemp("ks_fixtures")
    manifest = generate_all_fixtures(out_dir)
    return {k: Path(v) for k, v in manifest.items()}


@pytest.fixture(scope="session")
def include_build(request: pytest.FixtureRequest) -> bool:
    return bool(request.config.getoption("--include-build")) or os.environ.get("KS_E2E_INCLUDE_BUILD") == "1"


@pytest.fixture()
def sidecar() -> Iterator[SidecarClient]:
    with SidecarClient() as client:
        yield client
