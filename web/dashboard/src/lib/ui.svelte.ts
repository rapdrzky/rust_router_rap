// Toast / confirm / clipboard / modal-focus helpers (port of static/js/ui.js).

type ToastType = 'success' | 'error' | 'info';

export interface ToastEntry {
  key: number;
  message: string;
  type: ToastType;
  expires: number;
}

export function modalFocus(node: HTMLElement, getOpen: () => boolean) {
  $effect(() => manageModalFocus(getOpen(), node));
  return { destroy() {} };
}

export function drawerFocus(node: HTMLElement, getOpen: () => boolean) {
  $effect(() => manageDrawerFocus(getOpen(), node));
  return { destroy() {} };
}

const TOAST_MAX = 4;
const TOAST_COOLDOWN = 1500;
const TOAST_META: Record<ToastType, string> = { success: 'Success', error: 'Error', info: 'Notice' };

let toastSeq = 0;
export const toasts = $state<ToastEntry[]>([]);

function toastPrune(now: number) {
  for (let i = toasts.length - 1; i >= 0; i--) {
    if (toasts[i].expires <= now) toasts.splice(i, 1);
  }
}
function toastDismiss(key: number) {
  const i = toasts.findIndex((t) => t.key === key);
  if (i >= 0) toasts.splice(i, 1);
}

export function showToast(message: string, type: ToastType = 'info', duration = 4000) {
  const now = Date.now();
  toastPrune(now);
  const same = toasts.find((t) => t.message === message && t.type === type);
  if (same) {
    same.expires = now + duration;
    return;
  }
  if (toasts.length >= TOAST_MAX) toasts.shift();
  toasts.push({ key: ++toastSeq, message, type, expires: now + duration });
}

export function copyText(text: string, label = 'Nilai') {
  if (!text) return;
  navigator.clipboard
    .writeText(text)
    .then(() => showToast(label + ' copied to clipboard', 'success'))
    .catch(() => showToast('Failed to copy ' + label, 'error'));
}

// modal focus management ------------------------------------------------------
let _modalReturnFocus: HTMLElement | null = null;

function rememberFocus() {
  _modalReturnFocus = document.activeElement as HTMLElement | null;
}
function restoreModalFocus() {
  if (_modalReturnFocus && document.contains(_modalReturnFocus)) {
    try {
      _modalReturnFocus.focus();
    } catch {
      /* ignore */
    }
  }
  _modalReturnFocus = null;
}

function topDialog(): Element | null {
  const open = Array.from(document.querySelectorAll('[role="dialog"][aria-modal="true"]')).filter((d) =>
    d.getClientRects().length > 0,
  );
  if (!open.length) return null;
  const layer = (d: Element) => {
    let n: Element | null = d;
    let z = 0;
    while (n && n !== document.body) {
      const v = parseInt(getComputedStyle(n).zIndex, 10);
      if (!Number.isNaN(v)) z = Math.max(z, v);
      n = n.parentElement;
    }
    return z;
  };
  let top = open[0];
  for (const d of open.slice(1)) {
    if (layer(d) >= layer(top)) top = d;
  }
  return top;
}

function isTopModal(el: Element): boolean {
  const top = topDialog();
  return !top || top.contains(el) || el.contains(top);
}

function trapTab(e: KeyboardEvent) {
  if (e.key !== 'Tab') return;
  const openDialog = topDialog();
  if (!openDialog) return;
  const focusables = openDialog.querySelectorAll(
    'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea, [tabindex]:not([tabindex="-1"])',
  );
  if (!focusables.length) {
    e.preventDefault();
    return;
  }
  const first = focusables[0] as HTMLElement;
  const last = focusables[focusables.length - 1] as HTMLElement;
  if (e.shiftKey && document.activeElement === first) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && document.activeElement === last) {
    e.preventDefault();
    first.focus();
  } else if (!openDialog.contains(document.activeElement)) {
    e.preventDefault();
    first.focus();
  }
}
document.addEventListener('keydown', trapTab);

const _modalOpenState = new WeakMap<Element, boolean>();

export function manageModalFocus(open: boolean, el: Element | null) {
  if (!el) return;
  const wasOpen = _modalOpenState.get(el) || false;
  if (open === wasOpen) return;
  _modalOpenState.set(el, open);
  if (open) {
    rememberFocus();
    const focusFirst = () => {
      const dialog = el.querySelector('[role="dialog"]');
      if (!dialog) return null;
      const target =
        dialog.querySelector(
          'input:not([type="hidden"]):not([disabled]), textarea:not([disabled]), select:not([disabled])',
        ) ||
        dialog.querySelector('button:not([disabled]), [href], [tabindex]:not([tabindex="-1"])');
      if (target) (target as HTMLElement).focus();
      return dialog;
    };
    requestAnimationFrame(() => {
      const dialog = focusFirst();
      if (dialog) {
        requestAnimationFrame(() => {
          if (_modalOpenState.get(el) && !dialog.contains(document.activeElement)) focusFirst();
        });
      }
    });
  } else {
    restoreModalFocus();
  }
}

const _drawerOpenState = new WeakMap<Element, boolean>();
let _drawerReturnFocus: HTMLElement | null = null;

export function manageDrawerFocus(open: boolean, el: Element | null) {
  if (!el) return;
  const wasOpen = _drawerOpenState.get(el) || false;
  if (open === wasOpen) return;
  _drawerOpenState.set(el, open);
  if (open) {
    _drawerReturnFocus = document.activeElement as HTMLElement | null;
  } else if (_drawerReturnFocus && document.contains(_drawerReturnFocus)) {
    try {
      _drawerReturnFocus.focus();
    } catch {
      /* ignore */
    }
    _drawerReturnFocus = null;
  }
}

export { isTopModal };
