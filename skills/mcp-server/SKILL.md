---
name: mcp-server
description: Build or improve an MCP server that gives agents tools for an API, a database, a program or a company's own system
tags: [mcp, server, tools, api, integration]
---
# Building an MCP server

To connect a server that exists already, use the `kestrel-setup` skill instead. Look for one before you build: many services have their own.

1. **Settle what decides the rest.** Find out what it connects to, which tasks the user wants done with it, who will use it, and how the service checks who you are. Ask only about what you cannot find.
2. **Choose how it runs:**
   - **On this computer (stdio)** for local files, programs, or the user alone. It is the simplest.
   - **On the web (streamable HTTP)** if others will use it. Then it needs a sign-in, and someone has to host it.
3. **Use an official SDK** in the language of the project, or TypeScript or Python if there is none. SDKs change often: read the current documentation and the version that is installed, rather than writing from memory.
4. **Choose the tools by task, not by address of the API.** One tool that finishes a task is better than three that must be called in order.
   - Up to about 15 actions: one tool each. For far more, offer one tool to search the actions and one to run them.
   - Names say what happens: `search_issues`, `create_issue`.
   - The description says what it does, when to use it, and what it returns. It is all the model sees when choosing.
   - Give each argument a type, limits and an example. Use a list of allowed values where there is one.
   - Keep reading and changing in separate tools. Mark them with `readOnlyHint` and `destructiveHint`.
5. **Return only what helps.** Leave out fields nobody needs, limit long lists, and say how to get the next page.
6. **Write errors for the model:** what was wrong and what to do instead, such as "No project `web`. Call `list_projects` for the names."
7. **Keep it safe:**
   - Keys come from variables. They never appear in code, results, errors or logs.
   - Check every argument. Never build a shell command or a query from text, and keep paths inside the intended folder.
   - Ask the service for the smallest rights that are enough.
   - On the web, check who is calling for every request, and do not pass a caller's token on to another service.
8. **With stdio, print nothing to standard output** except the protocol. A single `console.log` or `print` breaks it: write logs to standard error.
9. **Test it.** Write tests for the tools against a pretend service. Then try the real server with the user's agreement: `kestrel mcp add <name> -- <command>` adds it, and `kestrel mcp list` shows whether it works. Kestrel finds the new tools after a restart. Give it a real task without naming the tool, and if the wrong one is chosen, correct the descriptions.

Finish with a short README: what it does, its tools, the variables it needs, and how to add it.
