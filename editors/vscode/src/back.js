"use strict";

/**
 * Finds the message of Kestrel for one in the chat. The chat can show more, such as commands, and
 * Kestrel can know less, as of what it has summarized. The same words can be there twice, so only a
 * message that is the same counted from both sides is certain.
 */

/**
 * Its number, where 1 is the last one, or undefined if it cannot be told. `messages` are those that
 * Kestrel can go back to, the last one first.
 */
function numberOf(items, item, messages) {
  const shown = items.filter(({ kind }) => kind === "user");
  const at = pair([...shown].reverse(), messages)?.indexOf(item) ?? -1;
  const fromStart = pair(shown, [...messages].reverse());
  return at >= 0 && fromStart?.[messages.length - 1 - at] === item ? at + 1 : undefined;
}

/** The first item in the chat for each message, in this order, or undefined if one has none. */
function pair(shown, messages) {
  let next = 0;
  const pairs = [];
  for (const { text } of messages) {
    while (next < shown.length && !isSame(shown[next], text)) next++;
    if (next === shown.length) return undefined;
    pairs.push(shown[next++]);
  }
  return pairs;
}

/** What was added to a message, such as the name of a file, is a part of its text for Kestrel. */
function isSame({ text, attached = [] }, known) {
  const own = text.trim();
  return own === known || (attached.length > 0 && known.startsWith(own));
}

module.exports = { numberOf };
