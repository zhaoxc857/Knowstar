import os
import threading

# Cap OpenBLAS threads before numpy loads libopenblas so Windows high-core hosts do not
# pre-commit ~750 MB of unused thread-local GEMM buffers at sidecar startup.
# ONNX Runtime manages its own intra_op thread pool independently.
os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")

__version__ = "0.1.0"

# Process-wide ONNX Runtime inference mutex shared across bge-m3 embeddings and RapidOCR
# to prevent multi-threaded intra_op CPU oversubscription across concurrent RPC workers.
ONNX_INFER_LOCK = threading.Lock()
