<script lang="ts">
  import { onMount } from 'svelte';
  import { request, unwrap, providers as providersClient, providerModels as providerModelsClient, catalog as catalogClient, oauth as oauthClient, misc as miscClient } from '../../lib/api';
  import { showToast, copyText, modalFocus } from '../../lib/ui.svelte.ts';
  import { captureFocus, restoreFocus } from '../../lib/focus';
  import { showConfirm } from '../../lib/confirm.svelte.ts';
  import { number as numFmt, date as formatDate } from '../../lib/format';
  import { dash, providersState, modelsState, proxiesState, refreshAllModels } from '../../lib/dash.svelte.ts';
  import type { Provider, ProviderModel, ProxyRow } from '../../lib/types';
  import {
    sameId, idText, trimFixed, fmtNum, fmtTokens, fmtCtx, fmtLatency, formatDateTime, fmtWhen, providerHealthOf,
    trafficVal, tokenVal, trafficClass, trafficTitle, breakerBadge, customProviderList, customProviderActiveCount,
    providerProxyId, proxyById, providerConnection, connChoice, connAvailableProxies, isRelayKind,
    kindName, oauthEnabled, type ProviderKey, type ProviderRow, type OAuthConnection, type OAuthProvider,
  } from './providersTabHelpers';

  // ---------------------------------------------------------------- types --


  interface ModelRow {
    model_id: string;
    alias?: string;
    display_name?: string;
    provider_id?: string | number;
    provider_name?: string;
    enabled?: boolean;
    is_valid?: boolean | null;
    modality?: string;
    latency_ms?: number | null;
    context_length?: number | null;
    clone_of?: string;
    system_prompt?: string;
    response_footer?: string;
    error_message?: string;
  }




  interface CatalogEdit {
    targetId: string | number;
    providerName: string;
    modelId: string;
    alias: string;
    system_prompt: string;
    response_footer: string;
    modality: string;
    clone_of: string;
    saving: boolean;
  }

  interface CatalogClone {
    targetId: string | number;
    providerName: string;
    sourceModelId: string;
    sourceDisplay: string;
    name: string;
    system_prompt: string;
    saving: boolean;
  }

  interface TestProgress {
    total: number;
    done: number;
    valid: number;
    fail: number;
    checking: boolean;
  }

  const MODEL_CHUNK = 60;
  const SECRET_CHUNK = 20;

  // ------------------------------------------------------- derived store data --

  const providers = $derived(providersState.providers as ProviderRow[]);
  const oauthDetail = $derived(providersState.oauthDetail as OAuthProvider | null);
  const catalogEdit = $derived(modelsState.catalogEdit as CatalogEdit | null);
  const catalogClone = $derived(modelsState.catalogClone as CatalogClone | null);
  const providerModalP = $derived(providers.find((x) => String(x.id) === String(providersState.providerModalId)) || null);
  const connectionP = $derived(providers.find((x) => String(x.id) === String(providersState.connectionProviderId)) || null);

  // ------------------------------------------------------------- local state --

  let fieldErrors = $state({ addName: '', editName: '' });
  let newProvider = $state({ name: '', provider_type: 'auto', api_key: '', base_url: '' });
  let editForm = $state({
    name: '',
    provider_type: 'auto',
    api_key: '',
    base_url: '',
    is_active: true,
    system_prompt: '',
    response_footer: '',
    rpm: '',
    timeout_secs: '',
    custom_headers: [] as { name: string; value: string }[],
  });
  let providerStateFilter = $state('all');
  let providerSearch = $state('');
  let providerTestResult = $state<Record<string, { ok: boolean; latency_ms: number | null }>>({});
  let modelTesting = $state<Record<string, boolean>>({});
  let modelToggling = $state<Record<string, boolean>>({});
  let catalogResetting = $state<Record<string, boolean>>({});
  let modelBulkLoading = $state<string | null>(null);
  let testAllProgress = $state<Record<string, TestProgress>>({});
  let providerToggling = $state<string | number | null>(null);
  let newKeyInput = $state('');
  let addingSecret = $state(false);
  let providerModalTrigger: HTMLElement | null = null;
  let addProviderTrigger: HTMLElement | null = null;
  let editProviderTrigger: HTMLElement | null = null;
  let oauthDetailTrigger: HTMLElement | null = null;
  let connectionTrigger: HTMLElement | null = null;
  let addSecretTrigger: HTMLElement | null = null;
  let catalogCloneTrigger: HTMLElement | null = null;
  let catalogEditTrigger: HTMLElement | null = null;
  let keyDeleting = $state<string | null>(null);
  let keyUpdating = $state<string | null>(null);
  let addingModel = $state<string | number | null>(null);
  let newModelId = $state('');
  let providerModelSearch = $state('');
  let connectionChoice = $state('');
  let connectionSaving = $state<string | number | null>(null);
  let modelShown = $state<Record<string, number>>({});
  let secretShown = $state<Record<string, number>>({});
  let menuOpen = $state<Record<string, boolean>>({});

  // OAuth local state.
  let oauthBusy = $state<string | null>(null);
  let oauthSecretConfigured = $state(false);
  let oauthSecretValue = $state('');
  let oauthSecretSaving = $state(false);
  let oauthDetailModels = $state<ModelRow[]>([]);
  let oauthDetailLoading = $state(false);
  let oauthTesting = $state<string | null>(null);
  let oauthModelQuery = $state('');
  let oauthModelLatency = $state<Record<string, string>>({});
  let oauthTestingModel = $state<string | null>(null);
  let oauthTogglingModel = $state<string | null>(null);
  let oauthDeletingModel = $state<string | null>(null);
  let oauthModelResult = $state<Record<string, { ok: boolean; latency?: number }>>({});
  let addingOAuthModel = $state(false);
  let newOAuthModelId = $state('');
  let oauthBulk = $state<string | null>(null);

  // ---------------------------------------------------------- small helpers --



  async function api(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<any> {
    const init: RequestInit = { method };
    if (signal) init.signal = signal;
    if (body !== undefined) {
      init.headers = { 'Content-Type': 'application/json' };
      init.body = JSON.stringify(body);
    }
    return request(path, init);
  }









  // --------------------------------------------------- provider list helpers --


  const PROVIDER_STATUSES = ['all', 'live', 'untested', 'invalid', 'paused'] as const;

  function setProviderStateFilter(next: string) {
    providerStateFilter = next;
    writeFilterUrl();
  }

  function setProviderSearch(next: string) {
    providerSearch = next;
    writeFilterUrl();
  }

  function resetProviderFilters() {
    providerSearch = '';
    providerStateFilter = 'all';
    writeFilterUrl();
  }

  function providerFiltersActive(): boolean {
    return providerSearch.trim() !== '' || providerStateFilter !== 'all';
  }

  function writeFilterUrl() {
    const params = new URLSearchParams(window.location.search);
    const q = providerSearch.trim();
    if (q) params.set('q', q.slice(0, 120));
    else params.delete('q');
    if (providerStateFilter !== 'all') params.set('status', providerStateFilter);
    else params.delete('status');
    const next = params.toString();
    const search = next ? '?' + next : '';
    if (search === window.location.search) return;
    history.replaceState(history.state, '', window.location.pathname + search + window.location.hash);
  }

  function readFilterUrl() {
    const params = new URLSearchParams(window.location.search);
    const q = (params.get('q') || '').slice(0, 120);
    if (q) providerSearch = q;
    const status = params.get('status');
    if (status && (PROVIDER_STATUSES as readonly string[]).includes(status)) providerStateFilter = status;
  }

  function filteredCustomProviders(): ProviderRow[] {
    const f = providerStateFilter;
    const q = providerSearch.trim().toLowerCase();
    let list = customProviderList();
    if (f === 'live') list = list.filter((p) => p.is_active !== false && p.is_valid === true);
    else if (f === 'paused') list = list.filter((p) => p.is_active === false);
    else if (f === 'invalid') list = list.filter((p) => p.is_valid === false);
    else if (f === 'untested') list = list.filter((p) => p.is_valid !== true && p.is_valid !== false);
    if (!q) return list;
    return list.filter((p) => [p.name, p.provider_type || '', p.base_url || ''].join(' ').toLowerCase().includes(q));
  }

  function providerTone(p: ProviderRow): string {
    if (p.is_active === false) return 'ui-status-idle';
    if (p.is_valid === false) return 'ui-status-danger';
    if (p.is_valid === true) return 'ui-status-ok';
    return 'ui-status-warn';
  }

  function providerStatusLabel(p: ProviderRow): string {
    if (p.is_active === false) return 'Paused';
    if (p.is_valid === false) return 'Invalid';
    if (p.is_valid === true) return 'Active';
    return 'Untested';
  }

  function providerStatusHint(p: ProviderRow): string {
    if (p.is_active === false) return 'Provider paused';
    if (p.is_valid === false) return 'Last connection test failed';
    if (p.is_valid === true) return 'Connection valid';
    return 'Untested';
  }

  // ------------------------------------------------------------ loading data --

  async function loadModels(providerId: string | number) {
    try {
      const d = await providerModelsClient.list(String(providerId));
      providersState.providerModels[providerId] = (d.data ?? []) as ProviderModel[];
    } catch (e) {
      console.error('Failed to load models:', e);
    }
  }

  async function reloadModels(providerId: string | number) {
    await loadModels(providerId);
    refreshAllModels();
  }

  async function loadBreakers() {
    try {
      const d = await providersClient.breakers();
      providersState.breakers = ((d && d.data) || {}) as Record<string, unknown>;
    } catch {
      /* ignore */
    }
  }

  async function loadProviderBreakdown() {
    try {
      const d = await miscClient.breakdown('weekly', 'provider');
      const map: Record<string, { tokens: number; latency: number; ttft: number; requests: number }> = {};
      for (const row of ((d && d.data) || []) as {
        id?: string | number;
        name?: string;
        input_tokens?: number;
        output_tokens?: number;
        cached_tokens?: number;
        avg_latency_ms?: number;
        avg_ttft_ms?: number;
        requests?: number;
      }[]) {
        map[String(row.id ?? row.name)] = {
          tokens: (row.input_tokens || 0) + (row.output_tokens || 0) + (row.cached_tokens || 0),
          latency: row.avg_latency_ms ?? 0,
          ttft: row.avg_ttft_ms ?? 0,
          requests: row.requests ?? 0,
        };
      }
      providersState.providerBreakdown = map;
    } catch {
      /* ignore */
    }
  }

  async function loadOAuth() {
    try {
      const d = await oauthClient.providers();
      providersState.oauthProviders = (d && d.providers) || [];
    } catch {
      /* ignore */
    }
  }

  async function loadProviders() {
    if (providersState.providers.length === 0) providersState.loadingProviders = true;
    try {
      const d = await providersClient.list();
      const list = ((d && d.data) || []) as ProviderRow[];
      providersState.providers.splice(0, providersState.providers.length, ...list);
      providersState.providerLoadError = '';
      await Promise.all(list.map((p) => loadModels(p.id)));
      refreshAllModels();
      loadProviderBreakdown();
      loadOAuth();
      loadBreakers();
    } catch (e) {
      providersState.providerLoadError = 'Failed to load providers: ' + (e as Error).message;
    } finally {
      providersState.loadingProviders = false;
    }
  }

  // --------------------------------------------------------- provider actions --

  function openProviderModal(p: ProviderRow) {
    providerModalTrigger = captureFocus();
    providersState.providerModalId = p.id;
    providerModelSearch = '';
  }

  function closeProviderModal() {
    if (providersState.providerModalId === null) return;
    providersState.providerModalId = null;
    providerModelSearch = '';
    restoreFocus(providerModalTrigger);
    providerModalTrigger = null;
  }

  function openAddProvider() {
    addProviderTrigger = captureFocus();
    newProvider = { name: '', provider_type: 'auto', api_key: '', base_url: '' };
    fieldErrors.addName = '';
    providersState.showAddProvider = true;
  }

  function closeAddProvider() {
    if (!providersState.showAddProvider) return;
    providersState.showAddProvider = false;
    fieldErrors.addName = '';
    restoreFocus(addProviderTrigger);
    addProviderTrigger = null;
  }

  function closeEditProvider() {
    if (!providersState.editingProvider) return;
    providersState.editingProvider = null;
    fieldErrors.editName = '';
    restoreFocus(editProviderTrigger);
    editProviderTrigger = null;
  }

  async function addProvider() {
    if (dash.loading.addProvider) return;
    const name = newProvider.name.trim();
    const baseUrl = newProvider.base_url.trim();
    if (!name) {
      fieldErrors.addName = 'Name is required';
      document.getElementById('newProviderName')?.focus();
      return;
    }
    dash.loading.addProvider = true;
    try {
      await api('POST', '/api/providers', {
        name,
        api_key: '',
        provider_type: newProvider.provider_type,
        base_url: baseUrl || null,
      });
      newProvider = { name: '', provider_type: 'auto', api_key: '', base_url: '' };
      closeAddProvider();
      showToast('Provider added', 'success');
      await loadProviders();
    } catch (e) {
      showToast('Failed to add provider: ' + (e as Error).message, 'error');
    } finally {
      dash.loading.addProvider = false;
    }
  }

  function openEdit(p: ProviderRow) {
    editProviderTrigger = providersState.providerModalId !== null ? providerModalTrigger : captureFocus();
    providersState.providerModalId = null;
    providersState.editingProvider = p;
    fieldErrors.editName = '';
    editForm = {
      name: p.name,
      provider_type: p.provider_type || 'auto',
      api_key: '',
      base_url: p.base_url || '',
      is_active: p.is_active !== false,
      system_prompt: p.system_prompt || '',
      response_footer: p.response_footer || '',
      rpm: p.rpm == null ? '' : String(p.rpm),
      timeout_secs: p.timeout_secs == null ? '' : String(p.timeout_secs),
      custom_headers: (p.custom_headers || []).map((h) => ({ name: h.name, value: h.value })),
    };
  }

  async function saveEdit() {
    const editing = providersState.editingProvider as ProviderRow | null;
    if (!editing) return;
    if (!editForm.name) {
      fieldErrors.editName = 'Name is required';
      document.getElementById('editFormName')?.focus();
      return;
    }
    dash.loading.saveEdit = true;
    const payload: Record<string, unknown> = {
      name: editForm.name,
      provider_type: editForm.provider_type,
      base_url: editForm.base_url || null,
      is_active: editForm.is_active,
      system_prompt: editForm.system_prompt || '',
      response_footer: editForm.response_footer || '',
      rpm: editForm.rpm === '' ? null : Number(editForm.rpm),
      timeout_secs: editForm.timeout_secs === '' ? null : Number(editForm.timeout_secs),
      custom_headers: editForm.custom_headers.filter((h) => (h.name || '').trim() !== ''),
    };
    if (editForm.api_key && editForm.api_key !== '') {
      payload.api_key = editForm.api_key;
    }
    try {
      await api('PUT', `/api/providers/${editing.id}`, payload);
      closeEditProvider();
      await loadProviders();
    } catch (e) {
      showToast('Failed to update: ' + (e as Error).message, 'error');
    } finally {
      dash.loading.saveEdit = false;
    }
  }

  async function deleteProvider(id: string | number) {
    const target = providers.find((x) => x.id === id);
    const confirmed = await showConfirm(
      'Delete provider',
      'Delete ' + (target ? target.name : 'this provider') + ' and its model catalog? This action cannot be undone.',
      'Delete provider',
      { tone: 'danger' },
    );
    if (!confirmed) return;
    dash.loading.deleteProvider = String(id);
    try {
      await api('DELETE', `/api/providers/${id}`);
      showToast('Provider deleted', 'success');
      closeProviderModal();
      await loadProviders();
    } catch (e) {
      showToast('Failed to delete: ' + (e as Error).message, 'error');
    } finally {
      dash.loading.deleteProvider = null;
    }
  }

  async function toggleProviderActive(p: ProviderRow) {
    providerToggling = String(p.id);
    try {
      await api('PUT', `/api/providers/${p.id}`, { is_active: !(p.is_active !== false) });
      showToast(p.is_active ? 'Provider disabled' : 'Provider enabled', 'success');
      await loadProviders();
    } catch (e) {
      showToast('Toggle failed: ' + (e as Error).message, 'error');
    } finally {
      providerToggling = null;
    }
  }

  async function testProvider(id: string | number) {
    dash.loading.testProvider = String(id);
    try {
      const d = await providersClient.test(String(id));
      const valid = d.valid === true;
      providerTestResult = {
        ...providerTestResult,
        [String(id)]: { ok: valid, latency_ms: typeof d.latency_ms === 'number' ? d.latency_ms : null },
      };
      const msg = valid
        ? d.message + ' (' + fmtLatency(d.latency_ms) + ')'
        : 'Invalid: ' + (d.message || 'HTTP ' + 400);
      showToast((d.provider || 'Provider') + ': ' + msg, valid ? 'success' : 'error');
    } catch (e) {
      showToast('Test failed: ' + (e as Error).message, 'error');
    } finally {
      dash.loading.testProvider = null;
      await loadProviders();
    }
  }

  async function testAllProviders() {
    if (dash.loading.testAllProviders) return;
    const targets = providers.slice();
    if (!targets.length) return;
    dash.loading.testAllProviders = true;
    let validCount = 0;
    try {
      for (const p of targets) {
        dash.loading.testProvider = String(p.id);
        try {
          const r = await providersClient.test(String(p.id));
          const ok = r.valid === true;
          if (ok) validCount++;
          providerTestResult = {
            ...providerTestResult,
            [String(p.id)]: { ok, latency_ms: typeof r.latency_ms === 'number' ? r.latency_ms : null },
          };
        } catch {
          /* ignore */
        }
      }
      const failCount = targets.length - validCount;
      showToast('Test complete: ' + validCount + ' valid, ' + failCount + ' invalid out of ' + targets.length + ' providers', failCount === 0 ? 'success' : 'info');
    } finally {
      dash.loading.testProvider = null;
      dash.loading.testAllProviders = false;
      await loadProviders();
    }
  }

  async function getModels(id: string | number) {
    dash.loading.getModels = String(id);
    try {
      const d = (await api('POST', `/api/providers/${id}/models`)) as { models?: unknown[]; provider?: string; message?: string };
      if (d.models && d.models.length > 0) {
        showToast('Fetched ' + d.models.length + ' models from ' + d.provider, 'success');
      } else {
        showToast(d.message || 'No models found', 'info');
      }
      await loadModels(id);
    } catch (e) {
      showToast('Failed to fetch models: ' + (e as Error).message, 'error');
    } finally {
      dash.loading.getModels = null;
    }
  }

  async function testProviderModel(providerId: string | number, modelId: string) {
    const key = providerId + ':' + modelId;
    modelTesting[key] = true;
    try {
      const d = await providerModelsClient.test(String(providerId), String(modelId));
      let msg = d.valid ? d.model + ': working (' + fmtLatency(d.latency_ms) + ')' : d.model + ': ' + d.message;
      if (d.auto_disabled) msg += ' (auto-disabled, enable it to try again)';
      showToast(msg, d.valid ? 'success' : 'error');
      await loadModels(providerId);
    } catch (e) {
      showToast('Test failed: ' + (e as Error).message, 'error');
    } finally {
      modelTesting[key] = false;
    }
  }

  async function testAllProviderModels(providerId: string | number) {
    if (dash.loading.testAllModels[providerId]) return;
    let modelList = ((providersState.providerModels[providerId] || []) as ModelRow[]).filter((m) => m.enabled !== false);
    if (modelList.length === 0 && !(providersState.providerModels[providerId] || []).length) {
      await getModels(providerId);
      modelList = ((providersState.providerModels[providerId] || []) as ModelRow[]).filter((m) => m.enabled !== false);
    }
    if (modelList.length === 0) {
      showToast('No models to test. Fetch models first or enable a few models', 'info');
      return;
    }
    const provider = providers.find((p) => p.id === providerId);
    const endpoint = ((provider && provider.base_url) || '').trim();
    if (endpoint) {
      dash.loading.testAllModels[providerId] = true;
      testAllProgress[providerId] = { total: modelList.length, done: 0, valid: 0, fail: 0, checking: true };
      try {
        const ctrl = new AbortController();
        const timer = setTimeout(() => ctrl.abort(), 8000);
        try {
          // Through the gateway, not straight to the provider: a browser-side
          // fetch depends on the upstream's CORS and mixed-content rules, and
          // would probe from the operator's IP rather than the server's.
          await providersClient.preflight({
            name: provider?.name,
            provider_type: provider?.provider_type,
            base_url: endpoint,
          }, ctrl.signal);
        } finally {
          clearTimeout(timer);
        }
      } catch {
        delete testAllProgress[providerId];
        delete dash.loading.testAllModels[providerId];
        showToast('Endpoint unreachable: ' + endpoint + '. Check the provider base URL before testing models', 'error');
        return;
      }
      testAllProgress[providerId] = { total: modelList.length, done: 0, valid: 0, fail: 0, checking: false };
    }
    dash.loading.testAllModels[providerId] = true;
    let validCount = 0;
    let failCount = 0;
    let autoDisabled = 0;
    testAllProgress[providerId] = { total: modelList.length, done: 0, valid: 0, fail: 0, checking: false };
    for (let idx = 0; idx < modelList.length; idx++) {
      const m = modelList[idx];
      const mtKey = providerId + ':' + m.model_id;
      modelTesting[mtKey] = true;
      try {
        const ctrl = new AbortController();
        const timer = setTimeout(() => ctrl.abort(), 12000);
        try {
          const d = await providerModelsClient.test(String(providerId), String(m.model_id), ctrl.signal);
          if (d.valid) validCount++;
          else failCount++;
          if (d.auto_disabled) autoDisabled++;
        } finally {
          clearTimeout(timer);
        }
      } catch {
        failCount++;
      }
      modelTesting[mtKey] = false;
      testAllProgress[providerId] = { total: modelList.length, done: idx + 1, valid: validCount, fail: failCount, checking: false };
    }
    delete testAllProgress[providerId];
    delete dash.loading.testAllModels[providerId];
    await loadModels(providerId);
    const note = autoDisabled ? ', ' + autoDisabled + ' auto-disabled' : '';
    showToast('Test complete: ' + validCount + ' valid, ' + failCount + ' invalid out of ' + modelList.length + ' models' + note, failCount === 0 ? 'success' : 'info');
  }

  // -------------------------------------------------------- key management --

  async function addProviderKey(pid: string | number) {
    const list = [...new Set((newKeyInput || '').split(/\r?\n/).map((s) => s.trim()).filter(Boolean))];
    if (!list.length) {
      showToast('Paste an API key first', 'error');
      return;
    }
    dash.loading.addProviderKey = String(pid);
    try {
      const body = list.length === 1 ? { api_key: list[0] } : { keys: list };
      const d = await providerModelsClient.addKey(String(pid), body);
      const n = d.added || 0;
      showToast('Added ' + n + ' keys', n ? 'success' : 'info');
      newKeyInput = '';
      closeAddSecret();
      await loadProviders();
    } catch (e) {
      showToast('Failed to add keys: ' + (e as Error).message, 'error');
    } finally {
      dash.loading.addProviderKey = null;
    }
  }

  async function deleteProviderKey(p: ProviderRow, k: ProviderKey) {
    const primary = k.is_primary;
    const ok = await showConfirm(
      'Delete key',
      primary
        ? 'Delete the primary credential from ' + p.name + '? This action cannot be undone.'
        : 'Delete this rotation key from ' + p.name + '? This action cannot be undone.',
      'Delete',
      { tone: 'danger' },
    );
    if (!ok) return;
    keyDeleting = primary ? 'primary' : String(k.id);
    try {
      const url = primary ? `/api/providers/${p.id}/key` : `/api/providers/${p.id}/keys/${k.id}`;
      await api('DELETE', url);
      showToast(primary ? 'Primary credential deleted' : 'Key removed from rotation', 'success');
      await loadProviders();
    } catch (e) {
      showToast('Failed to delete key: ' + (e as Error).message, 'error');
    } finally {
      keyDeleting = null;
    }
  }

  async function toggleProviderKeyActive(p: ProviderRow, k: ProviderKey) {
    keyUpdating = String(k.id);
    try {
      await api('PUT', `/api/providers/${p.id}/keys/${k.id}`, { is_active: !k.is_active });
      showToast(k.is_active ? 'API key disabled' : 'API key enabled', 'success');
      await loadProviders();
    } catch (e) {
      showToast('Failed to update: ' + (e as Error).message, 'error');
    } finally {
      keyUpdating = null;
    }
  }

  function visibleApiKeys(keys: ProviderKey[], id: string | number): ProviderKey[] {
    const shown = secretShown[id] || SECRET_CHUNK;
    return keys.slice(0, shown);
  }

  function secretKeysHidden(keys: ProviderKey[], id: string | number): number {
    return Math.max(0, keys.length - visibleApiKeys(keys, id).length);
  }

  function showMoreSecrets(id: string | number) {
    secretShown[id] = (secretShown[id] || SECRET_CHUNK) + SECRET_CHUNK;
  }

  // ------------------------------------------------------ model list helpers --

  function filteredProviderModels(id: string | number): ModelRow[] {
    const list = (providersState.providerModels[id] || []) as ModelRow[];
    const q = providerModelSearch.trim().toLowerCase();
    if (!q) return list;
    return list.filter(
      (m) =>
        m.model_id.toLowerCase().includes(q) ||
        (m.alias || '').toLowerCase().includes(q) ||
        (m.display_name || '').toLowerCase().includes(q),
    );
  }

  function visibleProviderModels(id: string | number): ModelRow[] {
    const list = filteredProviderModels(id);
    const q = providerModelSearch.trim().toLowerCase();
    if (q) return list;
    const shown = modelShown[id] || MODEL_CHUNK;
    return list.slice(0, shown);
  }

  function modelRowsHidden(id: string | number): number {
    return Math.max(0, filteredProviderModels(id).length - visibleProviderModels(id).length);
  }

  function showMoreModels(id: string | number) {
    modelShown[id] = (modelShown[id] || MODEL_CHUNK) + MODEL_CHUNK;
  }

  function beginAddModel(id: string | number) {
    newModelId = '';
    addingModel = id;
  }

  async function saveModel(p: ProviderRow) {
    const model_id = newModelId.trim();
    if (!model_id) {
      showToast('Model ID is required', 'error');
      return;
    }
    try {
      await catalogClient.addModel(String(p.id), { model_id });
      showToast('Model added ' + model_id, 'success');
      addingModel = null;
      await reloadModels(p.id);
    } catch (e) {
      showToast('Failed to add model: ' + (e as Error).message, 'error');
    }
  }

  async function deleteModel(p: ProviderRow, m: ModelRow) {
    const ok = await showConfirm('Delete model', 'Delete "' + m.model_id + '" from this provider?');
    if (!ok) return;
    try {
      await catalogClient.removeModel(String(p.id), String(m.model_id));
      showToast('Model deleted ' + m.model_id, 'success');
      await reloadModels(p.id);
    } catch (e) {
      showToast('Model deletion failed: ' + (e as Error).message, 'error');
    }
  }

  async function bulkModels(providerId: string | number, action: string) {
    modelBulkLoading = String(providerId);
    try {
      const d = await providerModelsClient.bulk(String(providerId), action);
      showToast('Updated ' + (d.updated || 0) + ' models', 'success');
      await reloadModels(providerId);
    } catch (e) {
      showToast('Bulk action failed: ' + (e as Error).message, 'error');
    } finally {
      modelBulkLoading = null;
    }
  }

  async function bulkDeleteModels(providerId: string | number, action: string, label: string) {
    const ok = await showConfirm('Delete model', 'Delete all ' + label + ' models for this provider? This action cannot be undone.', 'Delete', { tone: 'danger' });
    if (!ok) return;
    await bulkModels(providerId, action);
  }

  async function deleteAllProviderModels(p: ProviderRow) {
    const ok = await showConfirm('Delete all models', 'Delete every model for this provider? This action cannot be undone.', 'Delete', { tone: 'danger' });
    if (!ok) return;
    await bulkModels(p.id, 'delete_all');
  }

  // --------------------------------------------------------- catalog (edit/clone) --

  function transformModelName(providerId: string | number, modelId: string): string {
    const mid = String(modelId);
    const p = providers.find((x) => x.id === providerId);
    if (p) return p.name + '/' + mid;
    return mid;
  }

  function modelClientName(row: ModelRow & { provider_name?: string }): string {
    const alias = (row.alias || '').trim();
    return (row.provider_name || '') + '/' + (alias || row.model_id);
  }

  function copyModelName(row: ModelRow & { provider_name?: string }) {
    copyText(modelClientName(row), 'Model name');
  }

  function copyModel(id: string) {
    copyText(id, 'Model ID');
  }

  async function toggleModelEnabled(row: ModelRow, group: { provider_id: string | number }) {
    const targetId = group.provider_id;
    const next = !(row.enabled !== false);
    const key = targetId + ':' + row.model_id;
    modelToggling[key] = true;
    try {
      await catalogClient.setEnabled(String(targetId), { model_id: String(row.model_id), enabled: next });
      showToast(next ? 'Model enabled' : 'Model disabled', 'success');
      await reloadModels(targetId);
    } catch (e) {
      showToast('Failed to toggle: ' + (e as Error).message, 'error');
    } finally {
      modelToggling[key] = false;
    }
  }

  interface CatalogGroup {
    provider_id: string | number;
    provider_name?: string;
  }

  function catalogResetTarget(group: CatalogGroup) {
    return { targetId: group.provider_id, base: '/api/catalog/provider/' };
  }

  async function reloadAfterCatalogReset(target: { targetId: string | number }) {
    await reloadModels(target.targetId);
  }

  async function resetCatalogField(group: CatalogGroup, field: string, modelId: string | null) {
    const target = catalogResetTarget(group);
    const key = target.targetId + ':' + (modelId || '*') + ':' + field;
    catalogResetting[key] = true;
    try {
      const body: Record<string, unknown> = modelId ? { model_id: modelId } : {};
      body[field] = true;
      const d = (await api('PUT', target.base + target.targetId + '/reset', body)) as { updated?: number };
      const what = ({ alias: 'Model name', system_prompt: 'System prompt', response_footer: 'Response footer' } as Record<string, string>)[field] || field;
      showToast(
        modelId ? what + ' reset' : what + ' reset on ' + (d.updated || 0) + ' models',
        'success',
      );
      await reloadAfterCatalogReset(target);
    } catch (e) {
      showToast('Failed to reset: ' + (e as Error).message, 'error');
    } finally {
      catalogResetting[key] = false;
    }
  }

  function resetModelField(row: ModelRow, group: CatalogGroup, field: string) {
    return resetCatalogField(group, field, row.model_id);
  }

  function resetModelGroup(group: CatalogGroup, field: string) {
    return resetCatalogField(group, field, null);
  }

  function catalogResetCounts(rows: ModelRow[]) {
    let alias = 0;
    let prompt = 0;
    let footer = 0;
    for (const r of rows || []) {
      if ((r.alias || '').trim()) alias++;
      if ((r.system_prompt || '').trim()) prompt++;
      if ((r.response_footer || '').trim()) footer++;
    }
    return { alias, prompt, footer };
  }

  function resetModelAliases(p: ProviderRow) {
    return resetModelGroup({ provider_id: p.id }, 'alias');
  }

  function resetModelPrompts(p: ProviderRow) {
    return resetModelGroup({ provider_id: p.id }, 'system_prompt');
  }

  function openCatalogClone(row: ModelRow, group: CatalogGroup) {
    catalogCloneTrigger = captureFocus();
    const g = group || {};
    modelsState.catalogClone = {
      targetId: g.provider_id || row.provider_id,
      providerName: g.provider_name || row.provider_name,
      sourceModelId: row.model_id,
      sourceDisplay: row.display_name || row.model_id,
      name: '',
      system_prompt: row.system_prompt || '',
      saving: false,
    } as CatalogClone;
  }

  function closeCatalogClone() {
    if (!modelsState.catalogClone) return;
    modelsState.catalogClone = null;
    restoreFocus(catalogCloneTrigger);
    catalogCloneTrigger = null;
  }

  async function saveCatalogClone() {
    const c = catalogClone;
    if (!c) return;
    const name = (c.name || '').trim();
    if (!name) {
      showToast('Name for the cloned model is required', 'error');
      return;
    }
    c.saving = true;
    try {
      const d = await catalogClient.clone(String(c.targetId), {
        source_model_id: c.sourceModelId,
        name,
        system_prompt: c.system_prompt,
      });
      showToast('Cloned ' + c.sourceModelId + ' as ' + d.model_id, 'success');
      await reloadModels(c.targetId);
      closeCatalogClone();
    } catch (err) {
      showToast('Failed to clone: ' + (err as Error).message, 'error');
    } finally {
      if (modelsState.catalogClone) (modelsState.catalogClone as CatalogClone).saving = false;
    }
  }

  function openCatalogEdit(row: ModelRow, group: CatalogGroup) {
    catalogEditTrigger = captureFocus();
    const g = group || {};
    modelsState.catalogEdit = {
      targetId: g.provider_id || row.provider_id,
      providerName: g.provider_name || row.provider_name,
      modelId: row.model_id,
      alias: row.alias || '',
      system_prompt: row.system_prompt || '',
      response_footer: row.response_footer || '',
      modality: row.modality || '',
      clone_of: row.clone_of || '',
      saving: false,
    } as CatalogEdit;
  }

  function closeCatalogEdit() {
    if (!modelsState.catalogEdit) return;
    modelsState.catalogEdit = null;
    restoreFocus(catalogEditTrigger);
    catalogEditTrigger = null;
  }

  function catalogSaving(): boolean {
    return !!(catalogEdit && catalogEdit.saving);
  }

  async function saveCatalogEdit() {
    const e = catalogEdit;
    if (!e) return;
    e.saving = true;
    try {
      await catalogClient.update(String(e.targetId), {
        model_id: e.modelId,
        alias: e.alias,
        system_prompt: e.system_prompt,
        response_footer: e.response_footer,
        modality: e.modality,
      });
      showToast('Model updated', 'success');
      await reloadModels(e.targetId);
      closeCatalogEdit();
    } catch (err) {
      showToast('Failed to save: ' + (err as Error).message, 'error');
    } finally {
      if (modelsState.catalogEdit) (modelsState.catalogEdit as CatalogEdit).saving = false;
    }
  }

  // ------------------------------------------------------------- OAuth --


  function filteredOAuthModels(): ModelRow[] {
    const q = oauthModelQuery.trim().toLowerCase();
    if (!q) return oauthDetailModels;
    return oauthDetailModels.filter(
      (m) =>
        (m.model_id || '').toLowerCase().includes(q) ||
        ((m.display_name || '') || '').toLowerCase().includes(q),
    );
  }

  function openOAuthDetail(p: OAuthProvider) {
    oauthDetailTrigger = captureFocus();
    providersState.oauthDetail = p;
    oauthDetailModels = [];
    loadOAuthSecretConfig(p.id);
  }

  function closeOAuthDetail() {
    if (providersState.oauthDetail === null) return;
    providersState.oauthDetail = null;
    oauthDetailModels = [];
    restoreFocus(oauthDetailTrigger);
    oauthDetailTrigger = null;
  }

  async function loadOAuthSecretConfig(id: string) {
    try {
      const d = await oauthClient.getSecret(String(id));
      oauthSecretConfigured = !!d.configured;
    } catch {
      /* ignore */
    }
  }

  async function saveOAuthSecret(p: OAuthProvider) {
    const secret = oauthSecretValue.trim();
    oauthSecretSaving = true;
    try {
      const d = await oauthClient.setSecret(String(p.id), secret);
      oauthSecretConfigured = !!d.configured;
      oauthSecretValue = '';
      showToast(d.configured ? 'Client secret saved (encrypted)' : 'Client secret cleared', 'success');
    } catch (e) {
      showToast('Failed to save client secret: ' + (e as Error).message, 'error');
    } finally {
      oauthSecretSaving = false;
    }
  }

  async function clearOAuthSecret(p: OAuthProvider) {
    const ok = await showConfirm('Clear client secret', 'Delete the stored OAuth client secret for ' + p.name + '? This action cannot be undone.', 'Clear', { tone: 'danger' });
    if (!ok) return;
    oauthSecretValue = '';
    await saveOAuthSecret(p);
  }

  async function startOAuth(id: string) {
    oauthBusy = id;
    try {
      const j = await oauthClient.connect(String(id));
      if (j.authorize_url) {
        window.open(j.authorize_url, '_blank');
        const pollEnd = Date.now() + 120000;
        const iv = setInterval(async () => {
          await loadOAuth();
          const p = (providersState.oauthProviders as OAuthProvider[]).find((x) => x.id === id);
          if (p && p.connected) {
            if (oauthDetail && oauthDetail.id === id) {
              providersState.oauthDetail = { ...p };
            }
            clearInterval(iv);
            return;
          }
          if (Date.now() >= pollEnd) clearInterval(iv);
        }, 3000);
      }
    } catch (e) {
      showToast('Failed to connect OAuth: ' + (e as Error).message, 'error');
    } finally {
      oauthBusy = null;
    }
  }

  async function disconnectOAuth(providerId: string, connId: string | number) {
    const ok = await showConfirm('Delete account', 'Disconnect this account from the provider? This action cannot be undone.', 'Delete', { tone: 'danger' });
    if (!ok) return;
    try {
      await oauthClient.disconnectConnection(String(providerId), connId);
      showToast('Account deleted', 'success');
      await loadOAuth();
    } catch (e) {
      showToast('Failed to disconnect: ' + (e as Error).message, 'error');
    }
  }

  async function disconnectOAuthAll(p: OAuthProvider) {
    const conns = p.connections || [];
    const ok = await showConfirm('Delete provider', 'Disconnect ' + conns.length + (conns.length === 1 ? ' account' : ' accounts') + ' from ' + p.name + '? This action cannot be undone.', 'Disconnect provider', { tone: 'danger' });
    if (!ok) return;
    let failed = 0;
    let lastErr = '';
    for (const c of conns) {
      try {
        await oauthClient.disconnectConnection(String(p.id), c.id);
      } catch (e) {
        failed++;
        lastErr = (e as Error).message;
      }
    }
    await loadOAuth();
    if (failed) {
      showToast('Failed to disconnect ' + failed + (failed === 1 ? ' account' : ' accounts') + ': ' + lastErr, 'error');
      return;
    }
    showToast('Provider disconnected', 'success');
    closeOAuthDetail();
  }

  async function loadOAuthModels(id: string) {
    oauthDetailLoading = true;
    try {
      const d = await oauthClient.models(String(id));
      oauthDetailModels = ((d && d.data) || []).map((m) => ({ ...m, display_name: m.display_name ?? undefined }));
    } catch {
      oauthDetailModels = [];
    } finally {
      oauthDetailLoading = false;
    }
  }

  async function testOAuth(id: string) {
    oauthTesting = id;
    try {
      const j = await oauthClient.testProvider(String(id));
      showToast('Connected · ' + fmtLatency(j.latency_ms), 'success');
    } catch (e) {
      showToast('Test failed: ' + (e as Error).message, 'error');
    } finally {
      oauthTesting = null;
    }
  }

  async function oauthTestModel(p: OAuthProvider, m: string) {
    oauthTestingModel = m;
    try {
      const j = await oauthClient.testModel(String(p.id), m);
      oauthModelLatency[m] = fmtLatency(j.latency_ms);
      oauthModelResult[m] = { ok: true, latency: j.latency_ms };
      showToast('OK · ' + fmtLatency(j.latency_ms), 'success');
    } catch (e) {
      oauthModelResult[m] = { ok: false };
      showToast('Test failed: ' + (e as Error).message, 'error');
    } finally {
      oauthTestingModel = null;
    }
  }

  async function testAllOAuthModels(p: OAuthProvider) {
    if (oauthDetailModels.length === 0 && !oauthDetailLoading) {
      await loadOAuthModels(p.id);
    }
    if (oauthDetailModels.length === 0) {
      showToast('No models to test. Connect an account and fetch models first', 'info');
      return;
    }
    for (const m of oauthDetailModels) {
      await oauthTestModel(p, m.model_id);
    }
  }

  async function bulkOAuthByResult(p: OAuthProvider, action: string) {
    const deleting = action === 'delete_failed' || action === 'delete_untested';
    if (deleting) {
      const n = oauthDetailModels.filter((m) => {
        const r = oauthModelResult[m.model_id];
        return action === 'delete_failed' ? (r && r.ok === false) : !r;
      }).length;
      if (!n) {
        showToast('No matching models', 'info');
        return;
      }
      const ok = await showConfirm('Delete model', 'Delete ' + n + (n === 1 ? ' model' : ' models') + '? This action cannot be undone.');
      if (!ok) return;
    }
    for (const m of [...oauthDetailModels]) {
      const r = oauthModelResult[m.model_id];
      const failed = r && r.ok === false;
      const untested = !r;
      if (action === 'disable_failed' && failed) await oauthToggleModel(p, m.model_id, false);
      else if (action === 'delete_failed' && failed) await oauthDeleteModel(p, m.model_id, true);
      else if (action === 'disable_untested' && untested) await oauthToggleModel(p, m.model_id, false);
      else if (action === 'delete_untested' && untested) await oauthDeleteModel(p, m.model_id, true);
    }
  }

  async function saveOAuthModel(p: OAuthProvider) {
    const mid = newOAuthModelId.trim();
    if (!mid) return;
    try {
      await oauthClient.addModel(String(p.id), { model_id: mid });
      newOAuthModelId = '';
      addingOAuthModel = false;
      await loadOAuthModels(p.id);
    } catch (e) {
      showToast('Failed to add: ' + (e as Error).message, 'error');
    }
  }

  async function oauthToggleModel(p: OAuthProvider, m: string, enabled: boolean) {
    oauthTogglingModel = m;
    try {
      await oauthClient.setModelEnabled(String(p.id), m, enabled);
      await loadOAuthModels(p.id);
    } catch (e) {
      showToast('Failed to update: ' + (e as Error).message, 'error');
    } finally {
      oauthTogglingModel = null;
    }
  }

  async function oauthDeleteModel(p: OAuthProvider, m: string, confirmed = false) {
    if (!confirmed && !(await showConfirm('Delete model', 'Delete "' + m + '" from ' + p.name + '? This action cannot be undone.'))) return;
    oauthDeletingModel = m;
    try {
      await oauthClient.deleteModel(String(p.id), m);
      await loadOAuthModels(p.id);
    } catch (e) {
      showToast('Failed to delete: ' + (e as Error).message, 'error');
    } finally {
      oauthDeletingModel = null;
    }
  }

  async function bulkOAuthModels(p: OAuthProvider, action: string) {
    oauthBulk = action;
    try {
      await oauthClient.bulkModels(String(p.id), action);
      await loadOAuthModels(p.id);
    } catch (e) {
      showToast('Bulk action failed: ' + (e as Error).message, 'error');
    } finally {
      oauthBulk = null;
    }
  }

  // ------------------------------------------------------------- connection --


  function connectionChoiceIs(id: string | number): boolean {
    return idText(connectionChoice) === idText(id);
  }

  function connectionOptionClass(px: ProxyRow): string {
    return (connectionChoiceIs(px.id) ? 'prov-conn-opt-on' : '') + (px.is_active ? '' : ' prov-conn-opt-off');
  }


  function openConnection(p: ProviderRow) {
    connectionTrigger = captureFocus();
    providersState.connectionProviderId = p.id;
    connectionChoice = connChoice(p);
  }

  function closeConnection() {
    if (providersState.connectionProviderId === null) return;
    providersState.connectionProviderId = null;
    connectionChoice = '';
    restoreFocus(connectionTrigger);
    connectionTrigger = null;
  }

  function openAddSecret() {
    addSecretTrigger = captureFocus();
    addingSecret = true;
  }

  function closeAddSecret() {
    if (!addingSecret) return;
    addingSecret = false;
    restoreFocus(addSecretTrigger);
    addSecretTrigger = null;
  }

  async function saveConnection(p: ProviderRow) {
    const target = connectionChoice === 'direct' ? null : connectionChoice;
    if (target === providerProxyId(p)) {
      closeConnection();
      return;
    }
    connectionSaving = String(p.id);
    try {
      await miscClient.assignProviders([String(p.id)], target);
      showToast(p.name + ' now exits ' + (target === null ? 'directly' : 'via ' + (proxyById(target)?.name || 'that route')), 'success');
      closeConnection();
      await loadProviders();
    } catch (e) {
      showToast('Failed to change connection: ' + (e as Error).message, 'error');
    } finally {
      connectionSaving = null;
    }
  }

  // ------------------------------------------------------------ menus / keys --

  function toggleMenu(key: string) {
    menuOpen[key] = !menuOpen[key];
  }

  function closeMenus() {
    for (const k of Object.keys(menuOpen)) menuOpen[k] = false;
  }

  function onPointerDown(e: PointerEvent) {
    const t = e.target as HTMLElement | null;
    if (t && t.closest && t.closest('.ui-menu-wrap')) return;
    closeMenus();
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.key !== 'Escape') return;
    if (catalogEdit) {
      e.preventDefault();
      closeCatalogEdit();
      return;
    }
    if (catalogClone) {
      e.preventDefault();
      closeCatalogClone();
      return;
    }
    if (addingSecret) {
      e.preventDefault();
      closeAddSecret();
      if (providersState.providerModalId !== null) closeProviderModal();
      return;
    }
    if (providersState.connectionProviderId !== null) {
      e.preventDefault();
      closeConnection();
      return;
    }
    if (providersState.showAddProvider) {
      e.preventDefault();
      closeAddProvider();
      return;
    }
    if (providersState.editingProvider !== null) {
      e.preventDefault();
      closeEditProvider();
      return;
    }
    if (providersState.oauthDetail !== null) {
      e.preventDefault();
      closeOAuthDetail();
      return;
    }
    if (providersState.providerModalId !== null) {
      e.preventDefault();
      closeProviderModal();
      return;
    }
  }

  async function bootstrap() {
    if (providersState.providers.length > 0) {
      await Promise.all(providersState.providers.map((p) => loadModels(p.id)));
      loadProviderBreakdown();
      loadOAuth();
      loadBreakers();
    } else {
      await loadProviders();
    }
  }

  onMount(() => {
    readFilterUrl();
    window.addEventListener('keydown', onKeydown);
    window.addEventListener('pointerdown', onPointerDown);
    bootstrap();
    return () => {
      window.removeEventListener('keydown', onKeydown);
      window.removeEventListener('pointerdown', onPointerDown);
    };
  });
</script>

<div class="ui-page prov-page">
  <header class="ui-page-head prov-page-head">
    <div class="min-w-0">
      <span class="page-head-kicker">Gateway / Provider</span>
      <h1 class="ui-page-title">Provider connections</h1>
      <p class="ui-page-sub">Upstream endpoints, credentials, models.</p>
    </div>
    <div class="ui-page-actions prov-page-actions">
      <div class="ui-summary" aria-label="Provider summary">
        <span><b>{customProviderList().length}</b> configured</span>
        <span><b>{customProviderActiveCount()}</b> active</span>
      </div>
      {#if customProviderList().length > 0}
        <button type="button" onclick={openAddProvider} class="ui-btn ui-btn-primary">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>
          Add provider
        </button>
      {/if}
    </div>
  </header>

  {#if providersState.showAddProvider}
    <div class="ui-scrim ui-scrim-top" role="presentation" tabindex="-1"
      onclick={(e) => { if (e.target === e.currentTarget) closeAddProvider(); }}
      use:modalFocus={() => providersState.showAddProvider}>
      <!-- svelte-ignore a11y_no_noninteractive_element_to_interactive_role -->
      <form class="ui-modal prov-form-modal" role="dialog" aria-modal="true" aria-labelledby="addProviderTitle"
        onsubmit={(e) => { e.preventDefault(); addProvider(); }}>
        <header class="ui-modal-head">
          <div class="min-w-0"><h2 id="addProviderTitle" class="ui-modal-title">Add new provider</h2></div>
          <button type="button" onclick={closeAddProvider} class="ui-icon-btn" aria-label="Close">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
          </button>
        </header>
        <div class="ui-modal-body">
          <div class="ui-field">
            <label for="newProviderName">Name</label>
            <input id="newProviderName" bind:value={newProvider.name} type="text" class="ui-input"
              placeholder="e.g. anthropic-main"
              aria-invalid={!!fieldErrors.addName}
              aria-describedby="newProviderNameHelp"
              oninput={() => (fieldErrors.addName = '')}>
            <p id="newProviderNameHelp" class="ui-help">Unique name used as the basis for this provider's gateway routing.</p>
            {#if fieldErrors.addName}
              <p class="ui-error" role="alert">{fieldErrors.addName}</p>
            {/if}
          </div>
          <div class="ui-field">
            <label for="newProviderBaseUrl">Endpoint (optional)</label>
            <input id="newProviderBaseUrl" bind:value={newProvider.base_url} type="text" class="ui-input ui-mono" placeholder="https://api.anthropic.com" aria-describedby="newProviderBaseUrlHelp">
          </div>
        </div>
        <footer class="ui-modal-foot">
          <button type="button" onclick={closeAddProvider} class="ui-btn ui-btn-ghost">Cancel</button>
          <button type="submit" class="ui-btn ui-btn-primary" class:is-loading={dash.loading.addProvider}>
            <span>{dash.loading.addProvider ? 'Saving…' : 'Add provider'}</span>
          </button>
        </footer>
      </form>
    </div>
  {/if}

  {#if providersState.editingProvider}
    <div class="ui-scrim ui-scrim-top" role="presentation" tabindex="-1"
      onclick={(e) => { if (e.target === e.currentTarget) closeEditProvider(); }}
      use:modalFocus={() => providersState.editingProvider !== null}>
      <!-- svelte-ignore a11y_no_noninteractive_element_to_interactive_role -->
      <form class="ui-modal prov-form-modal" role="dialog" aria-modal="true" aria-labelledby="editProviderTitle"
        onsubmit={(e) => { e.preventDefault(); saveEdit(); }}>
        <header class="ui-modal-head prov-modal-head">
          <div class="prov-av" class:prov-av-accent={editForm.is_active} class:prov-av-off={!editForm.is_active}>
            <span>{editForm.name ? editForm.name.charAt(0).toUpperCase() : 'P'}</span>
          </div>
          <div class="min-w-0 flex-1">
            <h2 id="editProviderTitle" class="ui-modal-title truncate">{editForm.name || '-'}</h2>
            <div class="ui-muted text-xs truncate mono-t prov-modal-sub"><span>{editForm.base_url || '(none)'}</span></div>
          </div>
          <button type="button" onclick={closeEditProvider} class="ui-icon-btn" aria-label="Close">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
          </button>
        </header>
        <div class="ui-modal-body pm-edit-body">
          <div class="ui-field">
            <label for="editFormName">Name</label>
            <input id="editFormName" bind:value={editForm.name} type="text" class="ui-input ui-mono"
              placeholder="provider-name"
              aria-invalid={!!fieldErrors.editName}
              aria-describedby="editFormNameHelp"
              oninput={() => (fieldErrors.editName = '')}>
            {#if fieldErrors.editName}
              <p class="ui-error" role="alert">{fieldErrors.editName}</p>
            {/if}
          </div>
          <div class="ui-field">
            <label for="editFormBaseUrl">Endpoint</label>
            <input id="editFormBaseUrl" bind:value={editForm.base_url} type="text" class="ui-input ui-mono" placeholder="https://…" aria-describedby="editFormBaseUrlHelp">
          </div>
          <div class="ui-field">
            <label for="editFormSystemPrompt">Prompt</label>
            <textarea id="editFormSystemPrompt" bind:value={editForm.system_prompt} rows="2" class="ui-textarea ui-mono" placeholder="Injected into every request; lowest priority."></textarea>
          </div>
          <div class="ui-field">
            <label for="editFormFooter">Footer</label>
            <textarea id="editFormFooter" bind:value={editForm.response_footer} rows="2" class="ui-textarea ui-mono" placeholder="Appended to every response; empty = global footer."></textarea>
          </div>
        </div>
        <footer class="ui-modal-foot">
          <button type="button" onclick={closeEditProvider} class="ui-btn ui-btn-ghost">Cancel</button>
          <button type="submit" class="ui-btn ui-btn-primary" class:is-loading={dash.loading.saveEdit}>
            <span>{dash.loading.saveEdit ? 'Saving…' : 'Save'}</span>
          </button>
        </footer>
      </form>
    </div>
  {/if}

  {#if providersState.oauthDetail !== null && oauthDetail}
<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="fixed inset-0 z-modal flex items-center justify-center p-8 pm-backdrop bg-scrim"
      onclick={(e) => { if (e.target === e.currentTarget) closeOAuthDetail(); }}
      use:modalFocus={() => providersState.oauthDetail !== null}>
      <div class="bg-surface-2 rounded-xl w-full max-w-4xl flex flex-col pm-shell" role="dialog" aria-modal="true" aria-label="OAuth provider details">
        <div class="flex items-center justify-between gap-3 shrink-0 pm-header">
          <div class="flex items-center gap-3 min-w-0">
            <div class="prov-av" class:prov-av-accent={oauthEnabled(oauthDetail)} class:prov-av-off={!oauthEnabled(oauthDetail)}>
              <span>{oauthDetail.name.charAt(0).toUpperCase()}</span>
            </div>
            <div class="min-w-0 flex-1">
              <div class="flex items-center gap-2 min-w-0">
                <div class="text-lg font-medium truncate">{oauthDetail.name}</div>
                <span class="prov-flag">OAuth</span>
              </div>
              <div class="text-xs text-fg-muted font-mono truncate">{oauthDetail.flow}</div>
            </div>
          </div>
          <div class="flex items-center gap-3 shrink-0">
            {#if oauthEnabled(oauthDetail)}
              <span class="ui-status ui-status-ok">Active</span>
            {:else}
              <span class="ui-status ui-status-warn">Untested</span>
            {/if}
            <button onclick={closeOAuthDetail} aria-label="Close" class="ui-icon-btn">
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
            </button>
          </div>
        </div>
        <div class="px-5 py-3 bg-surface-0/40 shrink-0">
          <div class="ui-toolbar">
            <button type="button" onclick={() => testOAuth(oauthDetail.id)} class="ui-btn ui-btn-primary ui-btn-sm" class:is-loading={oauthTesting === oauthDetail.id}>
              <span>{oauthTesting === oauthDetail.id ? 'Checking…' : 'Check'}</span>
            </button>
            <button type="button" onclick={() => loadOAuthModels(oauthDetail.id)} class="ui-btn ui-btn-sm" class:is-loading={oauthDetailLoading}>
              <span>{oauthDetailLoading ? 'Fetching…' : 'Fetch'}</span>
            </button>
            <button type="button" onclick={() => startOAuth(oauthDetail.id)} class="ui-btn ui-btn-ghost ui-btn-sm" title="Add another account">Add account</button>
            <span class="text-xs ui-muted">{oauthDetail.account_count === 1 ? '1 account' : oauthDetail.account_count + ' accounts'}</span>
            <span class="ui-toolbar-spacer"></span>
            <div class="ui-menu-wrap">
              <button type="button" class="ui-icon-btn ui-icon-btn-sm" onclick={() => toggleMenu('oa-detail')} aria-expanded={menuOpen['oa-detail'] === true} aria-label="More actions">
                <svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="12" cy="5" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="12" cy="19" r="1.7"/></svg>
              </button>
              {#if menuOpen['oa-detail']}
                <div class="ui-menu">
                  <button type="button" class="is-danger" onclick={() => { disconnectOAuthAll(oauthDetail); closeMenus(); }}>Delete</button>
                </div>
              {/if}
            </div>
          </div>
        </div>
        <div class="px-5 py-3 bg-surface-0/40 shrink-0 pm-keys">
          <div class="flex items-center justify-between gap-3 mb-2">
            <div class="text-xs text-fg-muted font-medium">Accounts <span class="ui-num">{oauthDetail.connections ? oauthDetail.connections.length : 0}</span></div>
          </div>
          {#if (oauthDetail.connections || []).length > 0}
            <div class="pm-secrets-list">
              {#each oauthDetail.connections || [] as c (c.id)}
                <div class="pm-secrets-row">
                  <span class="prov-dot" class:is-off={c.active === false} title={c.active === false ? 'Disabled' : 'Active'}></span>
                  <span class="sr-only">{c.active === false ? 'Account disabled' : 'Account active'}</span>
                  <div class="flex items-center gap-2 flex-1 min-w-0">
                    <span class="pm-secrets-mask shrink-0">{c.email || 'account #' + c.id}</span>
                    <span class="flex-1"></span>
                    <button onclick={() => disconnectOAuth(oauthDetail.id, c.id)} class="prov-row-act is-danger" title="Delete this account" aria-label="Delete this account">
                      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
                    </button>
                  </div>
                </div>
              {/each}
            </div>
          {:else}
            <div class="state-empty prov-empty-sm">
              <p class="state-empty-title">No accounts yet</p>
              <p class="state-empty-text">Use "Add account" after signing in.</p>
            </div>
          {/if}
        </div>
        <div class="p-4 flex flex-col min-h-0 pm-models">
          <div class="mb-1 flex items-center justify-between pm-toolbar-head">
            <div class="text-xs text-fg-muted font-medium">Model <span class="ui-num">{oauthDetailModels.length}</span></div>
          </div>
          <div class="ui-toolbar">
            <input bind:value={oauthModelQuery} type="text" class="ui-input ui-input-sm" placeholder="Search" aria-label="Search models">
            <button type="button" onclick={() => testAllOAuthModels(oauthDetail)} class="ui-btn ui-btn-sm" disabled={oauthTestingModel !== null}>Test all models</button>
            {#if addingOAuthModel}
              <form class="inline-flex items-center gap-2" onsubmit={(e) => { e.preventDefault(); saveOAuthModel(oauthDetail); }}>
                <input bind:value={newOAuthModelId} type="text" class="ui-input ui-input-sm w-40" placeholder="model-id" onkeydown={(e) => { if ((e as KeyboardEvent).key === 'Escape') addingOAuthModel = false; }}>
                <button type="submit" class="ui-btn ui-btn-sm">Add</button>
                <button type="button" onclick={() => (addingOAuthModel = false)} class="ui-btn ui-btn-ghost ui-btn-sm">Cancel</button>
              </form>
            {:else}
              <button type="button" onclick={() => (addingOAuthModel = true)} class="ui-btn ui-btn-ghost ui-btn-sm" title="Add a model ID manually">Add model</button>
            {/if}
            <span class="ui-toolbar-spacer"></span>
            <div class="ui-menu-wrap">
              <button type="button" class="ui-icon-btn ui-icon-btn-sm" onclick={() => toggleMenu('oa-bulk')} aria-expanded={menuOpen['oa-bulk'] === true} aria-label="Bulk model actions">
                <svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="12" cy="5" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="12" cy="19" r="1.7"/></svg>
              </button>
              {#if menuOpen['oa-bulk']}
                <div class="ui-menu">
                  <button type="button" onclick={() => { bulkOAuthModels(oauthDetail, 'enable_all'); closeMenus(); }}>Enable all</button>
                  <button type="button" onclick={() => { bulkOAuthModels(oauthDetail, 'disable_all'); closeMenus(); }}>Disable all</button>
                  <hr>
                  <button type="button" class="is-danger" onclick={() => { bulkOAuthByResult(oauthDetail, 'disable_failed'); closeMenus(); }}>Disable failed</button>
                  <button type="button" class="is-danger" onclick={() => { bulkOAuthByResult(oauthDetail, 'delete_failed'); closeMenus(); }}>Delete failed</button>
                  <button type="button" onclick={() => { bulkOAuthByResult(oauthDetail, 'disable_untested'); closeMenus(); }}>Disable untested</button>
                  <button type="button" onclick={() => { bulkOAuthByResult(oauthDetail, 'delete_untested'); closeMenus(); }}>Delete untested</button>
                </div>
              {/if}
            </div>
          </div>
          <div class="pm-table-wrap">
            <table class="pm-table">
              <thead class="text-fg-muted">
                <tr>
                  <th scope="col" class="text-left px-3 py-2 rounded-l">Model</th>
                  <th scope="col" class="text-left px-3 py-2">Status</th>
                  <th scope="col" class="text-left px-3 py-2">Latency</th>
                  <th scope="col" class="text-right px-3 py-2 rounded-r">Actions</th>
                </tr>
              </thead>
              <tbody>
                {#each filteredOAuthModels() as m, i (m.model_id)}
                  <tr>
                    <td class="px-3 py-2">
                      <span class="pm-model-num pm-model-num-table">{i + 1}</span>
                      <span class="font-mono text-xs text-fg/80">{m.model_id}</span>
                      {#if m.display_name && m.display_name !== m.model_id}
                        <span class="block mt-1 text-xs text-fg-muted">{m.display_name}</span>
                      {/if}
                    </td>
                    <td class="px-3 py-2">
                      {#if m.enabled === false}
                        <div class="ui-status ui-status-idle">Disabled</div>
                      {:else}
                        <div class="ui-status ui-status-ok">Active</div>
                      {/if}
                    </td>
                    <td class="px-3 py-2 text-fg-muted text-xs">{oauthModelLatency[m.model_id] || '-'}</td>
                    <td class="px-3 py-2 text-right">
                      <div class="inline-flex items-center gap-1 whitespace-nowrap pm-model-actions prov-row-actions">
                        <button onclick={() => oauthTestModel(oauthDetail, m.model_id)} class="prov-row-act" class:is-loading={oauthTestingModel === m.model_id} disabled={m.enabled === false} title="Send a 1-token test request">
                          {#if oauthTestingModel === m.model_id}<span class="ui-spinner"></span>{/if}
                          <span>{oauthTestingModel === m.model_id ? '...' : 'Test'}</span>
                        </button>
                        <button onclick={() => oauthToggleModel(oauthDetail, m.model_id, m.enabled === false)} class="prov-row-act">
                          <span>{m.enabled === false ? 'Resume' : 'Pause'}</span>
                        </button>
                        <button onclick={() => oauthDeleteModel(oauthDetail, m.model_id)} class="prov-row-act is-danger">Delete</button>
                        <div class="ui-menu-wrap">
                          <button type="button" class="ui-icon-btn ui-icon-btn-sm" onclick={() => toggleMenu('oa-model-' + m.model_id)} aria-expanded={menuOpen['oa-model-' + m.model_id] === true} aria-label="More model actions">
                            <svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="12" cy="5" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="12" cy="19" r="1.7"/></svg>
                          </button>
                          {#if menuOpen['oa-model-' + m.model_id]}
                            <div class="ui-menu">
                              <button type="button" onclick={() => { copyModel(m.model_id); closeMenus(); }} title="Copy this model ID">Copy</button>
                            </div>
                          {/if}
                        </div>
                      </div>
                    </td>
                  </tr>
                {/each}
                {#if !oauthDetailModels.length}
                  <tr>
                    <td colspan="4" class="pm-table-empty">
                      <div class="state-empty prov-empty-sm">
                        <p class="state-empty-title">No models yet</p>
                        <p class="state-empty-text">Use "Fetch" to load from the account.</p>
                      </div>
                    </td>
                  </tr>
                {/if}
              </tbody>
            </table>
          </div>
        </div>
      </div>
    </div>
  {/if}

  <section class="prov-section" aria-labelledby="prov-custom-title">
    <div class="ui-toolbar prov-toolbar">
      <h2 id="prov-custom-title" class="ui-toolbar-title">Custom providers</h2>
      <span class="ui-badge ui-badge-neutral ui-num">{customProviderList().length}</span>
      <span class="ui-toolbar-spacer"></span>
      <div class="ui-toolbar-group">
        <div class="ui-search">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="8"/><path d="m21 21-4.35-4.35"/></svg>
          <input value={providerSearch} oninput={(e) => setProviderSearch(e.currentTarget.value)} type="text" class="ui-input" placeholder="Search name, type, endpoint" spellcheck="false" autocomplete="off" aria-label="Search providers">
        </div>
      </div>
      <div class="ui-toolbar-group">
        <div class="ui-seg" role="group" aria-label="Provider status filter">
          <button type="button" aria-pressed={providerStateFilter === 'all'} onclick={() => setProviderStateFilter('all')}>All</button>
          <button type="button" aria-pressed={providerStateFilter === 'live'} onclick={() => setProviderStateFilter('live')}>Active</button>
          <button type="button" aria-pressed={providerStateFilter === 'untested'} onclick={() => setProviderStateFilter('untested')}>Untested</button>
          <button type="button" aria-pressed={providerStateFilter === 'invalid'} onclick={() => setProviderStateFilter('invalid')}>Invalid</button>
          <button type="button" aria-pressed={providerStateFilter === 'paused'} onclick={() => setProviderStateFilter('paused')}>Paused</button>
        </div>
      </div>
      {#if providerFiltersActive()}
        <div class="ui-toolbar-group">
          <span class="ui-toolbar-title ui-num">{filteredCustomProviders().length} of {customProviderList().length}</span>
          <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={resetProviderFilters} title="Clear search and status filter">
            <span>Reset</span>
          </button>
        </div>
      {/if}
      {#if customProviderList().length > 0}
        <span class="ui-toolbar-rule" aria-hidden="true"></span>
        <div class="ui-toolbar-group">
          <button type="button" onclick={testAllProviders} class="ui-btn ui-btn-secondary ui-btn-sm"
            class:is-loading={dash.loading.testAllProviders} disabled={dash.loading.testAllProviders || customProviderList().length === 0}
            title="Send a test request to every configured provider">
            {#if !dash.loading.testAllProviders}
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="m8.5 12.5 2.5 2.5 4.5-6"/></svg>
            {/if}
            <span>{dash.loading.testAllProviders ? 'Testing…' : 'Test all'}</span>
          </button>
        </div>
      {/if}
    </div>
    {#if providersState.providerLoadError}
      <div class="inline-error prov-load-error" role="alert">
        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 8v4m0 4h.01"/></svg>
        <span class="inline-error-text">{providersState.providerLoadError}</span>
        <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={loadProviders}>Try again</button>
      </div>
    {/if}
    {#if providersState.loadingProviders}
      <div class="prov-grid" aria-busy="true">
        {#each Array(6) as _row, i (i)}
          <div class="prov-card prov-card-skeleton">
            <div class="prov-card-head">
              <span class="skeleton skeleton-circle"></span>
              <div class="prov-card-id">
                <span class="skeleton skeleton-line prov-skel-name"></span>
                <span class="skeleton skeleton-line-sm"></span>
              </div>
            </div>
            <div class="prov-metrics">
              <div class="prov-metric"><span class="skeleton skeleton-line-sm"></span><span class="skeleton skeleton-line prov-skel-val"></span></div>
              <div class="prov-metric"><span class="skeleton skeleton-line-sm"></span><span class="skeleton skeleton-line prov-skel-val"></span></div>
              <div class="prov-metric"><span class="skeleton skeleton-line-sm"></span><span class="skeleton skeleton-line prov-skel-val"></span></div>
            </div>
          </div>
        {/each}
      </div>
    {:else if filteredCustomProviders().length > 0}
      <div class="prov-grid">
        {#each filteredCustomProviders() as p (p.id)}
          {@const breaker = breakerBadge(p)}
          <article class="prov-card" class:prov-card-off={p.is_active === false} class:prov-card-open={providersState.providerModalId === p.id}>
            <div class="prov-card-head">
              <span class="prov-av" class:prov-av-accent={p.is_active} class:prov-av-off={!p.is_active} aria-hidden="true">
                <span>{p.name.charAt(0).toUpperCase()}</span>
              </span>
              <div class="prov-card-id">
                <button type="button" class="prov-id-btn prov-card-name" onclick={() => openProviderModal(p)} title={'Open details for ' + p.name}>{p.name}</button>
                <span class="prov-card-meta">
                  <span class="ui-badge ui-badge-neutral prov-type" title={p.provider_type}>{p.provider_type || 'custom'}</span>
                  <span class="prov-endpoint" title={p.base_url || p.provider_type}>{p.base_url || 'default endpoint'}</span>
                </span>
              </div>
              <span class="ui-status {providerTone(p)}" title={providerStatusHint(p)}>{providerStatusLabel(p)}</span>
            </div>
            <dl class="prov-metrics">
              <div class="prov-metric">
                <dt>Keys</dt>
                <dd class="ui-num">{fmtNum((p.api_keys || []).length)}</dd>
              </div>
              <div class="prov-metric">
                <dt>Model</dt>
                <dd class="ui-num">{fmtNum((providersState.providerModels[p.id] || []).length)}</dd>
              </div>
              <div class="prov-metric" title={trafficTitle(p.id)}>
                <dt>24 hours</dt>
                <dd class="ui-num prov-traffic">
                  <b class:models-val-err={trafficClass(p) === 'models-val-err'}>{trafficVal(p)}</b>
                  <span class="prov-unit">requests</span>
                  <span class="prov-metric-sep" aria-hidden="true">·</span>
                  <b>{fmtTokens(tokenVal(p))}</b>
                  <span class="prov-unit">token</span>
                </dd>
              </div>
              {#if breaker}
                <div class="prov-metric">
                  <dt>Breaker</dt>
                  <dd><span class="ui-status {breaker.label === 'Checking' ? 'ui-status-warn' : 'ui-status-danger'}" title={breaker.title}>{breaker.label}</span></dd>
                </div>
              {/if}
            </dl>
            {#if providerTestResult[String(p.id)]}
              {@const check = providerTestResult[String(p.id)]}
              <p class="ui-help flex items-center gap-2" aria-live="polite">
                <span class="ui-status {check.ok ? 'ui-status-ok' : 'ui-status-danger'}">{check.ok ? 'Check passed' : 'Check failed'}</span>
                {#if check.latency_ms != null}
                  <span class="ui-num">{fmtLatency(check.latency_ms)}</span>
                {/if}
              </p>
            {/if}
            <div class="prov-card-foot">
              <button type="button" onclick={() => testProvider(p.id)} class="prov-row-act" class:is-loading={sameId(dash.loading.testProvider, p.id)} disabled={sameId(dash.loading.testProvider, p.id)} title="Send a test request to verify this provider">
                <span>Check</span>
              </button>
              <button type="button" onclick={() => getModels(p.id)} class="prov-row-act" class:is-loading={sameId(dash.loading.getModels, p.id)} disabled={sameId(dash.loading.getModels, p.id)} title="Fetch the model list from this provider">
                <span>Fetch</span>
              </button>
              <button type="button" onclick={() => toggleProviderActive(p)} class="prov-row-act" class:is-loading={sameId(providerToggling, p.id)} disabled={sameId(providerToggling, p.id)} title={p.is_active === false ? 'Resume provider' : 'Pause provider'}>
                <span>{p.is_active === false ? 'Resume' : 'Pause'}</span>
              </button>
              <div class="ui-menu-wrap">
                <button type="button" class="ui-icon-btn ui-icon-btn-sm" onclick={() => toggleMenu('row-' + p.id)}
                  aria-expanded={menuOpen['row-' + p.id] === true} aria-label={'More actions for ' + p.name} title={'More actions for ' + p.name}>
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="12" cy="5" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="12" cy="19" r="1.7"/></svg>
                </button>
                {#if menuOpen['row-' + p.id]}
                  <div class="ui-menu">
                    <button type="button" onclick={() => { openProviderModal(p); closeMenus(); }}>Details and models</button>
                    <button type="button" onclick={() => { openEdit(p); closeMenus(); }}>Edit name, endpoint, prompt</button>
                    <button type="button" onclick={() => { openConnection(p); closeMenus(); }}>Set connection</button>
                    <hr>
                    <button type="button" class="is-danger" onclick={() => { deleteProvider(p.id); closeMenus(); }}>Delete provider</button>
                  </div>
                {/if}
              </div>
            </div>
          </article>
        {/each}
      </div>
    {/if}
    {#if !providersState.loadingProviders && customProviderList().length === 0}
      <div class="ui-panel">
        <div class="state-empty">
          <span class="state-empty-icon" aria-hidden="true">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M12 22v-5"/><path d="M9 8V2"/><path d="M15 8V2"/><path d="M18 8H6a2 2 0 0 0-2 2v3a6 6 0 0 0 12 0v-3a2 2 0 0 0-2-2Z"/></svg>
          </span>
          <p class="state-empty-title">No providers configured</p>
          <p class="state-empty-text">Add an upstream endpoint, then test the connection and fetch models.</p>
          <button type="button" onclick={openAddProvider} class="ui-btn ui-btn-primary ui-btn-sm">Add provider</button>
        </div>
      </div>
    {/if}
    {#if !providersState.loadingProviders && customProviderList().length > 0 && filteredCustomProviders().length === 0}
      <div class="ui-panel">
        <div class="state-empty">
          <span class="state-empty-icon" aria-hidden="true">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M7 12h10"/><path d="M10 18h4"/></svg>
          </span>
          <p class="state-empty-title">{providerSearch.trim() ? 'No providers match this search' : 'No providers with this status'}</p>
          <p class="state-empty-text">Nothing matches the current search and status filter. Reset to see every provider.</p>
          <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={resetProviderFilters}>Reset filters</button>
        </div>
      </div>
    {/if}
  </section>

  {#if providersState.connectionProviderId !== null && connectionP}
    <div class="ui-scrim ui-scrim-top" role="presentation" tabindex="-1"
      onclick={(e) => { if (e.target === e.currentTarget) closeConnection(); }}
      use:modalFocus={() => providersState.connectionProviderId !== null}>
      <div class="ui-modal prov-conn-modal" role="dialog" aria-modal="true" aria-labelledby="connTitle">
        <header class="ui-modal-head">
          <div class="prov-av prov-av-accent shrink-0">{connectionP.name.charAt(0).toUpperCase()}</div>
          <div class="min-w-0 flex-1">
            <h2 id="connTitle" class="ui-modal-title">Connection</h2>
            <p class="ui-help">Choose the egress route for this provider.</p>
          </div>
          <button onclick={closeConnection} class="ui-icon-btn" aria-label="Close">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
          </button>
        </header>
        <div class="ui-modal-body">
          {#if connAvailableProxies(connectionP).length === 0}
            <div class="state-empty prov-empty-sm">
              <p class="state-empty-title">No egress routes yet</p>
              <p class="state-empty-text">Add a proxy or relay before setting the provider connection.</p>
            </div>
          {:else}
            <div class="prov-conn-list" role="radiogroup" aria-label="Connection">
              {#each connAvailableProxies(connectionP) as px (px.id)}
                <label class="prov-conn-opt {connectionOptionClass(px)}">
                  <input type="radio" name="connChoice" value={idText(px.id)} class="check-input" bind:group={connectionChoice}>
                  <span class="prov-conn-opt-txt">
                    <b>{px.name}</b>
                    <small class="mono-t">{kindName(px.kind).toLowerCase() + ' · ' + px.url}</small>
                  </span>
                  <span class="ui-badge {isRelayKind(px.kind) ? 'ui-badge-info' : 'ui-badge-neutral'}">
                    {isRelayKind(px.kind) ? 'relay' : 'proxy'}
                  </span>
                </label>
              {/each}
            </div>
          {/if}
        </div>
        <footer class="ui-modal-foot">
          <button onclick={closeConnection} class="ui-btn ui-btn-ghost">Cancel</button>
          <button onclick={() => saveConnection(connectionP)} class="ui-btn ui-btn-primary" class:is-loading={sameId(connectionSaving, connectionP.id)}>
            <span>{sameId(connectionSaving, connectionP.id) ? 'Saving…' : 'Save connection'}</span>
          </button>
        </footer>
      </div>
    </div>
  {/if}

  {#if providersState.providerModalId !== null && providerModalP}
<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="fixed inset-0 z-modal flex items-center justify-center p-8 pm-backdrop bg-scrim"
      onclick={(e) => { if (e.target === e.currentTarget) closeProviderModal(); }}
      use:modalFocus={() => providersState.providerModalId !== null}>
      <div class="bg-surface-2 rounded-xl w-full max-w-3xl flex flex-col pm-shell" role="dialog" aria-modal="true" aria-label={'Provider: ' + providerModalP.name}>
        <div class="flex items-center justify-between gap-3 shrink-0 pm-header">
          <div class="flex items-center gap-3 min-w-0">
            <div class="prov-av" class:prov-av-accent={providerModalP.is_active} class:prov-av-off={!providerModalP.is_active}>
              <span>{providerModalP.name.charAt(0).toUpperCase()}</span>
            </div>
            <div class="min-w-0 flex-1">
              <div class="text-lg font-medium truncate">{providerModalP.name}</div>
              <div class="text-xs text-fg-muted font-mono truncate" title={providerModalP.base_url || ''}>{providerModalP.base_url || '(default endpoint)'}</div>
            </div>
          </div>
          <div class="flex items-center gap-3 shrink-0">
            {#if providerModalP.is_valid === true}
              <span class="ui-status ui-status-ok">Active</span>
            {:else if providerModalP.is_valid === false}
              <span class="ui-status ui-status-danger">Invalid</span>
            {:else}
              <span class="ui-status ui-status-warn">Untested</span>
            {/if}
            <button onclick={closeProviderModal} aria-label="Close" class="ui-icon-btn">
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
            </button>
          </div>
        </div>
        <div class="px-5 py-3 bg-surface-0/40 shrink-0 pm-actionbar">
          <div class="ui-toolbar">
            <button type="button" onclick={() => testProvider(providerModalP.id)} class="ui-btn ui-btn-primary ui-btn-sm" class:is-loading={sameId(dash.loading.testProvider, providerModalP.id)}>
              <span>{sameId(dash.loading.testProvider, providerModalP.id) ? 'Checking…' : 'Check'}</span>
            </button>
            {#if providerModalP.is_valid === true}
              <button type="button" onclick={() => getModels(providerModalP.id)} class="ui-btn ui-btn-sm pm-act-fetch" class:is-loading={sameId(dash.loading.getModels, providerModalP.id)}>
                <span>{sameId(dash.loading.getModels, providerModalP.id) ? 'Fetching…' : 'Fetch'}</span>
              </button>
            {/if}
            <button type="button" onclick={() => openConnection(providerModalP)} class="ui-btn ui-btn-ghost ui-btn-sm pm-act-conn" title={'Egress: ' + providerConnection(providerModalP).label}>
              <span>Connection</span>
            </button>
            <button type="button" onclick={openAddSecret} class="ui-btn ui-btn-ghost ui-btn-sm pm-act-cred" title="Add an API key for this provider">
              <span>Credentials</span>
            </button>
            <button type="button" onclick={() => toggleProviderActive(providerModalP)} class="ui-btn ui-btn-ghost ui-btn-sm pm-act-pause" class:is-loading={sameId(providerToggling, providerModalP.id)} disabled={sameId(providerToggling, providerModalP.id)} title={providerModalP.is_active === false ? 'Resume provider' : 'Pause provider'}>
              <span>{providerModalP.is_active === false ? 'Resume' : 'Pause'}</span>
            </button>
            <button type="button" onclick={() => openEdit(providerModalP)} class="ui-btn ui-btn-ghost ui-btn-sm pm-act-edit">Edit</button>
            <button type="button" onclick={() => deleteProvider(providerModalP.id)} class="ui-btn ui-btn-ghost ui-btn-sm is-danger">Delete</button>
          </div>
        </div>
        <div class="px-5 py-3 bg-surface-0/40 shrink-0 pm-keys">
          <div class="flex items-center justify-between gap-3 mb-2">
            <div class="pm-sec-head">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="4" y="10" width="16" height="10" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/></svg>
              <span class="pm-sec-lab">API Keys</span>
              <span class="pm-sec-count ui-num">{(providerModalP.api_keys || []).length}</span>
            </div>
          </div>
          {#if (providerModalP.api_keys || []).length > 0}
            <div class="pm-secrets-list">
              {#each visibleApiKeys(providerModalP.api_keys || [], providerModalP.id) as k, i (k.is_primary ? 'pk-primary' : 'pk-' + k.id)}
                <div class="pm-secrets-row">
                  <span class="prov-key-num">{i + 1}</span>
                  <span class="pm-secrets-sep" aria-hidden="true"></span>
                  <span class="prov-dot" class:is-off={k.is_active === false} title={k.is_active === false ? 'Disabled' : 'Active'}></span>
                  <span class="sr-only">{k.is_active === false ? 'Key disabled' : 'Key active'}</span>
                  <div class="flex items-center gap-2 flex-1 min-w-0">
                    <span class="pm-secrets-mask shrink-0">{k.api_key_masked}</span>
                    {#if k.label && !k.is_primary && k.label !== 'primary'}
                      <span class="text-fg-muted truncate">{k.label}</span>
                    {/if}
                    {#if k.last_used_at}
                      <span class="text-xs ui-muted" title={'Last used ' + formatDateTime(k.last_used_at * 1000)}>{fmtWhen(k.last_used_at * 1000)}</span>
                    {/if}
                    <span class="flex-1"></span>
                    {#if !k.is_primary}
                      <button onclick={() => toggleProviderKeyActive(providerModalP, k)} class="prov-row-act pm-pause" disabled={sameId(keyUpdating, k.id)} title={k.is_active === false ? 'Resume this key' : 'Pause this key'}>
                        <span>{k.is_active === false ? 'Resume' : 'Pause'}</span>
                      </button>
                    {/if}
                    <button onclick={() => deleteProviderKey(providerModalP, k)} class="prov-row-act is-danger" class:opacity-50={sameId(keyDeleting, k.is_primary ? 'primary' : k.id)} disabled={sameId(keyDeleting, k.is_primary ? 'primary' : k.id)} title="Delete this key">
                      {#if sameId(keyDeleting, k.is_primary ? 'primary' : k.id)}<span class="ui-spinner"></span>{/if}
                      {#if keyDeleting !== (k.is_primary ? 'primary' : k.id)}<span>Delete</span>{/if}
                    </button>
                  </div>
                </div>
              {/each}
              {#if secretKeysHidden(providerModalP.api_keys || [], providerModalP.id) > 0}
                <button type="button" class="pm-load-more" onclick={() => showMoreSecrets(providerModalP.id)}>
                  <span>{'Load more secrets (' + secretKeysHidden(providerModalP.api_keys || [], providerModalP.id) + ' more)'}</span>
                </button>
              {/if}
            </div>
          {:else}
            <div class="state-empty prov-empty-sm">
              <p class="state-empty-title">No keys yet</p>
              <p class="state-empty-text">Add a credential with the Credentials button.</p>
            </div>
          {/if}
        </div>
        <div class="px-5 py-4 flex flex-col min-h-0 pm-models">
          <div class="mb-2 flex items-center justify-between pm-toolbar-head">
            <div class="pm-sec-head">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/></svg>
              <span class="pm-sec-lab">Model</span>
              <span class="pm-sec-count ui-num">{(providersState.providerModels[providerModalP.id] || []).length}</span>
            </div>
          </div>
          {#if (providersState.providerModels[providerModalP.id] || []).length > 0}
            <div class="ui-toolbar">
              <div class="ui-search">
                <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m21 21-4.3-4.3"/></svg>
                <input bind:value={providerModelSearch} type="text" class="ui-input ui-input-sm" placeholder="Search" aria-label="Search models">
              </div>
              {#if addingModel === providerModalP.id}
                <form class="inline-flex items-center gap-2" onsubmit={(e) => { e.preventDefault(); saveModel(providerModalP); }}>
                  <input bind:value={newModelId} type="text" class="ui-input ui-input-sm w-40" placeholder="model-id" onkeydown={(e) => { if ((e as KeyboardEvent).key === 'Escape') addingModel = null; }} aria-label="New model ID">
                  <button type="submit" class="ui-btn ui-btn-sm" title="Add this model ID">Add</button>
                  <button type="button" onclick={() => (addingModel = null)} class="ui-btn ui-btn-ghost ui-btn-sm" title="Cancel">Cancel</button>
                </form>
              {/if}
              {#if dash.loading.testAllModels[providerModalP.id] && testAllProgress[providerModalP.id]}
                <div class="pm-test-progress" role="progressbar" aria-valuenow={testAllProgress[providerModalP.id] ? testAllProgress[providerModalP.id].done : 0} aria-valuemin="0" aria-valuemax={testAllProgress[providerModalP.id] ? testAllProgress[providerModalP.id].total : 0}>
                  <div class="pm-test-progress-track">
                    <div class="pm-test-progress-bar" style={'width: ' + (testAllProgress[providerModalP.id].total > 0 ? (testAllProgress[providerModalP.id].done / testAllProgress[providerModalP.id].total * 100) : 0) + '%'}></div>
                  </div>
                  <span class="pm-test-progress-label">
                    {#if testAllProgress[providerModalP.id].checking}
                      <span>Checking endpoints…</span>
                    {:else}
                      <span>Testing <b>{testAllProgress[providerModalP.id].done}</b>/<b>{testAllProgress[providerModalP.id].total}</b> models
                        {#if testAllProgress[providerModalP.id].valid > 0}
                          <span class="pm-test-ok">· <b>{testAllProgress[providerModalP.id].valid}</b> passed</span>
                        {/if}
                        {#if testAllProgress[providerModalP.id].fail > 0}
                          <span class="pm-test-bad">· <b>{testAllProgress[providerModalP.id].fail}</b> failed</span>
                        {/if}
                      </span>
                    {/if}
                  </span>
                </div>
              {/if}
              <span class="ui-toolbar-spacer"></span>
              <div class="ui-menu-wrap">
                <button type="button" class="ui-icon-btn ui-icon-btn-sm" onclick={() => toggleMenu('bulk-' + providerModalP.id)} aria-expanded={menuOpen['bulk-' + providerModalP.id] === true} aria-label="Bulk model actions">
                  <svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="12" cy="5" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="12" cy="19" r="1.7"/></svg>
                </button>
                {#if menuOpen['bulk-' + providerModalP.id]}
                  <div class="ui-menu">
                    <button type="button" onclick={() => { testAllProviderModels(providerModalP.id); closeMenus(); }} class:is-loading={dash.loading.testAllModels[providerModalP.id]} disabled={dash.loading.testAllModels[providerModalP.id]}>
                      <span>{dash.loading.testAllModels[providerModalP.id] ? 'Testing…' : 'Test all models'}</span>
                    </button>
                    {#if addingModel !== providerModalP.id}
                      <button type="button" onclick={() => { beginAddModel(providerModalP.id); closeMenus(); }}>Add model</button>
                    {/if}
                    <hr>
                    <button type="button" onclick={() => { bulkModels(providerModalP.id, 'enable_all'); closeMenus(); }}>Enable all</button>
                    <button type="button" onclick={() => { bulkModels(providerModalP.id, 'disable_all'); closeMenus(); }}>Disable all</button>
                    <button type="button" class="is-danger" onclick={() => { deleteAllProviderModels(providerModalP); closeMenus(); }}>Delete all</button>
                    <hr>
                    <button type="button" onclick={() => { bulkModels(providerModalP.id, 'enable_failed'); closeMenus(); }}>Enable failed</button>
                    <button type="button" class="is-danger" onclick={() => { bulkModels(providerModalP.id, 'disable_failed'); closeMenus(); }}>Disable failed</button>
                    <button type="button" class="is-danger" onclick={() => { bulkDeleteModels(providerModalP.id, 'delete_failed', 'failed'); closeMenus(); }}>Delete failed</button>
                    <hr>
                    <button type="button" onclick={() => { bulkModels(providerModalP.id, 'enable_untested'); closeMenus(); }}>Enable untested</button>
                    <button type="button" onclick={() => { bulkModels(providerModalP.id, 'disable_untested'); closeMenus(); }}>Disable untested</button>
                    <button type="button" class="is-danger" onclick={() => { bulkDeleteModels(providerModalP.id, 'delete_untested', 'untested'); closeMenus(); }}>Delete untested</button>
                    <hr>
                    <button type="button" onclick={() => { resetModelAliases(providerModalP); closeMenus(); }} title="Revert rebranded names to their original IDs">
                      <span>{'Reset names (' + catalogResetCounts((providersState.providerModels[providerModalP.id] || []) as ModelRow[]).alias + ')'}</span>
                    </button>
                    <button type="button" onclick={() => { resetModelPrompts(providerModalP); closeMenus(); }} title="Remove the system prompt injected into these models">
                      <span>{'Reset prompt (' + catalogResetCounts((providersState.providerModels[providerModalP.id] || []) as ModelRow[]).prompt + ')'}</span>
                    </button>
                  </div>
                {/if}
              </div>
            </div>
          {/if}
          <div class="pm-model-list">
            {#if sameId(dash.loading.getModels, providerModalP.id)}
              {#each Array(3) as _row, i (i)}
                <div class="pm-model-item prov-skeleton-row" aria-busy="true">
                  <span class="skeleton skeleton-circle"></span>
                  <div class="prov-skeleton-main">
                    <span class="skeleton skeleton-line"></span>
                    <span class="skeleton skeleton-line-sm"></span>
                  </div>
                </div>
              {/each}
            {/if}
            {#each visibleProviderModels(providerModalP.id) as m, i (m.model_id)}
              <div class="pm-model-item">
                <span class="pm-model-num">{i + 1}.</span>
                <span class="pm-model-sep" aria-hidden="true"></span>
                <div class="pm-model-main">
                  <div class="flex items-center gap-2 min-w-0 flex-wrap">
                    <span class="font-mono text-xs text-fg/80">{m.model_id}</span>
                    {#if m.clone_of}<span class="prov-flag" title="Cloned model: same upstream ID, custom name and prompt">clone</span>{/if}
                    {#if m.system_prompt}<span class="prov-flag" title="System prompt injected for this model">prompt</span>{/if}
                    {#if (m.response_footer || '').trim()}<span class="prov-flag" title="This model adds its own footer instead of the global footer">footer</span>{/if}
                  </div>
                  {#if (m.alias || '').trim() && m.alias !== m.model_id}
                    <div class="mt-1 font-mono text-xs ui-muted"> &#8594; <span>{m.alias}</span></div>
                  {/if}
                  {#if m.clone_of}
                    <div class="mt-1 font-mono text-xs ui-muted">cloned from <span>{m.clone_of}</span></div>
                  {/if}
                  {#if m.enabled !== false && m.is_valid === false && (m.error_message || '').trim()}
                    <span class="pm-model-reason" title={m.error_message}>{m.error_message}</span>
                  {/if}
                </div>
                <div class="pm-model-cell pm-cell-status">
                  {#if m.enabled === false}
                    <div class="ui-status ui-status-idle">Disabled</div>
                  {:else if m.is_valid === true}
                    <div class="ui-status ui-status-ok">Active</div>
                  {:else if m.is_valid === false}
                    <div class="ui-status ui-status-danger" title={m.error_message || 'Last test failed'}>Failed</div>
                  {:else}
                    <div class="ui-status ui-status-warn">Untested</div>
                  {/if}
                </div>
                <div class="pm-model-cell">
                  <b class="ui-num">{fmtCtx(m.context_length)}</b>
                </div>
                <div class="flex items-center gap-1 whitespace-nowrap pm-model-actions prov-row-actions">
                  {#if m.enabled !== false}
                    <button onclick={() => testProviderModel(providerModalP.id, m.model_id)} class="prov-row-act" class:is-loading={modelTesting[providerModalP.id + ':' + m.model_id]} title="Send a 1-token test request">
                      {#if modelTesting[providerModalP.id + ':' + m.model_id]}<span class="ui-spinner"></span>{/if}
                      <span>{modelTesting[providerModalP.id + ':' + m.model_id] ? '...' : 'Check'}</span>
                    </button>
                  {/if}
                  <button onclick={() => toggleModelEnabled(m, { provider_id: providerModalP.id })} class="prov-row-act" class:is-loading={modelToggling[providerModalP.id + ':' + m.model_id]} title={m.enabled === false ? 'Return this model to service' : 'Take this model out of service'}>
                    {#if modelToggling[providerModalP.id + ':' + m.model_id]}<span class="ui-spinner"></span>{/if}
                    <span>{m.enabled === false ? 'Resume' : 'Pause'}</span>
                  </button>
                  <button type="button" onclick={() => copyModelName({ provider_name: providerModalP.name, model_id: m.model_id, alias: m.alias })} class="prov-row-act" title="Copy the model name clients see">Copy</button>
                  {#if !m.clone_of}
                    <button type="button" onclick={() => openCatalogClone(m, { provider_id: providerModalP.id, provider_name: providerModalP.name })} class="prov-row-act" title="Serve this upstream model under another name with its own system prompt">Clone</button>
                  {/if}
                  <button type="button" onclick={() => openCatalogEdit(m, { provider_id: providerModalP.id, provider_name: providerModalP.name })} class="prov-row-act" title="Rebrand this model, inject a system prompt, or set its own response footer">Edit</button>
                  <button onclick={() => deleteModel(providerModalP, m)} class="prov-row-act is-danger" title="Delete this model row from the provider">Delete</button>
                </div>
              </div>
            {/each}
            {#if modelRowsHidden(providerModalP.id) > 0}
              <button type="button" class="pm-load-more" onclick={() => showMoreModels(providerModalP.id)}>
                <span>{'Load more models (' + modelRowsHidden(providerModalP.id) + ' more)'}</span>
              </button>
            {/if}
            {#if !(providersState.providerModels[providerModalP.id] || []).length && dash.loading.getModels !== providerModalP.id}
              <div class="state-empty prov-empty-sm">
                <p class="state-empty-title">No models yet</p>
                <p class="state-empty-text">Fetch from the provider or add an ID manually.</p>
              </div>
            {/if}
          </div>
        </div>
      </div>
      {#if addingSecret}
<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
        <div class="fixed inset-0 z-modal-top flex items-center justify-center p-4 pm-backdrop bg-scrim"
          onclick={(e) => { if (e.target === e.currentTarget) closeAddSecret(); }}
          use:modalFocus={() => addingSecret}>
          <div class="bg-surface-2 rounded-xl w-full max-w-sm p-5 shadow-3" role="dialog" aria-modal="true" aria-labelledby="credentialsTitle">
            <div class="flex items-center justify-between mb-4">
              <div id="credentialsTitle" class="ui-modal-title">Credentials</div>
              <button type="button" class="ui-icon-btn" onclick={closeAddSecret} aria-label="Close">
                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
              </button>
            </div>
            <form class="space-y-4" onsubmit={(e) => { e.preventDefault(); addProviderKey(providerModalP.id); }}>
              <textarea bind:value={newKeyInput} class="ui-textarea ui-mono w-full" rows="4" placeholder="rr_nokey_**********" aria-label="New rotation key"></textarea>
              <div class="flex justify-end gap-2">
                <button type="button" onclick={closeAddSecret} class="ui-btn ui-btn-ghost">Cancel</button>
                <button type="submit" class="ui-btn ui-btn-primary" class:is-loading={sameId(dash.loading.addProviderKey, providerModalP.id)} disabled={sameId(dash.loading.addProviderKey, providerModalP.id)}>
                  <span>{sameId(dash.loading.addProviderKey, providerModalP.id) ? 'Adding…' : 'Add'}</span>
                </button>
              </div>
            </form>
          </div>
        </div>
      {/if}
    </div>
  {/if}

  {#if catalogClone}
<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="ui-scrim ui-scrim-top" onclick={(e) => { if (e.target === e.currentTarget) closeCatalogClone(); }}
      use:modalFocus={() => modelsState.catalogClone !== null}>
<!-- svelte-ignore a11y_no_noninteractive_element_to_interactive_role -->
      <form class="ui-modal" role="dialog" aria-modal="true" aria-labelledby="cloneModelTitle" onsubmit={(e) => { e.preventDefault(); saveCatalogClone(); }}>
        <div class="ui-modal-head">
          <div class="min-w-0">
            <div id="cloneModelTitle" class="ui-modal-title">Clone model</div>
            <div class="ui-muted text-xs truncate mono-t">{catalogClone.providerName + ' / ' + catalogClone.sourceModelId}</div>
          </div>
          <button type="button" onclick={closeCatalogClone} class="ui-icon-btn" aria-label="Close"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg></button>
        </div>
        <div class="ui-modal-body">
          <p class="ui-help">A clone is a separate model served by the provider under the same upstream ID, with its own client-facing name and system prompt.</p>
          <div class="ui-field">
            <label for="cloneModelName">Name <span class="ui-muted">(required)</span></label>
            <input id="cloneModelName" bind:value={catalogClone.name} type="text" class="ui-input ui-mono" placeholder="e.g. gpt-4o-support" autocomplete="off" spellcheck="false" aria-describedby="cloneModelNameHelp">
            <p id="cloneModelNameHelp" class="ui-help">Name sent by the client as the model. It must not match an existing model or alias on this provider.</p>
          </div>
          <div class="ui-field">
            <label for="cloneModelPrompt">System prompt <span class="ui-muted">(optional)</span></label>
            <textarea id="cloneModelPrompt" bind:value={catalogClone.system_prompt} rows="5" class="ui-textarea ui-mono" placeholder="Opening system message for requests to this clone."></textarea>
          </div>
        </div>
        <div class="ui-modal-foot">
          <button type="button" onclick={closeCatalogClone} class="ui-btn ui-btn-ghost">Cancel</button>
          <button type="submit" class="ui-btn ui-btn-primary" class:is-loading={catalogClone.saving} disabled={catalogClone.saving}>
            <span>{catalogClone.saving ? 'Cloning…' : 'Clone'}</span>
          </button>
        </div>
      </form>
    </div>
  {/if}

  {#if catalogEdit}
<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="ui-scrim ui-scrim-top" onclick={(e) => { if (e.target === e.currentTarget) closeCatalogEdit(); }}
      use:modalFocus={() => modelsState.catalogEdit !== null}>
<!-- svelte-ignore a11y_no_noninteractive_element_to_interactive_role -->
      <form class="ui-modal" role="dialog" aria-modal="true" aria-labelledby="modelSettingsTitle" onsubmit={(e) => { e.preventDefault(); saveCatalogEdit(); }}>
        <div class="ui-modal-head">
          <div class="min-w-0">
            <div id="modelSettingsTitle" class="ui-modal-title">Model settings</div>
            <div class="ui-muted text-xs truncate mono-t">{catalogEdit.providerName + ' / ' + catalogEdit.modelId}</div>
          </div>
          <button type="button" onclick={closeCatalogEdit} class="ui-icon-btn" aria-label="Close"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg></button>
        </div>
        <div class="ui-modal-body">
          {#if catalogEdit.clone_of}
            <div class="ui-field">
              <p class="ui-help">This is a clone of <span class="mono-t">{catalogEdit.clone_of}</span>. It is addressed by its own name; to rename it, delete it and clone again, or use the prompt and footer below.</p>
            </div>
          {:else}
            <div class="ui-field">
              <label for="catalogAlias">Alias <span class="ui-muted">(empty = use original ID)</span></label>
              <input id="catalogAlias" bind:value={catalogEdit.alias} type="text" class="ui-input ui-mono" placeholder="e.g. gpt-4o" aria-describedby="catalogAliasHelp">
              <p id="catalogAliasHelp" class="ui-help">Model name clients see; empty falls back to the original ID.</p>
            </div>
          {/if}
          <div class="ui-field">
            <label for="catalogSystemPrompt">Prompt <span class="ui-muted">(empty = none)</span></label>
            <textarea id="catalogSystemPrompt" bind:value={catalogEdit.system_prompt} rows="4" class="ui-textarea ui-mono" placeholder="Opening system message for every request to this model."></textarea>
          </div>
          <div class="ui-field">
            <label for="catalogFooter">Footer <span class="ui-muted">(empty = inherit)</span></label>
            <textarea id="catalogFooter" bind:value={catalogEdit.response_footer} rows="3" class="ui-textarea ui-mono" placeholder="Appended to this model's replies; empty inherits the provider/global footer."></textarea>
          </div>
          <div class="ui-field">
            <label for="catalogModality">Modality <span class="ui-muted">(display only)</span></label>
            <select id="catalogModality" bind:value={catalogEdit.modality} class="ui-select">
              <option value="">text (default)</option>
              <option value="text">text</option>
              <option value="vision">vision (image in, text out)</option>
              <option value="image">image (generates images)</option>
              <option value="video">video (generates clips)</option>
            </select>
          </div>
        </div>
        <div class="ui-modal-foot">
          <button type="button" onclick={closeCatalogEdit} class="ui-btn ui-btn-ghost">Cancel</button>
          <button type="submit" class="ui-btn ui-btn-primary" class:is-loading={catalogSaving()} disabled={catalogSaving()}>
            <span>{catalogSaving() ? 'Saving…' : 'Save'}</span>
          </button>
        </div>
      </form>
    </div>
  {/if}
</div>

