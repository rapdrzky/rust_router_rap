<script lang="ts">
  import { onMount } from 'svelte';
  import { request, unwrap } from '../../lib/api';
  import { showToast } from '../../lib/ui.svelte.ts';
  import { showConfirm } from '../../lib/confirm.svelte.ts';
  import { dash } from '../../lib/dash.svelte.ts';
  import { number } from '../../lib/format';

  interface KeyRow {
    id: string;
    name: string;
  }

  let footer = $state('');
  let footerLoading = $state(false);
  let footerSaving = $state(false);
  let footerError = $state<string | null>(null);
  let footerDirty = $state(false);
  let footerScope = $state<'global' | 'apikey'>('global');
  let footerKeyId = $state<string | null>(null);
  let footerKeysLoading = $state(false);
  let footerKeysError = $state<string | null>(null);
  let footerLoadedKeyId = $state<string | null>(null);
  let footerKeys = $state<KeyRow[]>([]);

  async function confirmFooterDiscard(): Promise<boolean> {
    if (!footerDirty) return true;
    return showConfirm(
      'Discard unsaved footer?',
      'The closing block has unsaved changes. Switching now discards them.',
      'Discard',
    );
  }

  async function loadFooterKeys() {
    footerKeysLoading = true;
    footerKeysError = null;
    try {
      const d = unwrap(await request('/api/keys?limit=1000'));
      footerKeys = Array.isArray(d)
        ? (d as { id: string; name: string }[]).map((x) => ({ id: x.id, name: x.name }))
        : [];
    } catch (e) {
      footerKeysError = 'Failed to load API keys: ' + (e as Error).message;
    } finally {
      footerKeysLoading = false;
    }
  }

  async function setFooterScope(scope: 'global' | 'apikey') {
    if (scope === footerScope) return;
    if (!(await confirmFooterDiscard())) return;
    footerScope = scope;
    footerError = null;
    if (scope === 'apikey' && !footerKeys.length) {
      void loadFooterKeys();
    }
    void loadFooter();
  }

  async function selectFooterKey() {
    if (!(await confirmFooterDiscard())) {
      footerKeyId = footerLoadedKeyId;
      return;
    }
    void loadFooter();
  }

  async function loadFooter(notify = false) {
    footerLoading = true;
    footerError = null;
    footerLoadedKeyId = footerKeyId;
    try {
      const url = footerScope === 'apikey'
        ? (footerKeyId ? '/api/keys/' + footerKeyId + '/footer' : null)
        : '/api/footer';
      if (!url) {
        footer = '';
        footerDirty = false;
        return;
      }
      const d = (await request(url)) as { response_footer?: string };
      footer = d.response_footer || '';
      footerDirty = false;
      if (notify) showToast('Response footer reloaded', 'success');
    } catch (e) {
      footerError = 'Failed to load footer: ' + (e as Error).message;
    } finally {
      footerLoading = false;
    }
  }

  async function saveFooter() {
    const url = footerScope === 'apikey'
      ? '/api/keys/' + footerKeyId + '/footer'
      : '/api/footer';
    footerSaving = true;
    footerError = null;
    try {
      await request(url, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ response_footer: footer }),
      });
      footerDirty = false;
      showToast('Response footer saved. Active on the next request', 'success');
    } catch (e) {
      footerError = 'Failed to save: ' + (e as Error).message;
    } finally {
      footerSaving = false;
    }
  }

  function footerMetrics() {
    const t = footer || '';
    const words = t.trim() ? t.trim().split(/\s+/).length : 0;
    return { chars: t.length, words, tokens: Math.ceil(words * 1.6) };
  }

  const metrics = $derived(footerMetrics());
  const active = $derived(footer.trim() !== '');

  onMount(() => {
    void Promise.all([loadFooter(), loadFooterKeys()]);
  });
</script>

<div class="ui-page">
  <header class="ui-page-head">
    <div class="min-w-0">
      <span class="page-head-kicker">Developer / Footer</span>
      <h1 class="ui-page-title">Response footer</h1>
      <p class="ui-page-sub">A closing block appended to every response leaving the gateway. One shared block, or per API key overrides.</p>
    </div>
    <div class="ui-page-actions">
      <span class="ui-status" class:ui-status-ok={active} class:ui-status-idle={!active}>
        {active ? (footerScope === 'apikey' ? 'Active per key' : 'Active globally') : 'Inactive'}
      </span>
      {#if footerDirty}
        <span class="ui-badge ui-badge-warn">Unsaved</span>
      {/if}
    </div>
  </header>

  <div class="fgr-grid">
    <div class="fgr-stack">
      <section class="ui-panel" aria-labelledby="fg-scope-title">
        <div class="ui-panel-head">
          <div class="fgr-head">
            <h2 class="ui-panel-title" id="fg-scope-title">Scope</h2>
            <p class="ui-panel-sub">One shared block, or an override for a specific key.</p>
          </div>
          <span class="ui-badge ui-badge-neutral">{footerScope === 'global' ? 'global' : 'per key'}</span>
        </div>
        <div class="ui-panel-body fgr-scope">
          <div class="ui-seg" role="group" aria-label="Footer scope">
            <button type="button" onclick={() => void setFooterScope('global')} aria-pressed={footerScope === 'global'} disabled={footerLoading || footerSaving}>Global</button>
            <button type="button" onclick={() => void setFooterScope('apikey')} aria-pressed={footerScope === 'apikey'} disabled={footerLoading || footerSaving}>API key</button>
          </div>
          {#if footerScope === 'apikey'}
            {#if footerKeysLoading}
              <div class="fgr-skel" aria-busy="true">
                <span class="skeleton skeleton-line-sm"></span>
                <span class="skeleton skeleton-block fgr-skel-sel"></span>
              </div>
            {:else if footerKeysError}
              <p class="inline-error" role="alert"><span class="inline-error-text">{footerKeysError}</span></p>
              <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={() => void loadFooterKeys()} disabled={footerLoading || footerSaving}>Retry</button>
            {:else if footerKeys.length === 0}
              <div class="state-empty fgr-keys-empty">
                <span class="state-empty-icon" aria-hidden="true">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/></svg>
                </span>
                <p class="state-empty-title">No API keys yet</p>
                <p class="state-empty-text">A per-key footer needs a key as its target.</p>
                <button class="ui-btn ui-btn-primary ui-btn-sm" onclick={() => dash.switchTab('apikeys')}>Create key</button>
              </div>
            {:else}
              <div class="ui-textfield fgr-keyfield">
                <label for="footer-key">API key</label>
                <select
                  id="footer-key"
                  value={footerKeyId ?? ''}
                  onchange={(e) => { footerKeyId = (e.currentTarget as HTMLSelectElement).value || null; void selectFooterKey(); }}
                  class="ui-select"
                  disabled={footerLoading || footerSaving}
                >
                  <option value="" disabled>Select a key</option>
                  {#each footerKeys as k}
                    <option value={k.id}>{k.name}</option>
                  {/each}
                </select>
                <p class="ui-help">A key footer overrides the global block. Model and provider footers still override both.</p>
              </div>
            {/if}
          {:else}
            <p class="ui-help">Applies to every key without its own footer.</p>
          {/if}
        </div>
      </section>

      <section class="ui-panel" aria-labelledby="fg-closing-title">
        <div class="ui-panel-head">
          <div class="fgr-head">
            <h2 class="ui-panel-title" id="fg-closing-title">Closing block</h2>
            <p class="ui-panel-sub">Appended after a blank line in the response.</p>
          </div>
          <span class="ui-num fgr-count" aria-live="polite">{number(metrics.chars)} characters · ~{number(metrics.tokens)} tok</span>
        </div>
        <div class="ui-panel-body fgr-editor">
          <label class="sr-only" for="footerClosing">Response footer content</label>
          <textarea
            id="footerClosing"
            bind:value={footer}
            oninput={() => (footerDirty = true)}
            rows="6"
            disabled={footerLoading || footerSaving || (footerScope === 'apikey' && !footerKeyId)}
            class="ui-textarea ui-mono fgr-textarea"
            aria-invalid={footerScope === 'apikey' && !footerKeyId ? 'true' : undefined}
            placeholder="Served by Rap Router"
          ></textarea>
          {#if footerScope === 'apikey' && !footerKeyId}
            <p class="ui-alert">Select an API key in the scope panel to store the footer on that key.</p>
          {:else}
            <p class="ui-help">Leave empty to disable the footer for this scope.</p>
          {/if}
          {#if footerError}
            <p class="inline-error" role="alert"><span class="inline-error-text">{footerError}</span></p>
          {/if}
          <div class="fgr-actions">
            <button
              type="button"
              onclick={() => void saveFooter()}
              class="ui-btn ui-btn-primary"
              class:is-loading={footerSaving}
              disabled={footerSaving || footerLoading || !footerDirty || (footerScope === 'apikey' && !footerKeyId)}
            >
              <span>{footerSaving ? 'Saving…' : 'Save closing block'}</span>
            </button>
            <button type="button" onclick={() => void loadFooter(true)} class="ui-btn ui-btn-secondary" class:is-loading={footerLoading} disabled={footerLoading || footerSaving}>
              Reload
            </button>
            <span class="ui-hint-row fgr-dirty-hint">
              {footerDirty ? 'Unsaved changes' : 'Saved'}
            </span>
          </div>
        </div>
      </section>
    </div>

    <aside class="fgr-side">
      <section class="ui-panel" aria-labelledby="fg-preview-title">
        <div class="ui-panel-head">
          <h2 class="ui-panel-title" id="fg-preview-title">Preview</h2>
          <button type="button" class="ui-icon-btn ui-icon-btn-sm" onclick={() => dash.switchTab('playground')} title="Open the Playground to test a real response" aria-label="Open Playground">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 3h14v18l-7-4-7 4z"/></svg>
          </button>
        </div>
        <div class="ui-panel-body fgr-preview">
          <div class="fgr-msg">
            <div class="fgr-msg-head">
              <span class="fgr-avatar" aria-hidden="true">RR</span>
              <span class="ui-label-caps">Assistant</span>
              <span class="fgr-msg-model">raprouter</span>
            </div>
            <p class="fgr-answer">Rap Router is a self-hosted LLM gateway.</p>
            {#if active}
              <div class="fgr-inject">
                <div class="fgr-rule"><span>footer</span></div>
                <p class="fgr-inject-text">{footer.trim()}</p>
              </div>
            {:else}
              <div class="fgr-inject">
                <div class="fgr-rule"><span>no footer</span></div>
                <p class="fgr-idle">The response ends as-is.</p>
              </div>
            {/if}
          </div>

          <div class="fgr-metrics">
            <div class="fgr-metric">
              <span class="fgr-metric-v ui-num">{number(metrics.chars)}</span>
              <span class="fgr-metric-l">characters</span>
            </div>
            <div class="fgr-metric">
              <span class="fgr-metric-v ui-num">{number(metrics.words)}</span>
              <span class="fgr-metric-l">words</span>
            </div>
            <div class="fgr-metric">
              <span class="fgr-metric-v ui-num">~{number(metrics.tokens)}</span>
              <span class="fgr-metric-l">tokens</span>
            </div>
          </div>

          <ul class="fgr-notes">
            <li>Rides along with the response, never sent upstream.</li>
            <li>Stripped from replayed assistant turns.</li>
          </ul>
        </div>
      </section>
    </aside>
  </div>
</div>
