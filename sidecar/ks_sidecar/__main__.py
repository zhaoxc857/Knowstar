from __future__ import annotations

import json
import logging
import sys
from typing import Any

from ks_sidecar.rpc import handle_line


def main() -> int:
    if hasattr(sys.stdin, "reconfigure"):
        sys.stdin.reconfigure(encoding="utf-8")
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", line_buffering=True)

    logging.basicConfig(
        stream=sys.stderr,
        level=logging.INFO,
        format="[ks-sidecar] %(levelname)s %(message)s",
    )

    rpc_stdout = sys.stdout

    def emit(payload: dict[str, Any]) -> None:
        rpc_stdout.write(json.dumps(payload, ensure_ascii=False) + "\n")
        rpc_stdout.flush()

    for raw_line in sys.stdin:
        response, should_exit = handle_line(raw_line, notify=emit)
        if response is not None:
            emit(response)
        if should_exit:
            break

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
