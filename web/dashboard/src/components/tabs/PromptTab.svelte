<script lang="ts">
  import { onMount } from 'svelte';
  import { request, unwrap } from '../../lib/api';
  import { showToast, modalFocus } from '../../lib/ui.svelte.ts';
  import { captureFocus, restoreFocus } from '../../lib/focus';
  import { showConfirm } from '../../lib/confirm.svelte.ts';
  import { number } from '../../lib/format';

  interface PromptRow {
    id: string;
    name: string;
    content: string;
    enabled?: boolean;
  }

  let prompts = $state<PromptRow[]>([]);
  let promptLoading = $state(false);
  let promptSaving = $state(false);
  let promptError = $state<string | null>(null);
  let promptEditId = $state<string | null>(null);
  let promptForm = $state({ name: '', content: '', enabled: true });
  let promptFormOpen = $state(false);
  let promptFormTrigger: HTMLElement | null = null;
  let promptDirty = $state(false);
  let promptQuery = $state('');
  let promptFilter = $state<'all' | 'enabled' | 'disabled'>('all');

  async function loadPrompts(notify = false) {
    promptLoading = true;
    promptError = null;
    try {
      const d = unwrap(await request('/api/prompt-library'));
      prompts = Array.isArray(d) ? (d as PromptRow[]) : [];
      if (notify) showToast('Prompt library reloaded', 'success');
    } catch (e) {
      promptError = 'Failed to load prompt library: ' + (e as Error).message;
    } finally {
      promptLoading = false;
    }
  }

  function filteredPrompts(): PromptRow[] {
    const q = promptQuery.trim().toLowerCase();
    const f = promptFilter;
    return prompts.filter((p) => {
      if (f === 'enabled' && p.enabled === false) return false;
      if (f === 'disabled' && p.enabled !== false) return false;
      if (!q) return true;
      const hay = ((p.name || '') + ' ' + (p.content || '')).toLowerCase();
      return hay.indexOf(q) !== -1;
    });
  }

  function promptMetrics(p: PromptRow) {
    const t = (p && p.content) || '';
    const words = t.trim() ? t.trim().split(/\s+/).length : 0;
    return { chars: t.length, tokens: Math.ceil(words * 1.6) };
  }

  function toggleLabel(p: PromptRow): string {
    return (p.enabled !== false ? 'Disable' : 'Enable') + ' this prompt';
  }

  function resetFilters() {
    promptQuery = '';
    promptFilter = 'all';
  }

  function newPrompt() {
    promptFormTrigger = captureFocus();
    promptEditId = null;
    promptForm = { name: '', content: '', enabled: true };
    promptDirty = false;
    promptError = null;
    promptFormOpen = true;
  }

  function editPrompt(p: PromptRow) {
    promptFormTrigger = captureFocus();
    promptEditId = p.id;
    promptForm = { name: p.name || '', content: p.content || '', enabled: p.enabled !== false };
    promptDirty = false;
    promptError = null;
    promptFormOpen = true;
  }

  function closePromptForm() {
    if (!promptFormOpen) return;
    promptFormOpen = false;
    promptEditId = null;
    promptDirty = false;
    restoreFocus(promptFormTrigger);
    promptFormTrigger = null;
  }

  async function cancelPromptEdit() {
    if (promptDirty) {
      const ok = await showConfirm(
        'Discard unsaved prompt?',
        'This prompt has unsaved changes. Closing now discards them.',
        'Discard',
      );
      if (!ok) return;
    }
    closePromptForm();
  }

  async function savePrompt() {
    const name = (promptForm.name || '').trim();
    const content = (promptForm.content || '').trim();
    if (!name || !content) {
      promptError = 'Name and content are required';
      return;
    }
    promptSaving = true;
    promptError = null;
    try {
      const body = JSON.stringify({ name, content, enabled: promptForm.enabled });
      const url = promptEditId ? '/api/prompt-library/' + promptEditId : '/api/prompt-library';
      await request(url, {
        method: promptEditId ? 'PUT' : 'POST',
        headers: { 'Content-Type': 'application/json' },
        body,
      });
      showToast(promptEditId ? 'Prompt updated. Active on the next request' : 'Prompt saved. Active on the next request', 'success');
      closePromptForm();
      await loadPrompts();
    } catch (e) {
      promptError = 'Failed to save: ' + (e as Error).message;
    } finally {
      promptSaving = false;
    }
  }

  async function togglePrompt(p: PromptRow) {
    try {
      await request('/api/prompt-library/' + p.id, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ enabled: p.enabled === false }),
      });
      showToast(p.enabled ? 'Prompt disabled' : 'Prompt enabled', 'success');
      await loadPrompts();
    } catch (e) {
      showToast('Failed to toggle: ' + (e as Error).message, 'error');
    }
  }

  async function deletePrompt(p: PromptRow) {
    const ok = await showConfirm('Delete prompt', 'Delete this prompt? This cannot be undone.');
    if (!ok) return;
    try {
      await request('/api/prompt-library/' + p.id, { method: 'DELETE' });
      showToast('Prompt deleted', 'success');
      await loadPrompts();
    } catch (e) {
      showToast('Failed to delete: ' + (e as Error).message, 'error');
    }
  }

  const visiblePrompts = $derived(filteredPrompts());

  onMount(() => {
    void loadPrompts();
  });
</script>

<div class="ui-page">
  <header class="ui-page-head">
    <div class="min-w-0">
      <span class="page-head-kicker">Developer / Prompt</span>
      <h1 class="ui-page-title">Prompt library</h1>
      <p class="ui-page-sub">Fallback system instructions, ranked below the model prompt.</p>
    </div>
    <div class="ui-page-actions">
      {#if prompts.length > 0}
        <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => void loadPrompts(true)} disabled={promptLoading}>
          {promptLoading ? 'Loading…' : 'Reload'}
        </button>
      {/if}
      <button type="button" class="ui-btn ui-btn-primary ui-btn-sm" onclick={newPrompt}>
        <span>New prompt</span>
      </button>
    </div>
  </header>

  {#if promptFormOpen}
    <div
      class="ui-scrim"
      role="presentation"
      tabindex="-1"
      onclick={(e) => { if (e.target === e.currentTarget) void cancelPromptEdit(); }}
      onkeydown={(e) => { if (e.key === 'Escape') void cancelPromptEdit(); }}
      use:modalFocus={() => promptFormOpen}
    >
      <div class="ui-modal prompt-editor-modal" role="dialog" aria-modal="true" tabindex="-1" aria-labelledby="promptFormTitle">
        <div class="ui-modal-head">
          <h3 id="promptFormTitle" class="ui-modal-title">{promptEditId ? 'Edit prompt' : 'New prompt'}</h3>
          <button type="button" class="ui-icon-btn" onclick={() => void cancelPromptEdit()} aria-label="Close"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg></button>
        </div>
        <div class="ui-modal-body">
          <div class="ui-textfield">
            <label for="prompt-name">Name</label>
            <input id="prompt-name" bind:value={promptForm.name} type="text" class="ui-input" oninput={() => (promptDirty = true)} placeholder="e.g. terse, code-reviewer, formal">
          </div>
          <div class="ui-textfield">
            <label for="prompt-content">Prompt content</label>
            <textarea id="prompt-content" bind:value={promptForm.content} rows="8" class="ui-textarea ui-mono" oninput={() => (promptDirty = true)} placeholder="Fixed instructions"></textarea>
          </div>
          <label class="ui-check">
            <input type="checkbox" bind:checked={promptForm.enabled} onchange={() => (promptDirty = true)}>
            <span>Enabled</span>
          </label>
          {#if promptError}
            <p class="inline-error" role="alert"><span class="inline-error-text">{promptError}</span></p>
          {/if}
        </div>
        <div class="ui-modal-foot">
          <button type="button" onclick={() => void cancelPromptEdit()} class="ui-btn ui-btn-ghost">Cancel</button>
          <button type="button" onclick={() => void savePrompt()} class="ui-btn ui-btn-primary" class:is-loading={promptSaving} disabled={promptSaving}>
            <span>{promptSaving ? 'Saving…' : 'Save'}</span>
          </button>
        </div>
      </div>
    </div>
  {/if}

  {#if promptLoading && prompts.length === 0}
    <div class="prompt-grid">
      {#each [0, 1, 2] as i (i)}
        <div class="prompt-card prompt-card-skeleton">
          <div class="skeleton skeleton-title"></div>
          <div class="skeleton skeleton-block"></div>
          <div class="skeleton skeleton-line"></div>
          <div class="skeleton skeleton-line-sm"></div>
        </div>
      {/each}
    </div>
  {:else if !promptError && prompts.length === 0}
    <div class="ui-panel">
      <div class="state-empty">
        <span class="state-empty-icon">
          <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 5h16v11H9l-5 4z"/><path d="M8 9h8M8 12h5"/></svg>
        </span>
        <p class="state-empty-title">No prompts yet</p>
        <p class="state-empty-text">Used as the base of conversations without a more specific prompt. Create one to shape the tone of responses.</p>
        <button type="button" class="ui-btn ui-btn-primary ui-btn-sm" onclick={newPrompt}>New prompt</button>
      </div>
    </div>
  {:else if promptError && prompts.length === 0}
    <div class="inline-error" role="alert">
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 8v5M12 16.5v.5"/></svg>
      <span class="inline-error-text">{promptError}</span>
      <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => void loadPrompts()}>Retry</button>
    </div>
  {:else}
    <div class="ui-toolbar">
      <div class="ui-search">
        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="8"/><path d="m21 21-4.35-4.35"/></svg>
        <input bind:value={promptQuery} type="text" class="ui-input" placeholder="Search name or content" spellcheck="false" autocomplete="off" aria-label="Search prompts">
      </div>
      <div class="ui-seg" role="group" aria-label="Filter prompt status">
        <button type="button" aria-pressed={promptFilter === 'all'} onclick={() => (promptFilter = 'all')}>All</button>
        <button type="button" aria-pressed={promptFilter === 'enabled'} onclick={() => (promptFilter = 'enabled')}>Enabled</button>
        <button type="button" aria-pressed={promptFilter === 'disabled'} onclick={() => (promptFilter = 'disabled')}>Disabled</button>
      </div>
      <span class="prompt-count ui-muted">
        <b class="ui-num">{number(visiblePrompts.length)}</b> of {number(prompts.length)}
      </span>
    </div>

    <div class="prompt-grid">
      {#if visiblePrompts.length === 0}
        <div class="prompt-grid-empty">
          <div class="state-empty">
            <span class="state-empty-icon">
              <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="8"/><path d="m21 21-4.35-4.35"/></svg>
            </span>
            <p class="state-empty-title">No matching prompts</p>
            <p class="state-empty-text">Change the keyword, or show all statuses.</p>
            <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={resetFilters}>Clear filters</button>
          </div>
        </div>
      {/if}
      {#each visiblePrompts as p (p.id)}
        {@const m = promptMetrics(p)}
        <article class="prompt-card" class:is-off={p.enabled === false}>
          <div class="prompt-head">
            <div class="prompt-id">
              <span class="prompt-glyph" aria-hidden="true">{(p.name || '?').slice(0, 1).toUpperCase()}</span>
              <div class="prompt-id-text">
                <h3 class="prompt-name" title={p.name}>{p.name}</h3>
                <span class="ui-status" class:ui-status-ok={p.enabled !== false} class:ui-status-idle={p.enabled === false}>
                  {p.enabled !== false ? 'Injected' : 'Disabled'}
                </span>
              </div>
            </div>
            <label class="ui-switch" title={toggleLabel(p)}>
              <input type="checkbox" checked={p.enabled !== false} onchange={() => void togglePrompt(p)} aria-label={toggleLabel(p)}>
              <span></span>
            </label>
          </div>
          <div class="ui-label-caps prompt-label">Content</div>
          <p class="prompt-preview">{p.content}</p>
          <div class="prompt-foot">
            <span class="prompt-metrics">
              <span><b class="ui-num">{number(m.chars)}</b> characters</span>
              <span><b class="ui-num">~{number(m.tokens)}</b> tok</span>
            </span>
            <div class="prompt-acts">
              <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => editPrompt(p)}>Edit</button>
              <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm prompt-act-del" onclick={() => void deletePrompt(p)}>Delete</button>
            </div>
          </div>
        </article>
      {/each}
    </div>
  {/if}
</div>
