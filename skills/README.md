# Skills for agents that use the scanner

Each folder is one skill in the [Agent Skills](https://agentskills.io) format: a `SKILL.md` with a
name and a description that tell the agent when to load it, and references it reads when needed.
The files are built into the program: the tool `skill_reference` of its MCP server returns them.

| Skill | Loads when the agent |
|---|---|
| [`einstar-scanning`](einstar-scanning/SKILL.md) | scans an object with a person, or judges, refines, cleans up, repairs, measures, compares or saves a scan, or packs one for another agent |

A test (`the_skill_names_the_commands_there_are`) fails when a command is missing in
`references/commands.md` or when a file names a command that is not there.
