"""Regression for presentations whose PDF images are only slide decorations."""

import base64
from hashlib import sha256
from pathlib import Path

import pymupdf
import pytest
from ks_sidecar.rpc import METHODS, RpcException


@pytest.fixture
def source(tmp_path: Path):
    path = tmp_path / "两页.pdf"
    with pymupdf.open() as doc:
        doc.new_page(width=400, height=250).draw_rect(
            (10, 10, 390, 240), fill=(0, 0, 1)
        )
        second = doc.new_page(width=400, height=250)
        second.insert_text((10, 20), "CLK + QA")
        second.draw_rect((125, 70, 285, 160), fill=(1, 0, 0))
        second.draw_line((0, 128), (125, 128))
        second.draw_line((285, 128), (389, 128))
        doc.save(path)
    return {
        "path": str(path),
        "sha256": sha256(path.read_bytes()).hexdigest(),
        "page": 2,
        "pages": 2,
        "renderer": "pdf-page-v1",
    }


def test_render_only_the_confirmed_page_including_vector_contents(source):
    response = METHODS["render_review_page"](source, None)
    assert response["page"] == 2 and response["sha256"] == source["sha256"]
    data = base64.b64decode(response["png"], validate=True)
    assert data.startswith(b"\x89PNG") and b"%PDF-" not in data
    image = pymupdf.Pixmap(data)
    assert 400 <= image.width <= 1800 and 250 <= image.height <= 1800
    assert image.pixel(image.width // 2, image.height // 2) == (255, 0, 0)
    assert image.pixel(image.width // 4, image.height // 4) == (255, 255, 255)
    assert [p.name for p in Path(source["path"]).parent.iterdir()] == ["两页.pdf"]


@pytest.mark.parametrize(
    "field,value",
    [
        ("page", 0),
        ("page", 3),
        ("page", True),
        ("pages", 7),
        ("renderer", "implausible"),
        ("sha256", "0" * 64),
        ("path", "https://invalid.test/file.pdf"),
    ],
)
def test_refuse_other_pages_unverified_bytes_and_external_paths(source, field, value):
    with pytest.raises(RpcException):
        METHODS["render_review_page"]({**source, field: value}, None)


def test_replaced_original_cannot_supply_pages_to_an_old_confirmation(source):
    Path(source["path"]).write_bytes(b"replacement")
    with pytest.raises(RpcException):
        METHODS["render_review_page"](source, None)


def test_page_reader_limits_allocation_to_the_verified_file_size(source, monkeypatch):
    path = Path(source["path"])
    size = path.stat().st_size
    real_open = Path.open
    reads = []

    class TracedFile:
        def __enter__(self):
            return self

        def __exit__(self, *_):
            pass

        def read(self, count=-1):
            reads.append(count)
            with real_open(path, "rb") as stream:
                return stream.read(count)

    def traced_open(self, *a, **kw):
        if self == path and a == ("rb",):
            return TracedFile()
        return real_open(self, *a, **kw)

    monkeypatch.setattr(Path, "open", traced_open)
    response = METHODS["render_review_page"](source, None)
    assert response["sha256"] == source["sha256"]
    assert reads == [size + 1]


def test_temporary_render_problem_can_be_distinguished_from_an_invalid_digest(source, monkeypatch):
    def unavailable(*_args, **_kw):
        raise MemoryError("private path or engine details")

    monkeypatch.setattr("ks_sidecar.parsers._render_ocr_staging_pixmap", unavailable)
    with pytest.raises(RpcException) as exc:
        METHODS["render_review_page"](source, None)
    assert exc.value.data == {"error_code": "sidecar_unavailable"}
    assert "private" not in str(exc.value)
    with pytest.raises(RpcException) as exc:
        METHODS["render_review_page"]({**source, "sha256": "0" * 64}, None)
    assert exc.value.data == {"error_code": "parse_failed"}
