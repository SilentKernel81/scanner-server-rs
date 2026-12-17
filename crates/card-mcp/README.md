# `card-mcp` — Native Rust MCP Server for Card Scanner

Connect Claude Desktop, Claude Code, Antigravity, or any MCP-compatible AI assistant directly to your personal Card Scanner collection and decks over stdio JSON-RPC 2.0 — zero Python required.

## Quick Setup

1. Open your Card Scanner web UI -> **Sharing & Stations** -> **AI Assistant (MCP) API Tokens**.
2. Create a token (keep **Allow Deck Edits** unchecked for strict read-only access).
3. Test connectivity:

```bash
CARD_SCANNER_TOKEN="csapi_..." card-mcp --server http://127.0.0.1:5000 --check
```

4. Add to your MCP client config (e.g. Claude Desktop `claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "card-scanner": {
      "command": "/path/to/card-mcp",
      "args": ["--server", "http://127.0.0.1:5000"],
      "env": {
        "CARD_SCANNER_TOKEN": "csapi_..."
      }
    }
  }
}
```

Pass `"--allow-deck-writes"` in `args` (and use a token with **Allow Deck Edits** enabled) if you also want the assistant to create, update, or rename decks. It can never delete decks, modify your card collection, or call admin routes.
