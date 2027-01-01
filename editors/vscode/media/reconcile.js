// Updates the children of an element, and leaves those alone that did not change, so that a
// selection, the focus and the place in a long chat stay while a reply comes in.

/** Shown children by key, as `{ key, deps, node }`. */
export function createReconciler(root) {
  let shown = new Map();

  /** `parts` are `{ key, deps, build }`. A part is built again if one of its `deps` changed. */
  return function update(parts) {
    const next = new Map();
    for (const { key, deps, build } of parts) {
      const old = shown.get(key);
      const isSame = old && old.deps.length === deps.length && old.deps.every((dep, n) => dep === deps[n]);
      next.set(key, isSame ? old : { deps, node: build(), was: old?.node });
    }
    for (const [key, { node }] of shown) if (!next.has(key)) node.remove();
    let at = root.firstChild;
    for (const part of next.values()) {
      const { node, was } = part;
      if (was) {
        const place = focusIn(was);
        if (was === at) at = was.nextSibling;
        was.replaceWith(node);
        focusables(node)[place]?.focus({ preventScroll: true });
        delete part.was;
      }
      if (node === at) at = at.nextSibling;
      else if (node.nextSibling !== at || node.parentNode !== root) root.insertBefore(node, at);
    }
    shown = next;
  };
}

const focusables = (node) => [...node.querySelectorAll("button, summary")];

/** Which of its buttons has the focus, or -1. */
function focusIn(node) {
  const active = node.ownerDocument.activeElement;
  return node.contains(active) ? focusables(node).indexOf(active) : -1;
}
