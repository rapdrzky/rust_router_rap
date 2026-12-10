// Central reactive state for the dashboard (port of core.js + dashboard.js merge).
// Svelte 5 runes at module scope → shared across all components.
import { request, unwrap } from './api';
import { theme } from './theme';
import { slugToTab } from './format';
import { showToast } from './ui.svelte.ts';
import type { Provider, ProviderModel, ApiKey, ProxyRow, UsageRow, PeriodStats, ActiveUser, SessionRow } from './types';

export const TAB_SLUGS: Record<string, string> = {
  home: 'overview',
  providers: 'providers',
  fetching: 'fetching',
  proxies: 'proxies',
  prices: 'prices',
  apikeys: 'api-keys',
  prompt: 'prompt',
  footer: 'footer',
  playground: 'playground',
  settings: 'settings',
  audit: 'audit',
};

function storedPreference(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function initialTab(): string {
  const fromPath = slugToTab(location.pathname);
  if (fromPath) return fromPath;
  const saved = storedPreference('raprouter_tab');
  return saved &&
    ['home', 'providers', 'fetching', 'proxies', 'prices', 'apikeys', 'prompt', 'footer', 'playground', 'settings', 'audit'].includes(saved) &&
    storedPreference('raprouter_restore_tab') !== '0'
    ? saved
    : 'home';
}

export const dash = $state({
  pgPickOpen: false,
  calOpen: false,
  providerModalId: null,
  editingProvider: null,
  connectionProviderId: null,
  addingModel: null,
  catalogEdit: null,
  catalogClone: null,
  keyCheckDetail: null,
  revealedKey: null,
  relayCode: null,
  relayForm: { token: '' },
  relayShowToken: false,
  loadProgress: 1,
  baseEndpoint: location.origin + '/v1',
  tab: initialTab(),
  tabFading: false,
  bandOpen: false,
  bandCollapsed: storedPreference('raprouter_band_collapsed') === '1',
  loading: {
    init: true,
    testProvider: null as string | null,
    testAllProviders: false,
    getModels: null as string | null,
    testAllModels: {} as Record<string, boolean>,
    addProviderKey: null as string | null,
    testModel: null as string | null,
    addProvider: false,
    saveEdit: false,
    deleteProvider: null as string | null,
    createApiKey: false,
    deleteApiKey: null as string | null,
    editApiKey: null as string | null,
    toggleApiKey: null as string | null,
    addProxy: false,
    deployRelay: false,
    registerRelay: false,
    relayCode: false,
    bulkAddProxy: false,
    testProxy: null as string | null,
    bulkKeys: null,
  },
  boardPending: {} as Record<string, number>,

  closeAllOverlays() {
    for (const k of Object.keys(this)) {
      if (k.startsWith('show') && (this as Record<string, unknown>)[k] === true) {
        (this as Record<string, unknown>)[k] = false;
      }
    }
    this.pgPickOpen = false;
    this.calOpen = false;
    this.providerModalId = null;
    this.editingProvider = null;
    this.connectionProviderId = null;
    this.addingModel = null;
    this.catalogEdit = null;
    this.catalogClone = null;
    this.keyCheckDetail = null;
    this.revealedKey = null;
    this.relayCode = null;
    this.relayForm = { token: '' };
    this.relayShowToken = false;
    keysState.keyCheckDetail = null;
    keysState.revealedKey = null;
    keysState.showAddApiKey = false;
    providersState.providerModalId = null;
    providersState.editingProvider = null;
    providersState.connectionProviderId = null;
    providersState.showAddProvider = false;
    proxiesState.relayCode = null;
    proxiesState.relayForm = { token: '' };
    proxiesState.relayShowToken = false;
    proxiesState.showAddProxy = false;
  },
  switchTab(t: string) {
    if (this.tab === t || this.tabFading) return;
    this.bandOpen = false;
    this.closeAllOverlays();
    this.tabFading = true;
    const main = document.querySelector('main');
    if (main) {
      (main as HTMLElement).style.transition = 'opacity 130ms ease';
      (main as HTMLElement).style.opacity = '0';
    }
    setTimeout(() => {
      this.tab = t;
      history.replaceState(null, '', '/' + (TAB_SLUGS[t] || 'overview'));
      localStorage.setItem('raprouter_tab', t);
      const titles: Record<string, string> = {
        home: 'Overview', providers: 'Providers', fetching: 'Fetching',
        proxies: 'Proxies', prices: 'Prices', apikeys: 'API Keys', prompt: 'Prompt',
        footer: 'Footer', playground: 'Playground', settings: 'Settings', audit: 'Audit',
      };
      document.title = (titles[t] || 'Rap Router') + ' | Rap Router';
      if (t === 'playground') openPlayground();
      if (main) {
        requestAnimationFrame(() => requestAnimationFrame(() => {
          (main as HTMLElement).style.opacity = '1';
        }));
      }
      if (t === 'home') bumpFlowTick();
      if (t === 'prompt') openPrompt();
      if (t === 'footer') openFooter();
      this.tabFading = false;
    }, 130);
  },
  theme: theme.get(),
  toggleTheme() {
    this.theme = theme.toggle();
    showToast(this.theme === 'dark' ? 'Dark theme' : 'Light theme', 'info');
  },
  toggleSidebar() {
    if (window.innerWidth <= 768) {
      this.bandOpen = !this.bandOpen;
      return;
    }
    this.bandCollapsed = !this.bandCollapsed;
    localStorage.setItem('raprouter_band_collapsed', this.bandCollapsed ? '1' : '0');
    document.documentElement.classList.toggle('band-collapsed', this.bandCollapsed);
    setTimeout(() => bumpFlowTick(), 260);
  },
  queueBoardReload(kind: string) {
    clearTimeout(this.boardPending[kind]);
    this.boardPending[kind] = window.setTimeout(() => {
      delete this.boardPending[kind];
      this.reloadArea(kind);
    }, 200);
  },
  reloadArea(kind: string) {
    switch (kind) {
      case 'providers': loadProviders(); break;
      case 'proxies': loadProxies(); loadProviders(); break;
      case 'keys': loadApiKeys(); break;
      case 'models': refreshAllModels(); break;
      case 'all': loadProviders(); loadApiKeys(); loadProxies(); refreshAllModels(); break;
    }
  },
});

export const providersState = $state({
  providers: [] as Provider[],
  providerHealth: {} as Record<string, unknown>,
  breakers: {} as Record<string, unknown>,
  providerBreakdown: {} as Record<string, unknown>,
  oauthProviders: [] as unknown[],
  oauthDetail: null as unknown,
  providerModels: {} as Record<string, ProviderModel[]>,
  loadingProviders: false,
  providerLoadError: '',
  showAddProvider: false,
  editingProvider: null as Provider | null,
  providerModalId: null as string | number | null,
  connectionProviderId: null as string | number | null,
});

export const keysState = $state({
  apiKeys: [] as ApiKey[],
  keyDefaults: null as unknown,
  keyCheckDetail: null as unknown,
  revealedKey: null as unknown,
  showAddApiKey: false,
});

export const proxiesState = $state({
  proxies: [] as ProxyRow[],
  showAddProxy: false,
  relayCode: null as unknown,
  relayForm: { token: '' },
  relayShowToken: false,
});

export const modelsState = $state({
  allModels: [] as (ProviderModel & { provider_id: string | number; provider_name: string })[],
  catalogEdit: null as unknown,
  catalogClone: null as unknown,
});

export const statsState = $state({
  recentUsages: [] as UsageRow[],
  activeUsers: [] as ActiveUser[],
  dashPeriod: 'daily',
  rangeFrom: '',
  rangeTo: '',
  streamTick: 0,
  sseOpen: false,
  periodStats: { requests: 0, input_tokens: 0, output_tokens: 0, cached_tokens: 0, cost_micro_usd: 0, avg_latency_ms: 0, success: 0 } as PeriodStats,
  statsLoading: true,
  statsError: '',
});

export const playgroundState = $state({
  pgTarget: '',
  pgSystem: '',
  pgMessages: [] as Record<string, any>[],
  pgInput: '',
  pgSending: false,
  pgSessions: [] as SessionRow[],
  pgSessionId: null as string | number | null,
  pgTitle: '',
  pgSessionModel: '',
  pgSessionSystem: '',
  pgSessionBusy: false,
  pgRailOpen: window.matchMedia('(max-width: 900px)').matches ? false : storedPreference('raprouter_pg_rail') !== '0',
  pgShowReasoning: storedPreference('raprouter_pg_reasoning') !== '0',
  pgPickOpen: false,
});

export const calState = $state({
  calOpen: false,
  calApplying: false,
  calView: 'days',
  calMonth: '',
  calAnchor: '',
  calHover: '',
  calFrom: '',
  calTo: '',
  calFromText: '',
  calToText: '',
  calFromBad: false,
  calToBad: false,
});

export const flowState = $state({ flowTick: 0, flowSettling: false });
function bumpFlowTick() {
  flowState.flowTick++;
}

let _openPlayground: (() => void) | null = null;
let _openPrompt: (() => void) | null = null;
let _openFooter: (() => void) | null = null;
export function registerOpeners(o: { playground: () => void; prompt: () => void; footer: () => void }) {
  _openPlayground = o.playground;
  _openPrompt = o.prompt;
  _openFooter = o.footer;
}
function openPlayground() { _openPlayground?.(); }
function openPrompt() { _openPrompt?.(); }
function openFooter() { _openFooter?.(); }

export async function loadProviders() {
  try {
    const d = unwrap(await request('/api/providers'));
    providersState.providers.splice(0, providersState.providers.length, ...(Array.isArray(d) ? (d as Provider[]) : []));
    providersState.providerLoadError = '';
    await Promise.all(providersState.providers.map((p) => loadModels(p.id)));
    await refreshAllModels();
    loadBreakers();
  } catch (e) {
    providersState.providerLoadError = 'Failed to load providers: ' + (e as Error).message;
  }
}
async function loadModels(providerId: string | number) {
  try {
    const d = (await request(`/api/providers/${providerId}/models/list`)) as { data?: unknown };
    providersState.providerModels[providerId] = Array.isArray(d.data) ? (d.data as ProviderModel[]) : [];
  } catch {
    /* ignore */
  }
}
async function loadBreakers() {
  try {
    const d = (await request('/api/providers/breakers')) as { data?: unknown };
    providersState.breakers = (d.data as Record<string, unknown> | undefined) ?? {};
  } catch {
    /* ignore */
  }
}
export async function loadApiKeys() {
  try {
    const PAGE = 500;
    const rows: ApiKey[] = [];
    for (let offset = 0; ; offset += PAGE) {
      const d = unwrap(await request(`/api/keys?limit=${PAGE}&offset=${offset}`));
      const batch = Array.isArray(d) ? (d as ApiKey[]) : [];
      rows.push(...batch);
      if (batch.length < PAGE) break;
    }
    keysState.apiKeys.splice(0, keysState.apiKeys.length, ...rows);
  } catch {
    /* ignore */
  }
}
export async function loadProxies() {
  try {
    const d = unwrap(await request('/api/proxies'));
    proxiesState.proxies.splice(0, proxiesState.proxies.length, ...(Array.isArray(d) ? (d as ProxyRow[]) : []));
  } catch {
    /* ignore */
  }
}
export async function refreshAllModels() {
  const rows: (ProviderModel & { provider_id: string | number; provider_name: string })[] = [];
  for (const p of providersState.providers) {
    const pool = providersState.providerModels[p.id] || [];
    for (const m of pool) {
      rows.push({ provider_id: p.id, provider_name: p.name, ...m });
    }
  }
  modelsState.allModels.splice(0, modelsState.allModels.length, ...rows);
}
export function modelDisplayName(modelId: unknown, providerName: string | undefined): string {
  const mid = String(modelId || '').trim();
  if (!mid) return '-';
  const pname = String(providerName || '').trim();
  let bare = mid;
  if (bare.startsWith('raprouter/')) bare = bare.slice('raprouter/'.length);
  if (pname === 'cache') {
    const slash = bare.indexOf('/');
    if (slash > 0) bare = bare.slice(slash + 1);
  } else if (pname && bare.startsWith(pname + '/')) {
    bare = bare.slice(pname.length + 1);
  }
  const p = providersState.providers.find((x) => x.name === providerName);
  const pools: ProviderModel[][] = [];
  if (p) pools.push(providersState.providerModels[p.id] || []);
  for (const pool of pools) {
    const row = pool.find((m) => m.model_id === bare && m.alias);
    const alias = row?.alias?.trim();
    if (alias) return alias;
  }
  return bare;
}
