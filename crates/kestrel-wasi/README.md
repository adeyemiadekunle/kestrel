# `kestrel-wasi` — Single-Artifact Polyglot WASI Runtime

Embed Kestrel's portable Rust core (Code Mode VM, Okapi BM25 tool discovery, universal LLM request normalizer, XML tag extraction/filtering, `SKILL.md` matching, JSON Schema validation, PDF & Jupyter notebook extraction, and token cost estimation) in **Go, Python, Java, C# / .NET, Ruby, or any WASI host** using a single `.wasm` artifact — with **zero native FFI builds**, inside the sandbox of the WASM runtime.

It is a WASI command: the host starts it and exchanges [JSON-RPC 2.0](#supported-json-rpc-methods) messages with it, one per line, over stdin and stdout.

## Build the Single Artifact

```bash
rustup target add wasm32-wasip2
./scripts/build-wasi.sh
# Outputs dist/wasi/kestrel-wasi.wasm + dist/wasi/kestrel.wit
```

You can also target WASI Preview 1 (`./scripts/build-wasi.sh dist/wasi-p1 wasm32-wasip1`) for hosts like Go `wazero` or Java `Chicory`.

## Quick Test with Wasmtime

```bash
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"list_models","params":{"provider":"gemini"}}' \
  '{"jsonrpc":"2.0","id":2,"method":"execute_code","params":{"code":"return [1,2,3].reduce((a,b)=>a+b,0);"}}' \
  | wasmtime run dist/wasi/kestrel-wasi.wasm
```

[`wit/kestrel.wit`](wit/kestrel.wit) is a draft of the same operations as a typed Component Model interface. The artifact **does not import or export it yet**, so bindings generated from it (`wit-bindgen`, `componentize-py`, `jco`) do not work with it. To print it:

```bash
wasmtime run dist/wasi/kestrel-wasi.wasm -- --wit
```

## Bidirectional Host Tool Callbacks

When a script running inside `execute_code` calls `tools.my_host_tool({ ... })`, `kestrel-wasi` enforces `allow_tools` / `deny_tools` policies first, then emits a reverse JSON-RPC 2.0 request on stdout:

```json
{"jsonrpc":"2.0","id":"host_tool_1","method":"host.call_tool","params":{"name":"my_host_tool","args":{"id":"42"}}}
```

The polyglot host executes the tool and writes one JSON-RPC response line back to stdin:

```json
{"jsonrpc":"2.0","id":"host_tool_1","result":{"is_error":false,"content":"TICKET-42: open"}}
```

`CodeModeVm` immediately resumes with that tool output while keeping persistent `state` strictly transactional.

## Polyglot Host Starters

- **Go (`wazero`, zero CGO)**: [examples/go/main.go](examples/go/main.go)
- **Python (`wasmtime`)**: [examples/python/host.py](examples/python/host.py)
- **C# / .NET (`Wasmtime`)**: [examples/dotnet/Program.cs](examples/dotnet/Program.cs)
- **Java (`Chicory`, pure JVM)**: [examples/java/KestrelWasiHost.java](examples/java/KestrelWasiHost.java)

Requests that the host sends while a script waits for a tool are answered afterwards, in order.

The starters send all requests at once. A host whose scripts call tools has to answer `host.call_tool` while the program runs, as described above.

## Supported JSON-RPC Methods

| Category | Methods |
| --- | --- |
| Models & Costs | `list_models`, `add_custom_model`, `inspect_model`, `estimate_cost` |
| Tools & BM25 | `register_tools`, `upsert_tool`, `remove_tool`, `list_tools`, `search_tools` |
| Skills | `register_skill`, `list_skills`, `remove_skill`, `render_skills_prompt_index`, `match_skill_triggers`, `search_skills` |
| Normalization & XML | `normalize_request`, `extract_xml`, `stream_filter_push`, `stream_filter_finish` |
| Docs & Validation | `check_json`, `export_markdown`, `suggestion_request`, `read_suggestion`, `read_pdf`, `read_notebook`, `edit_notebook` |
| Code Mode VM | `execute_code` (with `limits`, `policy`, and bidirectional `host.call_tool`), `get_state`, `reset_state`, `wit` |
