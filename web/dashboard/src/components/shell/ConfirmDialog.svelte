<script lang="ts">
  import { tick } from 'svelte';
  import { confirmState } from '../../lib/confirm.svelte.ts';

  let boxEl = $state<HTMLDivElement | null>(null);
  let returnFocus: HTMLElement | null = null;

  $effect(() => {
    if (confirmState.open) {
      returnFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      tick().then(() => {
        // Destructive dialogs open on the safe action, not on the red button.
        const prefer = confirmState.tone === 'danger' ? '.ui-btn-ghost' : '.ui-btn-primary';
        const target =
          boxEl?.querySelector<HTMLElement>(prefer) ??
          boxEl?.querySelector<HTMLElement>('button');
        target?.focus();
      });
    } else if (returnFocus) {
      const el = returnFocus;
      returnFocus = null;
      if (document.contains(el)) el.focus();
    }
  });

  $effect(() => {
    if (!confirmState.open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') confirmState.set(false);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });
</script>

{#if confirmState.open}
  <div
    class="confirm-overlay flex"
    role="presentation"
    tabindex="-1"
    onclick={(e) => { if (e.target === e.currentTarget) confirmState.set(false); }}
  >
    <div
      class="confirm-box"
      role="dialog"
      aria-modal="true"
      aria-labelledby="confirmTitle"
      aria-describedby="confirmMsg"
      tabindex="-1"
      bind:this={boxEl}
    >
      <div class="confirm-head">
        <span class="confirm-icon" data-tone={confirmState.tone} aria-hidden="true">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">
            <path d="M12 9v4m0 4h.01" />
            <path d="M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0Z" />
          </svg>
        </span>
        <h2 id="confirmTitle" class="confirm-title">{confirmState.title}</h2>
      </div>
      <p class="confirm-msg" id="confirmMsg">{confirmState.message}</p>
      <div class="confirm-actions">
        <button type="button" class="ui-btn ui-btn-ghost" onclick={() => confirmState.set(false)}>Cancel</button>
        <button type="button" class={confirmState.tone === 'danger' ? 'ui-btn ui-btn-danger-fill' : 'ui-btn ui-btn-primary'} onclick={() => confirmState.set(true)}>{confirmState.okLabel}</button>
      </div>
    </div>
  </div>
{/if}
