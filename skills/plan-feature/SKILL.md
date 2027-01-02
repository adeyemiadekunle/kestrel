---
name: plan-feature
description: Plan a new feature before building it, when it touches several parts of a project, could be built in more than one way, or the request leaves important things open
tags: [feature, plan, architecture, design, requirements]
---
# Planning a feature

A small, clear change needs none of this: just make it. If the user asked only for a plan, stop after step 4 and change no files.

1. **Say what it is for.** Write in one or two sentences what the user will be able to do afterwards. If you cannot, ask that first.
2. **Learn how the project does it.** Find the feature that is most like this one and follow it from the screen, command or request down to the data. Read its tests too. Note the files, names and helpers to reuse, and the rules in `AGENTS.md`. In a large project, `subagent` can look at separate parts at the same time; read the important files it names yourself.
3. **Ask what the code cannot tell you**, with `ask_user` if you have it. Ask everything at once, at most about four questions, each with the answer you suggest. Ask only if the answer changes what you build, such as:
   - What belongs to it, and what does not
   - What happens to existing data, settings and users
   - Who may use it, and what they see when it fails

   Decide the rest yourself and say what you assumed.
4. **Propose one way to build it:**
   - How it works, and why this way. Name another way only if it is a real alternative, and what it would cost.
   - Each file to add or change, and what changes there
   - Data formats, public functions or settings that will be hard to change later
   - What could go wrong, and how it will be tested

   Prefer the smallest change that fits how the project is built. Add no layer, option or library for needs that nobody has yet.
5. **Wait for the user's yes** if you asked something, or if the plan changes stored data or something that others depend on. If they already told you to go ahead, show the plan briefly and continue.
6. **Build it in steps that each work.** Keep them with `task_plan`. Start with the thinnest version that runs from end to end, then add the rest. Test after each step. If something shows that the plan is wrong, stop and say so instead of building around it.
7. **Check it** as a user would, including what happens when it fails. Run the project's tests and read the whole diff once.

Finish by saying what works now, what you assumed, and what you left out.
