<script lang="ts">
  import { dash, statsState } from '../../lib/dash.svelte.ts';
  import { openPalette } from '../../lib/palette.svelte.ts';
  import { notifyState, toggleNotifications } from '../../lib/notifications.svelte.ts';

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

  const statusTone = $derived(statsState.statsError ? 'danger' : statsState.sseOpen ? 'ok' : 'idle');
  const statusLabel = $derived(statsState.statsError ? 'Disconnected' : statsState.sseOpen ? 'Live' : 'Connecting');
  const tabLabel = $derived(TAB_LABELS[dash.tab] || 'Dashboard');

  // Below 768px the same control opens the sheet instead of collapsing the rail.
  let narrow = $state(false);
  $effect(() => {
    const mq = window.matchMedia('(max-width: 768px)');
    const sync = () => (narrow = mq.matches);
    sync();
    mq.addEventListener('change', sync);
    return () => mq.removeEventListener('change', sync);
  });
  const toggleLabel = $derived(
    dash.bandOpen
      ? 'Close navigation'
      : narrow
        ? 'Open navigation'
        : dash.bandCollapsed
          ? 'Expand navigation'
          : 'Collapse navigation',
  );
</script>

<header class="appbar shrink-0" aria-label="Dashboard top bar">
  <button
    type="button"
    class="appbar-toggle"
    onclick={() => dash.toggleSidebar()}
    aria-expanded={narrow ? dash.bandOpen : !dash.bandCollapsed}
    aria-controls="navRail"
    aria-label={toggleLabel}
    title={toggleLabel}
  >
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="3" y="4" width="18" height="16" rx="2" /><path d="M9 4v16" />
    </svg>
  </button>

  <div class="appbar-heading">
    <span class="appbar-kicker">Console</span>
    <span class="appbar-title" title={tabLabel}>{tabLabel}</span>
  </div>

  <span
    class="ui-status appbar-status ui-status-{statusTone}"
    role="status"
    aria-label={`Stats status: ${statusLabel}`}
  >{statusLabel}</span>

  <span class="appbar-spacer"></span>

  <button
    type="button"
    class="ui-icon-btn appbar-search"
    onclick={openPalette}
    aria-label="Open command palette"
    aria-keyshortcuts="Control+K Meta+K"
    title="Search"
  >
    <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true">
      <circle cx="11" cy="11" r="8" /><path d="m21 21-4.35-4.35" />
    </svg>
  </button>

  <button
    id="notificationTrigger"
    type="button"
    class="ui-icon-btn appbar-notif"
    onclick={toggleNotifications}
    aria-label={notifyState.unread > 0 ? `Notifications, ${notifyState.unread} unread` : 'Notifications'}
    aria-haspopup="dialog"
    aria-expanded={notifyState.open}
    aria-controls="notificationPanel"
    title="Notifications"
  >
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9" />
      <path d="M13.7 21a2 2 0 0 1-3.4 0" />
    </svg>
    {#if notifyState.unread > 0}
      <span class="notif-badge" aria-hidden="true">{notifyState.unread > 99 ? '99+' : notifyState.unread}</span>
    {/if}
  </button>
</header>
