"""Opaque-box stdio JSON-RPC 2.0 tests for ks_sidecar `export_anki` (M3-07 / M3-B).

Verifies `.apkg` output strictly via stdlib `zipfile` + `sqlite3` (never imports `genanki`).
"""

from __future__ import annotations

import sqlite3
import zipfile
from pathlib import Path
from typing import List, Tuple

import pytest

from sidecar_e2e.rpc_client import SidecarClient


def _inspect_apkg_notes_and_cards(apkg_path: Path, tmp_dir: Path) -> Tuple[List[Tuple[str, str]], int]:
    assert apkg_path.is_file() and apkg_path.stat().st_size > 0
    with zipfile.ZipFile(apkg_path, "r") as zf:
        names = set(zf.namelist())
        db_name = next((n for n in ("collection.anki21", "collection.anki2") if n in names), None)
        assert db_name is not None, f".apkg missing Anki SQLite collection; entries={sorted(names)}"
        extracted = tmp_dir / f"{apkg_path.stem}_{db_name}"
        extracted.write_bytes(zf.read(db_name))

    conn = sqlite3.connect(str(extracted))
    try:
        notes = conn.execute("SELECT flds, tags FROM notes").fetchall()
        card_count = conn.execute("SELECT COUNT(*) FROM cards").fetchone()[0]
        return [(str(flds), str(tags)) for flds, tags in notes], int(card_count)
    finally:
        conn.close()


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.sidecar
@pytest.mark.tier1
def test_t1_m3b_export_anki_basic_apkg_structure(sidecar: SidecarClient, tmp_path: Path) -> None:
    """T1-M3-07-1: export_anki produces valid .apkg ZIP + SQLite DB with expected notes, cards, and tags."""
    out_apkg = tmp_path / "linear_algebra.apkg"
    resp = sidecar.call(
        "export_anki",
        {
            "title": "Linear Algebra Review",
            "cards": [
                {
                    "front": "What is the characteristic polynomial of A?",
                    "back": "det(A - lambda I) = 0",
                    "tags": ["eigenvalues", "ch4"],
                    "deck": "Linear Algebra::Chapter 4",
                },
                {
                    "front": "Define rank-nullity theorem",
                    "back": "rank(A) + nullity(A) = n",
                    "tags": ["subspaces"],
                },
                {
                    "front": "When is a symmetric matrix positive definite?",
                    "back": "All eigenvalues are strictly positive.",
                    "tags": ["spectral", "positive-definite"],
                },
            ],
            "output_path": str(out_apkg),
        },
        timeout=30.0,
    )
    assert "result" in resp, f"export_anki failed: {resp}"
    res = resp["result"]
    assert Path(res["path"]).resolve() == out_apkg.resolve()
    assert res["card_count"] == 3

    notes, card_count = _inspect_apkg_notes_and_cards(out_apkg, tmp_path)
    assert len(notes) == 3
    assert card_count == 3
    joined_flds = "\n".join(flds for flds, _ in notes)
    joined_tags = " ".join(tags for _, tags in notes)
    assert "det(A - lambda I) = 0" in joined_flds
    assert "rank(A) + nullity(A) = n" in joined_flds
    assert "eigenvalues" in joined_tags
    assert sidecar.shutdown() == 0


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.sidecar
@pytest.mark.tier1
def test_t1_m3b_export_anki_bilingual_cjk_and_latex(sidecar: SidecarClient, tmp_path: Path) -> None:
    """T1-M3-07-2: export_anki preserves UTF-8 CJK characters and LaTeX math inside .apkg SQLite notes."""
    out_apkg = tmp_path / "bilingual_stem.apkg"
    resp = sidecar.call(
        "export_anki",
        {
            "title": "高数与线性代数",
            "cards": [
                {
                    "front": "特征值与特征向量定义",
                    "back": "$det(A - \\lambda I) = 0$，且 $Ax = \\lambda x$",
                    "tags": ["线性代数", "考点"],
                },
                {
                    "front": "泰勒展开余项公式",
                    "back": "$f(x) = \\sum_{k=0}^n \\frac{f^{(k)}(x_0)}{k!}(x-x_0)^k + R_n(x)$",
                    "tags": ["微积分"],
                },
            ],
            "output_path": str(out_apkg),
        },
        timeout=30.0,
    )
    assert "result" in resp, f"export_anki CJK failed: {resp}"
    assert resp["result"]["card_count"] == 2

    notes, card_count = _inspect_apkg_notes_and_cards(out_apkg, tmp_path)
    assert len(notes) == 2
    assert card_count == 2
    joined_flds = "\n".join(flds for flds, _ in notes)
    assert "特征值与特征向量定义" in joined_flds
    assert "$det(A - \\lambda I) = 0$" in joined_flds
    assert "泰勒展开余项公式" in joined_flds
    assert sidecar.shutdown() == 0


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.sidecar
@pytest.mark.tier1
def test_t1_m3b_export_anki_nested_path_and_stateless_calls(sidecar: SidecarClient, tmp_path: Path) -> None:
    """T1-M3-07-3: Nested output_path auto-creates dirs and repeated RPC calls remain strictly stateless."""
    out1 = tmp_path / "nested" / "deck1" / "first.apkg"
    out2 = tmp_path / "nested" / "deck2" / "second.apkg"

    r1 = sidecar.call(
        "export_anki",
        {
            "title": "Deck One",
            "cards": [{"front": "Q1_ALPHA", "back": "A1_ALPHA", "tags": ["d1"]}],
            "output_path": str(out1),
        },
        timeout=30.0,
    )
    assert "result" in r1 and r1["result"]["card_count"] == 1

    r2 = sidecar.call(
        "export_anki",
        {
            "title": "Deck Two",
            "cards": [
                {"front": "Q2_BETA", "back": "A2_BETA", "tags": ["d2"]},
                {"front": "Q3_GAMMA", "back": "A3_GAMMA", "tags": ["d2"]},
            ],
            "output_path": str(out2),
        },
        timeout=30.0,
    )
    assert "result" in r2 and r2["result"]["card_count"] == 2

    notes1, cards1 = _inspect_apkg_notes_and_cards(out1, tmp_path)
    notes2, cards2 = _inspect_apkg_notes_and_cards(out2, tmp_path)
    assert len(notes1) == 1 and cards1 == 1
    assert len(notes2) == 2 and cards2 == 2
    assert "Q1_ALPHA" not in "\n".join(f for f, _ in notes2)
    assert sidecar.shutdown() == 0


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.sidecar
@pytest.mark.tier2
def test_t2_m3b_export_anki_empty_cards_boundary(sidecar: SidecarClient, tmp_path: Path) -> None:
    """T2-M3-07-1: Empty cards=[] either returns structured JSON-RPC error or valid 0-card .apkg; worker stays healthy."""
    out_apkg = tmp_path / "empty_deck.apkg"
    resp = sidecar.call(
        "export_anki",
        {
            "title": "Empty Deck",
            "cards": [],
            "output_path": str(out_apkg),
        },
        timeout=30.0,
    )
    if "error" in resp:
        assert isinstance(resp["error"]["code"], int) and resp["error"]["code"] < 0
    else:
        assert resp["result"]["card_count"] == 0
        notes, card_count = _inspect_apkg_notes_and_cards(out_apkg, tmp_path)
        assert len(notes) == 0 and card_count == 0

    ping = sidecar.call("ping")
    assert "result" in ping
    assert sidecar.shutdown() == 0


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.sidecar
@pytest.mark.tier2
def test_t2_m3b_export_anki_invalid_params_recovers_worker(sidecar: SidecarClient, tmp_path: Path) -> None:
    """T2-M3-07-2: Malformed export_anki params return negative JSON-RPC error without crashing worker."""
    bad_payloads = [
        {"title": "Bad Cards Type", "cards": "not-a-list", "output_path": str(tmp_path / "bad1.apkg")},
        {"title": "Missing Card Fields", "cards": [{"front": "Only front"}], "output_path": str(tmp_path / "bad2.apkg")},
        {"title": "Blank Path", "cards": [{"front": "Q", "back": "A", "tags": []}], "output_path": "   "},
    ]
    for params in bad_payloads:
        resp = sidecar.call("export_anki", params, timeout=30.0)
        assert "error" in resp, f"Expected JSON-RPC error for params={params}, got {resp}"
        assert isinstance(resp["error"]["code"], int) and resp["error"]["code"] < 0

    valid_out = tmp_path / "recovered.apkg"
    ok_resp = sidecar.call(
        "export_anki",
        {
            "title": "Recovered Deck",
            "cards": [{"front": "Recovered Q", "back": "Recovered A", "tags": []}],
            "output_path": str(valid_out),
        },
        timeout=30.0,
    )
    assert "result" in ok_resp and ok_resp["result"]["card_count"] == 1
    assert sidecar.shutdown() == 0


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.sidecar
@pytest.mark.tier2
def test_t2_m3b_export_anki_directory_output_path_returns_error(sidecar: SidecarClient, tmp_path: Path) -> None:
    """T2-M3-07-3: Passing an existing directory as output_path returns structured JSON-RPC error and preserves worker."""
    resp = sidecar.call(
        "export_anki",
        {
            "title": "Dir Target",
            "cards": [{"front": "Q", "back": "A", "tags": []}],
            "output_path": str(tmp_path),
        },
        timeout=30.0,
    )
    assert "error" in resp
    assert isinstance(resp["error"]["code"], int) and resp["error"]["code"] < 0
    assert "result" in sidecar.call("ping")
    assert sidecar.shutdown() == 0
