<script lang="ts">
  import { onMount } from 'svelte';
  import { request, unwrap } from '../../lib/api';
  import { showToast, copyText, modalFocus } from '../../lib/ui.svelte.ts';
  import { captureFocus, restoreFocus } from '../../lib/focus';
  import { loadProviders, loadApiKeys, loadProxies } from '../../lib/dash.svelte.ts';
  import { number } from '../../lib/format';

  interface BackupImportResult {
    providers?: { created: number; updated: number };
    proxies?: { created: number; updated: number };
    api_keys?: { created: number; updated: number };
    new_api_keys?: { name: string; api_key: string }[];
    warnings?: string[];
    failed?: string[];
  }

  interface LimitRow {
    key: string;
    env_var: string;
    value: number;
    source: 'env' | 'setting' | 'default';
    default: number;
    min: number;
    max: number;
  }

  interface LimitMeta {
    label: string;
    help: string;
    unit: string;
  }

  interface LimitGroup {
    id: string;
    title: string;
    sub: string;
    keys: string[];
  }

  const LIMIT_META: Record<string, LimitMeta> = {
    request_timeout_secs: {
      label: 'Request timeout',
      help: 'Total time for one upstream call before it is canceled.',
      unit: 'seconds',
    },
    stream_timeout_secs: {
      label: 'Stream idle timeout',
      help: 'Gap without data during a streaming response; 0 disables the limit.',
      unit: 'seconds',
    },
    breaker_threshold: {
      label: 'Breaker threshold',
      help: 'Consecutive failures before a provider is temporarily cut off.',
      unit: 'failures',
    },
    breaker_cooldown_secs: {
      label: 'Cooldown',
      help: 'How long a provider rests before it is retried.',
      unit: 'seconds',
    },
    cache_max_mb: {
      label: 'Cache budget',
      help: 'Total on-disk size allowed for the response cache.',
      unit: 'MB',
    },
    cache_key_max_mb: {
      label: 'Per-key limit',
      help: 'Maximum size of one cache entry for a single key.',
      unit: 'MB',
    },
    cache_ttl_secs: {
      label: 'Cache age',
      help: 'Entry lifetime before expiry; 0 disables TTL.',
      unit: 'seconds',
    },
    backup_interval_hours: {
      label: 'Backup interval',
      help: 'Time between automatic backups; 0 pauses entirely.',
      unit: 'hours',
    },
    backup_keep: {
      label: 'Backups kept',
      help: 'Number of recent backup files retained.',
      unit: 'files',
    },
    usage_retention_days: {
      label: 'Usage retention',
      help: 'Age of usage logs before they are trimmed.',
      unit: 'days',
    },
  };

  const LIMIT_GROUPS: LimitGroup[] = [
    {
      id: 'set-group-timeout',
      title: 'Timeouts',
      sub: 'Per-request and per-stream limits.',
      keys: ['request_timeout_secs', 'stream_timeout_secs'],
    },
    {
      id: 'set-group-breaker',
      title: 'Circuit breaker',
      sub: 'When a provider is considered unhealthy and how long it rests.',
      keys: ['breaker_threshold', 'breaker_cooldown_secs'],
    },
    {
      id: 'set-group-cache',
      title: 'Response cache',
      sub: 'Disk budget, per-key limit, and retention.',
      keys: ['cache_max_mb', 'cache_key_max_mb', 'cache_ttl_secs'],
    },
    {
      id: 'set-group-maintenance',
      title: 'Data maintenance',
      sub: 'Automatic backups and usage log trimming.',
      keys: ['backup_interval_hours', 'backup_keep', 'usage_retention_days'],
    },
  ];

  const SOURCE_LABEL: Record<LimitRow['source'], string> = {
    env: 'env',
    setting: 'setting',
    default: 'default',
  };

  let limits = $state<LimitRow[]>([]);
  let limitsLoading = $state(true);
  let limitsError = $state('');
  let editingKey = $state<string | null>(null);
  let editValue = $state('');
  let editError = $state('');
  let savingKey = $state<string | null>(null);
  let resettingKey = $state<string | null>(null);

  let backupExportOpen = $state(false);
  let backupExportTrigger: HTMLElement | null = null;
  let backupExportPassword = $state('');
  let backupExportConfirm = $state('');
  let backupExporting = $state(false);
  let backupExportError = $state<string | null>(null);

  let backupImportOpen = $state(false);
  let backupImportTrigger: HTMLElement | null = null;
  let backupImportPassword = $state('');
  let backupImportFileName = $state('');
  let backupImportText = $state<string | null>(null);
  let backupImporting = $state(false);
  let backupImportError = $state<string | null>(null);
  let backupImportResult = $state<BackupImportResult | null>(null);

  async function loadLimits() {
    limitsLoading = true;
    limitsError = '';
    try {
      const d = unwrap(await request('/api/settings/limits'));
      limits = Array.isArray(d) ? (d as LimitRow[]) : [];
    } catch (e) {
      limitsError = 'Failed to load runtime limits: ' + (e as Error).message;
    } finally {
      limitsLoading = false;
    }
  }

  function sourceCount(source: LimitRow['source']): number {
    return limits.filter((l) => l.source === source).length;
  }

  function metaOf(key: string): LimitMeta {
    return LIMIT_META[key] ?? { label: key, help: '', unit: '' };
  }

  function groupRows(g: LimitGroup): LimitRow[] {
    return g.keys
      .map((key) => limits.find((l) => l.key === key))
      .filter((l): l is LimitRow => l != null);
  }

  function replaceLimit(next: LimitRow) {
    limits = limits.map((l) => (l.key === next.key ? next : l));
  }

  function startEdit(l: LimitRow) {
    editingKey = l.key;
    editValue = String(l.value);
    editError = '';
  }

  function cancelEdit() {
    editingKey = null;
    editValue = '';
    editError = '';
  }

  async function saveLimit(l: LimitRow) {
    if (savingKey) return;
    const raw = editValue.trim();
    const value = Number(raw);
    if (!raw) {
      editError = 'Value is required.';
      return;
    }
    if (!Number.isInteger(value)) {
      editError = 'Value must be an integer.';
      return;
    }
    if (value < l.min || value > l.max) {
      editError = 'Value must be between ' + number(l.min) + ' and ' + number(l.max) + '.';
      return;
    }
    savingKey = l.key;
    editError = '';
    try {
      const d = unwrap(
        await request('/api/settings/limits', {
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ key: l.key, value }),
        }),
      ) as LimitRow;
      replaceLimit(d);
      cancelEdit();
      showToast('Settings saved. Applies to the next requests.', 'success');
    } catch (e) {
      editError = 'Failed to save: ' + (e as Error).message;
    } finally {
      savingKey = null;
    }
  }

  async function resetLimit(l: LimitRow) {
    if (resettingKey) return;
    resettingKey = l.key;
    try {
      const d = unwrap(
        await request('/api/settings/limits', {
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ key: l.key, value: null }),
        }),
      ) as LimitRow;
      replaceLimit(d);
      if (editingKey === l.key) cancelEdit();
      showToast('Override removed, value reverted to default.', 'success');
    } catch (e) {
      showToast('Failed to restore value: ' + (e as Error).message, 'error');
    } finally {
      resettingKey = null;
    }
  }

  function openBackupExport() {
    backupExportTrigger = captureFocus();
    backupExportOpen = true;
    backupExportPassword = '';
    backupExportConfirm = '';
    backupExportError = null;
  }

  function closeBackupExport() {
    if (!backupExportOpen) return;
    backupExportOpen = false;
    backupExportPassword = '';
    backupExportConfirm = '';
    backupExportError = null;
    restoreFocus(backupExportTrigger);
    backupExportTrigger = null;
  }

  async function runBackupExport() {
    if (!backupExportPassword) {
      backupExportError = 'Enter a passphrase';
      return;
    }
    if (backupExportPassword !== backupExportConfirm) {
      backupExportError = 'Passphrases do not match';
      return;
    }
    backupExporting = true;
    backupExportError = null;
    try {
      const d = (await request('/api/config/export', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ password: backupExportPassword }),
      })) as { bundle?: string };
      const stamp = new Date().toISOString().slice(0, 19).replace(/[:T]/g, '-');
      const blob = new Blob([d.bundle || ''], { type: 'application/json' });
      const a = document.createElement('a');
      a.href = URL.createObjectURL(blob);
      a.download = 'raprouter-config-' + stamp + '.json';
      a.click();
      URL.revokeObjectURL(a.href);
      showToast('System configuration exported', 'success');
      closeBackupExport();
    } catch (e) {
      backupExportError = (e as Error).message;
    } finally {
      backupExporting = false;
    }
  }

  function openBackupImport() {
    backupImportTrigger = captureFocus();
    backupImportOpen = true;
    backupImportPassword = '';
    backupImportFileName = '';
    backupImportText = null;
    backupImportError = null;
    backupImportResult = null;
  }

  function closeBackupImport() {
    if (!backupImportOpen) return;
    backupImportOpen = false;
    backupImportPassword = '';
    backupImportFileName = '';
    backupImportText = null;
    backupImportError = null;
    backupImportResult = null;
    restoreFocus(backupImportTrigger);
    backupImportTrigger = null;
  }

  function backupImportNewKeys(): { name: string; api_key: string }[] {
    const k = backupImportResult && backupImportResult.new_api_keys;
    return Array.isArray(k) ? k : [];
  }

  function backupImportWarnings(): string[] {
    const w = backupImportResult && backupImportResult.warnings;
    return Array.isArray(w) ? w : [];
  }

  function backupImportFailed(): string[] {
    const f = backupImportResult && backupImportResult.failed;
    return Array.isArray(f) ? f : [];
  }

  function onBackupImportFile(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const f = input.files && input.files[0];
    if (!f) return;
    backupImportFileName = f.name;
    backupImportError = null;
    const reader = new FileReader();
    reader.onload = () => {
      backupImportText = typeof reader.result === 'string' ? reader.result : null;
    };
    reader.onerror = () => {
      backupImportError = 'Unable to read the selected file';
    };
    reader.readAsText(f);
  }

  async function runBackupImport() {
    if (!backupImportText) {
      backupImportError = 'Select a backup file first';
      return;
    }
    if (!backupImportPassword) {
      backupImportError = 'Enter the backup passphrase';
      return;
    }
    backupImporting = true;
    backupImportError = null;
    try {
      const d = (await request('/api/config/import', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          password: backupImportPassword,
          bundle: backupImportText,
        }),
      })) as BackupImportResult;
      backupImportResult = d;
      backupImportPassword = '';
      void loadProviders();
      void loadApiKeys();
      void loadProxies();
      void loadLimits();
      showToast(
        d.failed && d.failed.length
          ? 'Imported with ' + d.failed.length + ' failed entries. See the report'
          : 'Configuration imported',
        d.failed && d.failed.length ? 'info' : 'success',
      );
    } catch (e) {
      backupImportError = (e as Error).message;
    } finally {
      backupImporting = false;
    }
  }

  onMount(() => {
    void loadLimits();
  });
</script>

<div class="ui-page cfg-page">
  <header class="ui-page-head">
    <div class="min-w-0">
      <span class="page-head-kicker">System / Settings</span>
      <h1 class="ui-page-title">Gateway settings</h1>
      <p class="ui-page-sub">
        Runtime limits that apply to the next requests, plus encrypted configuration bundle
        transfer. Values from env stay locked until the gateway restarts.
      </p>
    </div>
    <div class="ui-page-actions">
      <button
        type="button"
        class="ui-btn ui-btn-ghost ui-btn-sm"
        onclick={() => void loadLimits()}
        disabled={limitsLoading}
      >
        {limitsLoading ? 'Loading…' : 'Reload'}
      </button>
    </div>
  </header>

  {#if limits.length > 0}
    <div class="cfg-rail" aria-label="Value source summary">
      <div class="ui-tile">
        <span class="ui-num ui-tile-v">{number(limits.length)}</span>
        <span class="ui-label-caps ui-tile-l">runtime limits</span>
      </div>
      <div class="ui-tile">
        <span class="ui-num ui-tile-v">{number(sourceCount('env'))}</span>
        <span class="ui-label-caps ui-tile-l">from env</span>
      </div>
      <div class="ui-tile">
        <span class="ui-num ui-tile-v">{number(sourceCount('setting'))}</span>
        <span class="ui-label-caps ui-tile-l">setting</span>
      </div>
      <div class="ui-tile">
        <span class="ui-num ui-tile-v">{number(sourceCount('default'))}</span>
        <span class="ui-label-caps ui-tile-l">default</span>
      </div>
    </div>
  {/if}

  {#if limitsError}
    <div class="inline-error" role="alert">
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 8v5M12 16.5v.5"/></svg>
      <span class="inline-error-text">{limitsError}</span>
      <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => void loadLimits()}>Try again</button>
    </div>
  {/if}

  {#if limitsLoading && limits.length === 0}
    <section class="ui-panel">
      <div class="ui-panel-body cfg-skeleton">
        <div class="skeleton skeleton-title"></div>
        <div class="skeleton skeleton-line"></div>
        <div class="skeleton skeleton-line"></div>
        <div class="skeleton skeleton-line-sm"></div>
      </div>
    </section>
  {:else}
    {#each LIMIT_GROUPS as group (group.id)}
      {@const rows = groupRows(group)}
      {#if rows.length > 0}
        <section class="ui-panel set-group" aria-labelledby={group.id}>
          <div class="ui-panel-head">
            <div class="set-group-head">
              <h2 class="ui-panel-title" id={group.id}>{group.title}</h2>
              <p class="ui-panel-sub">{group.sub}</p>
            </div>
            <span class="ui-badge ui-badge-neutral ui-num">{rows.length}</span>
          </div>
          <div class="set-rows">
            {#each rows as limit (limit.key)}
              {@const info = metaOf(limit.key)}
              {@const locked = limit.source === 'env'}
              <div class="set-row" class:is-editing={editingKey === limit.key}>
                <div class="set-row-main">
                  <p class="set-row-name">{info.label}</p>
                  <p class="set-row-help">
                    {info.help}
                    <code class="set-key">{limit.key}</code>
                  </p>
                </div>

                <div class="set-row-side">
                  {#if editingKey === limit.key}
                    <div class="set-edit">
                      <label class="sr-only" for={'set-input-' + limit.key}>Value {info.label}</label>
                      <input
                        id={'set-input-' + limit.key}
                        type="number"
                        class="ui-input ui-input-sm ui-mono set-edit-input"
                        min={limit.min}
                        max={limit.max}
                        step="1"
                        value={editValue}
                        oninput={(e) => (editValue = e.currentTarget.value)}
                        aria-invalid={editError ? 'true' : 'false'}
                        aria-describedby={editError ? 'set-err-' + limit.key : 'set-range-' + limit.key}
                        onkeydown={(e) => {
                          if (e.key === 'Enter') { e.preventDefault(); void saveLimit(limit); }
                          if (e.key === 'Escape') cancelEdit();
                        }}
                      />
                      <span class="set-range" id={'set-range-' + limit.key}>
                        {number(limit.min)}–{number(limit.max)}
                      </span>
                      <button
                        type="button"
                        class="ui-btn ui-btn-primary ui-btn-sm"
                        onclick={() => void saveLimit(limit)}
                        disabled={savingKey === limit.key}
                        class:is-loading={savingKey === limit.key}
                      >
                        <span>{savingKey === limit.key ? 'Saving' : 'Save'}</span>
                      </button>
                      <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={cancelEdit} disabled={savingKey === limit.key}>
                        Cancel
                      </button>
                    </div>
                    {#if editError}
                      <p class="inline-error" id={'set-err-' + limit.key} role="alert">
                        <span class="inline-error-text">{editError}</span>
                      </p>
                    {/if}
                  {:else}
                    <div class="set-value">
                      <b class="set-value-num">{number(limit.value)}</b>
                      <span class="set-value-unit">{info.unit}</span>
                    </div>
                    <div class="set-chips">
                      <span
                        class="ui-badge"
                        class:ui-badge-info={limit.source === 'env'}
                        class:ui-badge-accent={limit.source === 'setting'}
                        class:ui-badge-neutral={limit.source === 'default'}
                        title={limit.source === 'env'
                          ? 'Effective value from ' + limit.env_var + ' (wins over overrides).'
                          : limit.source === 'setting'
                            ? 'Override stored in gateway_settings.'
                            : 'Server profile default: ' + number(limit.default) + '.'}
                      >
                        {SOURCE_LABEL[limit.source]}
                      </span>
                      {#if locked}
                        <span class="ui-badge ui-badge-warn" title={'Change ' + limit.env_var + ' and restart the gateway to change this value.'}>
                          restart required
                        </span>
                      {/if}
                    </div>
                    <div class="set-actions">
                      {#if locked}
                        <span class="set-locked">locked by env</span>
                      {:else}
                        <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => startEdit(limit)}>
                          Edit
                        </button>
                        {#if limit.source === 'setting'}
                          <button
                            type="button"
                            class="ui-btn ui-btn-ghost ui-btn-sm set-reset"
                            onclick={() => void resetLimit(limit)}
                            disabled={resettingKey === limit.key}
                            class:is-loading={resettingKey === limit.key}
                            title={'Reset to ' + number(limit.default) + ' (remove override).'}
                          >
                            <span>{resettingKey === limit.key ? 'Resetting' : 'Reset to default'}</span>
                          </button>
                        {/if}
                      {/if}
                    </div>
                  {/if}
                </div>
              </div>
            {/each}
          </div>
        </section>
      {/if}
    {/each}
  {/if}

  <section class="ui-panel set-group" aria-labelledby="transfer-title">
    <div class="ui-panel-head">
      <div class="set-group-head">
        <h2 class="ui-panel-title" id="transfer-title">Configuration transfer</h2>
        <p class="ui-panel-sub">Providers, proxies, API keys, global footer, and runtime settings. OAuth connections are excluded.</p>
      </div>
      <span class="ui-badge ui-badge-neutral">AES-256-GCM</span>
    </div>
    <div class="set-rows">
      <div class="set-row set-transfer-row">
        <div class="set-row-main">
          <p class="set-row-name">Export</p>
          <p class="set-row-help">Encrypted bundle with a passphrase; key secrets are not included.</p>
        </div>
        <div class="set-row-side">
          <button type="button" onclick={openBackupExport} class="ui-btn ui-btn-primary ui-btn-sm">Export</button>
        </div>
      </div>
      <div class="set-row set-transfer-row">
        <div class="set-row-main">
          <p class="set-row-name">Import</p>
          <p class="set-row-help">Imported keys receive new secrets shown once; old secrets cannot be recovered.</p>
        </div>
        <div class="set-row-side">
          <button type="button" onclick={openBackupImport} class="ui-btn ui-btn-secondary ui-btn-sm">Import</button>
        </div>
      </div>
    </div>
  </section>

  {#if backupExportOpen}
    <div
      class="ui-scrim"
      role="presentation"
      tabindex="-1"
      onclick={(e) => { if (e.target === e.currentTarget) closeBackupExport(); }}
      onkeydown={(e) => { if (e.key === 'Escape') closeBackupExport(); }}
      use:modalFocus={() => backupExportOpen}
    >
      <div class="ui-modal ui-modal-sm" role="dialog" aria-modal="true" tabindex="-1" aria-labelledby="backupExportTitle">
        <div class="ui-modal-head">
          <h3 id="backupExportTitle" class="ui-modal-title">Export configuration</h3>
          <button type="button" class="ui-icon-btn" onclick={closeBackupExport} aria-label="Close">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
          </button>
        </div>
        <div class="ui-modal-body">
          <div class="ui-textfield">
            <label for="backup-export-pass">Passphrase</label>
            <input id="backup-export-pass" type="password" bind:value={backupExportPassword} class="ui-input" placeholder="At least 8 characters" autocomplete="new-password" required>
          </div>
          <div class="ui-textfield">
            <label for="backup-export-confirm">Confirm passphrase</label>
            <input id="backup-export-confirm" type="password" bind:value={backupExportConfirm} class="ui-input" placeholder="Re-enter the passphrase" autocomplete="new-password" required>
          </div>
          <p class="ui-help">At least 8 characters. The passphrase is only used to encrypt the bundle; it is not stored and cannot be recovered.</p>
          {#if backupExportError}
            <p class="inline-error" role="alert"><span class="inline-error-text">{backupExportError}</span></p>
          {/if}
        </div>
        <div class="ui-modal-foot">
          <button type="button" onclick={closeBackupExport} class="ui-btn ui-btn-ghost">Cancel</button>
          <button type="button" onclick={() => void runBackupExport()} class="ui-btn ui-btn-primary" class:is-loading={backupExporting} disabled={backupExporting || backupExportPassword.length < 8 || backupExportPassword !== backupExportConfirm}>
            <span>{backupExporting ? 'Exporting…' : 'Export'}</span>
          </button>
        </div>
      </div>
    </div>
  {/if}

  {#if backupImportOpen}
    <div
      class="ui-scrim"
      role="presentation"
      tabindex="-1"
      onclick={(e) => { if (e.target === e.currentTarget) closeBackupImport(); }}
      onkeydown={(e) => { if (e.key === 'Escape') closeBackupImport(); }}
      use:modalFocus={() => backupImportOpen}
    >
      <div class="ui-modal ui-modal-sm" role="dialog" aria-modal="true" tabindex="-1" aria-labelledby="backupImportTitle">
        <div class="ui-modal-head">
          <h3 id="backupImportTitle" class="ui-modal-title">Import configuration</h3>
          <button type="button" class="ui-icon-btn" onclick={closeBackupImport} aria-label="Close">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
          </button>
        </div>
        <div class="ui-modal-body">
          <div class="ui-textfield">
            <label for="backup-import-file">Bundle file</label>
            <input id="backup-import-file" type="file" accept=".json,application/json" onchange={onBackupImportFile} class="ui-input">
            <p class="ui-help">{backupImportFileName || 'No file selected'}</p>
          </div>
          <div class="ui-textfield">
            <label for="backup-import-pass">Passphrase</label>
            <input id="backup-import-pass" type="password" bind:value={backupImportPassword} class="ui-input" placeholder="At least 8 characters" autocomplete="current-password" required>
          </div>
          {#if backupImportError}
            <p class="inline-error" role="alert"><span class="inline-error-text">{backupImportError}</span></p>
          {/if}
          {#if backupImportResult}
            <div class="cfg-import-result">
              <div class="ui-alert" class:ui-alert-warn={backupImportFailed().length > 0} class:ui-alert-ok={backupImportFailed().length === 0}>
                {#if backupImportFailed().length === 0}
                  <span>Imported successfully</span>
                {:else}
                  <span>Imported with {backupImportFailed().length} failed entries</span>
                {/if}
              </div>
              <div class="cfg-tally">
                <div class="cfg-tally-item">
                  <span class="cfg-tally-value ui-num">{(backupImportResult.providers?.created || 0) + (backupImportResult.providers?.updated || 0)}</span>
                  <span class="cfg-tally-label">provider</span>
                </div>
                <div class="cfg-tally-item">
                  <span class="cfg-tally-value ui-num">{(backupImportResult.proxies?.created || 0) + (backupImportResult.proxies?.updated || 0)}</span>
                  <span class="cfg-tally-label">proxy</span>
                </div>
                <div class="cfg-tally-item">
                  <span class="cfg-tally-value ui-num">{(backupImportResult.api_keys?.created || 0) + (backupImportResult.api_keys?.updated || 0)}</span>
                  <span class="cfg-tally-label">API key</span>
                </div>
              </div>
              {#if backupImportNewKeys().length}
                <div class="cfg-import-block">
                  <p class="ui-label-caps">New key secrets</p>
                  <p class="ui-help">Shown once. Only hashes are stored.</p>
                  {#each backupImportNewKeys() as nk, i (i)}
                    <div class="cfg-secret">
                      <span class="ui-label">{nk.name}</span>
                      <div class="cfg-secret-row">
                        <input type="text" readonly value={nk.api_key} onfocus={(e) => (e.currentTarget as HTMLInputElement).select()} aria-label={'Secret for ' + nk.name} class="ui-input ui-mono ui-input-sm">
                        <button type="button" class="ui-btn ui-btn-sm" onclick={() => copyText(nk.api_key, 'API Key')}>Copy</button>
                      </div>
                    </div>
                  {/each}
                </div>
              {/if}
              {#if backupImportWarnings().length}
                <div class="cfg-import-block">
                  <p class="ui-label-caps">Warnings</p>
                  <ul class="cfg-list ui-muted">
                    {#each backupImportWarnings() as w, i (i)}
                      <li>{w}</li>
                    {/each}
                  </ul>
                </div>
              {/if}
              {#if backupImportFailed().length}
                <div class="ui-alert ui-alert-danger">
                  <div>
                    <p class="ui-label-caps">Failed entries</p>
                    <ul class="cfg-list">
                      {#each backupImportFailed() as f, i (i)}
                        <li>{f}</li>
                      {/each}
                    </ul>
                  </div>
                </div>
              {/if}
            </div>
          {/if}
        </div>
        <div class="ui-modal-foot">
          <button type="button" onclick={closeBackupImport} class="ui-btn ui-btn-ghost">Cancel</button>
          <button type="button" onclick={() => void runBackupImport()} class="ui-btn ui-btn-primary" class:is-loading={backupImporting} disabled={backupImporting || !backupImportText || backupImportPassword.length < 8}>
            <span>{backupImporting ? 'Importing…' : 'Import'}</span>
          </button>
        </div>
      </div>
    </div>
  {/if}
</div>
