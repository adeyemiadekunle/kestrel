---
name: writing-docs
description: Write or improve documentation for people, such as a README, a guide, an API reference, a design document or a proposal
tags: [documentation, README, guide, proposal, spec, writing]
---
# Writing documentation

For instructions to coding agents, such as `AGENTS.md`, use the `project-instructions` skill instead.

1. **Know the reader.** Who reads it, what do they know already, and what should they be able to do or decide afterwards? Take it from the project, and ask only if the answer would change the text.
2. **Look at what is there.** Follow the language, tone, format and place of the existing docs. Correct or extend a page instead of adding a second one about the same thing.
3. **Collect the facts from the source:** the code, `--help`, tests, settings and history. Never describe what you have not seen. For a decision or its reasons, ask the user: do not invent them.
4. **Choose the kind of text, and do not mix them:**
   - **README:** what it is, who it is for, how to install it, and the shortest example that works. Link to the rest.
   - **Guide:** one goal, numbered steps, and what the reader should see after each important one
   - **Reference:** complete and in the same form for every entry: what it does, arguments, defaults, errors, an example
   - **Design document or proposal:** the problem, the decision, why, the other ways and why not those, risks, and open questions
5. **Write it:**
   - Start with what most readers came for. Background comes later, or not at all.
   - Short sentences, common words, and one name for each thing. Explain a term when it first appears.
   - Headings that say what is below them, so that a reader can skip
   - Examples that can be copied and run
   - Say what can go wrong where it goes wrong
   - No praise (`powerful`, `seamless`), and nothing that only repeats the heading
6. **Check every claim.** Run the commands and examples if that is safe, and open the links to files. Compare names, options and defaults with the code. Mark what you could not check in your answer, not in the text.
7. **Read it as a newcomer.** List the questions such a reader would have, and answer them from the text alone. For a long or important text, a `subagent` that gets only the text and the questions does this better than you. Fix what it could not answer, and then cut what nobody needed.

Do not change code to fit the docs. If the two disagree, or the code looks wrong, tell the user.
