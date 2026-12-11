// Focus return helpers for dialogs mounted inside {#if} blocks.
//
// A {#if} block removes the dialog before its focus action can observe
// open=false, so the trigger element must be remembered when the open
// function runs and restored explicitly from every close path.

export function captureFocus(): HTMLElement | null {
  const active = typeof document === 'undefined' ? null : document.activeElement;
  return active instanceof HTMLElement ? active : null;
}

export function restoreFocus(el: HTMLElement | null): void {
  if (!el || !el.isConnected) return;
  try {
    el.focus();
  } catch {
    /* element may no longer be focusable */
  }
}
