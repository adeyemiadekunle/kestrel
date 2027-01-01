// Zero-CGO Go host embedding Kestrel's single-artifact WASI runtime via wazero.
// Build the artifact first: ./scripts/build-wasi.sh dist/wasi-p1 wasm32-wasip1
package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"log"
	"os"

	"github.com/tetratelabs/wazero"
	"github.com/tetratelabs/wazero/imports/wasi_snapshot_preview1"
)

func main() {
	ctx := context.Background()
	wasmBytes, err := os.ReadFile("dist/wasi-p1/kestrel-wasi.wasm")
	if err != nil {
		log.Fatalf("read kestrel-wasi.wasm: %v", err)
	}

	r := wazero.NewRuntime(ctx)
	defer r.Close(ctx)
	wasi_snapshot_preview1.MustInstantiate(ctx, r)

	requests := []map[string]any{
		{
			"jsonrpc": "2.0",
			"id":      1,
			"method":  "register_tools",
			"params": map[string]any{
				"tools": []map[string]any{{
					"name":        "lookup_order",
					"description": "Look up customer order status by ID",
					"parameters":  map[string]any{"type": "object"},
				}},
			},
		},
		{
			"jsonrpc": "2.0",
			"id":      2,
			"method":  "search_tools",
			"params":  map[string]any{"query": "order status", "limit": 3},
		},
	}

	var stdinBuf, stdoutBuf bytes.Buffer
	for _, req := range requests {
		line, _ := json.Marshal(req)
		stdinBuf.Write(line)
		stdinBuf.WriteByte('\n')
	}

	cfg := wazero.NewModuleConfig().WithStdin(&stdinBuf).WithStdout(&stdoutBuf)
	if _, err := r.InstantiateWithConfig(ctx, wasmBytes, cfg); err != nil {
		log.Fatalf("run kestrel-wasi: %v", err)
	}
	fmt.Print(stdoutBuf.String())
}
