<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import { dash, providersState, statsState, loadProviders, loadApiKeys, loadProxies, refreshAllModels } from './lib/dash.svelte.ts';
  import { request, unwrap } from './lib/api.ts';
  import { showToast } from './lib/ui.svelte.ts';
  import type { UsageRow } from './lib/types.ts';
  import { openPalette } from './lib/palette.svelte.ts';
  import Topbar from './components/shell/Topbar.svelte';
  import Sidebar from './components/shell/Sidebar.svelte';
  import Palette from './components/shell/Palette.svelte';
  import ToastHost from './components/shell/ToastHost.svelte';
  import ConfirmDialog from './components/shell/ConfirmDialog.svelte';
  import LoadOverlay from './components/shell/LoadOverlay.svelte';
  import NotificationPanel from './components/shell/NotificationPanel.svelte';
  import { connectNotifications, disconnectNotifications, loadNotifications } from './lib/notifications.svelte.ts';
  import HomeTab from './components/tabs/HomeTab.svelte';
  import ProvidersTab from './components/tabs/ProvidersTab.svelte';
  import FetchingTab from './components/tabs/FetchingTab.svelte';
  import ApiKeysTab from './components/tabs/ApiKeysTab.svelte';
  import ProxiesTab from './components/tabs/ProxiesTab.svelte';
  import PricesTab from './components/tabs/PricesTab.svelte';
  import PlaygroundTab from './components/tabs/PlaygroundTab.svelte';
  import PromptTab from './components/tabs/PromptTab.svelte';
  import FooterTab from './components/tabs/FooterTab.svelte';
  import SettingsTab from './components/tabs/SettingsTab.svelte';
  import AuditTab from './components/tabs/AuditTab.svelte';

  const TAB_LABELS: Record<string, string> = {
    home: 'Overview',
    providers: 'Providers',
    fetching: 'Fetching',
    proxies: 'Proxies',
    prices: 'Prices',
    apikeys: 'API Keys',
    prompt: 'Prompt',
    footer: 'Footer',
    playground: 'Playground',
    settings: 'Settings',
    audit: 'Audit',
  };

  let usageEs: EventSource | null = null;
  let usageWatchdog: ReturnType<typeof setInterval> | null = null;
  let pollIntervals: ReturnType<typeof setInterval>[] = [];
  const FLOW_SETTLE_MS = 600;
  const FLOW_FADE_MS = 240;

  function syncTitle() {
    document.title = (TAB_LABELS[dash.tab] || 'Rap Router') + ' | Rap Router';
  }
  function setLoadProgress(pct: number) {
    const v = Math.min(100, Math.max(1, Math.round(pct)));
    dash.loadProgress = v;
    const ring = document.getElementById('loadRing');
    const label = document.getElementById('loadRingPct');
    if (ring) {
      ring.style.setProperty('--pct', String(v));
      ring.setAttribute('aria-valuenow', String(v));
    }
    if (label) label.textContent = v + '%';
  }
  function pausePolling() {
    pollIntervals.forEach(clearInterval);
    pollIntervals = [];
  }
  function resumePolling() {
    if (pollIntervals.length > 0) return;
    pollIntervals.push(setInterval(() => loadActiveUsers(), 5000));
    pollIntervals.push(setInterval(() => loadApiKeys(), 10000));
    pollIntervals.push(setInterval(() => loadProviders(), 10000));
    pollIntervals.push(setInterval(() => refreshAllModels(), 30000));
  }

  async function loadActiveUsers() {
    try {
      const d = unwrap(await request('/api/active'));
      applyActiveUsers(Array.isArray(d) ? d : []);
    } catch {
      /* ignore */
    }
  }
  let activeEpoch = 0;
  function applyActiveUsers(rows: unknown[]) {
    const live = Array.isArray(rows) ? rows : [];
    if (live.length) {
      activeEpoch += 1;
      statsState.activeUsers.splice(0, statsState.activeUsers.length, ...(live as { client_name: string; count: number }[]));
    } else if (statsState.activeUsers.length) {
      const epoch = ++activeEpoch;
      setTimeout(() => {
        if (epoch !== activeEpoch || !statsState.activeUsers.length) return;
        setTimeout(() => {
          if (epoch !== activeEpoch) return;
          statsState.activeUsers.splice(0, statsState.activeUsers.length);
        }, FLOW_FADE_MS);
      }, FLOW_SETTLE_MS - FLOW_FADE_MS);
    }
  }
  function startUsageStream() {
    if (usageEs) {
      usageEs.close();
      usageEs = null;
    }
    if (usageWatchdog) {
      clearInterval(usageWatchdog);
      usageWatchdog = null;
    }
    let url = '/api/usages/stream?period=' + statsState.dashPeriod;
    if (statsState.dashPeriod === 'custom') {
      if (!statsState.rangeFrom || !statsState.rangeTo) return;
      url += '&from=' + statsState.rangeFrom + '&to=' + statsState.rangeTo;
    }
    const es = new EventSource(url);
    usageEs = es;
    es.onopen = () => (statsState.sseOpen = true);
    es.onerror = () => {
      if (es.readyState === EventSource.CLOSED) {
        statsState.sseOpen = false;
        statsState.statsLoading = false;
        statsState.statsError = 'Stats stream unavailable';
      }
    };
    usageWatchdog = setInterval(() => {
      if (usageEs && usageEs.readyState === 2) startUsageStream();
    }, 5000);
    es.addEventListener('stats', (ev) => {
      try {
        const d = JSON.parse((ev as MessageEvent).data);
        statsState.periodStats = {
          requests: d.requests ?? 0,
          input_tokens: d.input_tokens ?? 0,
          output_tokens: d.output_tokens ?? 0,
          cached_tokens: d.cached_tokens ?? 0,
          cost_micro_usd: d.cost_micro_usd ?? 0,
          avg_latency_ms: d.avg_latency_ms ?? 0,
          success: d.success ?? 0,
          latency_p50_ms: d.latency_p50_ms ?? undefined,
          latency_p95_ms: d.latency_p95_ms ?? undefined,
          failed: d.failed ?? undefined,
          aborted: d.aborted ?? undefined,
        };
        statsState.statsLoading = false;
        statsState.statsError = '';
      } catch {
        statsState.statsError = 'Failed to load stats';
      }
    });
    es.addEventListener('active', (ev) => {
      try {
        const rows = JSON.parse((ev as MessageEvent).data);
        if (Array.isArray(rows)) applyActiveUsers(rows);
      } catch {
        /* ignore */
      }
    });
    es.addEventListener('usage', (ev) => {
      try {
        const row = JSON.parse((ev as MessageEvent).data);
        if (!statsState.recentUsages.some((r) => r.id === row.id)) {
          statsState.recentUsages.unshift(row);
          if (statsState.recentUsages.length > 5) statsState.recentUsages.pop();
        }
      } catch {
        /* ignore */
      }
    });
    es.addEventListener('board', (ev) => {
      try {
        const d = JSON.parse((ev as MessageEvent).data);
        dash.queueBoardReload(d.kind);
      } catch {
        /* ignore */
      }
    });
    es.addEventListener('health', (ev) => {
      try {
        const map: Record<string, unknown> = {};
        const d = JSON.parse((ev as MessageEvent).data);
        for (const h of (d.data || [])) map[h.id || h.name] = h;
        providersState.providerHealth = map;
      } catch {
        /* ignore */
      }
    });
  }
  function stopUsageStream() {
    statsState.sseOpen = false;
    if (usageWatchdog) {
      clearInterval(usageWatchdog);
      usageWatchdog = null;
    }
    if (usageEs) {
      usageEs.close();
      usageEs = null;
    }
  }
  async function loadRecentUsages() {
    try {
      const d = unwrap(await request('/api/usages'));
      const rows = (Array.isArray(d) ? d : []) as UsageRow[];
      statsState.recentUsages = rows.slice(0, 5);
    } catch {
      /* ignore */
    }
  }

  function scrubTokenFromUrl() {
    try {
      history.replaceState(null, '', location.pathname);
    } catch {
      /* ignore */
    }
  }
  function handleToken() {
    const m = /#token=([^&]+)/.exec(location.hash);
    if (!m) return;
    const token = decodeURIComponent(m[1]);
    request('/api/session', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ token }),
      credentials: 'same-origin',
    })
      .then(() => {
        scrubTokenFromUrl();
        location.reload();
      })
      .catch(() => {
        scrubTokenFromUrl();
        showToast('Session token rejected or expired.', 'error', 8000);
      });
  }

  function onGlobalKey(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    if (mod && e.key === 'k') {
      e.preventDefault();
      openPalette();
    }
  }

  // Satu pemilik stream: setiap perubahan periode/rentang membuka ulang SSE.
  $effect(() => {
    const period = statsState.dashPeriod;
    const from = statsState.rangeFrom;
    const to = statsState.rangeTo;
    void statsState.streamTick;
    statsState.statsLoading = period !== 'custom' || (!!from && !!to);
    statsState.statsError = '';
    startUsageStream();
  });

  onMount(() => {
    handleToken();
    window.addEventListener('keydown', onGlobalKey);
    if (localStorage.getItem('raprouter_band_collapsed') === '1') {
      document.documentElement.classList.add('band-collapsed');
    }
    syncTitle();
    connectNotifications();
    setLoadProgress(1);
    const steps = [
      () => loadProviders(),
      () => loadApiKeys(),
      () => loadProxies(),
      () => loadActiveUsers(),
      () => loadRecentUsages(),
    ];
    (async () => {
      for (let i = 0; i < steps.length; i++) {
        await steps[i]();
        setLoadProgress(1 + (95 * (i + 1)) / steps.length);
      }
      resumePolling();
      const onVis = () => {
        if (document.hidden) {
          pausePolling();
          stopUsageStream();
        } else {
          resumePolling();
          startUsageStream();
          loadActiveUsers();
          void loadNotifications();
        }
      };
      document.addEventListener('visibilitychange', onVis);
      dash.loading.init = false;
      setLoadProgress(100);
      await new Promise((r) => setTimeout(r, 260));
      const overlay = document.getElementById('loadOverlay');
      if (overlay) overlay.style.display = 'none';
    })();
  });

  onDestroy(() => {
    window.removeEventListener('keydown', onGlobalKey);
    pausePolling();
    stopUsageStream();
    disconnectNotifications();
  });
</script>

<div class="dash-app flex flex-1 min-h-0 min-w-0">
  <Sidebar />
  <div class="flex min-h-0 min-w-0 flex-1 flex-col">
    <Topbar />
    <main
      id="main"
      tabindex="-1"
      aria-label="Dashboard content"
      class="flex-1 overflow-y-auto min-w-0 board"
      class:board-fill={dash.tab === 'playground'}
    >
      <div id="board">
        {#if dash.tab === 'home'}<HomeTab />{/if}
        {#if dash.tab === 'providers'}<ProvidersTab />{/if}
        {#if dash.tab === 'fetching'}<FetchingTab />{/if}
        {#if dash.tab === 'apikeys'}<ApiKeysTab />{/if}
        {#if dash.tab === 'proxies'}<ProxiesTab />{/if}
        {#if dash.tab === 'prices'}<PricesTab />{/if}
        {#if dash.tab === 'playground'}<PlaygroundTab />{/if}
        {#if dash.tab === 'prompt'}<PromptTab />{/if}
        {#if dash.tab === 'footer'}<FooterTab />{/if}
        {#if dash.tab === 'settings'}<SettingsTab />{/if}
        {#if dash.tab === 'audit'}<AuditTab />{/if}
      </div>
    </main>
  </div>
</div>

<LoadOverlay />
<Palette />
<NotificationPanel />
<ToastHost />
<ConfirmDialog />
