<script lang="ts">
  import { tick } from 'svelte';
  import { dash, statsState } from '../../lib/dash.svelte.ts';
  import { copyText, drawerFocus, showToast } from '../../lib/ui.svelte.ts';
  import { openPalette } from '../../lib/palette.svelte.ts';

  let asideEl = $state<HTMLElement | null>(null);

  // Three labelled groups over the same eleven destinations: the tab ids the
  // router switches on never change, only how the rail reads.
  const GROUPS: { key: string; label: string; items: { tab: string; label: string; icon: string }[] }[] = [
    {
      key: 'operate',
      label: 'Operate',
      items: [
        {
          tab: 'home',
          label: 'Overview',
          icon: '<rect x="3" y="3" width="7" height="7" rx="1.5" /><rect x="14" y="3" width="7" height="7" rx="1.5" /><rect x="14" y="14" width="7" height="7" rx="1.5" /><rect x="3" y="14" width="7" height="7" rx="1.5" />',
        },
        {
          tab: 'providers',
          label: 'Providers',
          icon: '<rect x="2" y="3" width="20" height="7" rx="2" /><rect x="2" y="14" width="20" height="7" rx="2" /><path d="M6 6.5h.01M6 17.5h.01" />',
        },
        {
          tab: 'fetching',
          label: 'Models',
          icon: '<path d="M12 3v12" /><path d="m7 10 5 5 5-5" /><path d="M5 21h14" />',
        },
        {
          tab: 'proxies',
          label: 'Proxies',
          icon: '<circle cx="6" cy="19" r="3" /><path d="M9 19h8.5a3.5 3.5 0 0 0 0-7h-11a3.5 3.5 0 0 1 0-7H15" /><circle cx="18" cy="5" r="3" />',
        },
      ],
    },
    {
      key: 'serve',
      label: 'Serve',
      items: [
        {
          tab: 'apikeys',
          label: 'API Keys',
          icon: '<rect x="3" y="11" width="18" height="11" rx="2" /><path d="M7 11V7a5 5 0 0 1 10 0v4" />',
        },
        {
          tab: 'prices',
          label: 'Prices',
          icon: '<circle cx="12" cy="12" r="9" /><path d="M12 7v10" /><path d="M15 9.5c-.6-1-1.7-1.5-3-1.5-1.7 0-3 .8-3 2s1.3 1.7 3 2 3 .9 3 2-1.3 2-3 2c-1.3 0-2.4-.5-3-1.5" />',
        },
        {
          tab: 'playground',
          label: 'Playground',
          icon: '<path d="M10 2v7.3" /><path d="M14 9.3V2" /><path d="M8.5 2h7" /><path d="M14 9.3a6.5 6.5 0 1 1-4 0" /><path d="M5.52 16h12.96" />',
        },
      ],
    },
    {
      key: 'configure',
      label: 'Configure',
      items: [
        {
          tab: 'prompt',
          label: 'Prompt',
          icon: '<path d="M4 7V5a2 2 0 0 1 2-2h4" /><path d="M14 3h4a2 2 0 0 1 2 2v2" /><path d="M4 17v2a2 2 0 0 0 2 2h4" /><path d="M14 21h4a2 2 0 0 0 2-2v-2" /><path d="M12 8v8" /><path d="m8 12 4 4 4-4" />',
        },
        {
          tab: 'footer',
          label: 'Footer',
          icon: '<path d="M4 6h16" /><path d="M4 12h16" /><path d="M4 18h10" />',
        },
        {
          tab: 'audit',
          label: 'Audit',
          icon: '<path d="M5 3h14v18H5z" /><path d="M8 8h8M8 12h8M8 16h5" />',
        },
        {
          tab: 'settings',
          label: 'Settings',
          icon: '<circle cx="12" cy="12" r="3" /><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />',
        },
      ],
    },
  ];

  function switchTab(t: string) {
    dash.switchTab(t);
  }
  function copyEndpoint() {
    copyText(dash.baseEndpoint, 'Endpoint');
  }
  function logout() {
    fetch('/api/logout', { method: 'POST', credentials: 'same-origin' })
      .then((r) => {
        // 403 means the session is already gone; anything else is a real failure.
        if (!r.ok && r.status !== 403) throw new Error('logout ' + r.status);
        location.replace('/signin');
      })
      .catch(() => showToast('Still signed in. Try again.', 'error'));
  }

  // The sheet is modal below 768px: Esc closes it and drawerFocus puts the
  // caret back on the trigger. Focus moves inside as soon as it opens.
  $effect(() => {
    if (!dash.bandOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        dash.bandOpen = false;
      }
    };
    window.addEventListener('keydown', onKey);
    tick().then(() => {
      if (!asideEl) return;
      const first = asideEl.querySelector<HTMLElement>(
        'button:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])',
      );
      first?.focus();
    });
    return () => window.removeEventListener('keydown', onKey);
  });

  // Below 768px the rail is a modal sheet: while it is closed its controls
  // stay off-screen, so they must also leave the tab order.
  let sheet = $state(false);
  $effect(() => {
    const mq = window.matchMedia('(max-width: 768px)');
    const sync = () => {
      sheet = mq.matches;
      // A sheet that is open while the window grows past the breakpoint stops
      // being a modal: its dialog role and focus trap must go with it.
      if (!sheet) dash.bandOpen = false;
    };
    sync();
    mq.addEventListener('change', sync);
    return () => mq.removeEventListener('change', sync);
  });
</script>

<div class="rail-backdrop" class:rail-backdrop-on={dash.bandOpen} aria-hidden="true" onclick={() => (dash.bandOpen = false)}></div>
<aside
  id="navRail"
  bind:this={asideEl}
  class="rail shrink-0"
  class:rail-open={dash.bandOpen}
  class:rail-collapsed={dash.bandCollapsed}
  use:drawerFocus={() => dash.bandOpen}
  role={dash.bandOpen ? 'dialog' : undefined}
  aria-modal={dash.bandOpen ? 'true' : undefined}
  aria-label="Main navigation"
  aria-hidden={sheet && !dash.bandOpen}
  inert={sheet && !dash.bandOpen}
>
  <div class="rail-head">
    <span class="rail-brand">
      <img src="/brand-mark.png" width="26" height="26" alt="" aria-hidden="true" decoding="async" />
      <span class="rail-wordmark">RAPROUTER</span>
      <span class="rail-ver">v1.0.0</span>
    </span>
    <button class="rail-close" onclick={() => (dash.bandOpen = false)} aria-label="Close navigation">
      <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12" /></svg>
    </button>
  </div>

  <button
    type="button"
    class="rail-search"
    onclick={openPalette}
    aria-label="Open command palette"
    aria-keyshortcuts="Control+K Meta+K"
    title="Command palette"
  >
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="8" /><path d="m21 21-4.35-4.35" /></svg>
    <span class="rail-search-label">Search</span>
    <kbd class="rail-kbd" aria-hidden="true">⌘K</kbd>
  </button>

  <nav class="rail-nav no-scrollbar" aria-label="Main navigation">
    {#each GROUPS as group (group.key)}
      <div class="rail-group" role="group" aria-labelledby={`rail-group-${group.key}`}>
        <span class="rail-group-label" id={`rail-group-${group.key}`}>{group.label}</span>
        {#each group.items as item (item.tab)}
          <button
            type="button"
            class="rail-item"
            class:is-on={dash.tab === item.tab}
            onclick={() => switchTab(item.tab)}
            aria-current={dash.tab === item.tab ? 'page' : undefined}
            aria-label={item.label}
            title={item.label}
          >
            <span class="rail-ico" aria-hidden="true">
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">{@html item.icon}</svg>
            </span>
            <span class="rail-label">{item.label}</span>
            {#if item.tab === 'home' && statsState.activeUsers.length}
              <span class="rail-count" aria-hidden="true">{statsState.activeUsers.length}</span>
            {/if}
          </button>
        {/each}
      </div>
    {/each}
  </nav>

  <div class="rail-foot">
    <button class="rail-endpoint" onclick={copyEndpoint} aria-label="Copy endpoint to clipboard" title="Copy endpoint to clipboard">
      <span class="rail-kicker">Endpoint</span>
      <span class="rail-url mono-t">{dash.baseEndpoint}</span>
      <svg class="rail-copy" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="8" y="2" width="8" height="4" rx="1" /><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2" /></svg>
    </button>
    <div class="rail-actions">
      <button onclick={() => dash.toggleTheme()} class="rail-action" aria-label="Toggle theme" title="Toggle theme">
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="4" /><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" /></svg>
        <span class="rail-action-label">Theme</span>
      </button>
      <button onclick={logout} class="rail-action" aria-label="Sign out" title="Sign out">
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M18.36 6.64a9 9 0 1 1-12.73 0" /><line x1="12" y1="2" x2="12" y2="12" /></svg>
        <span class="rail-action-label">Sign out</span>
      </button>
    </div>
  </div>
</aside>
