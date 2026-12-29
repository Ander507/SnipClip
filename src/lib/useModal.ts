import { useEffect, type RefObject } from "react";

const FOCUSABLE =
  "a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex='-1'])";

/** The open ones, newest last. Only that one holds the focus. */
const stack: object[] = [];

/** While `open`, Tab stays inside `ref`. Afterwards the focus goes back to where it was. */
export function useModal(ref: RefObject<HTMLElement | null>, open = true) {
  useEffect(() => {
    const root = ref.current;
    if (!open || !root) return;
    const before = document.activeElement;
    const me = {};
    stack.push(me);
    const stops = () =>
      [...root.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
        (el) => el.tabIndex >= 0 && el.getClientRects().length > 0
      );
    if (!root.contains(before)) (stops()[0] ?? root).focus();

    const onKey = (e: KeyboardEvent) => {
      if (stack[stack.length - 1] !== me || e.key !== "Tab" || e.ctrlKey || e.altKey) return;
      const all = stops();
      const at = all.indexOf(document.activeElement as HTMLElement);
      const inside = root.contains(document.activeElement);
      const leaves = e.shiftKey ? at <= 0 : at === all.length - 1;
      if (inside && !leaves) return;
      e.preventDefault();
      (all[e.shiftKey ? all.length - 1 : 0] ?? root).focus();
    };
    document.addEventListener("keydown", onKey, true);
    return () => {
      stack.splice(stack.indexOf(me), 1);
      document.removeEventListener("keydown", onKey, true);
      if (before instanceof HTMLElement && before.isConnected) before.focus();
    };
  }, [ref, open]);
}
