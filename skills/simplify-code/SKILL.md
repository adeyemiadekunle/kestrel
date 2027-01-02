---
name: simplify-code
description: Make recently changed code simpler and easier to read without changing what it does, when the user asks to simplify, clean up or tidy code
tags: [simplify, cleanup, refactor, readability, duplicate code]
---
# Simplifying code

The code must do exactly the same afterwards: same results, errors, order of effects, and public names.

1. **Choose what to look at.** Without other instructions, that is only what changed: `git diff HEAD` and new files, or the last commit if there is nothing else. Leave the rest of the project alone.
2. **Run the tests first.** If nothing covers the code, say so, and keep to changes that are clearly safe, or write a test before.
3. **Read how the project does it:** its `AGENTS.md`, and the files nearby. Its style counts, not yours.
4. **Look for, in this order:**
   - Something that exists already: search with `grep_search` for a helper of the project, the standard library or a dependency that does this
   - Code that nothing uses, checks for what cannot happen, and settings that always have the same value
   - The same lines in several places, if they also change for the same reason
   - Deep nesting that an early return would flatten, and conditions nobody can read at once
   - A layer, class or option that is there only for one user
   - Work done again and again, such as a query inside of a loop
   - Names that do not say what something is, and comments that repeat the code
5. **Change one thing at a time**, with small edits, and run the tests after each group.
6. **Stop in time.** Fewer lines are not the goal. Keep code that is long but clear, a helper whose name explains something, and comments that say why. Do not merge what only looks alike.

Something odd may be there for a reason: check `git log -L` or `git blame` before you remove it. If you find a bug, report it; do not fix it in silence, as that changes what the code does.

Finish by saying what is simpler now, what you left alone and why, and which tests ran.
