# -*- mode: python ; coding: utf-8 -*-

from PyInstaller.utils.hooks import collect_all

datas = []
binaries = []
hiddenimports = [
    'ks_sidecar',
    'ks_sidecar.paths',
    'ks_sidecar.model_downloader',
    'ks_sidecar.rpc',
    'ks_sidecar.parsers',
    'ks_sidecar.ocr',
    'ks_sidecar.embed',
    'ks_sidecar.anki',
]

for pkg in (
    'pymupdf',
    'rapidocr',
    'onnxruntime',
    'tokenizers',
    'ebooklib',
    'docx',
    'pptx',
    'PIL',
    'bs4',
    'lxml',
    'markdown_it',
    'cv2',
    'pyclipper',
    'shapely',
    'yaml',
    'omegaconf',
    'genanki',
    'chevron',
    'frozendict',
    'cached_property',
):
    p_datas, p_binaries, p_hidden = collect_all(pkg)
    datas += p_datas
    binaries += p_binaries
    hiddenimports += p_hidden

a = Analysis(
    ['ks_sidecar/__main__.py'],
    pathex=['.'],
    binaries=binaries,
    datas=datas,
    hiddenimports=hiddenimports,
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=[
        'tkinter',
        'matplotlib',
        'pytest',
        'torch',
        'IPython',
        'huggingface_hub',
        'hf_xet',
    ],
    noarchive=False,
    optimize=0,
)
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
