# Kestrel for Zed

Kestrel integrates natively with Zed's Agent Panel over the [Agent Client Protocol (ACP)](https://agentclientprotocol.com).

## Quick Setup (Recommended)

1. Sign in to a provider once in your terminal (`kestrel login anthropic`, `kestrel login openai`, `kestrel login openrouter`, etc.).
2. Register Kestrel in Zed's `settings.json` with one command:

```bash
kestrel acp install zed
```

3. Verify the setup:

```bash
kestrel acp status
```

4. Reload or restart Zed, open the **Agent Panel**, and choose **Kestrel**.

To remove the entry later:

```bash
kestrel acp uninstall zed
```

## Manual Setup (`~/.config/zed/settings.json`)

If you prefer editing Zed's settings manually (see [settings.example.json](settings.example.json)):

```json
{
  "agent_servers": {
    "Kestrel": {
      "type": "custom",
      "command": "kestrel",
      "args": ["acp"]
    }
  }
}
```

## Inline Edit Predictions in Zed

To also enable cursor edit predictions using Kestrel's `suggestion_model`:

1. Set `suggestion_model` in your `kestrel.toml` (e.g. `suggestion_model = "deepseek/deepseek-flash"`). `kestrel doctor` shows where that file is.
2. Run `kestrel serve --http 127.0.0.1:7788` in your workspace.
3. Launch Zed with `ZED_OPEN_AI_COMPATIBLE_EDIT_PREDICTION_API_KEY` set to the printed bearer token, and add:

```json
{
  "edit_predictions": {
    "provider": "open_ai_compatible_api",
    "open_ai_compatible_api": {
      "api_url": "http://127.0.0.1:7788/v1/completions",
      "model": "kestrel",
      "prompt_format": "qwen",
      "max_output_tokens": 256
    }
  }
}
```

## What Zed Renders Natively via Kestrel ACP

- Streaming responses and collapsed thinking blocks
- Native inline diffs on `edit_file`, `write_file`, and `apply_patch`
- Clean tool rows (raw read/search dumps hidden on success) with clickable line-accurate file locations
- Native ACP plan checklist updates (no duplicate `task_plan` tool cards)
- Multi-question `ask_user` prompts (`Question N/M: …`) and permission approvals
- Model, permission mode, thinking level pickers, and slash commands (`/undo`, `/redo`, `/rewind`, `/fork`, `/compact`, `/review`, `/tokens`, `/export`)

## Remote Edge MCP & WebAssembly Workflows in Zed

Zed extensions compile to WebAssembly and Zed supports remote MCP context servers directly. You can pair Zed with a remote Edge MCP server powered by [`@kestrel-code/wasm/edge`](https://github.com/kunemi-group/kestrel/blob/main/crates/kestrel-wasm/README.md) (for BM25 tool discovery over large tool catalogs and sandboxed Code Mode execution on Cloudflare Workers / Deno Deploy), or use `kestrel-code-core` (`wasm32`) inside custom Zed WASM extensions.
