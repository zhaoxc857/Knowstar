# -*- mode: python ; coding: utf-8 -*-

from pathlib import Path
from PyInstaller.utils.hooks import (
    collect_data_files,
    collect_dynamic_libs,
    collect_submodules,
)

EXCLUDED_RAPIDOCR_ENGINES = (
    'rapidocr.inference_engine.pytorch',
    'rapidocr.inference_engine.paddle',
    'rapidocr.inference_engine.openvino',
    'rapidocr.inference_engine.tensorrt',
    'rapidocr.inference_engine.mnn',
)

EXCLUDED_MODULES = [
    'tkinter',
    'matplotlib',
    'pytest',
    'torch',
    'IPython',
    'huggingface_hub',
    'hf_xet',
    'PIL._avif',
    'PIL.AvifImagePlugin',
    'PIL._imagingtk',
    'PIL.ImageTk',
    'PIL.ImageQt',
    'onnxruntime.transformers',
    'onnxruntime.quantization',
    'onnxruntime.tools',
    'onnxruntime.datasets',
    'onnxruntime.training',
    'lxml.objectify',
    'lxml.isoschematron',
    'shapely.tests',
    *EXCLUDED_RAPIDOCR_ENGINES,
]


def _is_excluded_submodule(name: str, prefixes: tuple[str, ...]) -> bool:
    return any(name == p or name.startswith(p + '.') for p in prefixes)


datas = []
binaries = []
hiddenimports = [
    'ks_sidecar',
    'ks_sidecar.paths',
    'ks_sidecar.model_downloader',
    'ks_sidecar.rpc',
    'ks_sidecar.memory',
    'ks_sidecar.parsers',
    'ks_sidecar.ocr',
    'ks_sidecar.embed',
    'ks_sidecar.rerank',
    'ks_sidecar.anki',
    'lxml.etree',
    'lxml._elementpath',
    'lxml.html',
    'pyclipper',
    'tokenizers',
    'chevron',
    'frozendict',
    'cached_property',
]

# Runtime data files only (avoids blanket collect_all dumping loose .py/.pyi/.h/.lib/.onnx).
# RapidOCR ONNX weights are excluded from Lite dist/ and downloaded on demand (or bundled in
# dist/ks-sidecar/models/ for Full builds).
datas += collect_data_files('rapidocr', includes=['config.yaml', 'default_models.yaml'])
datas += collect_data_files('docx', includes=['templates/**'])
datas += collect_data_files('pptx', includes=['templates/**'])

# Explicit native libraries not always traced purely through Python imports.
binaries += collect_dynamic_libs('pymupdf')
binaries += collect_dynamic_libs('onnxruntime')

# Targeted submodules for packages that load plugins/builders/engines dynamically.
hiddenimports += collect_submodules(
    'pymupdf',
    filter=lambda name: name != 'pymupdf._build',
)
hiddenimports += collect_submodules(
    'rapidocr',
    filter=lambda name: not _is_excluded_submodule(name, EXCLUDED_RAPIDOCR_ENGINES),
)
for pkg in (
    'docx',
    'pptx',
    'ebooklib',
    'bs4',
    'markdown_it',
    'yaml',
    'omegaconf',
    'genanki',
):
    hiddenimports += collect_submodules(pkg)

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
    'opencv_videoio_ffmpeg',
    '_avif',
    '_imagingtk',
    'mupdf-devel',
)

_EXCLUDED_DATA_SUFFIXES = frozenset({
    '.pyi',
    '.h',
    '.hpp',
    '.lib',
    '.a',
    '.pyx',
    '.pxi',
    '.pxd',
    '.c',
    '.cpp',
})

_EXCLUDED_DATA_DIR_PREFIXES = (
    'pymupdf/mupdf-devel/',
    'rapidocr/models/',
    'rapidocr/inference_engine/pytorch/',
    'rapidocr/inference_engine/paddle/',
    'rapidocr/inference_engine/openvino/',
    'rapidocr/inference_engine/tensorrt/',
    'rapidocr/inference_engine/mnn/',
    'onnxruntime/transformers/',
    'onnxruntime/quantization/',
    'onnxruntime/tools/',
    'onnxruntime/datasets/',
    'shapely/tests/',
    'lxml/includes/',
    'lxml/isoschematron/',
)


def _norm_dest(dest: str) -> str:
    return dest.replace('\\', '/').lstrip('./').lower()


def _keep_binary(entry: tuple[str, str, str]) -> bool:
    dest = _norm_dest(entry[0])
    if any(pat in dest for pat in _EXCLUDED_BINARY_PATTERNS):
        return False
    if Path(dest).suffix in _EXCLUDED_DATA_SUFFIXES:
        return False
    return True


def _keep_data(entry: tuple[str, str, str]) -> bool:
    dest = _norm_dest(entry[0])
    if any(dest.startswith(prefix) for prefix in _EXCLUDED_DATA_DIR_PREFIXES):
        return False
    if any(pat in dest for pat in _EXCLUDED_BINARY_PATTERNS):
        return False
    suffix = Path(dest).suffix
    if suffix in _EXCLUDED_DATA_SUFFIXES or suffix == '.onnx':
        return False
    # Disallow loose .py files outside PYZ except cv2/, whose hook sets
    # module_collection_mode='py' so OpenCV's bootstrapper can exec config*.py.
    if suffix == '.py' and not dest.startswith('cv2/'):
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
