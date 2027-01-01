---
name: project-instructions
description: Check, correct and improve the instructions for coding agents in a project, such as AGENTS.md, CLAUDE.md or KESTREL.md, when they are old, too long or missing something
tags: [AGENTS.md, CLAUDE.md, KESTREL.md, instructions, conventions]
---
# Instructions of a project

Kestrel reads `AGENTS.md` at the start of each session, and one in a subfolder when it opens a file there. Every line costs room in each session, so it has to help. If there is none yet, the user can also run `/init`.

1. **Find them all** with `glob_files`: `**/AGENTS.md`, `**/CLAUDE.md`, `**/KESTREL.md`, `.cursorrules` and `.github/copilot-instructions.md`. Read each completely.
2. **Check every claim** against the project:
   - **Commands:** are they in the manifest, `Makefile` or CI? Run the quick ones that change nothing.
   - **Paths and names:** do they still exist?
   - **Versions and tools:** do they match the manifests?
   - Two files that say different things, or the same thing twice
3. **Look for what is missing**, above all what somebody could not guess from the files:
   - How to build, test, lint and run, and how to run a single test
   - How the parts fit together
   - Conventions that differ from what is usual, with the reason
   - Traps: files that are generated, steps in a fixed order, tests that need something first
   - What had to be found out the hard way, or the user corrected, in this conversation
4. **Look for what should go:** general advice, lists of files, things the code shows by itself, old plans, and rules that a formatter or linter checks anyway. Rules for one folder belong into an `AGENTS.md` there.
5. **Report first:** what is wrong, what is missing and what should go, each with its file and line. If the user asked only for a check, stop here.
6. **Change it with small edits.** Keep the user's own rules and words unless they are wrong; ask before you remove one. Write short, exact lines, with commands that can be copied. Stay under about 80 lines in the top folder.

Write down only what you have checked. Never put passwords, keys or private addresses in these files: they are usually committed.
