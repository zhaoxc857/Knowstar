# -*- mode: python ; coding: utf-8 -*-

from pathlib import Path
from PyInstaller.utils.hooks import (
    collect_dynamic_libs,
    collect_submodules,
)

EXCLUDED_MODULES = [
    'cv2',
    'PIL',
    'rapidocr',
    'lxml',
    'docx',
    'pptx',
    'xlsxwriter',
    'ebooklib',
    'bs4',
    'soupsieve',
    'genanki',
    'chevron',
    'frozendict',
    'cached_property',
    'markdown_it',
    'yaml',
    'omegaconf',
    'shapely',
    'pyclipper',
    'requests',
    'urllib3',
    'tqdm',
    'sqlite3',
    '_sqlite3',
    'ssl',
    '_ssl',
    '_hashlib',
    'asyncio',
    '_asyncio',
    '_overlapped',
    '_bz2',
    '_lzma',
    'tkinter',
    '_tkinter',
    'unittest',
    'pydoc',
    'doctest',
    'pytest',
    'matplotlib',
    'scipy',
    'torch',
    'IPython',
    'huggingface_hub',
    'hf_xet',
    'numpy.f2py',
    'numpy.fft',
    'numpy.random',
    'numpy.testing',
    'numpy.distutils',
    'numpy._core._multiarray_tests',
    'onnxruntime.transformers',
    'onnxruntime.quantization',
    'onnxruntime.tools',
    'onnxruntime.datasets',
    'onnxruntime.training',
]

datas = []
binaries = []
hiddenimports = [
    'ks_sidecar',
    'ks_sidecar.paths',
    'ks_sidecar.rpc',
    'ks_sidecar.memory',
    'ks_sidecar.parsers',
    'ks_sidecar.embed',
    'tokenizers',
]

# Explicit native libraries for PyMuPDF and ONNX Runtime ONLY.
binaries += collect_dynamic_libs('pymupdf')
binaries += collect_dynamic_libs('onnxruntime')

hiddenimports += collect_submodules(
    'pymupdf',
    filter=lambda name: name not in ('pymupdf._build', 'pymupdf.__main__'),
)

a = Analysis(
    ['ks_sidecar/__main__.py'],
    pathex=['.'],
    binaries=binaries,
    datas=datas,
    hiddenimports=hiddenimports,
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=EXCLUDED_MODULES,
    noarchive=False,
    optimize=0,
)

_EXCLUDED_BINARY_PATTERNS = (
    'mupdf-devel',
    'opencv',
    'cv2',
    'pil',
    'pillow',
    'lxml',
    'sqlite3',
    'libcrypto-',
    'libssl-',
    '_multiarray_tests',
    'tcl8',
    'tk8',
    'onnxruntime_providers_cuda',
    'onnxruntime_providers_tensorrt',
    'onnxruntime_providers_openvino',
    'onnxruntime_training',
)

_EXCLUDED_DATA_SUFFIXES = frozenset({
    '.pyi',
    '.pdb',
    '.h',
    '.hpp',
    '.lib',
    '.a',
    '.exp',
    '.pyx',
    '.pxi',
    '.pxd',
    '.c',
    '.cpp',
})

_EXCLUDED_DATA_DIR_PREFIXES = (
    'pymupdf/mupdf-devel/',
    'onnxruntime/transformers/',
    'onnxruntime/quantization/',
    'onnxruntime/tools/',
    'onnxruntime/datasets/',
    'onnxruntime/training/',
    'numpy/f2py/',
    'numpy/testing/',
    'numpy/_core/tests/',
    'numpy/lib/tests/',
    'numpy/linalg/tests/',
    'numpy/ma/tests/',
    'numpy/random/tests/',
    'numpy/fft/tests/',
    'numpy/polynomial/tests/',
    'numpy/typing/tests/',
)


def _norm_dest(dest: str) -> str:
    return dest.replace('\\', '/').lstrip('./').lower()


def _keep_binary(entry: tuple[str, str, str]) -> bool:
    dest = _norm_dest(entry[0])
    if any(pat in dest for pat in _EXCLUDED_BINARY_PATTERNS):
        return False
    if Path(dest).suffix.lower() in _EXCLUDED_DATA_SUFFIXES:
        return False
    return True


def _keep_data(entry: tuple[str, str, str]) -> bool:
    dest = _norm_dest(entry[0])
    if any(dest.startswith(prefix) for prefix in _EXCLUDED_DATA_DIR_PREFIXES):
        return False
    if any(pat in dest for pat in _EXCLUDED_BINARY_PATTERNS):
        return False
    if '/tests/' in dest:
        return False
    suffix = Path(dest).suffix.lower()
    if suffix in _EXCLUDED_DATA_SUFFIXES or suffix == '.onnx' or suffix == '.py':
        return False
    return True


a.binaries = [entry for entry in a.binaries if _keep_binary(entry)]
a.datas = [entry for entry in a.datas if _keep_data(entry)]

pyz = PYZ(a.pure)

exe = EXE(
    pyz,
    a.scripts,
    [],
    exclude_binaries=True,
    name='ks-sidecar',
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=False,
    console=True,
    disable_windowed_traceback=False,
    argv_emulation=False,
    target_arch=None,
    codesign_identity=None,
    entitlements_file=None,
)
coll = COLLECT(
    exe,
    a.binaries,
    a.datas,
    strip=False,
    upx=False,
    upx_exclude=[],
    name='ks-sidecar',
)
