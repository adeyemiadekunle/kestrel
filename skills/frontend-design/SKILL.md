---
name: frontend-design
description: Design or restyle a web page, app screen or component so that it looks made for its subject instead of generic, and is easy to use
tags: [design, ui, ux, css, page, website, frontend, styling]
---
# Frontend design

What the user asked for always comes first, also when it is a look that is named below as overused. In a project that has a design, use its colors, fonts, spacing and components, and add nothing that looks foreign.

1. **Know what it is for.** Name the subject, who uses it, and the one thing the page has to do. Look at the project for this; if it is not clear, choose something concrete and say so. Use real content, not filler.
2. **Plan before you write code**, in a few lines:
   - **Color:** 4 to 6 values, and what each is for
   - **Type:** one or two typefaces, and a clear scale of sizes
   - **Layout:** how the parts are arranged, and what is seen first
   - **One thing to remember:** the single bold idea. Everything around it stays quiet.
3. **Check the plan against what is always done.** If it would fit any other product just as well, change it. Signs of a generic page:
   - A cream background with a serif headline and a clay accent, or near-black with one bright accent
   - Purple gradients, and everything cut into the same rounded cards with the same soft shadow
   - Small labels in capitals above each heading, numbers such as 01 / 02 / 03 where nothing is in order, and arrows after every link
   - One word of the headline in italics or another color
   - Everything fades in on scroll, and every card moves under the pointer
4. **Build it** with what the project uses. Lines of text stay under about 80 characters. Use movement only to show what changed after somebody did something, or once for emphasis. Keep CSS selectors from cancelling each other out.
5. **Write the words as part of the design.** Use the words of the user, not of the code. A button says what happens: "Save changes", not "Submit". An error says what went wrong and what to do now. An empty screen says how to start.
6. **Make it work for everybody:**
   - Narrow phones and wide screens, with no scrolling sideways
   - Keyboard alone, with a visible focus, and labels on every field and icon button
   - Enough contrast, in the dark theme too if there is one
   - `prefers-reduced-motion`, long names, no data, loading and errors
7. **Look at it.** With the `browser` tool, if you have it, take a picture at the width of a phone and of a computer, click through it, and read the errors. Then take away one thing that does nothing for the page. Without the tool, say that you have not seen it.

Finish by saying in a few lines what you chose and why.
