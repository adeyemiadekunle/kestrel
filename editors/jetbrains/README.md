# Kestrel for JetBrains IDEs

Kestrel connects natively to **IntelliJ IDEA, WebStorm, PyCharm, RustRover, GoLand, Rider, CLion, PhpStorm, and Android Studio** via JetBrains AI Chat's [Agent Client Protocol (ACP)](https://agentclientprotocol.com) support.

## Quick Setup (Recommended)

1. Sign in to a provider once in your terminal (`kestrel login anthropic`, `kestrel login openai`, `kestrel login openrouter`, etc.).
2. Register Kestrel in `~/.jetbrains/acp.json` with one command (writes the absolute path to your `kestrel` binary):

```bash
kestrel acp install jetbrains
```

To also expose your JetBrains IDE's built-in MCP tools (`use_idea_mcp: true`) to Kestrel:

```bash
kestrel acp install jetbrains --idea-mcp
```

3. Verify the setup:

```bash
kestrel acp status
```

4. Reopen **AI Chat** in your JetBrains IDE and pick **Kestrel** from the agent dropdown.

To remove Kestrel later:

```bash
kestrel acp uninstall jetbrains
```

## Manual Setup (`~/.jetbrains/acp.json`)

In AI Chat, choose **More Agents → Add Custom Agent** to open `~/.jetbrains/acp.json`, then add (see [acp.example.json](acp.example.json)):

```json
{
  "agent_servers": {
    "Kestrel": {
      "command": "/full/path/to/kestrel",
      "args": ["acp"],
      "use_idea_mcp": false
    }
  }
}
```

> Always use the full path to `kestrel` on macOS, Linux, and Windows, since JetBrains GUI apps may inherit a minimal `PATH`.

## What JetBrains AI Chat Renders Natively via Kestrel ACP

- Streaming responses and thought summaries
- Native IDE diffs for `edit_file`, `write_file`, and `apply_patch`
- Clean tool activity rows with clickable line-accurate file locations (`start_line` and matched edit lines)
- Native plan progress checklists (no duplicate `task_plan` tool cards)
- Multi-question `ask_user` prompts (`Question N/M: …`) and interactive permission approvals
- Model/mode/thinking configuration and slash commands (`/undo`, `/redo`, `/rewind`, `/fork`, `/compact`, `/review`, `/tokens`, `/export`)
