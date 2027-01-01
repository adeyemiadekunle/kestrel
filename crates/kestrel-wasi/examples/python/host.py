"""Embed Kestrel's single-artifact WASI runtime in Python with zero native FFI builds.

Build the artifact first:
    ./scripts/build-wasi.sh dist/wasi-p1 wasm32-wasip1
Install wasmtime-py:
    pip install wasmtime
"""

from __future__ import annotations

import json
import tempfile
from pathlib import Path
from wasmtime import Engine, Linker, Module, Store, WasiConfig


def run_kestrel_wasi(wasm_path: Path, requests: list[dict]) -> list[dict]:
    engine = Engine()
    store = Store(engine)
    linker = Linker(engine)
    linker.define_wasi()

    with tempfile.TemporaryDirectory() as tmp:
        in_file = Path(tmp) / "in.jsonl"
        out_file = Path(tmp) / "out.jsonl"
        in_file.write_text("\n".join(json.dumps(r) for r in requests) + "\n", encoding="utf-8")

        wasi = WasiConfig()
        wasi.stdin_file = str(in_file)
        wasi.stdout_file = str(out_file)
        store.set_wasi(wasi)

        module = Module.from_file(engine, str(wasm_path))
        instance = linker.instantiate(store, module)
        instance.exports(store)["_start"](store)

        lines = [line for line in out_file.read_text(encoding="utf-8").splitlines() if line.strip()]
        return [json.loads(line) for line in lines]


if __name__ == "__main__":
    replies = run_kestrel_wasi(
        Path("dist/wasi-p1/kestrel-wasi.wasm"),
        [
            {"jsonrpc": "2.0", "id": 1, "method": "list_models", "params": {"provider": "gemini"}},
            {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "execute_code",
                "params": {"code": "return [2, 4, 6].reduce((a, b) => a + b, 0);"},
            },
        ],
    )
    print(json.dumps(replies, indent=2))
