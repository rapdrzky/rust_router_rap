<script lang="ts">
  import {
    notifyState,
    loadNotifications,
    loadMoreNotifications,
    markAllNotificationsRead,
    clearReadNotifications,
    openNotification,
    setDesktopNotifications,
    desktopSupported,
    desktopPermission,
  } from '../../lib/notifications.svelte.ts';
  import { dateTime } from '../../lib/format.ts';

  const KIND_LABEL: Record<string, string> = {
    request: 'Requests',
    security: 'Security',
    limit: 'Limit',
    key: 'Key',
    provider: 'Provider',
    config: 'Config',
    system: 'System',
  };

  let panelEl = $state<HTMLElement | null>(null);

  const visible = $derived(
    notifyState.filter === 'unread'
      ? notifyState.items.filter((row) => !row.read_at)
      : notifyState.items,
  );
  const unreadLoaded = $derived(notifyState.items.filter((row) => !row.read_at).length);
  const canLoadMore = $derived(notifyState.items.length < notifyState.total);
  const desktopHint = $derived(
    !desktopSupported()
      ? 'Requires HTTPS or localhost'
      : desktopPermission() === 'denied'
        ? 'Blocked by browser permission'
        : '',
  );

  function close() {
    notifyState.open = false;
    document.getElementById('notificationTrigger')?.focus();
  }

  $effect(() => {
    if (!notifyState.open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.stopPropagation();
      close();
    };
    const onPointer = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (panelEl?.contains(target)) return;
      if (document.getElementById('notificationTrigger')?.contains(target)) return;
      notifyState.open = false;
    };
    window.addEventListener('keydown', onKey);
    document.addEventListener('pointerdown', onPointer);
    requestAnimationFrame(() => panelEl?.querySelector<HTMLElement>('button')?.focus());
    return () => {
      window.removeEventListener('keydown', onKey);
      document.removeEventListener('pointerdown', onPointer);
    };
  });
</script>

{#if notifyState.open}
  <dialog
    bind:this={panelEl}
    open
    id="notificationPanel"
    class="notif-panel"
    aria-label="Notifications"
    tabindex="-1"
  >
    <header class="notif-head">
      <div class="notif-heading">
        <span class="notif-kicker">Notifications</span>
        <span class="notif-count">
          {notifyState.unread > 0 ? `${notifyState.unread} unread` : 'All read'}
        </span>
      </div>
      <button type="button" class="notif-icon-btn" onclick={close} aria-label="Close notifications" title="Close">
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
          <path d="M18 6 6 18M6 6l12 12" />
        </svg>
      </button>
    </header>

    <div class="notif-toolbar">
      <div class="notif-tabs" role="group" aria-label="Notification filters">
        <button
          type="button"
          class="notif-tab"
          class:is-on={notifyState.filter === 'all'}
          aria-pressed={notifyState.filter === 'all'}
          onclick={() => (notifyState.filter = 'all')}
        >All</button>
        <button
          type="button"
          class="notif-tab"
          class:is-on={notifyState.filter === 'unread'}
          aria-pressed={notifyState.filter === 'unread'}
          onclick={() => (notifyState.filter = 'unread')}
        >Unread{unreadLoaded ? ` (${unreadLoaded})` : ''}</button>
      </div>
      <div class="notif-actions">
        <button
          type="button"
          class="notif-link-btn"
          onclick={() => void markAllNotificationsRead()}
          disabled={notifyState.unread === 0}
        >Mark read</button>
        <button
          type="button"
          class="notif-link-btn"
          onclick={() => void clearReadNotifications()}
          disabled={!notifyState.items.some((row) => row.read_at)}
        >Clear</button>
      </div>
    </div>

    {#if notifyState.error}
      <div class="notif-state" role="alert">
        <p>{notifyState.error}</p>
        <button type="button" class="notif-retry" onclick={() => void loadNotifications()}>Try again</button>
      </div>
    {:else if notifyState.loading && !notifyState.items.length}
      <div class="notif-state" role="status">Loading notifications</div>
    {:else if !visible.length}
      <div class="notif-state">
        <p>{notifyState.filter === 'unread' ? 'No unread notifications.' : 'No notifications yet.'}</p>
        <p class="notif-state-note">New events will appear here in real time.</p>
      </div>
    {:else}
      <ul class="notif-list" aria-label="Notifications">
        {#each visible as row (row.id)}
          <li class="notif-row" class:is-unread={!row.read_at}>
            <button
              type="button"
              class="notif-item sev-{row.severity}"
              onclick={() => openNotification(row)}
              aria-label={`${row.read_at ? '' : 'Unread. '}${row.title}. ${row.body}`}
            >
              <span class="notif-dot" aria-hidden="true"></span>
              <span class="notif-main">
                <span class="notif-row-head">
                  <span class="notif-title">{row.title}</span>
                  <span class="notif-time">{dateTime(row.ts)}</span>
                </span>
                {#if row.body}
                  <span class="notif-body">{row.body}</span>
                {/if}
              </span>
              <span class="notif-kind">{KIND_LABEL[row.kind] ?? row.kind}</span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}

    <footer class="notif-foot">
      {#if canLoadMore}
        <button
          type="button"
          class="notif-more"
          onclick={() => void loadMoreNotifications()}
          disabled={notifyState.loading}
        >{notifyState.loading ? 'Loading' : 'Load more'}</button>
      {/if}
      <label class="notif-toggle" title={desktopHint || 'Show desktop notifications when the tab is inactive'}>
        <input
          type="checkbox"
          checked={notifyState.desktop}
          disabled={!desktopSupported()}
          onchange={(event) => void setDesktopNotifications((event.currentTarget as HTMLInputElement).checked)}
        />
        <span>Desktop notifications</span>
        {#if desktopHint}<span class="notif-toggle-note">{desktopHint}</span>{/if}
      </label>
    </footer>
  </dialog>
{/if}
