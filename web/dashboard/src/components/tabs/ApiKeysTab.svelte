<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import { request, unwrap, apiKeys as apiKeysClient } from '../../lib/api';
  import type { components as keysComponents } from '../../lib/api/keys';
  import { showToast, copyText, modalFocus } from '../../lib/ui.svelte.ts';
  import { captureFocus, restoreFocus } from '../../lib/focus';
  import { showConfirm } from '../../lib/confirm.svelte.ts';
  import { number, dateTime, usdMicro } from '../../lib/format';
  import { dash, keysState, providersState, loadApiKeys } from '../../lib/dash.svelte.ts';

  interface KeyDefaults {
    daily_quota: number | null;
    token_limit: number | null;
    rpm: number | null;
    concurrency: number | null;
  }

  interface ApiKeyRow {
    id: string | number;
    name?: string;
    key_prefix?: string;
    is_active?: boolean;
    expires_at?: string | null;
    secret_class?: string;
    bansos_public?: boolean;
    daily_quota?: number | null;
    token_limit?: number | null;
    rpm?: number | null;
    concurrency?: number | null;
    providers?: (string | number)[];
    models?: string[];
    usage?: {
      requests?: number;
      failed?: number;
      last_used?: string;
      prompt_tokens?: number;
      completion_tokens?: number;
      input_tokens?: number;
      output_tokens?: number;
      cached_tokens?: number;
      avg_latency_ms?: number;
      last_client_ip?: string;
      last_client_region?: string;
      /** Present when the list summary starts carrying recorded spend. */
      cost_micro_usd?: number;
    };
  }

  interface KeyUsageDay {
    day: string;
    requests: number;
    tokens: number;
    cost_micro_usd: number;
  }

  interface KeyUsageModel {
    model: string;
    requests: number;
    tokens: number;
    cost_micro_usd: number;
  }

  interface KeyUsageRecent {
    timestamp: string;
    model: string;
    provider_name: string;
    status_code: number;
    prompt_tokens: number;
    completion_tokens: number;
    cost_micro_usd: number;
    latency_ms: number;
  }

  interface KeyUsageDetail {
    key: {
      id: string;
      name: string;
      key_prefix?: string | null;
      secret_class?: string;
      is_active?: boolean;
      expires_at?: string | null;
      rpm?: number | null;
      concurrency?: number | null;
      daily_quota?: number | null;
      token_limit?: number | null;
    };
    totals: {
      requests: number;
      tokens_in: number;
      tokens_out: number;
      cost_micro_usd: number;
      errors: number;
    };
    days: KeyUsageDay[];
    top_models: KeyUsageModel[];
    recent: KeyUsageRecent[];
  }

  interface KeyForm {
    name: string;
    expiryMode: 'never' | 'date';
    expiresDate: string;
    keyClass: 'live' | 'bansos';
    providers: (string | number)[];
    models: string[];
    quotaMode: 'default' | 'unlimited' | 'custom';
    dailyQuota: number | null;
    tokenMode: 'default' | 'unlimited' | 'custom';
    tokenLimit: number | null;
    rpmMode: 'default' | 'unlimited' | 'custom';
    rpm: number | null;
    ccMode: 'default' | 'unlimited' | 'custom';
    concurrency: number | null;
  }

  interface KeyLoading {
    createApiKey: boolean;
    deleteApiKey: string | number | null;
    editApiKey: string | number | null;
    toggleApiKey: string | number | null;
    bulkKeys: string | null;
  }

  const loading = dash.loading as unknown as KeyLoading;

  function emptyKeyForm(): KeyForm {
    return {
      name: '', expiryMode: 'never', expiresDate: '',
      keyClass: 'live',
      providers: [], models: [],
      quotaMode: 'default', dailyQuota: null,
      tokenMode: 'default', tokenLimit: null,
      rpmMode: 'default', rpm: null,
      ccMode: 'default', concurrency: null,
    };
  }

  const EMPTY_DEFAULTS: KeyDefaults = { daily_quota: null, token_limit: null, rpm: null, concurrency: null };
  function getDefaults(): KeyDefaults {
    const d = keysState.keyDefaults as KeyDefaults | null;
    return d || EMPTY_DEFAULTS;
  }

  // ---- local UI state ------------------------------------------------------
  let keyLoading = $state(keysState.apiKeys.length === 0);
  let keyLoadError = $state('');
  let keyQuery = $state('');
  let keyFilter = $state<'all' | 'active' | 'disabled' | 'expired'>('all');
  let keyProvQuery = $state('');
  let keyModelQuery = $state('');
  let keyDefaultsLoaded = $state(false);

  let revealingKey = $state<string | number | null>(null);
  let regeneratingKey = $state<string | number | null>(null);
  let keyRevealError = $state('');
  let keyRevealErrorFor = $state<string | number | null>(null);
  let keySnippet = $state<ApiKeyRow | null>(null);
  let keySnippetLang = $state<'curl' | 'python' | 'node'>('curl');
  let usageKey = $state<ApiKeyRow | null>(null);
  let usageDetail = $state<KeyUsageDetail | null>(null);
  let usageDays = $state(30);
  let usageLoading = $state(false);
  let usageError = $state('');
  let usageTrigger: HTMLElement | null = null;

  let form = $state<KeyForm>(emptyKeyForm());
  let editingApiKey = $state<string | number | null>(null);
  let generatedKey = $state('');
  let showGeneratedKeyPopup = $state(false);
  let keyFormTrigger: HTMLElement | null = null;
  let generatedKeyTrigger: HTMLElement | null = null;
  let keyDetailTrigger: HTMLElement | null = null;
  let keySnippetTrigger: HTMLElement | null = null;

  let bulkMenuOpen = $state(false);
  let rowMenuOpen = $state<string | number | null>(null);

  const formApiKey = (): KeyForm => form;
  const apiKeys = keysState.apiKeys as unknown as ApiKeyRow[];

  // ---- loaders --------------------------------------------------------------
  async function loadKeys() {
    if (!keyDefaultsLoaded) {
      try {
        const d = await apiKeysClient.defaults();
        if (d.data?.defaults) {
          keysState.keyDefaults = { ...getDefaults(), ...d.data.defaults };
          keyDefaultsLoaded = true;
        }
      } catch (e) {
        console.error('Failed to load key defaults:', e);
      }
    }
    if (apiKeys.length === 0) keyLoading = true;
    try {
      const PAGE = 500;
      // The generated key types do not carry the bansos flag yet; widen at the use site.
      type ListedKey = NonNullable<Awaited<ReturnType<typeof apiKeysClient.list>>['data']>[number]
        & { bansos_public?: boolean };
      const rows: ListedKey[] = [];
      for (let offset = 0; ; offset += PAGE) {
        const page = await apiKeysClient.list(PAGE, offset);
        const batch = (page.data ?? []) as ListedKey[];
        rows.push(...batch);
        if (batch.length < PAGE) break;
      }
      apiKeys.splice(
        0,
        apiKeys.length,
        ...rows.map((f): ApiKeyRow => ({
          id: f.id,
          name: f.name,
          key_prefix: f.key_prefix ?? undefined,
          is_active: f.is_active,
          expires_at: f.expires_at ?? undefined,
          daily_quota: f.daily_quota,
          token_limit: f.token_limit,
          rpm: f.rpm,
          concurrency: f.concurrency,
          secret_class: f.secret_class,
          bansos_public: f.bansos_public,
          providers: f.providers,
          models: f.models,
          usage: {
            requests: f.usage?.requests,
            failed: f.usage?.failed,
            last_used: f.usage?.last_used ?? undefined,
            input_tokens: f.usage?.input_tokens,
            output_tokens: f.usage?.output_tokens,
            cached_tokens: f.usage?.cached_tokens,
            avg_latency_ms: f.usage?.avg_latency_ms,
            last_client_ip: f.usage?.last_client_ip ?? undefined,
            last_client_region: f.usage?.last_client_region ?? undefined,
            // The generated list schema omits spend; carry it when the
            // response includes it so the card never needs a second fetch.
            cost_micro_usd: (f.usage as { cost_micro_usd?: number } | undefined)?.cost_micro_usd,
          },
        })),
      );
      const det = keysState.keyCheckDetail as { id?: string | number; key?: ApiKeyRow | null } | null;
      if (det && det.id != null) det.key = apiKeys.find((k) => k.id === det.id) || null;
      keyLoadError = '';
    } catch (e) {
      console.error('Failed to load secret keys:', e);
      if (apiKeys.length === 0) {
        keyLoadError = 'Cannot load secret keys: ' + (e as Error).message;
      }
    } finally {
      keyLoading = false;
    }
  }

  async function reloadKeys() {
    await loadApiKeys();
    const det = keysState.keyCheckDetail as { id?: string | number; key?: ApiKeyRow | null } | null;
    if (det && det.id != null) det.key = apiKeys.find((k) => k.id === det.id) || null;
  }

  // ---- api error helper ------------------------------------------------------
  function apiError(body: unknown, fallback: string): string {
    if (body && typeof body === 'object') {
      const b = body as { error?: unknown };
      const e = b.error;
      if (typeof e === 'string') return e;
      if (e && typeof e === 'object') {
        const eb = e as { message?: unknown; code?: unknown };
        if (typeof eb.message === 'string') return eb.message;
        if (typeof eb.code === 'string') return eb.code;
      }
    }
    return fallback || '';
  }

  // ---- key form helpers ------------------------------------------------------
  interface ModelOpt {
    provider_id: string | number | null;
    model_id: string;
    alias?: string;
    providers: string[];
    outOfScope?: boolean;
  }

  function keyModelOptions(): ModelOpt[] {
    const selected = formApiKey().providers || [];
    const inScope = (pid: string | number) => !selected.length || selected.includes(pid);
    const byModel = new Map<string, ModelOpt>();
    for (const p of providersState.providers) {
      if (!inScope(p.id)) continue;
      const pool = providersState.providerModels[p.id] || [];
      for (const m of pool) {
        const bare = String(m.model_id).split('/').pop() || '';
        let row = byModel.get(bare);
        if (!row) {
          row = { provider_id: p.id, model_id: m.model_id, alias: m.alias, providers: [] };
          byModel.set(bare, row);
        }
        if (!row.alias && m.alias) row.alias = m.alias;
        row.providers.push(p.name);
      }
    }
    for (const pinned of formApiKey().models || []) {
      const bare = String(pinned).split('/').pop() || '';
      if (byModel.has(bare)) continue;
      byModel.set(bare, { provider_id: null, model_id: pinned, providers: [], outOfScope: true });
    }
    return [...byModel.values()];
  }

  function transformModelName(providerId: string | number | null, modelId: string): string {
    const mid = String(modelId);
    const p = providersState.providers.find((x) => x.id === providerId);
    return p ? p.name + '/' + mid : mid;
  }

  function keyModelLabel(opt: ModelOpt): string {
    const base = transformModelName(opt.provider_id, opt.model_id);
    return opt.alias ? base + ' -> ' + opt.alias : base;
  }

  function keyModelProviders(opt: ModelOpt): string {
    if (opt.outOfScope) return 'outside provider scope';
    return (opt.providers || []).join(', ');
  }

  function toggleKeyProvider(pid: string | number) {
    const form = formApiKey();
    const idx = form.providers.indexOf(pid);
    if (idx >= 0) form.providers.splice(idx, 1);
    else form.providers.push(pid);
  }

  function toggleKeyModel(modelId: string) {
    const form = formApiKey();
    const idx = form.models.indexOf(modelId);
    if (idx >= 0) form.models.splice(idx, 1);
    else form.models.push(modelId);
  }

  const isKeyModelSelected = (modelId: string) => formApiKey().models.includes(modelId);

  function keyFilteredProviders() {
    const q = keyProvQuery.trim().toLowerCase();
    if (!q) return providersState.providers;
    return providersState.providers.filter(
      (p) => (p.name || '').toLowerCase().includes(q) || (p.provider_type || '').toLowerCase().includes(q),
    );
  }

  function keyFilteredModels() {
    const q = keyModelQuery.trim().toLowerCase();
    const opts = keyModelOptions();
    if (!q) return opts;
    return opts.filter(
      (o) => keyModelLabel(o).toLowerCase().includes(q) || keyModelProviders(o).toLowerCase().includes(q),
    );
  }

  function keyPickAllProviders() { formApiKey().providers = providersState.providers.map((p) => p.id); }
  function keyPickNoProviders() { formApiKey().providers = []; }

  function keyPickAllModels() {
    const form = formApiKey();
    const held = new Set(form.models);
    for (const o of keyModelOptions()) {
      if (o.outOfScope || held.has(o.model_id)) continue;
      form.models.push(o.model_id);
    }
  }

  function keyPickNoModels() { formApiKey().models = []; }

  function keyProviderCountText(): string {
    const n = formApiKey().providers.length;
    const t = providersState.providers.length;
    if (n) return number(n) + ' of ' + number(t) + ' pinned';
    return t ? 'all ' + number(t) : 'none configured';
  }

  function keyModelCountText(): string {
    const n = formApiKey().models.length;
    const t = keyModelOptions().length;
    if (n) return number(n) + ' of ' + number(t) + ' pinned';
    return t ? 'all in scope (' + number(t) + ')' : 'none in scope';
  }

  function keyPolicySummary(): string {
    const f = formApiKey();
    const plural = (n: number, w: string) => n + ' ' + w;
    const parts: string[] = [];
    parts.push(f.keyClass === 'bansos' ? 'bansos key' : 'normal key');
    parts.push(f.expiryMode === 'date' && f.expiresDate ? 'expires ' + f.expiresDate : 'never expires');
    parts.push(f.providers.length ? plural(f.providers.length, 'provider') : 'all providers');
    parts.push(f.models.length ? plural(f.models.length, 'model') : 'all models');
    const kd = getDefaults();
    const limit = (mode: string, value: number | null, inherited: number | null, unit: string) => {
      if (mode === 'custom') return value ? number(value) + ' ' + unit : 'unlimited ' + unit;
      if (mode === 'unlimited') return 'unlimited ' + unit;
      return inherited ? number(inherited) + ' ' + unit + ' (default)' : 'unlimited ' + unit;
    };
    parts.push(limit(f.quotaMode, f.dailyQuota, kd.daily_quota, 'req/day'));
    parts.push(limit(f.tokenMode, f.tokenLimit, kd.token_limit, 'tokens'));
    parts.push(limit(f.rpmMode, f.rpm, kd.rpm, 'rpm'));
    parts.push(limit(f.ccMode, f.concurrency, kd.concurrency, 'parallel'));
    return parts.join(' · ');
  }

  function keyPolicyPayload(f: KeyForm, forEdit: boolean): Record<string, unknown> {
    const limit = (mode: string, value: number | null) => {
      if (forEdit) return mode === 'custom' ? value || null : null;
      if (mode === 'custom') return value || null;
      if (mode === 'unlimited') return null;
      return undefined;
    };
    return {
      name: f.name.trim(),
      expires_at: f.expiryMode === 'date' && f.expiresDate ? f.expiresDate + ' 23:59:59' : null,
      daily_quota: limit(f.quotaMode, f.dailyQuota),
      token_limit: limit(f.tokenMode, f.tokenLimit),
      rpm: limit(f.rpmMode, f.rpm),
      concurrency: limit(f.ccMode, f.concurrency),
      secret_class: f.keyClass,
      providers: f.providers,
      models: f.models,
    };
  }

  // ---- mutations --------------------------------------------------------------
  async function createApiKey() {
    if (loading.createApiKey) return;
    if (!form.name.trim()) { showToast('Name is required', 'error'); return; }
    loading.createApiKey = true;
    try {
      const formPayload = keyPolicyPayload(form, false) as keysComponents['schemas']['ApiKeyInput'];
      const { data: d } = await apiKeysClient.create(formPayload);
      if (d.api_key) {
        generatedKey = d.api_key;
        form = emptyKeyForm();
        closeApiKeyForm();
        showGeneratedKeyPopup = true;
        generatedKeyTrigger = captureFocus();
        showToast('Secret key created', 'success');
        await reloadKeys();
      } else {
        showToast(apiError(d, 'Failed to create key'), 'error');
      }
    } catch (e) {
      showToast('Failed to create key: ' + (e as Error).message, 'error');
    } finally {
      loading.createApiKey = false;
    }
  }

  async function deleteApiKey(id: string | number) {
    const row = apiKeys.find((k) => k.id === id);
    const confirmed = await showConfirm(
      'Delete Secret Key',
      'Delete "' + ((row && row.name) || 'this key') + '"? Any client holding it will start failing with 401, and its stored responses are lost. This cannot be undone.',
    );
    if (!confirmed) return;
    loading.deleteApiKey = id;
    try {
      const { data: d } = await apiKeysClient.remove(String(id));
      if (!d.deleted) { showToast(apiError(d, 'Delete failed'), 'error'); return; }
      showToast('Secret key deleted', 'success');
      await reloadKeys();
    } catch (e) {
      showToast('Failed to delete: ' + (e as Error).message, 'error');
    } finally {
      loading.deleteApiKey = null;
    }
  }

  async function bulkKeys(action: string) {
    const labels: Record<string, string> = {
      enable_all: 'Enable all',
      disable_all: 'Disable all',
      delete_expired: 'Delete expired',
      delete_unused: 'Delete unused',
      delete_all: 'Delete all',
    };
    const label = labels[action] || action;
    if (action === 'delete_all' || action === 'delete_expired' || action === 'delete_unused') {
      const detail = action === 'delete_expired'
        ? 'keys whose expiry date has passed'
        : action === 'delete_unused'
          ? 'keys with zero recorded requests'
          : 'every secret key, including the ones you use';
      const ok = await showConfirm(label, 'Delete ' + detail + '? This cannot be undone.', 'Delete', { tone: 'danger' });
      if (!ok) return;
    }
    loading.bulkKeys = action;
    try {
      const d = unwrap(await request('/api/keys/bulk', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ action }),
      })) as { updated?: number; deleted?: number };
      const n = (d.updated != null ? d.updated : d.deleted) || 0;
      const noun = action.startsWith('delete') ? 'deleted' : 'updated';
      showToast(label + ': ' + n + ' keys ' + noun, 'success');
      await reloadKeys();
    } catch (e) {
      showToast('Bulk action failed: ' + (e as Error).message, 'error');
    } finally {
      loading.bulkKeys = null;
    }
  }

  function startEditApiKey(k: ApiKeyRow) {
    form = {
      name: k.name || '',
      expiryMode: k.expires_at ? 'date' : 'never',
      expiresDate: k.expires_at ? k.expires_at.slice(0, 10) : '',
      keyClass: k.secret_class === 'bansos' ? 'bansos' : 'live',
      providers: [...(k.providers || [])],
      models: [...(k.models || [])],
      quotaMode: k.daily_quota != null ? 'custom' : 'unlimited',
      dailyQuota: k.daily_quota ?? null,
      tokenMode: k.token_limit != null ? 'custom' : 'unlimited',
      tokenLimit: k.token_limit ?? null,
      rpmMode: k.rpm != null ? 'custom' : 'unlimited',
      rpm: k.rpm ?? null,
      ccMode: k.concurrency != null ? 'custom' : 'unlimited',
      concurrency: k.concurrency ?? null,
    };
    editingApiKey = k.id;
    keyFormTrigger = captureFocus();
    keyProvQuery = '';
    keyModelQuery = '';
    keysState.showAddApiKey = true;
  }

  function closeApiKeyForm() {
    if (!keysState.showAddApiKey) return;
    keysState.showAddApiKey = false;
    editingApiKey = null;
    keyProvQuery = '';
    keyModelQuery = '';
    restoreFocus(keyFormTrigger);
    keyFormTrigger = null;
  }

  function addApiKeyFromScratch() {
    editingApiKey = null;
    form = emptyKeyForm();
    keyFormTrigger = captureFocus();
    keysState.showAddApiKey = true;
  }

  function openKeySnippet(k: ApiKeyRow) {
    keySnippetTrigger = captureFocus();
    keySnippet = k;
    keySnippetLang = 'curl';
  }

  function closeKeySnippet() {
    if (!keySnippet) return;
    keySnippet = null;
    restoreFocus(keySnippetTrigger);
    keySnippetTrigger = null;
  }

  function keySnippetKey(): string {
    const rv = keysState.revealedKey as { id?: string | number; api_key?: string } | null;
    if (rv && rv.id === keySnippet?.id && rv.api_key) return rv.api_key;
    return '<YOUR_SECRET_KEY>';
  }

  function keySnippetCode(): string {
    if (!keySnippet) return '';
    const key = keySnippetKey();
    const ep = dash.baseEndpoint;
    if (keySnippetLang === 'python') {
      return [
        'from openai import OpenAI',
        `client = OpenAI(base_url="${ep}", api_key="${key}")`,
        '',
        'resp = client.chat.completions.create(',
        '    model="YOUR_MODEL",',
        '    messages=[{"role": "user", "content": "Hello"}]',
        ')',
        'print(resp.choices[0].message.content)',
      ].join('\n');
    }
    if (keySnippetLang === 'node') {
      return [
        "import OpenAI from 'openai';",
        `const client = new OpenAI({ baseURL: "${ep}", apiKey: "${key}" });`,
        '',
        'const resp = await client.chat.completions.create({',
        "  model: 'YOUR_MODEL',",
        "  messages: [{ role: 'user', content: 'Hello' }],",
        '});',
        'console.log(resp.choices[0].message.content);',
      ].join('\n');
    }
    return [
      `curl ${ep}/chat/completions \\`,
      '  -H "Content-Type: application/json" \\',
      `  -H "Authorization: Bearer ${key}" \\`,
      "  -d '{",
      '    "model": "YOUR_MODEL",',
      '    "messages": [{"role": "user", "content": "Hello"}]',
      "  }'",
    ].join('\n');
  }

  async function saveApiKey(id: string | number) {
    const f = form;
    if (!f.name.trim()) { showToast('Name cannot be empty', 'error'); return; }
    loading.editApiKey = id;
    try {
      const payload = keyPolicyPayload(f, true);
      const { data: d } = await apiKeysClient.update(String(id), payload as keysComponents['schemas']['ApiKeyUpdateInput']);
      if (d.updated) {
        closeApiKeyForm();
        showToast('Secret key updated', 'success');
        await reloadKeys();
      } else {
        showToast(apiError(d, 'Update failed'), 'error');
      }
    } catch (e) {
      showToast('Failed to update: ' + (e as Error).message, 'error');
    } finally {
      loading.editApiKey = null;
    }
  }

  async function toggleBansosPublic(k: ApiKeyRow) {
    const publish = !k.bansos_public;
    if (publish) {
      const name = k.name || 'this key';
      const ok = await showConfirm(
        'Show on bansos page',
        'Anyone who opens /bansos will see the full secret for "' + name + '" and can send requests with it, '
        + 'within the limits set on this key. Show it?',
        'Show key',
        { tone: 'primary' },
      );
      if (!ok) return;
    }
    loading.toggleApiKey = k.id;
    try {
      const d = unwrap(await request('/api/keys/' + encodeURIComponent(String(k.id)) + '/bansos-public', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ bansos_public: publish }),
      })) as { updated?: boolean };
      if (d.updated) {
        showToast(publish ? '"' + (k.name || 'Key') + '" is now on the bansos page' : 'Key taken off the bansos page', 'success');
      } else {
        showToast('This key is not on the bansos page', 'info');
      }
      await reloadKeys();
    } catch (e) {
      showToast('Failed to update: ' + (e as Error).message, 'error');
    } finally {
      loading.toggleApiKey = null;
    }
  }

  async function toggleApiKey(id: string | number, active: boolean) {
    loading.toggleApiKey = id;
    try {
      const { data: d } = await apiKeysClient.update(String(id), { is_active: active });
      if (d.updated) {
        showToast(active ? 'Secret key enabled' : 'Secret key disabled', 'success');
      } else {
        showToast(apiError(d, 'Update failed'), 'error');
      }
      await reloadKeys();
    } catch (e) {
      showToast('Failed to update: ' + (e as Error).message, 'error');
    } finally {
      loading.toggleApiKey = null;
    }
  }

  async function openSecretKey(id: string | number) {
    try {
      const { data: report } = await apiKeysClient.check(String(id));
      openKeyCheckDetail(id, report);
    } catch (e) {
      showToast('Cannot open key: ' + (e as Error).message, 'error');
    }
  }

  function openKeyCheckDetail(id: string | number, report: unknown) {
    keyDetailTrigger = captureFocus();
    keysState.keyCheckDetail = { id, key: apiKeys.find((k) => k.id === id) || null, report };
  }

  function closeKeyCheckDetail() {
    if (!keysState.keyCheckDetail) return;
    keysState.keyCheckDetail = null;
    keysState.revealedKey = null;
    keyRevealError = '';
    keyRevealErrorFor = null;
    restoreFocus(keyDetailTrigger);
    keyDetailTrigger = null;
  }

  // ---- usage detail sheet ----------------------------------------------------
  async function openKeyUsage(k: ApiKeyRow) {
    usageTrigger = captureFocus();
    usageKey = k;
    usageDays = 30;
    await loadKeyUsage(k.id, usageDays);
  }

  async function loadKeyUsage(id: string | number, days: number) {
    usageLoading = true;
    usageError = '';
    usageDetail = null;
    try {
      const body = await request(
        '/api/keys/' + encodeURIComponent(String(id)) + '/usage?days=' + days,
      );
      if (!usageKey || usageKey.id !== id) return;
      usageDetail = unwrap(body) as KeyUsageDetail;
    } catch (e) {
      if (!usageKey || usageKey.id !== id) return;
      usageError = 'Cannot load usage: ' + ((e as Error).message || 'unknown error');
    } finally {
      if (usageKey && usageKey.id === id) usageLoading = false;
    }
  }

  function setUsageDays(days: number) {
    if (!usageKey || usageDays === days) return;
    usageDays = days;
    loadKeyUsage(usageKey.id, days);
  }

  function closeKeyUsage() {
    if (!usageKey) return;
    usageKey = null;
    usageDetail = null;
    usageError = '';
    usageLoading = false;
    restoreFocus(usageTrigger);
    usageTrigger = null;
  }

  function usageMaxRequests(rows: KeyUsageDay[]): number {
    return Math.max(1, ...rows.map((r) => r.requests || 0));
  }

  function usageMaxModels(rows: KeyUsageModel[]): number {
    return Math.max(1, ...rows.map((r) => r.requests || 0));
  }

  function usageBarPct(value: number, max: number): number {
    if (max <= 0) return 0;
    return Math.max(2, Math.min(100, Math.round((value / max) * 100)));
  }

  function usageDayLabel(day: string): string {
    return day.length >= 10 ? day.slice(5) : day;
  }

  async function revealApiKey(id: string | number) {
    revealingKey = id;
    keyRevealError = '';
    keyRevealErrorFor = null;
    const rv = keysState.revealedKey as { id?: string | number } | null;
    if (rv && rv.id !== id) keysState.revealedKey = null;
    try {
      const { data: d } = await apiKeysClient.reveal(String(id));
      keysState.revealedKey = { id, api_key: d.api_key };
    } catch (e) {
      const msg = 'Reveal failed: ' + (e as Error).message;
      keyRevealError = msg;
      keyRevealErrorFor = id;
      showToast(msg, 'error');
    } finally {
      revealingKey = null;
    }
  }

  async function regenerateApiKey(id: string | number) {
    const row = apiKeys.find((k) => k.id === id);
    const name = (row && row.name) || 'this key';
    const ok = await showConfirm(
      'Regenerate Secret Key',
      'The stored secret for "' + name + '" cannot be recovered. Create a new one? '
      + 'Any client still sending the old secret will start failing with 401. '
      + 'Its policy, model/provider scope, and usage history stay with this key.',
      'Regenerate',
    );
    if (!ok) return;
    regeneratingKey = id;
    try {
      const { data: d } = await apiKeysClient.regenerate(String(id));
      keyRevealError = '';
      keyRevealErrorFor = null;
      keysState.revealedKey = { id, api_key: d.api_key };
      showToast('New secret created, copy it now', 'success');
      await reloadKeys();
    } catch (e) {
      showToast('Failed to regenerate: ' + (e as Error).message, 'error');
    } finally {
      regeneratingKey = null;
    }
  }

  function hideRevealedKey() {
    keysState.revealedKey = null;
  }

  function copyRevealedKey() {
    let v: string | null = null;
    const rv = keysState.revealedKey as { id?: string | number; api_key?: string } | null;
    const det = keysState.keyCheckDetail as { report?: { id?: string | number }; key?: { key_prefix?: string } | null } | null;
    if (rv && rv.id === det?.report?.id) {
      v = rv.api_key ?? null;
    } else if (det?.key?.key_prefix) {
      v = det.key.key_prefix;
    }
    if (!v) return;
    copyText(v, 'Secret key');
  }

  function closeGeneratedKeyPopup() {
    if (!showGeneratedKeyPopup) return;
    showGeneratedKeyPopup = false;
    generatedKey = '';
    restoreFocus(generatedKeyTrigger);
    generatedKeyTrigger = null;
  }

  // ---- display helpers --------------------------------------------------------
  function keyProviderNames(k: { providers?: (string | number)[] } | null): string[] {
    if (!k) return [];
    const ids = k.providers || [];
    if (!ids.length) return [];
    return ids.map((id) => {
      const p = providersState.providers.find((x) => x.id === id);
      return p ? p.name : '#' + id;
    });
  }

  function keyModelNames(k: { models?: string[] } | null): string[] {
    if (!k) return [];
    const bare = (k.models || []).map((m) => String(m).split('/').pop() || '');
    if (!bare.length) return [];
    const out: string[] = [];
    for (const name of bare) {
      let label: string | null = null;
      for (const p of providersState.providers) {
        const row = (providersState.providerModels[p.id] || []).find(
          (m) => (String(m.model_id).split('/').pop() || '') === name,
        );
        if (row) {
          label = row.alias ? name + ' → ' + row.alias : p.name + '/' + name;
          break;
        }
      }
      out.push(label || name);
    }
    return out;
  }

  function keyCacheRate(u: { requests?: number; input_tokens?: number; output_tokens?: number; cached_tokens?: number } | null | undefined): number | null {
    if (!u || !u.requests) return null;
    const total = (u.input_tokens || 0) + (u.output_tokens || 0);
    if (!total) return 0;
    return Math.round(((u.cached_tokens || 0) / total) * 100);
  }

  // Key summaries name the pair input_tokens/output_tokens; request rows name
  // the same counts prompt_tokens/completion_tokens. Prefer the summary pair
  // and fall back per field, so a key row never reads zero while it has usage.
  function usageTokens(u: {
    input_tokens?: number;
    output_tokens?: number;
    prompt_tokens?: number;
    completion_tokens?: number;
  } | null | undefined): number {
    if (!u) return 0;
    return (u.input_tokens ?? u.prompt_tokens ?? 0) + (u.output_tokens ?? u.completion_tokens ?? 0);
  }

  function timeAgo(ts: string | null | undefined): string {
    const m = /^(\d{4})-(\d{2})-(\d{2})[ T](\d{2}):(\d{2}):(\d{2})/.exec(ts || '');
    if (!m) return dateTime(ts) || '-';
    const then = Date.UTC(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6]);
    const secs = Math.max(0, Math.round((Date.now() + 7 * 3600 * 1000 - then) / 1000));
    if (secs < 60) return secs + 's ago';
    const mins = Math.round(secs / 60);
    if (mins < 60) return mins + 'm ago';
    const hrs = Math.round(secs / 3600);
    if (hrs < 24) return hrs + 'h ago';
    const days = Math.round(secs / 86400);
    if (days < 7) return days + 'd ago';
    if (days < 35) return Math.round(days / 7) + 'w ago';
    if (days < 365) return Math.round(days / 30.44) + 'mo ago';
    return Math.round(days / 365.25) + 'y ago';
  }

  function keyExpiryCountdown(k: { expires_at?: string | null } | null | undefined): string | null {
    if (!k || !k.expires_at) return null;
    const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(k.expires_at);
    if (!m) return null;
    const end = Date.UTC(+m[1], +m[2] - 1, +m[3], 23, 59, 59);
    const now = Date.now() + 7 * 3600 * 1000;
    const days = Math.ceil((end - now) / 86400000);
    if (days < 0) return 'expired';
    if (days === 0) return 'today';
    return days + ' days left';
  }

  function keyStatus(k: ApiKeyRow | null | undefined): string {
    if (!k || k.is_active === false) return 'inactive';
    if (k.expires_at && keyExpiryCountdown(k) === 'expired') return 'expired';
    return 'active';
  }

  function keyStatusLabel(k: ApiKeyRow | null | undefined): string {
    const labels: Record<string, string> = { active: 'Active', inactive: 'Inactive', expired: 'Expired' };
    return labels[keyStatus(k)] || '';
  }

  function keyStateClass(k: ApiKeyRow | null | undefined): string {
    const s = keyStatus(k);
    return s === 'active' ? 'ui-status-ok' : s === 'expired' ? 'ui-status-danger' : 'ui-status-idle';
  }

  function keyClass(k: ApiKeyRow | null | undefined): string {
    if (k && k.secret_class) return k.secret_class === 'bansos' ? 'bansos' : 'normal';
    const p = ((k && k.key_prefix) || '').toLowerCase();
    if (p.indexOf('rr_bankey') === 0 || p.indexOf('sk_rap_bansos_') === 0 || p.indexOf('sk_rap_b*********') === 0) return 'bansos';
    if (((k && k.name) || '').toLowerCase().indexOf('bansos') !== -1) return 'bansos';
    return 'normal';
  }

  const keyClassLabel = (k: ApiKeyRow | null | undefined) => (keyClass(k) === 'bansos' ? 'Bansos' : 'Normal');

  function keyLastUsed(k: ApiKeyRow | null): string {
    const last = k && k.usage && k.usage.last_used;
    return last ? timeAgo(last) : 'never';
  }

  /** Noun agreement for counts: one failed request, two failed requests. */
  function plural(n: number, one: string, many: string): string {
    return Math.round(n) === 1 ? one : many;
  }

  function keyExpiryText(k: ApiKeyRow | null): string {
    if (!k || !k.expires_at) return 'never';
    const c = keyExpiryCountdown(k);
    if (c === 'expired') return 'expired';
    if (c === 'today') return 'today';
    return k.expires_at.slice(0, 10);
  }

  function keyExpiryClass(k: ApiKeyRow | null): string {
    if (!k || !k.expires_at) return 'mut';
    const c = keyExpiryCountdown(k);
    if (c === 'expired') return 'ks-val-err';
    if (c === 'today') return 'ks-val-warn';
    const m = /^(\d+)/.exec(c || '');
    if (m && +m[1] <= 7) return 'ks-val-warn';
    return '';
  }

  function keyTotals() {
    const t: Record<string, number> = { total: apiKeys.length, active: 0, disabled: 0, expired: 0 };
    const bucket: Record<string, string> = { active: 'active', inactive: 'disabled', expired: 'expired' };
    for (const k of apiKeys) {
      const key = bucket[keyStatus(k)];
      if (key) t[key]++;
    }
    return t;
  }

  const KEY_STATUSES = ['all', 'active', 'disabled', 'expired'] as const;

  function setKeyFilter(next: string) {
    keyFilter = next as typeof keyFilter;
    writeKeyFilterUrl();
  }

  function setKeyQuery(next: string) {
    keyQuery = next;
    writeKeyFilterUrl();
  }

  function keyFiltersActive(): boolean {
    return keyQuery.trim() !== '' || keyFilter !== 'all';
  }

  function writeKeyFilterUrl() {
    const params = new URLSearchParams(window.location.search);
    const q = keyQuery.trim();
    if (q) params.set('q', q.slice(0, 120));
    else params.delete('q');
    if (keyFilter !== 'all') params.set('status', keyFilter);
    else params.delete('status');
    const next = params.toString();
    const search = next ? '?' + next : '';
    if (search === window.location.search) return;
    history.replaceState(history.state, '', window.location.pathname + search + window.location.hash);
  }

  function readKeyFilterUrl() {
    const params = new URLSearchParams(window.location.search);
    const q = (params.get('q') || '').slice(0, 120);
    if (q) keyQuery = q;
    const status = params.get('status');
    if (status && (KEY_STATUSES as readonly string[]).includes(status)) keyFilter = status as typeof keyFilter;
  }

  function resetKeyFilters() {
    keyQuery = '';
    keyFilter = 'all';
    writeKeyFilterUrl();
  }

  function keyRows(): ApiKeyRow[] {
    const q = keyQuery.trim().toLowerCase();
    const f = keyFilter;
    const wanted: Record<string, string> = { active: 'active', disabled: 'inactive', expired: 'expired' };
    return apiKeys.filter((k) => {
      if (f !== 'all' && keyStatus(k) !== wanted[f]) return false;
      if (!q) return true;
      const hay = [
        k.name,
        k.key_prefix || '',
        keyPrefixDisplay(k).text,
        keyClassLabel(k),
        keyStatusLabel(k),
        keyExpiryText(k),
        keyLastUsed(k),
      ].join(' ').toLowerCase();
      return hay.indexOf(q) !== -1;
    });
  }

  // ---- check-detail sheet helpers --------------------------------------------
  const kcdReport = () => (keysState.keyCheckDetail as { report?: unknown } | null)?.report ?? null;
  const kcdKey = () => (keysState.keyCheckDetail as { key?: ApiKeyRow | null } | null)?.key ?? null;
  const kcdUsage = () => kcdKey()?.usage ?? null;
  const rep = () => (kcdReport() as Record<string, unknown>) || {};

  function repNum(field: string): number {
    const v = rep()[field];
    return v === null || v === undefined ? 0 : Number(v);
  }

  function kcdName(): string {
    const k = kcdKey();
    if (k && k.name) return k.name;
    const r = kcdReport() as { id?: string | number } | null;
    return r && r.id ? 'Key ' + r.id : '';
  }

  const kcdActive = () => !!(kcdKey() && kcdKey()!.is_active);
  const kcdActiveLabel = () => (kcdActive() ? 'Active' : 'Inactive');
  const kcdActiveClass = () => (kcdActive() ? 'ui-status-ok' : 'ui-status-idle');

  function kcdPrefix(): string {
    const k = kcdKey();
    return k && k.key_prefix ? k.key_prefix : 'prefix not recorded';
  }

  // The list endpoint only exposes the stored mask (`key_prefix`); there is no
  // `key_masked` on this payload. Peel the mask without inventing key bytes:
  // literal prefix first, then the literal tail when the mask kept one, then
  // the last four characters of the key record id as a disambiguator.
  function keyPrefixDisplay(k: ApiKeyRow): { text: string; title: string } {
    const raw = (k.key_prefix || '').trim();
    if (!raw) {
      return { text: 'prefix not recorded', title: 'Created before masked prefixes were recorded' };
    }
    const star = raw.indexOf('*');
    if (star === -1) {
      if (raw.length <= 12) return { text: raw, title: 'Literal key prefix' };
      return { text: raw.slice(0, 8) + '…' + raw.slice(-4), title: 'Key prefix and its last four available characters' };
    }
    const head = raw.slice(0, star);
    const tail = raw.slice(star).replace(/\*/g, '');
    if (tail) {
      return { text: head + '…' + tail.slice(-4), title: 'Key prefix and its last four available characters' };
    }
    const idTail = String(k.id).slice(-4);
    return {
      text: (head || 'key') + '…' + idTail,
      title: 'Key prefix plus the last four characters of the key record id; the secret tail is not stored',
    };
  }

  const kcdRevealed = () => {
    const rv = keysState.revealedKey as { id?: string | number } | null;
    const r = kcdReport() as { id?: string | number } | null;
    return !!(rv && r && rv.id === r.id);
  };

  const kcdCredential = () => (kcdRevealed() ? (keysState.revealedKey as { api_key?: string }).api_key ?? '' : kcdPrefix());

  function kcdUsageValue(field: string): number {
    const u = kcdUsage() as Record<string, unknown> | null;
    const v = u ? u[field] : null;
    return v === null || v === undefined ? 0 : Number(v);
  }

  const kcdUsageText = (field: string) => number(kcdUsageValue(field));

  const kcdCacheRate = () => {
    const rate = keyCacheRate(kcdUsage());
    return rate === null || rate === undefined ? '-' : rate + '%';
  };

  const kcdLatency = () => {
    const ms = kcdUsageValue('avg_latency_ms');
    if (ms < 1000) return ms + 'ms';
    return (ms / 1000).toFixed(1) + 's';
  };

  const kcdLastClient = () => {
    const u = kcdUsage() as { last_client_ip?: string } | null;
    return u && u.last_client_ip ? u.last_client_ip : '-';
  };

  const kcdRegion = () => {
    const u = kcdUsage() as { last_client_region?: string } | null;
    return u && u.last_client_region ? u.last_client_region : '-';
  };

  const kcdLastUsed = () => {
    const u = kcdUsage() as { last_used?: string } | null;
    return u && u.last_used ? dateTime(u.last_used) : 'never';
  };

  const kcdRevealedForSnippet = () => {
    const rv = keysState.revealedKey as { id?: string | number } | null;
    return !!(rv && keySnippet && rv.id === keySnippet.id);
  };

  // ---- global handlers ----------------------------------------------------------
  function onDocPointerDown(e: PointerEvent) {
    const t = e.target as Node | null;
    if (!t || !(t instanceof Node)) { bulkMenuOpen = false; rowMenuOpen = null; return; }
    const bulkEl = document.querySelector('.ks-bulk-menu');
    if (!bulkEl || !bulkEl.contains(t)) bulkMenuOpen = false;
    if (rowMenuOpen != null) {
      const rowEl = document.querySelector(`[data-row-menu="${rowMenuOpen}"]`);
      if (!rowEl || !rowEl.contains(t)) rowMenuOpen = null;
    }
  }

  function onDocKeydown(e: KeyboardEvent) {
    if (e.key !== 'Escape') return;
    if (keysState.showAddApiKey) closeApiKeyForm();
    else if (showGeneratedKeyPopup) closeGeneratedKeyPopup();
    else if (keysState.keyCheckDetail) closeKeyCheckDetail();
    else if (usageKey) closeKeyUsage();
    else if (keySnippet) closeKeySnippet();
  }

  function runBulk(action: string) {
    bulkMenuOpen = false;
    bulkKeys(action);
  }

  function toggleRowMenu(id: string | number) {
    rowMenuOpen = rowMenuOpen === id ? null : id;
  }

  onMount(() => {
    readKeyFilterUrl();
    loadKeys();
    document.addEventListener('pointerdown', onDocPointerDown);
    document.addEventListener('keydown', onDocKeydown);
  });

  onDestroy(() => {
    document.removeEventListener('pointerdown', onDocPointerDown);
    document.removeEventListener('keydown', onDocKeydown);
  });
</script>

<div class="ui-page ks-page">
  <header class="ui-page-head">
    <div class="min-w-0">
      <span class="page-head-kicker">Developer / API Keys</span>
      <h1 class="ui-page-title">API Keys</h1>
      <p class="ui-page-sub">Create keys, set scopes, track quotas.</p>
    </div>
    <div class="ui-page-actions">
      {#if apiKeys.length > 0}
        <button class="ui-btn ui-btn-primary" onclick={() => addApiKeyFromScratch()}>Create key</button>
      {/if}
    </div>
  </header>

  {#if keyLoading && apiKeys.length === 0}
    <div class="ui-panel ks-skeleton-panel" aria-busy="true">
      <div class="ui-panel-body ks-skeleton">
        {#each Array(4) as _row, i (i)}
          <div class="ks-skel-row">
            <span class="skeleton skeleton-circle"></span>
            <div class="ks-skel-main">
              <span class="skeleton skeleton-line"></span>
              <span class="skeleton skeleton-line-sm"></span>
            </div>
            <span class="skeleton skeleton-line-sm ks-skel-meta"></span>
          </div>
        {/each}
      </div>
    </div>
  {/if}

  {#if !keyLoading && keyLoadError && apiKeys.length === 0}
    <div class="inline-error" role="alert">
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 8v4m0 4h.01"/></svg>
      <span class="inline-error-text">{keyLoadError}</span>
      <button class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => loadKeys()}>Try again</button>
    </div>
  {/if}

  {#if !keyLoading && !keyLoadError && apiKeys.length === 0}
    <div class="ui-panel">
      <div class="state-empty">
        <span class="state-empty-icon" aria-hidden="true">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/></svg>
        </span>
        <p class="state-empty-title">No API keys yet</p>
        <p class="state-empty-text">Keys carry scope and limits, not clients.</p>
        <button class="ui-btn ui-btn-primary ui-btn-sm" onclick={() => addApiKeyFromScratch()}>Create key</button>
      </div>
    </div>
  {/if}

  {#if apiKeys.length > 0}
    <div class="ui-readout" aria-label="Key summary">
      <div class="ui-tile">
        <span class="ui-num ui-tile-v">{number(keyTotals().total)}</span>
        <span class="ui-label ui-tile-l">total</span>
      </div>
      <div class="ui-tile ui-tile-on">
        <span class="ui-num ui-tile-v">{number(keyTotals().active)}</span>
        <span class="ui-label ui-tile-l">active</span>
      </div>
      <div class="ui-tile">
        <span class="ui-num ui-tile-v">{number(keyTotals().disabled)}</span>
        <span class="ui-label ui-tile-l">inactive</span>
      </div>
      <div class="ui-tile ui-tile-off">
        <span class="ui-num ui-tile-v">{number(keyTotals().expired)}</span>
        <span class="ui-label ui-tile-l">expired</span>
      </div>
    </div>
  {/if}

  {#if apiKeys.length > 0}
    <div class="ui-toolbar ks-toolbar">
      <div class="ui-toolbar-group ks-toolbar-search">
        <div class="ui-search">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="8"/><path d="m21 21-4.35-4.35"/></svg>
          <input value={keyQuery} oninput={(e) => setKeyQuery(e.currentTarget.value)} type="text" class="ui-input" placeholder="Search name, prefix, status" spellcheck="false" autocomplete="off" aria-label="Search keys">
        </div>
      </div>
      <span class="ui-toolbar-rule" aria-hidden="true"></span>
      <div class="ui-toolbar-group">
        <div class="ui-seg" role="group" aria-label="Filter by status">
          <button type="button" aria-pressed={keyFilter==='all'} onclick={() => setKeyFilter('all')}>All</button>
          <button type="button" aria-pressed={keyFilter==='active'} onclick={() => setKeyFilter('active')}>Active</button>
          <button type="button" aria-pressed={keyFilter==='disabled'} onclick={() => setKeyFilter('disabled')}>Inactive</button>
          <button type="button" aria-pressed={keyFilter==='expired'} onclick={() => setKeyFilter('expired')}>Expired</button>
        </div>
      </div>
      {#if keyFiltersActive()}
        <div class="ui-toolbar-group">
          <span class="ui-toolbar-title ui-num">{keyRows().length} of {apiKeys.length}</span>
          <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={resetKeyFilters} title="Clear search and status filter">
            <span>Reset</span>
          </button>
        </div>
      {/if}
      <span class="ui-toolbar-spacer"></span>
      <div class="ui-toolbar-group">
        <span class="ui-toolbar-title">Bulk</span>
        <div class="ui-menu-wrap ks-bulk-menu">
          <button type="button" class="ui-icon-btn ui-icon-btn-sm" onclick={() => (bulkMenuOpen = !bulkMenuOpen)}
                  aria-expanded={bulkMenuOpen} aria-label="Bulk key actions">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="12" cy="5" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="12" cy="19" r="1.7"/></svg>
          </button>
          {#if bulkMenuOpen}
            <div class="ui-menu">
              <button type="button" onclick={() => runBulk('enable_all')}
                      disabled={loading.bulkKeys==='enable_all'} class:is-loading={loading.bulkKeys==='enable_all'}>
                <span>{loading.bulkKeys==='enable_all' ? 'Processing…' : 'Enable all'}</span>
              </button>
              <button type="button" onclick={() => runBulk('disable_all')}
                      disabled={loading.bulkKeys==='disable_all'} class:is-loading={loading.bulkKeys==='disable_all'}>
                <span>{loading.bulkKeys==='disable_all' ? 'Processing…' : 'Disable all'}</span>
              </button>
              <hr>
              <button type="button" onclick={() => runBulk('delete_expired')}
                      disabled={loading.bulkKeys==='delete_expired'} class:is-loading={loading.bulkKeys==='delete_expired'}>
                <span>{loading.bulkKeys==='delete_expired' ? 'Processing…' : 'Delete expired'}</span>
              </button>
              <button type="button" onclick={() => runBulk('delete_unused')}
                      disabled={loading.bulkKeys==='delete_unused'} class:is-loading={loading.bulkKeys==='delete_unused'}>
                <span>{loading.bulkKeys==='delete_unused' ? 'Processing…' : 'Delete unused'}</span>
              </button>
              <hr>
              <button type="button" class="is-danger" onclick={() => runBulk('delete_all')}
                      disabled={loading.bulkKeys==='delete_all'} class:is-loading={loading.bulkKeys==='delete_all'}>
                <span>{loading.bulkKeys==='delete_all' ? 'Processing…' : 'Delete all'}</span>
              </button>
            </div>
          {/if}
        </div>
      </div>
    </div>
  {/if}

  {#if apiKeys.length > 0 && keyRows().length > 0}
    <section class="ui-panel ks-table-card" aria-label="API key list">
      <p class="ks-table-hint">Scroll sideways for usage, expiry, and last used.</p>
      <div class="ui-table-wrap ks-table-wrap">
      <table class="ui-table ks-table">
        <thead>
          <tr>
            <th>Key</th>
            <th>Status</th>
            <th class="is-num">Usage</th>
            <th class="is-num">Expires</th>
            <th class="is-num">Last used</th>
            <th class="is-num ks-col-acts">Actions</th>
          </tr>
        </thead>
        <tbody>
          {#each keyRows() as k (k.id)}
            {@const prefix = keyPrefixDisplay(k)}
            <tr class:ks-row-off={!k.is_active}>
              <td>
                <div class="ks-id">
                  <span class="ks-av" class:ks-av-on={keyStatus(k)==='active'} class:ks-av-off={keyStatus(k)!=='active'} aria-hidden="true">
                    <span>{(k.name || '').charAt(0).toUpperCase()}</span>
                  </span>
                  <span class="ks-id-txt">
                    <button type="button" class="ks-name ks-name-btn"
                            onclick={() => openKeyUsage(k)}
                            title={'Open usage detail for ' + (k.name || 'this key')}>{k.name}</button>
                    <span class="ks-id-sub">
                      <code class="ks-mask" title={prefix.title}>{prefix.text}</code>
                      <span class="ui-badge">{keyClassLabel(k)}</span>
                      {#if k.bansos_public}
                        <span class="ui-badge ui-badge-accent" title="This key is shown on the public /bansos page">Public</span>
                      {/if}
                    </span>
                  </span>
                </div>
              </td>
              <td data-label="Status">
                <span class="ui-status {keyStateClass(k)}">{keyStatusLabel(k)}</span>
              </td>
              <td class="is-num" data-label="Usage">
                <span class="ks-usage-text">
                  <b>{number((k.usage?.requests ?? 0))}</b> {plural(k.usage?.requests ?? 0, 'request', 'requests')}
                  <span class="ui-muted">·</span>
                  <b>{number(usageTokens(k.usage))}</b> tokens
                  <span class="ui-muted">·</span>
                  <b class:ks-bad={(k.usage?.failed ?? 0) > 0}>{number((k.usage?.failed ?? 0))}</b> failed
                  {#if k.usage?.cost_micro_usd != null}
                    <span class="ui-muted">·</span>
                    <b>{usdMicro(k.usage.cost_micro_usd)}</b> cost
                  {/if}
                </span>
              </td>
              <td class="is-num" data-label="Expires">
                <span class="ui-num {keyExpiryClass(k)}">{keyExpiryText(k)}</span>
              </td>
              <td class="is-num" data-label="Last used">
                <span class="ui-num">{keyLastUsed(k)}</span>
              </td>
              <td class="is-num ks-col-acts" data-label="Actions">
                <div class="ks-acts">
                  <button type="button" class="ks-act" class:ks-act-dis={k.is_active} class:ks-act-en={!k.is_active}
                          onclick={() => toggleApiKey(k.id, !k.is_active)}
                          title={(k.is_active ? 'Disable' : 'Enable') + ' ' + k.name}>
                    <span>{k.is_active ? 'Disable' : 'Enable'}</span>
                  </button>
                  <div class="ui-menu-wrap" data-row-menu={k.id}>
                    <button type="button" class="ui-icon-btn ui-icon-btn-sm" onclick={() => toggleRowMenu(k.id)}
                            aria-expanded={rowMenuOpen===k.id} aria-label={'More actions for ' + k.name} title={'More actions for ' + k.name}>
                      <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="12" cy="5" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="12" cy="19" r="1.7"/></svg>
                    </button>
                    {#if rowMenuOpen === k.id}
                      <div class="ui-menu ui-menu-right">
                        <button type="button" onclick={() => { rowMenuOpen = null; startEditApiKey(k); }}>Edit name, scope, limits</button>
                        <button type="button" onclick={() => { rowMenuOpen = null; openKeySnippet(k); }}>Integration snippet</button>
                        <button type="button" onclick={() => { rowMenuOpen = null; openSecretKey(k.id); }}>Details and stats</button>
                        {#if keyClass(k) === 'bansos'}
                          <hr>
                          <button type="button" onclick={() => { rowMenuOpen = null; toggleBansosPublic(k); }}>
                            {k.bansos_public ? 'Hide from bansos page' : 'Show on bansos page'}
                          </button>
                        {/if}
                        <hr>
                        <button type="button" class="is-danger ks-act-del" onclick={() => { rowMenuOpen = null; deleteApiKey(k.id); }}
                                disabled={loading.deleteApiKey === k.id}>
                          {#if loading.deleteApiKey !== k.id}<span>Delete key</span>{:else}<span>Deleting…</span>{/if}
                        </button>
                      </div>
                    {/if}
                  </div>
                </div>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
      </div>
    </section>
  {/if}

  {#if apiKeys.length > 0 && keyRows().length === 0}
    <div class="ui-panel">
      <div class="state-empty">
        <span class="state-empty-icon" aria-hidden="true">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m21 21-4.3-4.3"/></svg>
        </span>
        <p class="state-empty-title">No keys match this view</p>
        <p class="state-empty-text">Try another keyword, or reset the filter to "All".</p>
        <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={() => resetKeyFilters()}>Reset search</button>
      </div>
    </div>
  {/if}

  {#if keysState.showAddApiKey}
    <div class="ui-scrim" role="presentation" tabindex="-1" use:modalFocus={() => keysState.showAddApiKey}
         onclick={(e) => { if (e.target === e.currentTarget) closeApiKeyForm(); }}
         onkeydown={(e) => { if (e.key === 'Escape') closeApiKeyForm(); }}>
      <div class="ui-modal ui-modal-lg" role="dialog" aria-modal="true" aria-labelledby="apiKeyFormTitle">
        <header class="ui-modal-head">
          <div class="min-w-0 flex-1">
            <h2 id="apiKeyFormTitle" class="ui-modal-title">{editingApiKey ? 'Edit secret key: ' + form.name : 'Create new secret key'}</h2>
          </div>
          <button onclick={() => closeApiKeyForm()} class="ui-icon-btn" aria-label="Close">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
          </button>
        </header>
        <div class="ui-modal-body ks-form">
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-4">
            <div class="ui-field">
              <label for="key-name">Name <span class="ui-muted">(any label)</span></label>
              <input id="key-name" bind:value={form.name} type="text" class="ui-input" placeholder="e.g. cursor-cli, vscode, my-app" autocomplete="off">
            </div>
            <div class="ui-field">
              <label for="key-expiry-mode">Expiry</label>
              <div class="flex items-center gap-2">
                <select id="key-expiry-mode" bind:value={form.expiryMode} class="ui-select w-32 shrink-0">
                  <option value="never">Never expires</option>
                  <option value="date">Date</option>
                </select>
                {#if formApiKey().expiryMode==='date'}
                  <input id="key-expires-date" type="date" bind:value={form.expiresDate} class="ui-input">
                {/if}
              </div>
            </div>
          </div>
          {#if !editingApiKey}
            <div class="ui-field">
              <label for="key-class">Credential type</label>
              <select id="key-class" bind:value={form.keyClass} class="ui-select">
                <option value="live">Normal: rr_nokey_…</option>
                <option value="bansos">Bansos: rr_bankey_…</option>
              </select>
            </div>
          {/if}
          <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
            <div class="ui-field">
              <div class="ui-hint-row">
                <label for="key-prov-find" class="ui-label">Providers <span class="ui-muted">(empty = all)</span></label>
                <span class="ui-num">{keyProviderCountText()}</span>
              </div>
              {#if providersState.providers.length > 0}
                <div class="flex items-center gap-2">
                  <input id="key-prov-find" bind:value={keyProvQuery} type="text" class="ui-input ui-input-sm flex-1 min-w-0" placeholder="Filter providers" autocomplete="off">
                  <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => keyPickAllProviders()} title="Select all configured providers">All</button>
                  <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => keyPickNoProviders()} title="Clear selection; an empty scope allows all providers">None</button>
                </div>
              {/if}
              {#if providersState.providers.length > 0}
                <div class="ks-pick">
                  {#each keyFilteredProviders() as p (p.id)}
                    <label class="ui-check">
                      <input type="checkbox" checked={formApiKey().providers.includes(p.id)} onchange={() => toggleKeyProvider(p.id)}>
                      <span class="flex-1 truncate">{p.name}</span>
                      <span class="ui-muted text-xs">{p.provider_type}</span>
                      <span class="ui-badge" class:ui-badge-ok={p.is_valid === true}>{p.is_valid === true ? 'Valid' : 'Not tested'}</span>
                    </label>
                  {/each}
                </div>
              {/if}
              {#if providersState.providers.length === 0}
                <p class="ui-help">No providers configured.</p>
              {/if}
              {#if providersState.providers.length > 0 && keyFilteredProviders().length === 0}
                <p class="ui-help">No providers match <span class="ui-num">{keyProvQuery}</span>.</p>
              {/if}
            </div>
            <div class="ui-field">
              <div class="ui-hint-row">
                <label for="key-model-find" class="ui-label">Models <span class="ui-muted">(empty = all in scope)</span></label>
                <span class="ui-num">{keyModelCountText()}</span>
              </div>
              {#if keyModelOptions().length > 0}
                <div class="flex items-center gap-2">
                  <input id="key-model-find" bind:value={keyModelQuery} type="text" class="ui-input ui-input-sm flex-1 min-w-0" placeholder="Filter models" autocomplete="off">
                  <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => keyPickAllModels()} title="Select all models in scope">All</button>
                  <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => keyPickNoModels()} title="Clear selection; an empty scope allows all models in scope">None</button>
                </div>
              {/if}
              {#if keyModelOptions().length > 0}
                <div class="ks-pick">
                  {#each keyFilteredModels() as opt (opt.model_id)}
                    <label class="ui-check">
                      <input type="checkbox" checked={isKeyModelSelected(opt.model_id)} onchange={() => toggleKeyModel(opt.model_id)}>
                      <span class="flex-1 ui-num truncate">{keyModelLabel(opt)}</span>
                      <span class="ui-muted text-xs truncate" title={keyModelProviders(opt)}>{keyModelProviders(opt)}</span>
                    </label>
                  {/each}
                </div>
              {/if}
              {#if providersState.providers.length === 0}
                <p class="ui-help">No providers configured.</p>
              {/if}
              {#if providersState.providers.length > 0 && keyModelOptions().length === 0}
                <p class="ui-help">No models in scope.</p>
              {/if}
              {#if keyModelOptions().length > 0 && keyFilteredModels().length === 0}
                <p class="ui-help">No models match <span class="ui-num">{keyModelQuery}</span>.</p>
              {/if}
            </div>
          </div>
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-4">
            <div class="ui-field">
              <label for="key-quota-mode">Daily quota <span class="ui-muted">(requests/day)</span></label>
              <div class="flex items-center gap-2">
                <select id="key-quota-mode" bind:value={form.quotaMode} class="ui-select w-28 shrink-0">
                  {#if !editingApiKey}<option value="default">Default</option>{/if}
                  <option value="unlimited">Unlimited</option>
                  <option value="custom">Custom</option>
                </select>
                {#if formApiKey().quotaMode==='custom'}
                  <input id="key-daily-quota" bind:value={form.dailyQuota} type="number" min="0" class="ui-input ui-mono" placeholder="e.g. 1000">
                {/if}
              </div>
              {#if formApiKey().quotaMode==='default' && getDefaults().daily_quota}
                <p class="ui-help">{'Inherits ' + number(getDefaults().daily_quota ?? 0) + ' requests/day from Settings'}</p>
              {/if}
            </div>
            <div class="ui-field">
              <label for="key-token-mode">Token limit <span class="ui-muted">(total)</span></label>
              <div class="flex items-center gap-2">
                <select id="key-token-mode" bind:value={form.tokenMode} class="ui-select w-28 shrink-0">
                  {#if !editingApiKey}<option value="default">Default</option>{/if}
                  <option value="unlimited">Unlimited</option>
                  <option value="custom">Custom</option>
                </select>
                {#if formApiKey().tokenMode==='custom'}
                  <input id="key-token-limit" bind:value={form.tokenLimit} type="number" min="0" class="ui-input ui-mono" placeholder="e.g. 1000000">
                {/if}
              </div>
              {#if formApiKey().tokenMode==='default' && getDefaults().token_limit}
                <p class="ui-help">{'Inherits ' + number(getDefaults().token_limit ?? 0) + ' tokens from Settings'}</p>
              {/if}
            </div>
            <div class="ui-field">
              <label for="key-rpm-mode">RPM <span class="ui-muted">(requests/min)</span></label>
              <div class="flex items-center gap-2">
                <select id="key-rpm-mode" bind:value={form.rpmMode} class="ui-select w-28 shrink-0">
                  {#if !editingApiKey}<option value="default">Default</option>{/if}
                  <option value="unlimited">Unlimited</option>
                  <option value="custom">Custom</option>
                </select>
                {#if formApiKey().rpmMode==='custom'}
                  <input id="key-rpm" bind:value={form.rpm} type="number" min="1" class="ui-input ui-mono" placeholder="e.g. 60">
                {/if}
              </div>
              {#if formApiKey().rpmMode==='default' && getDefaults().rpm}
                <p class="ui-help">{'Inherits ' + number(getDefaults().rpm ?? 0) + ' rpm from Settings'}</p>
              {/if}
            </div>
            <div class="ui-field">
              <label for="key-cc-mode">Concurrency <span class="ui-muted">(parallel)</span></label>
              <div class="flex items-center gap-2">
                <select id="key-cc-mode" bind:value={form.ccMode} class="ui-select w-28 shrink-0">
                  {#if !editingApiKey}<option value="default">Default</option>{/if}
                  <option value="unlimited">Unlimited</option>
                  <option value="custom">Custom</option>
                </select>
                {#if formApiKey().ccMode==='custom'}
                  <input id="key-concurrency" bind:value={form.concurrency} type="number" min="1" class="ui-input ui-mono" placeholder="e.g. 4">
                {/if}
              </div>
              {#if formApiKey().ccMode==='default' && getDefaults().concurrency}
                <p class="ui-help">{'Inherits ' + getDefaults().concurrency + ' parallel from Settings'}</p>
              {/if}
            </div>
          </div>
        </div>
        <footer class="ui-modal-foot ks-form-foot">
          <div class="ks-foot-summary" title="Policy this form will save">{keyPolicySummary()}</div>
          <div class="flex gap-3">
            {#if !editingApiKey}
              <button onclick={() => createApiKey()} disabled={loading.createApiKey} class="ui-btn ui-btn-primary" class:is-loading={loading.createApiKey}>
                {#if loading.createApiKey}<span class="ui-spinner"></span>{/if}
                <span>{loading.createApiKey ? 'Creating…' : 'Create'}</span>
              </button>
            {/if}
            {#if editingApiKey}
              <button onclick={() => editingApiKey != null && saveApiKey(editingApiKey)} class="ui-btn ui-btn-primary" class:is-loading={loading.editApiKey}>
                {#if loading.editApiKey}<span class="ui-spinner"></span>{/if}
                <span>{loading.editApiKey ? 'Saving…' : 'Save'}</span>
              </button>
            {/if}
            <button onclick={() => closeApiKeyForm()} class="ui-btn ui-btn-ghost">Cancel</button>
          </div>
        </footer>
      </div>
    </div>
  {/if}

  {#if showGeneratedKeyPopup}
    <div class="ui-scrim ui-scrim-top" role="presentation" tabindex="-1" use:modalFocus={() => showGeneratedKeyPopup}
         onclick={(e) => { if (e.target === e.currentTarget) closeGeneratedKeyPopup(); }}
         onkeydown={(e) => { if (e.key === 'Escape') closeGeneratedKeyPopup(); }}>
      {#if generatedKey}
        <div class="ui-modal ui-modal-sm" role="dialog" aria-modal="true" aria-labelledby="generatedKeyTitle">
          <header class="ui-modal-head">
            <h2 id="generatedKeyTitle" class="ui-modal-title">Secret key created</h2>
            <button onclick={() => closeGeneratedKeyPopup()} class="ui-icon-btn" aria-label="Close">
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
            </button>
          </header>
          <div class="ui-modal-body">
            <p class="ui-help">Copy this key now. It will not be shown again. Anyone holding it can call the gateway as this credential.</p>
            <code class="ui-code">{generatedKey}</code>
            <p class="ui-help">Use it as a bearer token: <span class="ui-num">Authorization: Bearer rr_nokey_…</span></p>
          </div>
          <footer class="ui-modal-foot">
            <button onclick={() => copyText(generatedKey, 'Secret key')} class="ui-btn ui-btn-primary">Copy</button>
            <button onclick={() => closeGeneratedKeyPopup()} class="ui-btn ui-btn-ghost">Done</button>
          </footer>
        </div>
      {/if}
    </div>
  {/if}

  {#if keysState.keyCheckDetail}
    <div class="ui-scrim" role="presentation" tabindex="-1"
         use:modalFocus={() => !!keysState.keyCheckDetail}
         onclick={(e) => { if (e.target === e.currentTarget) closeKeyCheckDetail(); }}
         onkeydown={(e) => { if (e.key === 'Escape') closeKeyCheckDetail(); }}>
      <div class="ui-modal ks-sheet" role="dialog" aria-modal="true" aria-labelledby="keyDetailTitle">
        <header class="ui-modal-head">
          <div class="min-w-0 flex-1">
            <h2 id="keyDetailTitle" class="ui-modal-title">{kcdName()}</h2>
            <span class="ui-status {kcdActiveClass()}">{kcdActiveLabel()}</span>
          </div>
          <button onclick={() => closeKeyCheckDetail()} class="ui-icon-btn" aria-label="Close">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
          </button>
        </header>
        {#if !kcdReport()}
          <div class="ui-modal-body min-h-0 ks-sheet-loading" aria-busy="true">
            <div class="skeleton skeleton-title"></div>
            <div class="skeleton skeleton-line"></div>
            <div class="skeleton skeleton-block"></div>
            <div class="skeleton skeleton-block"></div>
          </div>
        {:else}
          <div class="ui-modal-body min-h-0">
            <section class="ui-card">
              <div class="ui-card-head"><h3 class="ui-card-title">Credential</h3></div>
              <div class="ui-card-body">
                <code class="ui-code">{kcdCredential()}</code>
                <div class="flex gap-2 mt-2">
                  {#if !kcdRevealed()}
                    <button onclick={() => revealApiKey(rep().id as string | number)} class="ui-btn ui-btn-ghost ui-btn-sm"
                            class:is-loading={revealingKey === rep().id} title="Reveal the secret">
                      {#if revealingKey === rep().id}<span class="ui-spinner"></span>{/if}
                      {#if revealingKey !== rep().id}<span>Reveal</span>{/if}
                    </button>
                  {:else}
                    <div class="flex gap-2">
                      <button onclick={() => copyRevealedKey()} class="ui-btn ui-btn-primary ui-btn-sm">Copy</button>
                      <button onclick={() => hideRevealedKey()} class="ui-btn ui-btn-ghost ui-btn-sm" title="Hide the secret">Hide</button>
                    </div>
                  {/if}
                </div>
                {#if keyRevealErrorFor === rep().id && !kcdRevealed()}
                  <div class="inline-error mt-2" role="alert">
                    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 8v4m0 4h.01"/></svg>
                    <span class="inline-error-text">{keyRevealError}</span>
                    <button onclick={() => regenerateApiKey(rep().id as string | number)} class="ui-btn ui-btn-danger ui-btn-sm"
                            class:is-loading={regeneratingKey === rep().id} title="Create a new secret for this key">
                      {#if regeneratingKey === rep().id}<span class="ui-spinner"></span>{/if}
                      {#if regeneratingKey !== rep().id}<span>Regenerate secret</span>{/if}
                    </button>
                  </div>
                {/if}
              </div>
            </section>
            <section class="ui-card">
              <div class="ui-card-head"><h3 class="ui-card-title">Live stats</h3></div>
              <div class="ui-card-body grid grid-cols-3 gap-3">
                <div class="ui-stat">
                  <span class="ui-num ui-stat-value">{number(repNum('requests_today'))}</span>
                  <span class="ui-stat-meta">
                    {#if rep().daily_quota != null}
                      <span>{'of ' + number(repNum('daily_quota')) + ' requests'}</span>
                    {:else}
                      <span>requests today</span>
                    {/if}
                  </span>
                </div>
                <div class="ui-stat">
                  <span class="ui-num ui-stat-value">{number(repNum('tokens_used'))}</span>
                  <span class="ui-stat-meta">
                    {#if rep().token_limit != null}
                      <span>{'of ' + number(repNum('token_limit')) + ' tokens'}</span>
                    {:else}
                      <span>tokens used</span>
                    {/if}
                  </span>
                </div>
                <div class="ui-stat">
                  <span class="ui-num ui-stat-value">{kcdCacheRate()}</span>
                  <span class="ui-stat-meta">cache hit</span>
                </div>
              </div>
            </section>
            <section class="ui-card">
              <div class="ui-card-head"><h3 class="ui-card-title">Effective policy</h3></div>
              <dl class="ui-kv ui-card-body">
                <dt>Daily quota</dt><dd class="ui-num">{rep().daily_quota != null ? number(repNum('daily_quota')) : '∞'}</dd>
                <dt>Token limit</dt><dd class="ui-num">{rep().token_limit != null ? number(repNum('token_limit')) : '∞'}</dd>
                <dt>RPM</dt><dd class="ui-num">{kcdKey()?.rpm != null ? number(kcdKey()?.rpm ?? 0) : (kcdKey() ? '∞' : '-')}</dd>
                <dt>Concurrency</dt><dd class="ui-num">{kcdKey()?.concurrency != null ? number(kcdKey()?.concurrency ?? 0) : (kcdKey() ? '∞' : '-')}</dd>
              </dl>
            </section>
            <section class="ui-card">
              <div class="ui-card-head"><h3 class="ui-card-title">Scope</h3></div>
              <div class="ui-card-body">
                {#if !kcdKey() || !((kcdKey()?.providers || []).length || (kcdKey()?.models || []).length)}
                  <span class="ui-badge">all providers · all models</span>
                {/if}
                {#if kcdKey() && (kcdKey()?.providers || []).length}
                  <div class="flex flex-wrap gap-2 mb-2">
                    {#each keyProviderNames(kcdKey()) as n (n)}
                      <span class="ui-badge">{n}</span>
                    {/each}
                  </div>
                {/if}
                {#if kcdKey() && (kcdKey()?.models || []).length}
                  <div class="flex flex-wrap gap-2">
                    {#each keyModelNames(kcdKey()) as n (n)}
                      <span class="ui-badge ui-num">{n}</span>
                    {/each}
                  </div>
                {/if}
              </div>
            </section>
            <section class="ui-card">
              <div class="ui-card-head"><h3 class="ui-card-title">Lifetime usage</h3></div>
              <div class="ui-card-body grid grid-cols-2 gap-3">
                <div class="ui-stat">
                  <span class="ui-num ui-stat-value">{kcdUsageText('requests')}</span>
                  <span class="ui-stat-meta">requests</span>
                </div>
                <div class="ui-stat">
                  <span class="ui-num ui-stat-value">{kcdUsageText('input_tokens')}</span>
                  <span class="ui-stat-meta">input tokens</span>
                </div>
                <div class="ui-stat">
                  <span class="ui-num ui-stat-value">{kcdUsageText('output_tokens')}</span>
                  <span class="ui-stat-meta">output tokens</span>
                </div>
                <div class="ui-stat">
                  <span class="ui-num ui-stat-value">{kcdUsageText('cached_tokens')}</span>
                  <span class="ui-stat-meta">cached tokens</span>
                </div>
                <div class="ui-stat">
                  <span class="ui-num ui-stat-value" class:ks-bad={(kcdKey()?.usage?.failed ?? 0) > 0}>{number((kcdKey()?.usage?.failed ?? 0))}</span>
                  <span class="ui-stat-meta">failed</span>
                </div>
                <div class="ui-stat">
                  <span class="ui-num ui-stat-value">{kcdLatency()}</span>
                  <span class="ui-stat-meta">average latency</span>
                </div>
                <div class="ui-stat">
                  <span class="ui-num ui-stat-value">{kcdLastClient()}</span>
                  <span class="ui-stat-meta">last client</span>
                </div>
                <div class="ui-stat">
                  <span class="ui-num ui-stat-value">{kcdRegion()}</span>
                  <span class="ui-stat-meta">region</span>
                </div>
                <div class="ui-stat">
                  <span class="ui-num ui-stat-value">{kcdLastUsed()}</span>
                  <span class="ui-stat-meta">last used</span>
                </div>
              </div>
            </section>
          </div>
        {/if}
      </div>
    </div>
  {/if}

  {#if usageKey}
    <div class="ui-scrim" role="presentation" tabindex="-1"
         use:modalFocus={() => !!usageKey}
         onclick={(e) => { if (e.target === e.currentTarget) closeKeyUsage(); }}
         onkeydown={(e) => { if (e.key === 'Escape') closeKeyUsage(); }}>
      <div class="ui-modal ks-sheet" role="dialog" aria-modal="true" aria-labelledby="keyUsageTitle">
        <header class="ui-modal-head">
          <div class="min-w-0 flex-1">
            <h2 id="keyUsageTitle" class="ui-modal-title">{usageKey.name}</h2>
            <span class="ui-status {usageKey.is_active ? 'ui-status-ok' : 'ui-status-idle'}">{usageKey.is_active ? 'Active' : 'Inactive'}</span>
          </div>
          <button type="button" onclick={() => closeKeyUsage()} class="ui-icon-btn" aria-label="Close">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
          </button>
        </header>
        <div class="ui-modal-body min-h-0">
          <div class="ks-usage-range" role="group" aria-label="Usage window">
            {#each [7, 30, 90] as d (d)}
              <button type="button" class="ui-btn ui-btn-sm"
                      class:ui-btn-primary={usageDays === d}
                      class:ui-btn-ghost={usageDays !== d}
                      aria-pressed={usageDays === d}
                      onclick={() => setUsageDays(d)}>{d} days</button>
            {/each}
          </div>
          {#if usageLoading}
            <div class="ks-sheet-loading" aria-busy="true">
              <div class="skeleton skeleton-title"></div>
              <div class="skeleton skeleton-line"></div>
              <div class="skeleton skeleton-block"></div>
            </div>
          {:else if usageError}
            <div class="inline-error" role="alert">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 8v4m0 4h.01"/></svg>
              <span class="inline-error-text">{usageError}</span>
              <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm"
                      onclick={() => usageKey && loadKeyUsage(usageKey.id, usageDays)}>Retry</button>
            </div>
          {:else if usageDetail}
            {@const u = usageDetail}
            {#if u.totals.requests === 0 && u.recent.length === 0}
              <div class="state-empty">
                <span class="state-empty-icon" aria-hidden="true">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M4 19V5m0 14h16M8 15l3-4 3 3 4-6"/></svg>
                </span>
                <p class="state-empty-title">No usage yet</p>
                <p class="state-empty-text">Requests made with this key appear here within a minute.</p>
              </div>
            {:else}
              <section class="ui-card">
                <div class="ui-card-head"><h3 class="ui-card-title">{usageDays}-day summary</h3></div>
                <div class="ui-card-body ks-usage-stats">
                  <div class="ks-stat">
                    <span class="ui-num ks-stat-v">{number(u.totals.requests)}</span>
                    <span class="ks-stat-l">{plural(u.totals.requests, 'request', 'requests')}</span>
                  </div>
                  <div class="ks-stat">
                    <span class="ui-num ks-stat-v">{number(u.totals.tokens_in + u.totals.tokens_out)}</span>
                    <span class="ks-stat-l">tokens</span>
                    <span class="ks-stat-sub">{number(u.totals.tokens_in)} in · {number(u.totals.tokens_out)} out</span>
                  </div>
                  <div class="ks-stat">
                    <span class="ui-num ks-stat-v">{usdMicro(u.totals.cost_micro_usd)}</span>
                    <span class="ks-stat-l">cost</span>
                  </div>
                  <div class="ks-stat">
                    <span class="ui-num ks-stat-v" class:ks-bad={u.totals.errors > 0}>{number(u.totals.errors)}</span>
                    <span class="ks-stat-l">{plural(u.totals.errors, 'failed request', 'failed requests')}</span>
                  </div>
                </div>
              </section>
              <section class="ui-card">
                <div class="ui-card-head">
                  <h3 class="ui-card-title">Daily requests</h3>
                  <span class="ui-muted ks-chart-total">{u.days.length} active {u.days.length === 1 ? 'day' : 'days'}</span>
                </div>
                <div class="ui-card-body">
                  {#if u.days.length}
                    <div class="ks-bars" role="img" aria-label={'Daily requests for ' + (usageKey.name || 'this key')}>
                      {#each u.days as d (d.day)}
                        <div class="ks-bar-col"
                             title={d.day + ': ' + number(d.requests) + ' requests · ' + number(d.tokens) + ' tokens · ' + usdMicro(d.cost_micro_usd)}>
                          <div class="ks-bar-wrap">
                            <div class="ks-bar" style={'height:' + usageBarPct(d.requests, usageMaxRequests(u.days)) + '%'}></div>
                          </div>
                          {#if u.days.length <= 31}
                            <span class="ks-bar-label">{usageDayLabel(d.day)}</span>
                          {/if}
                        </div>
                      {/each}
                    </div>
                  {:else}
                    <p class="ui-help">No requests in this window.</p>
                  {/if}
                </div>
              </section>
              <section class="ui-card">
                <div class="ui-card-head"><h3 class="ui-card-title">Top models</h3></div>
                <div class="ui-card-body">
                  {#if u.top_models.length}
                    <ul class="ks-model-list">
                      {#each u.top_models as m (m.model)}
                        <li class="ks-model-row">
                          <span class="ks-model-name ui-num" title={m.model}>{m.model || '(unnamed model)'}</span>
                          <span class="ks-model-track" aria-hidden="true">
                            <span class="ks-model-fill" style={'width:' + usageBarPct(m.requests, usageMaxModels(u.top_models)) + '%'}></span>
                          </span>
                          <span class="ui-num ks-model-num">{number(m.requests)} req</span>
                          <span class="ui-num ks-model-cost">{usdMicro(m.cost_micro_usd)}</span>
                        </li>
                      {/each}
                    </ul>
                  {:else}
                    <p class="ui-help">No model usage in this window.</p>
                  {/if}
                </div>
              </section>
              <section class="ui-card">
                <div class="ui-card-head"><h3 class="ui-card-title">Recent requests</h3></div>
                <div class="ui-card-body">
                  {#if u.recent.length}
                    <div class="ui-table-wrap ks-recent-table">
                      <table class="ui-table ks-recent">
                        <thead>
                          <tr>
                            <th>Time</th>
                            <th>Model</th>
                            <th>Provider</th>
                            <th>Status</th>
                            <th class="is-num">Tokens</th>
                            <th class="is-num">Cost</th>
                            <th class="is-num">Latency</th>
                          </tr>
                        </thead>
                        <tbody>
                          {#each u.recent as r, i (r.timestamp + '#' + i)}
                            <tr>
                              <td class="ui-num">{dateTime(r.timestamp)}</td>
                              <td class="ks-recent-model" title={r.model}>{r.model || '-'}</td>
                              <td>{r.provider_name || '-'}</td>
                              <td><span class="ui-status {r.status_code >= 400 ? 'ui-status-danger' : 'ui-status-ok'}">{r.status_code}</span></td>
                              <td class="is-num ui-num">{number(usageTokens(r))}</td>
                              <td class="is-num ui-num">{usdMicro(r.cost_micro_usd)}</td>
                              <td class="is-num ui-num">{number(r.latency_ms)} ms</td>
                            </tr>
                          {/each}
                        </tbody>
                      </table>
                    </div>
                    <ol class="ks-recent-cards">
                      {#each u.recent as r, i (r.timestamp + '#' + i)}
                        <li class="ks-recent-card">
                          <div class="ks-rc-top">
                            <span class="min-w-0">
                              <span class="ks-rc-k">time</span>
                              <span class="ui-num ks-rc-v">{dateTime(r.timestamp)}</span>
                            </span>
                            <span class="ui-status {r.status_code >= 400 ? 'ui-status-danger' : 'ui-status-ok'}"
                                  aria-label={'HTTP status ' + r.status_code}>{r.status_code}</span>
                          </div>
                          <dl class="ks-rc-meta">
                            <div class="ks-rc-f">
                              <dt class="ks-rc-k">model</dt>
                              <dd class="ks-rc-v" title={r.model}>{r.model || '-'}</dd>
                            </div>
                            <div class="ks-rc-f">
                              <dt class="ks-rc-k">provider</dt>
                              <dd class="ks-rc-v">{r.provider_name || '-'}</dd>
                            </div>
                            <div class="ks-rc-f">
                              <dt class="ks-rc-k">tokens</dt>
                              <dd class="ui-num ks-rc-v">{number(usageTokens(r))}</dd>
                            </div>
                            <div class="ks-rc-f">
                              <dt class="ks-rc-k">cost</dt>
                              <dd class="ui-num ks-rc-v">{usdMicro(r.cost_micro_usd)}</dd>
                            </div>
                            <div class="ks-rc-f">
                              <dt class="ks-rc-k">latency</dt>
                              <dd class="ui-num ks-rc-v">{number(r.latency_ms)} ms</dd>
                            </div>
                          </dl>
                        </li>
                      {/each}
                    </ol>
                  {:else}
                    <p class="ui-help">No requests recorded.</p>
                  {/if}
                </div>
              </section>
            {/if}
          {/if}
        </div>
      </div>
    </div>
  {/if}

  {#if keySnippet}
    <div class="ui-scrim" role="presentation" tabindex="-1" use:modalFocus={() => !!keySnippet}
         onclick={(e) => { if (e.target === e.currentTarget) closeKeySnippet(); }}
         onkeydown={(e) => { if (e.key === 'Escape') closeKeySnippet(); }}>
      <div class="ui-modal" role="dialog" aria-modal="true" aria-labelledby="keySnippetTitle">
        <header class="ui-modal-head">
          <div class="min-w-0 flex-1">
            <h2 id="keySnippetTitle" class="ui-modal-title">Integration snippet</h2>
            <p class="ui-help">{keySnippet ? ('For ' + keySnippet.name) : ''}</p>
          </div>
          <button onclick={() => closeKeySnippet()} class="ui-icon-btn" aria-label="Close">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
          </button>
        </header>
        <div class="ui-modal-body">
          <div class="ui-seg" role="group" aria-label="Language">
            <button type="button" aria-pressed={keySnippetLang==='curl'} onclick={() => (keySnippetLang = 'curl')}>cURL</button>
            <button type="button" aria-pressed={keySnippetLang==='python'} onclick={() => (keySnippetLang = 'python')}>Python</button>
            <button type="button" aria-pressed={keySnippetLang==='node'} onclick={() => (keySnippetLang = 'node')}>Node.js</button>
          </div>
          {#if !kcdRevealedForSnippet()}
            <p class="ui-help"><span class="ui-muted">Placeholder values.</span> Reveal the key from its details to insert the real credential.</p>
          {/if}
          <pre class="ui-code"><code>{keySnippetCode()}</code></pre>
        </div>
        <footer class="ui-modal-foot">
          <button onclick={() => copyText(keySnippetCode(), 'Snippet')} class="ui-btn ui-btn-primary ui-btn-sm" title="Copy snippet to clipboard">Copy</button>
          <button onclick={() => closeKeySnippet()} class="ui-btn ui-btn-ghost ui-btn-sm">Close</button>
        </footer>
      </div>
    </div>
  {/if}
</div>
