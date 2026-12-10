<script lang="ts">
  import { onMount } from 'svelte';
  import { prices, unwrap } from '../../lib/api';
  import { showToast } from '../../lib/ui.svelte.ts';
  import { showConfirm } from '../../lib/confirm.svelte.ts';
  import { providersState, loadProviders } from '../../lib/dash.svelte.ts';
  import { dateTime, number, usdMicro } from '../../lib/format.ts';

  interface PriceRow {
    provider_id: string;
    model_id: string;
    input_micro_per_mtok: number;
    output_micro_per_mtok: number;
    cached_input_micro_per_mtok: number | null;
    reasoning_micro_per_mtok: number | null;
    effective_from: string;
  }

  const MICRO_PER_USD = 1_000_000;

  let entries = $state<PriceRow[]>([]);
  let loading = $state(true);
  let error = $state('');
  let saving = $state(false);
  let deleting = $state<string | null>(null);
  let editing = $state<string | null>(null);

  let filterProvider = $state('');
  let filterModel = $state('');

  let pProvider = $state('');
  let pModel = $state('');
  let pDate = $state('');
  let pTime = $state('00:00:00');
  let pInput = $state('');
  let pOutput = $state('');
  let pCached = $state('');
  let pReasoning = $state('');

  let providerSelect = $state<HTMLSelectElement | null>(null);

  function keyOf(row: { provider_id: string; model_id: string; effective_from: string }): string {
    return row.provider_id + '\u0000' + row.model_id + '\u0000' + row.effective_from;
  }

  function providerName(id: string): string {
    const found = providersState.providers.find((p) => String(p.id) === id);
    return found?.name ?? id;
  }

  function usdToMicro(raw: string): number | null {
    const text = raw.trim();
    if (!text) return null;
    const value = Number(text);
    if (!Number.isFinite(value)) return null;
    return Math.round(value * MICRO_PER_USD);
  }

  function microToUsd(micro: number | null | undefined): string {
    if (micro == null) return '';
    return String(Number((micro / MICRO_PER_USD).toFixed(6)));
  }

  function microHint(raw: string): string {
    const micro = usdToMicro(raw);
    if (micro == null || micro < 0) return '–';
    return number(micro) + ' µUSD / Mtok';
  }

  function rowDate(row: PriceRow): string {
    return row.effective_from.slice(0, 10);
  }

  function rowTime(row: PriceRow): string {
    const part = row.effective_from.slice(11, 19);
    return part.length === 8 ? part : '00:00:00';
  }

  async function loadPrices() {
    loading = true;
    error = '';
    try {
      const resp = await prices.list(
        filterProvider || undefined,
        filterModel.trim() || undefined,
      );
      const data = unwrap(resp);
      entries = Array.isArray(data) ? (data as PriceRow[]) : [];
    } catch (e) {
      error = 'Failed to load prices: ' + (e as Error).message;
    } finally {
      loading = false;
    }
  }

  function resetForm() {
    editing = null;
    pDate = '';
    pTime = '00:00:00';
    pInput = '';
    pOutput = '';
    pCached = '';
    pReasoning = '';
  }

  function startEdit(row: PriceRow) {
    editing = keyOf(row);
    pProvider = row.provider_id;
    pModel = row.model_id;
    pDate = rowDate(row);
    pTime = rowTime(row);
    pInput = microToUsd(row.input_micro_per_mtok);
    pOutput = microToUsd(row.output_micro_per_mtok);
    pCached = microToUsd(row.cached_input_micro_per_mtok);
    pReasoning = microToUsd(row.reasoning_micro_per_mtok);
    providerSelect?.scrollIntoView({ block: 'center', behavior: 'smooth' });
    providerSelect?.focus({ preventScroll: true });
  }

  function clearFilters() {
    filterProvider = '';
    filterModel = '';
    void loadPrices();
  }

  function focusForm() {
    providerSelect?.focus();
  }

  async function savePrice() {
    if (saving) return;
    if (!pProvider) {
      showToast('Select a provider first.', 'error');
      return;
    }
    if (!pModel.trim()) {
      showToast('Model ID cannot be empty.', 'error');
      return;
    }
    if (!pDate) {
      showToast('Effective date is required.', 'error');
      return;
    }
    const input = usdToMicro(pInput);
    const output = usdToMicro(pOutput);
    if (input == null || output == null) {
      showToast('Input and output prices must be numbers.', 'error');
      return;
    }
    if (input < 0 || output < 0) {
      showToast('Prices cannot be negative.', 'error');
      return;
    }
    const cached = pCached.trim() ? usdToMicro(pCached) : null;
    const reasoning = pReasoning.trim() ? usdToMicro(pReasoning) : null;
    if (cached != null && cached < 0) {
      showToast('Cached price cannot be negative.', 'error');
      return;
    }
    if (reasoning != null && reasoning < 0) {
      showToast('Reasoning price cannot be negative.', 'error');
      return;
    }
    const effective = pDate + ' ' + (pTime || '00:00:00');
    saving = true;
    try {
      await prices.save({
        provider_id: pProvider,
        model_id: pModel.trim(),
        effective_from: effective,
        input_micro_per_mtok: input,
        output_micro_per_mtok: output,
        cached_input_micro_per_mtok: cached,
        reasoning_micro_per_mtok: reasoning,
      });
      showToast(editing ? 'Price updated.' : 'Price saved.', 'success');
      resetForm();
      await loadPrices();
    } catch (e) {
      showToast('Failed to save price: ' + (e as Error).message, 'error', 8000);
    } finally {
      saving = false;
    }
  }

  async function deleteRow(row: PriceRow) {
    const ok = await showConfirm(
      'Delete price version',
      'Delete the ' + providerName(row.provider_id) + ' · ' + row.model_id +
        ' price effective ' + dateTime(row.effective_from) + '?',
      'Delete',
      { tone: 'danger' },
    );
    if (!ok) return;
    deleting = keyOf(row);
    try {
      await prices.remove(row.provider_id, row.model_id, row.effective_from);
      showToast('Price version deleted.', 'success');
      if (editing === keyOf(row)) resetForm();
      await loadPrices();
    } catch (e) {
      showToast('Failed to delete price: ' + (e as Error).message, 'error', 8000);
    } finally {
      deleting = null;
    }
  }

  onMount(() => {
    void (async () => {
      if (!providersState.providers.length) await loadProviders();
      await loadPrices();
    })();
  });

  $effect(() => {
    if (!pProvider && providersState.providers.length) {
      pProvider = String(providersState.providers[0].id);
    }
  });
</script>

<div class="ui-page">
  <header class="ui-page-head">
    <div class="min-w-0">
      <span class="page-head-kicker">Gateway / Prices</span>
      <h1 class="ui-page-title">Model prices</h1>
      <p class="ui-page-sub">
        Cost per 1M tokens in USD. Stored as micro-USD and effective from the set date; older
        requests keep the version in effect at that time.
      </p>
    </div>
    <div class="ui-page-actions">
      <span class="ui-summary">
        <span><b>{number(entries.length)}</b> versions</span>
      </span>
      <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => loadPrices()} disabled={loading}>
        {loading ? 'Loading…' : 'Reload'}
      </button>
    </div>
  </header>

  {#if error}
    <div class="inline-error" role="alert">
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 8v5M12 16.5v.5"/></svg>
      <span class="inline-error-text">{error}</span>
    </div>
  {/if}

  <section class="ui-panel" aria-labelledby="price-form-title">
    <div class="ui-panel-head">
      <div class="price-form-head">
        <h2 id="price-form-title" class="ui-panel-title">
          {editing ? 'Edit price version' : 'Add price version'}
        </h2>
        <p class="ui-panel-sub">Enter values in USD per 1M tokens; the micro-USD conversion appears below each field.</p>
      </div>
      <div class="price-form-actions">
        {#if editing}
          <span class="ui-badge ui-badge-accent">editing</span>
          <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => resetForm()}>Cancel edit</button>
        {/if}
      </div>
    </div>
    <form
      class="ui-panel-body price-form"
      onsubmit={(e) => {
        e.preventDefault();
        savePrice();
      }}
    >
      <div class="price-grid">
        <div class="ui-textfield">
          <label for="priceProvider">Provider</label>
          <select id="priceProvider" bind:this={providerSelect} bind:value={pProvider} class="ui-select">
            {#each providersState.providers as p (p.id)}
              <option value={String(p.id)}>{p.name}</option>
            {/each}
          </select>
        </div>
        <div class="ui-textfield">
          <label for="priceModel">Model</label>
          <input
            id="priceModel"
            bind:value={pModel}
            list="priceModelOptions"
            class="ui-input ui-mono"
            spellcheck="false"
            placeholder="gpt-4o-mini"
          />
          <datalist id="priceModelOptions">
            {#each providersState.providerModels[pProvider] ?? [] as m (m.model_id)}
              <option value={m.model_id}></option>
            {/each}
          </datalist>
        </div>
        <div class="ui-textfield price-field-date">
          <label for="priceDate">Effective from</label>
          <div class="price-date-row">
            <input id="priceDate" type="date" bind:value={pDate} class="ui-input" />
            <input type="time" step="1" bind:value={pTime} class="ui-input ui-mono price-time" aria-label="Effective time" />
          </div>
        </div>
        <div class="ui-textfield">
          <label for="priceInput">Input (USD / 1M)</label>
          <input id="priceInput" type="number" min="0" step="0.000001" value={pInput} oninput={(e) => (pInput = e.currentTarget.value)} class="ui-input ui-mono" placeholder="3.000000" />
          <p class="price-conv">= <b>{microHint(pInput)}</b></p>
        </div>
        <div class="ui-textfield">
          <label for="priceOutput">Output (USD / 1M)</label>
          <input id="priceOutput" type="number" min="0" step="0.000001" value={pOutput} oninput={(e) => (pOutput = e.currentTarget.value)} class="ui-input ui-mono" placeholder="15.000000" />
          <p class="price-conv">= <b>{microHint(pOutput)}</b></p>
        </div>
        <div class="ui-textfield">
          <label for="priceCached">Cached input (USD / 1M, optional)</label>
          <input id="priceCached" type="number" min="0" step="0.000001" value={pCached} oninput={(e) => (pCached = e.currentTarget.value)} class="ui-input ui-mono" />
          <p class="price-conv">= <b>{microHint(pCached)}</b></p>
        </div>
        <div class="ui-textfield">
          <label for="priceReasoning">Reasoning (USD / 1M, optional)</label>
          <input id="priceReasoning" type="number" min="0" step="0.000001" value={pReasoning} oninput={(e) => (pReasoning = e.currentTarget.value)} class="ui-input ui-mono" />
          <p class="price-conv">= <b>{microHint(pReasoning)}</b></p>
        </div>
      </div>
      <div class="price-form-foot">
        <p class="ui-hint-row price-form-hint">
          <span>New version takes effect {pDate ? dateTime(pDate + ' ' + (pTime || '00:00:00')) : 'once a date is set'}.</span>
          <span class="price-form-micro">micro-USD / 1M tok</span>
        </p>
        <button id="priceSubmit" type="submit" class="ui-btn ui-btn-primary" class:is-loading={saving} disabled={saving}>
          <span>{saving ? 'Saving' : editing ? 'Update version' : 'Save version'}</span>
        </button>
      </div>
    </form>
  </section>

  <section class="ui-panel" aria-labelledby="price-list-title">
    <div class="ui-panel-head">
      <div class="price-list-head">
        <h2 id="price-list-title" class="ui-panel-title">
          Price list
          <span class="ui-badge ui-badge-neutral ui-num">{number(entries.length)}</span>
        </h2>
        <p class="ui-panel-sub">Newest first per provider and model.</p>
      </div>
      <div class="price-toolbar">
        <div class="ui-textfield">
          <label class="sr-only" for="priceFilterProvider">Filter provider</label>
          <select id="priceFilterProvider" bind:value={filterProvider} onchange={() => loadPrices()} class="ui-select ui-input-sm">
            <option value="">All providers</option>
            {#each providersState.providers as p (p.id)}
              <option value={String(p.id)}>{p.name}</option>
            {/each}
          </select>
        </div>
        <div class="ui-textfield">
          <label class="sr-only" for="priceFilterModel">Filter model</label>
          <input
            id="priceFilterModel"
            bind:value={filterModel}
            class="ui-input ui-input-sm ui-mono"
            placeholder="Filter model"
            spellcheck="false"
          />
        </div>
        <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={() => loadPrices()} disabled={loading}>
          Apply
        </button>
      </div>
    </div>

    {#if loading && entries.length === 0}
      <div class="ui-panel-body price-skeleton">
        <div class="skeleton skeleton-title"></div>
        <div class="skeleton skeleton-line"></div>
        <div class="skeleton skeleton-line"></div>
        <div class="skeleton skeleton-line-sm"></div>
      </div>
    {:else if entries.length > 0}
      <div class="ui-table-wrap price-table-wrap">
        <table class="ui-table price-table">
          <thead>
            <tr>
              <th scope="col">Provider</th>
              <th scope="col">Model</th>
              <th scope="col" class="num">Input (USD / 1M)</th>
              <th scope="col" class="num">Output (USD / 1M)</th>
              <th scope="col" class="num">Cache</th>
              <th scope="col" class="num">Reasoning</th>
              <th scope="col">Effective</th>
              <th scope="col" class="price-col-acts"><span class="sr-only">Actions</span></th>
            </tr>
          </thead>
          <tbody>
            {#each entries as row (keyOf(row))}
              <tr class:is-editing={editing === keyOf(row)}>
                <td data-label="Provider" class="price-provider">
                  <span class="price-prov">{providerName(row.provider_id)}</span>
                </td>
                <td data-label="Model" class="price-model">
                  <span class="cfg-mono">{row.model_id}</span>
                </td>
                <td data-label="Input (USD / 1M)" class="num" title={number(row.input_micro_per_mtok) + ' micro-USD / Mtok'}>
                  <span class="price-amt">{usdMicro(row.input_micro_per_mtok)}</span>
                  <span class="price-amt-sub">{number(row.input_micro_per_mtok)} µ</span>
                </td>
                <td data-label="Output (USD / 1M)" class="num" title={number(row.output_micro_per_mtok) + ' micro-USD / Mtok'}>
                  <span class="price-amt">{usdMicro(row.output_micro_per_mtok)}</span>
                  <span class="price-amt-sub">{number(row.output_micro_per_mtok)} µ</span>
                </td>
                <td data-label="Cache" class="num">
                  {#if row.cached_input_micro_per_mtok == null}
                    <span class="price-none">–</span>
                  {:else}
                    <span class="price-amt">{usdMicro(row.cached_input_micro_per_mtok)}</span>
                    <span class="price-amt-sub">{number(row.cached_input_micro_per_mtok)} µ</span>
                  {/if}
                </td>
                <td data-label="Reasoning (USD / 1M)" class="num">
                  {#if row.reasoning_micro_per_mtok == null}
                    <span class="price-none">–</span>
                  {:else}
                    <span class="price-amt">{usdMicro(row.reasoning_micro_per_mtok)}</span>
                    <span class="price-amt-sub">{number(row.reasoning_micro_per_mtok)} µ</span>
                  {/if}
                </td>
                <td data-label="Effective" class="price-when">
                  <span class="cfg-mono">{dateTime(row.effective_from)}</span>
                </td>
                <td class="price-col-acts price-acts">
                  <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => startEdit(row)}>Edit</button>
                  <button
                    type="button"
                    class="ui-btn ui-btn-ghost ui-btn-sm price-act-del"
                    class:is-loading={deleting === keyOf(row)}
                    disabled={deleting === keyOf(row)}
                    onclick={() => deleteRow(row)}
                  >
                    <span>{deleting === keyOf(row) ? 'Deleting' : 'Delete'}</span>
                  </button>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else}
      <div class="state-empty">
        <span class="state-empty-icon">
          <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 7h16M4 12h10M4 17h7"/><path d="m17 14 3 3 3-3"/></svg>
        </span>
        {#if filterProvider || filterModel.trim()}
          <p class="state-empty-title">No matching prices</p>
          <p class="state-empty-text">No price versions match the provider or model filter. Clear the filters to see everything.</p>
          <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={clearFilters}>Clear filters</button>
        {:else}
          <p class="state-empty-title">No prices yet</p>
          <p class="state-empty-text">Add the first price version using the form above. Without prices, request costs cannot be calculated.</p>
          <button type="button" class="ui-btn ui-btn-primary ui-btn-sm" onclick={focusForm}>Open price form</button>
        {/if}
      </div>
    {/if}
  </section>
</div>
