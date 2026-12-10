// theme store (formerly static/js/theme.js)
// Dark is the product default, matching the landing page; an explicit
// light/dark choice persists and wins over the default.
const KEY = 'raprouter_theme';
const DEFAULT_THEME = 'dark';
let current: string | null = null;

function stored(): string | null {
  try {
    const v = localStorage.getItem(KEY);
    return v === 'light' || v === 'dark' ? v : null;
  } catch {
    return null;
  }
}
function apply(t: string | null) {
  const resolved = t || DEFAULT_THEME;
  const root = document.documentElement;
  root.dataset.theme = resolved;
  current = resolved;
  root.style.colorScheme = resolved;
  const meta = document.querySelector('meta[name="theme-color"]') as HTMLMetaElement | null;
  if (meta) meta.setAttribute('content', resolved === 'dark' ? meta.dataset.dark || '' : meta.dataset.light || '');
  window.dispatchEvent(new CustomEvent('rr:theme', { detail: resolved }));
}
export const theme = {
  get: () => current || stored() || DEFAULT_THEME,
  set(t: string | null) {
    try {
      if (t) localStorage.setItem(KEY, t);
      else localStorage.removeItem(KEY);
    } catch {
      /* ignore */
    }
    apply(t);
  },
  toggle() {
    const n = theme.get() === 'dark' ? 'light' : 'dark';
    theme.set(n);
    return n;
  },
};
try {
  apply(stored());
} catch {
  /* ignore */
}
