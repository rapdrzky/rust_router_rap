export function number(n: number | null | undefined): string {
  return new Intl.NumberFormat('en-US').format(Math.round(n ?? 0));
}
export function ttft(ms: number | null | undefined): string {
  if (ms == null || Number.isNaN(ms)) return '-';
  const v = Number(ms);
  return v < 1000 ? Math.round(v) + ' ms' : (v / 1000).toFixed(1) + 's';
}
export function date(ts: string | null | undefined): string {
  if (!ts) return ts ?? '';
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(ts);
  return m ? `${m[3]}-${m[2]}-${m[1]}` : ts;
}
export function dateTime(ts: string | null | undefined): string {
  if (!ts) return ts ?? '';
  const m = /^(\d{4})-(\d{2})-(\d{2})( +(\S.*))?$/.exec(ts);
  if (!m) return ts;
  const d = `${m[3]}-${m[2]}-${m[1]}`;
  return m[4] ? `${d}, ${m[4].trim()}` : d;
}
/** Micro-USD → USD with six decimals, e.g. 1234 → $0.001234. */
export function usdMicro(micro: number | null | undefined): string {
  if (micro == null || !Number.isFinite(Number(micro))) return '-';
  return '$' + (Number(micro) / 1_000_000).toFixed(6);
}
export function connName(conn: string | null | undefined): string {
  if (!conn) return 'Direct';
  return conn.replace(/^(proxy|relay):/, '');
}
const SLUG_TABS: Record<string, string> = {
  overview: 'home',
  providers: 'providers',
  fetching: 'fetching',
  proxies: 'proxies',
  prices: 'prices',
  'api-keys': 'apikeys',
  prompt: 'prompt',
  footer: 'footer',
  playground: 'playground',
  settings: 'settings',
  audit: 'audit',
  rapiariep: 'home',
  // Legacy Indonesian and old alias paths, kept for bookmarks; the server
  // redirects these to the English slugs above.
  ringkasan: 'home',
  provider: 'providers',
  pengambilan: 'fetching',
  proxy: 'proxies',
  harga: 'prices',
  'kunci-api': 'apikeys',
  pengaturan: 'settings',
  secretrap: 'apikeys',
  secretpi: 'apikeys',
  raplay: 'playground',
  rapsis: 'playground',
};
export function slugToTab(slug: string | null | undefined): string | null {
  if (!slug) return null;
  const clean = slug.replace(/^\/+|\/+$/g, '');
  return SLUG_TABS[clean] ?? null;
}
