<script lang="ts">
  import { onMount } from 'svelte';
  import { toasts } from '../../lib/ui.svelte.ts';

  const TOAST_META: Record<string, string> = { success: 'Success', error: 'Error', info: 'Notice' };

  let paused = $state(false);

  function dismiss(key: number) {
    const i = toasts.findIndex((t) => t.key === key);
    if (i >= 0) toasts.splice(i, 1);
  }

  function onFocusOut(e: FocusEvent) {
    const host = e.currentTarget as HTMLElement | null;
    if (!host || !host.contains(e.relatedTarget as Node | null)) paused = false;
  }

  // The toast model stores an absolute expiry; this is the only consumer that
  // removes entries once that time passes. Hovering/focusing holds the clock
  // for every visible toast, matching the CSS drain-bar pause.
  onMount(() => {
    let last = Date.now();
    const timer = setInterval(() => {
      const now = Date.now();
      const dt = now - last;
      last = now;
      for (let i = toasts.length - 1; i >= 0; i--) {
        if (paused) {
          toasts[i].expires += dt;
        } else if (toasts[i].expires <= now) {
          toasts.splice(i, 1);
        }
      }
    }, 120);
    return () => clearInterval(timer);
  });
</script>

<div
  class="toast-container"
  role="region"
  aria-label="System notifications"
  onmouseenter={() => (paused = true)}
  onmouseleave={() => (paused = false)}
  onfocusin={() => (paused = true)}
  onfocusout={onFocusOut}
>
  {#each toasts as t (t.key)}
    <div
      class="toast toast-{t.type}"
      role={t.type === 'error' ? 'alert' : 'status'}
      aria-atomic="true"
    >
      <span class="toast-dot" aria-hidden="true"></span>
      <div class="toast-main">
        <div class="toast-head">
          <span class="toast-title">{TOAST_META[t.type] ?? 'Notice'}</span>
        </div>
        <p class="toast-msg">{t.message}</p>
      </div>
      <button
        type="button"
        class="toast-close"
        onclick={() => dismiss(t.key)}
        aria-label="Close notification"
        title="Close"
      >
        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
          <path d="M18 6 6 18M6 6l12 12" />
        </svg>
      </button>
      <span
        class="toast-bar draining"
        style={`--toast-life: ${Math.max(600, t.expires - Date.now())}ms`}
        aria-hidden="true"
      ></span>
    </div>
  {/each}
</div>
