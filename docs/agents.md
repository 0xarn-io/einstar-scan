# Using the scanner with AI agents

An AI agent such as Claude Code can run the scanner program for you: start and pause a scan while you hold
the scanner, tell you what is missing, then refine, clean up, measure and save the model. It uses the same
commands as the buttons, and you see everything it does in the live view.

## Connect Claude Code

Start the live view as usual. Then, once, in PowerShell in the folder of this repository:

```powershell
claude mcp add --scope user einstar -- "$PWD/target/release/einstar-probe.exe" --mcp
```

From the next session on, Claude Code has the scanner's tools. Say for example "Scan the thing on my table
with me", or "Open the last scan, hide the table and save it as STL".

To take it out again: `claude mcp remove --scope user einstar`.

## Connect other agents

In the lines below, put the folder of this repository in place of `C:/path/to/einstar-scan`.

Most take these lines in their settings file for MCP servers (Claude Desktop, Cursor and others):

```json
{
  "mcpServers": {
    "einstar": {
      "command": "C:/path/to/einstar-scan/target/release/einstar-probe.exe",
      "args": ["--mcp"]
    }
  }
}
```

Codex, in `~/.codex/config.toml`:

```toml
[mcp_servers.einstar]
command = 'C:/path/to/einstar-scan/target/release/einstar-probe.exe'
args = ["--mcp"]
```

Agents that connect by address can use `http://127.0.0.1:8317/mcp` while the live view runs. That way they can
switch the lights on only while the program's window is open, or its page in a browser.

## Without the live view

For saved scans only, no live view is needed. Add these words after `--mcp`:

```
--headless --scans C:/path/to/einstar-scan/scans
```

## Good to know

- **Lights.** An agent has to confirm before it switches lights on, and it is told to warn you first. The
  lights go off when the agent leaves, or 5 minutes after it last did anything, unless the
  window or page is open.
- **Your scans.** An agent cannot delete a scan. Refining and taking back frames change a saved scan; an
  agent has to confirm that too, as well as undoing all cuts at once, and is told to work on a copy.
- **Files.** An agent can save files anywhere on this computer's drives, but only models (PLY, STL, OBJ, ASC, GLB, 3MF, and the material and picture of an OBJ with photos),
  sheets of tags (PDF, SVG) and new EXStar projects. It has to confirm before it replaces a file; an EXStar
  project never replaces anything. Pictures it takes from the shell never replace one.
- **The scanner itself.** Nothing an agent can call changes the scanner's calibration, firmware or memory.
  An agent can check the calibration and make a better one, which is kept on this computer; it has to confirm
  before that one is used, and the scanner's own is always there to go back to.
- While an agent is connected, Windows does not let the program file be replaced. Close the agent before
  installing a new version.

Skill files that explain scanning to agents are in `skills/einstar-scanning`. The program hands them out
itself; agents that read skills from a folder can be given that folder.
