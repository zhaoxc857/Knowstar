import threading

__version__ = "0.1.0"

# Process-wide ONNX Runtime inference mutex shared across bge-m3 embeddings and RapidOCR
# to prevent multi-threaded intra_op CPU oversubscription across concurrent RPC workers.
ONNX_INFER_LOCK = threading.Lock()
