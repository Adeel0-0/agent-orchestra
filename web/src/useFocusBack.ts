import { useLayoutEffect } from "react";

/** Gives the focus back to where it was before a dialog opened. The browser would do that when
 * a dialog is closed, but ours has left the page by then. */
export function useFocusBack(open: boolean) {
  // Before the effect that shows the dialog, so the focus is still where the user was.
  useLayoutEffect(() => {
    if (!open) return;
    const before = document.activeElement;
    return () => {
      // Whoever has the focus by now keeps it.
      if (document.activeElement !== document.body) return;
      if (before instanceof HTMLElement && before.isConnected)
        before.focus({ preventScroll: true });
    };
  }, [open]);
}
