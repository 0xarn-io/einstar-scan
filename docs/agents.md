# Using the scanner with AI agents

An AI agent such as Claude Code can run the scanner program for you: start and pause a scan while you hold
the scanner, tell you what is missing, then refine, clean up, repair, measure and save the model, compare it with
the file it was made from, and turn your view to what it means. It uses the same
commands as the buttons, and you see everything it does in the live view.

There are two ways: the assistant in the program's window, or an agent outside that you connect to it.

## The assistant in the window

The program looks for agents on this computer and talks to the one you choose, under the sign-in that agent
already has. Claude Code needs a small helper beside it, once:

```powershell
npm install -g @agentclientprotocol/claude-agent-acp
```

If it is not signed in, the panel shows the command for that. Codex, Google Antigravity, OpenCode, Grok,
GitHub Copilot, Qwen Code, goose and Mistral Vibe can be chosen, too, as well as any other program that speaks the
Agent Client Protocol. So far only Claude Code was tried here.

**With an API key instead.** Choose "Claude with an API key" and enter a key from the
[Claude Console](https://platform.claude.com). No other program is needed. Anthropic bills the key for what is used, apart
from any Claude subscription. Claude Opus 5.6 is used unless you choose another model; Anthropic keeps what is sent to that
model for 30 days. The key is kept in the Windows Credential Manager, is never shown again, is sent to
Anthropic only, and can be removed in the same place. Programs that run under your Windows account could read it
there, and so could an agent with tools of its own.

How much it may do without asking is your choice:

| | Runs at once | Asks you first |
|---|---|---|
| Ask first | Looking, measuring, stopping | Changes and files (each kind can be allowed for good), lights, replacing |
| Make edits (to begin with) | Also settings, cuts and meshes | Files (can be allowed for good), lights, replacing |
| Do everything | Everything else, also lights, files and replacing | Only deleting scans and projects, and letting others on the network send places |

**Do everything** lets the agent switch the scanner's bright and infrared lights on, and overwrite, export and replace,
without asking you. It asks only before it deletes a scan or a project, or lets others on the network
[send places](addon.md). Use it only with an agent you trust. What follows holds for every choice:

- **Stop** ends at once what it is doing. Lights it switched on for that message go off, and what was scanned is kept.
- Lights it switched on go off when nothing has happened for 5 minutes, also while the window is open.
- A question nobody answers within 4 minutes counts as no.
- **Its own tools.** Claude Code and Claude with an API key get none here: no files, no shell, no web, no other connections of yours. Other
  agents keep theirs, which follow their own settings and not the table above; they could also reach the
  scanner without asking here. The panel says so for each.
- **Describing a part.** Ask the Assistant, in the question before a pack, sends a picture of the scan as you see it, its
  sizes and what you wrote. The agent answers in words alone: for that message every command is declined.
- **What goes where.** The conversation, the pictures it takes and the names of your scans go to the agent you
  chose, under your own account or key, and nowhere else. An agent may keep conversations itself, as it does elsewhere.

## Scanning, Processing, Inspection

The window has three workspaces. An agent sees which one is open, and can switch so that you see what it talks about. Its
commands work in each. Pictures and measures are of what is shown. While scanning is on, only Scanning can be open.
Opening one of the other two switches the lights off.

## Connect Claude Code from outside

Start the program as usual. Then, once, open PowerShell in the folder that `einstar-probe.exe` is in (`target/release`
if you built it yourself):

```powershell
claude mcp add --scope user einstar -- "$PWD/einstar-probe.exe" --mcp
```

From the next session on, Claude Code has the scanner's tools. Say for example "Scan the thing on my table
with me", or "Open the last scan, hide the table and save it as STL".

To take it out again: `claude mcp remove --scope user einstar`.

## Connect other agents from outside

In the lines below, put the folder that `einstar-probe.exe` is in, in place of `C:/path/to/einstar-scan`.

Most take these lines in their settings file for MCP servers (Claude Desktop, Cursor and others):

```json
{
  "mcpServers": {
    "einstar": {
      "command": "C:/path/to/einstar-scan/einstar-probe.exe",
      "args": ["--mcp"]
    }
  }
}
```

Codex, in `~/.codex/config.toml`:

```toml
[mcp_servers.einstar]
command = 'C:/path/to/einstar-scan/einstar-probe.exe'
args = ["--mcp"]
```

Agents that connect by address can use `http://127.0.0.1:8317/mcp` while the program runs. That way they can
switch the lights on only while the program's window is open, or its page in a browser.

## Without the window

For saved scans only, the program need not be open. Add these words after `--mcp`, with the folder your scans are in:

```
--headless --scans C:/path/to/einstar-scan/scans
```

## Good to know

- **Lights.** An agent has to confirm before it switches lights on, and it is told to warn you first. The
  lights go off when the agent leaves, or 5 minutes after it last did anything, unless the
  window or page is open.
- **Your scans.** An agent can delete scans and projects, but the assistant always asks you first, and an agent from outside
  has to confirm. They go to the Recycle Bin, and you can bring them back from there. Refining and taking back frames change a saved scan; an
  agent has to confirm that too, as well as undoing all cuts at once, and is told to work on a copy.
- **Files.** An agent can save files anywhere on this computer's drives, but only models (PLY, STL, OBJ, ASC, GLB, 3MF, and the material and picture of an OBJ with photos),
  sheets of tags (PDF, SVG), the calibration sheet and comparisons with a reference (PDF), outlines (DXF), tables of dimensions (CSV), project files, new EXStar projects and packs for other agents (a folder and a ZIP in `exports`, with photos cropped to the object unless you choose none). It has to confirm before it replaces a file; an EXStar
  project never replaces anything. Pictures it takes from the shell never replace one.
- **The scanner itself.** Nothing an agent can call changes the scanner's calibration, firmware or memory.
  An agent can check the calibration and make a better one, which is kept on this computer; it has to confirm
  before that one is used, and the scanner's own is always there to go back to.
- While an agent is connected, Windows does not let the program file be replaced. Close the agent before
  installing a new version.

Skill files that explain scanning to agents are in `skills/einstar-scanning` of the source code. The program hands them out
itself; agents that read skills from a folder can be given that folder.
