// Command palette state (port of static/js/palette.js).
import { dash } from './dash.svelte.ts';
import { captureFocus, restoreFocus } from './focus';

export interface PaletteRow {
  type: string;
  label: string;
  sub: string;
  run: () => void;
  match: string;
}

export const palette = $state({
  open: false,
  query: '',
  idx: 0,
  rows: [] as PaletteRow[],
});

function navRows(): PaletteRow[] {
  const nav = [
    { label: 'Overview', group: 'Dashboard', tab: 'home' },
    { label: 'Providers', group: 'Gateway', tab: 'providers' },
    { label: 'Fetching', group: 'Gateway', tab: 'fetching' },
    { label: 'Proxy', group: 'Gateway', tab: 'proxies' },
    { label: 'API Keys', group: 'Developer', tab: 'apikeys' },
    { label: 'Playground', group: 'Developer', tab: 'playground' },
    { label: 'Prompt', group: 'Developer', tab: 'prompt' },
    { label: 'Footer', group: 'Developer', tab: 'footer' },
    { label: 'Audit', group: 'System', tab: 'audit' },
    { label: 'Settings', group: 'System', tab: 'settings' },
  ];
  return nav.map((n) => ({
    type: 'nav',
    label: n.label,
    sub: n.group,
    run: () => dash.switchTab(n.tab),
    match: n.label + ' ' + n.group,
  }));
}

function actionRows(): PaletteRow[] {
  const actions: { label: string; run: () => void }[] = [
    { label: dash.bandCollapsed ? 'Open sidebar' : 'Close sidebar', run: () => dash.toggleSidebar() },
    { label: 'Toggle theme', run: () => dash.toggleTheme() },
  ];
  return actions.map((a) => ({ type: 'action', label: a.label, sub: '', run: a.run, match: a.label }));
}

let paletteReturnFocus: HTMLElement | null = null;

export function openPalette() {
  if (!palette.open) paletteReturnFocus = captureFocus();
  palette.open = true;
  palette.query = '';
  palette.idx = 0;
  paletteBuild();
}
export function closePalette() {
  if (!palette.open) return;
  palette.open = false;
  palette.idx = 0;
  restoreFocus(paletteReturnFocus);
  paletteReturnFocus = null;
}
export function paletteBuild() {
  const q = palette.query.trim().toLowerCase();
  const rows = [...navRows(), ...actionRows()];
  const filtered = q ? rows.filter((r) => r.match.toLowerCase().includes(q)) : rows.slice(0, 28);
  palette.rows = filtered;
  if (palette.idx >= filtered.length) palette.idx = filtered.length ? filtered.length - 1 : 0;
  if (palette.idx < 0) palette.idx = 0;
}
export function paletteMove(step: number) {
  const n = palette.rows.length;
  if (!n) return;
  palette.idx = (palette.idx + step + n) % n;
}
export function paletteRun() {
  const row = palette.rows[palette.idx];
  if (!row) return;
  closePalette();
  row.run();
}
