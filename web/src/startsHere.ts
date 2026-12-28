/** A ref for the control at which a dialog starts. The browser looks for this attribute when it
 * opens one, else it takes the first button, which is the one that closes; and React doesn't
 * write it. */
export const startsHere = (element: HTMLElement | null) =>
  element?.setAttribute("autofocus", "");
