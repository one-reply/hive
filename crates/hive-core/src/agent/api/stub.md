---
name: hive-agents
description: Work with other coding agents in Hive terminal panes - list them, start helpers, exchange messages, run commands. Use only when the HIVE_SOCKET environment variable is set or Hive MCP tools are available; outside Hive this skill does not apply.
---
<!-- hive-skill-stub: written by Hive (Settings > Agents or `hive skill install`), which updates and removes it. Copy it under another name to keep your own edits. -->

# Hive agents

You may be running in a terminal pane of Hive, a desktop app for coding agents. Check first:

- If Hive MCP tools (`list`, `start`, `send`, …) are available, use them.
- Otherwise, if `HIVE_SOCKET` is set in your shell, run `"$HIVE_BIN" --skill` (or
  `hive --skill`) and follow what it prints: it explains `hive agent list`, `start`, `send`,
  `wait`, `read`, `run` and `close` for this version of Hive.
- If neither is true, you are not in Hive: ignore this skill.
