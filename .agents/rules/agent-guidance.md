# Agent guidance

Applies to `AGENTS.md`, `.agents/rules/`, `.agents/skills/` and any other instructions written for agents.

## Read the current guides first

Advice changes with each model release, and your training predates the newest models. Before adding, restructuring or auditing guidance, read the pages below that match the change. Fixing a typo, path or command doesn't need them.

| Change | OpenAI | Anthropic |
| --- | --- | --- |
| `AGENTS.md` or a rule | [AGENTS.md](https://learn.chatgpt.com/docs/agent-configuration/agents-md), [Codex best practices](https://learn.chatgpt.com/guides/best-practices) | [Memory and rules](https://code.claude.com/docs/en/memory), [Claude Code best practices](https://code.claude.com/docs/en/best-practices) |
| A skill | [Build skills](https://learn.chatgpt.com/docs/build-skills) | [Skill authoring](https://platform.claude.com/docs/en/agents-and-tools/agent-skills/best-practices) |
| Wording, or an audit for newer models | [Latest model](https://developers.openai.com/api/docs/guides/latest-model) | [Prompting](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices), which links a page for each model |

Agents from both vendors work here, so write guidance that holds for both. If a guide contradicts this file, follow the guide and update this file in the same change. In the pull request, link the guides you used.

## Where guidance goes

- `AGENTS.md` is in context for every task. Keep it to facts an agent needs in most tasks and could not quickly find in the code, plus pointers to the rest.
- `.agents/rules/<topic>.md` holds conventions for one kind of work. No tool loads this directory, so a rule has no effect until `AGENTS.md` says when to read it. Codex uses "rules" for something else, the command policies in `.codex/rules/*.rules`.
- `.agents/skills/<name>/SKILL.md` holds a procedure or the working knowledge for one area. Codex discovers these, but its CLI shows the model only their names by default, and Claude Code does not look in `.agents/`. Give each skill a name that states its task and a row in `AGENTS.md`.
- `references/` inside a skill holds detail that only some uses need. Link each file from `SKILL.md` and say when to read it.

## Writing it

- Add guidance after a real mistake or repeated correction, and only if it changes what an agent does.
- Say each thing in one place and link to it. Remove text that repeats code, docs or another rule.
- State the outcome and the constraint, with the reason when it isn't obvious. Save exact steps for fragile procedures.
- Say when an instruction applies. A blanket "always read" or "always run" costs every task.
- Word it plainly. Capitals and repeated warnings make current models over-apply a rule or stop to ask.
- Point to the file that owns a version, limit or count instead of copying the value.

## Check it

Run the commands you added or changed, and confirm that paths, links and names exist. For a new or restructured rule or skill, give a fresh agent a realistic task and see whether it reads the right files. Don't write tests for the wording, as [testing.md](testing.md) explains.
