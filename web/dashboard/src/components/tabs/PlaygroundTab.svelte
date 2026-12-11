<script lang="ts">
  import { onMount, onDestroy, tick } from 'svelte';
  import { showToast, copyText } from '../../lib/ui.svelte.ts';
  import { showConfirm } from '../../lib/confirm.svelte.ts';
  import { unwrap } from '../../lib/api.ts';
  import { number as formatNumber, date as formatDate, dateTime as formatDateTime } from '../../lib/format.ts';
  import { playgroundState as pg, providersState, modelsState, dash, loadProviders } from '../../lib/dash.svelte.ts';
  import { pgContentIn, pgContentStore, pgContentOut, pgToolBody, pgSearchRows, pgToolStateLabel, pgToolStateClass, pgAppendToolCalls, pgFinalizeToolCalls, pgToolCard, pgBlankTurn, pgErrorText, pgAppendContent, pgNormalizeContent, pgHtml, pgCopyCode, pgTurnFlag, pgExportMarkdown, pgCopy, pgBytes, pgIsVideoAtt, pgAttIcon, type Turn, type Card } from './playgroundTabHelpers';
  import { marked } from 'marked';
  import DOMPurify from 'dompurify';
  import hljs from '@highlightjs/cdn-assets/highlight.min.js';
  import renderMathInElement from 'katex/contrib/auto-render';

  const PG_TOOL_ROUNDS = 1000;
  const PG_TOOLS = [{
    type: 'function',
    function: {
      name: 'web_search',
      description:
        'Search the public web and return organic results (title, URL, snippet) for a single '
        + 'query. Use it when the answer needs facts from the internet: release dates, documented errors, latest versions. '
        + 'Then answer normally, but cite the sources you used. Markdown links with result titles are how the operator reads them.',
      parameters: {
        type: 'object',
        properties: {
          query: {
            type: 'string',
            description: 'A single search query, as keywords (for a search engine to read, not a chat).',
          },
          max_results: {
            type: 'integer',
            description: 'Number of results to return (1-10; default 5).',
          },
        },
        required: ['query'],
      },
    },
  }];

  function apiError(body: unknown, fallback: string): string {
    if (body && typeof body === 'object') {
      const b = body as { error?: unknown };
      if (b.error) {
        const e = b.error;
        if (typeof e === 'string') return e;
        if (e && typeof e === 'object') {
          const o = e as { message?: unknown; code?: unknown };
          if (typeof o.message === 'string') return o.message;
          if (typeof o.code === 'string') return o.code;
        }
      }
    }
    return fallback || '';
  }

  // ---- local (non-store) state ----
  let pgRailFind = $state('');
  let pgRailQuery = $state('');
  let pgRailSearching = $state(false);
  let pgRailTimer: ReturnType<typeof setTimeout> | null = null;
  let pgDraftTimer: ReturnType<typeof setTimeout> | null = null;
  let pgPickFind = $state('');
  let pgPickCursor = $state('');
  let pgAbort: AbortController | null = null;
  let pgAttachments = $state<any[]>([]);
  let pgUploading = $state(false);
  let pgDragOver = $state(false);
  let pgAtBottom = $state(true);
  let pgInflight: Promise<void> | null = null;
  let pgToolWait: Record<string, any> = {};
  let pgQueue = $state<any[]>([]);
  let pgPreempt: any = null;
  let pgQueueDriving = $state(false);
  let pgDeletingSession = $state<string | number | null>(null);
  let pgEditIdx = $state<number | null>(null);
  let pgEditText = $state('');
  let pgOptsOpen = $state(false);
  let pgPickModality = $state('');
  let pgIsSheet = $state(false);
  let pgBooting = $state(true);
  let pgEstimate = $state<any>(null);
  let pgEstimateLoading = $state(false);
  let pgEstimateTimer: ReturnType<typeof setTimeout> | null = null;
  let pgEstimateAbort: AbortController | null = null;
  let pgEstimateKey = '';

  let pgLogEl = $state<HTMLElement | null>(null);
  let pgInputEl = $state<HTMLTextAreaElement | null>(null);
  let pgFilesEl = $state<HTMLInputElement | null>(null);
  let pgPickFindEl = $state<HTMLInputElement | null>(null);
  let pgPickListEl = $state<HTMLElement | null>(null);
  let journalJumpKeyBound = false;

  function clickOutside(node: HTMLElement, cb: () => void) {
    function fn(e: Event) {
      if (!node.contains(e.target as Node)) cb();
    }
    document.addEventListener('click', fn, true);
    return {
      destroy() {
        document.removeEventListener('click', fn, true);
      },
    };
  }

  function toolFollow(node: HTMLElement) {
    requestAnimationFrame(() => {
      node.scrollTop = node.scrollHeight;
    });
    return {};
  }

  // ---- helpers ----
  function pgModelLabel(m: any): string {
    let label = m.model_id;
    const alias = (m.alias || '').trim();
    const display = (m.display_name || '').trim();
    if (alias) label += ' · ' + alias;
    if (display && display !== m.model_id && display !== alias) label += ' · ' + display;
    return label;
  }

  function pgRoutableRows(): any[] {
    const models: any[] = [];
    for (const m of modelsState.allModels) {
      if (m.enabled === false || m.is_valid === false) continue;
      const prefix = m.provider_name;
      if (!prefix || !m.model_id) continue;
      const modality = ((m.modality || '').trim() || 'text');
      const id = ((m.alias || '').trim() || m.model_id);
      const display = ((m.display_name || '').trim());
      const meta: string[] = [];
      if (display && display !== m.model_id && display !== id) meta.push(display);
      if (modality !== 'text') meta.push(modality);
      models.push({
        group: prefix,
        modality,
        value: prefix + '/' + id,
        label: pgModelLabel(m),
        name: id,
        meta: meta.join(' · '),
        state: m.is_valid === true ? 'ok' : 'idle',
      });
    }
    return models;
  }

  function pgTargetGroups(): any[] {
    const wanted = pgPickModality;
    const rows = pgRoutableRows().filter((r) => !wanted || r.modality === wanted);
    const byGroup = new Map();
    for (const r of rows) {
      if (!byGroup.has(r.group)) byGroup.set(r.group, []);
      byGroup.get(r.group).push(r);
    }
    return [...byGroup].map(([label, options]) => ({ label, options }));
  }

  function pgTargetCount(): number {
    return pgRoutableRows().length;
  }

  function pgModalityCount(modality: string): number {
    if (!modality) return pgTargetCount();
    return pgRoutableRows().filter((r) => r.modality === modality).length;
  }
  function pgModalityLabel(): string {
    const map: Record<string, string> = { text: 'text', vision: 'vision', image: 'image', video: 'video' };
    return map[pgPickModality] || 'routable';
  }

  function pgPickerGroups(): any[] {
    const groups = pgTargetGroups();
    const target = (pg.pgTarget || '').trim();
    if (!target) return groups;
    if (pgRoutableRows().some((r) => r.value === target)) return groups;
    if (groups.some((g) => g.options.some((o: any) => o.value === target))) return groups;
    return [
      {
        label: 'This chat',
        options: [{
          value: target,
          label: target,
          name: target,
          meta: 'not routable right now',
          state: 'off',
        }],
      },
      ...groups,
    ];
  }

  function pgTargetParts(): { name: string; state: string } {
    const target = (pg.pgTarget || '').trim();
    if (!target) return { name: 'No routable model yet', state: 'off' };
    for (const g of pgPickerGroups()) {
      const hit = g.options.find((o: any) => o.value === target);
      if (!hit) continue;
      return { name: hit.value, state: hit.state || 'idle' };
    }
    return { name: target, state: 'off' };
  }

  function pgPickGroups(): any[] {
    const q = pgPickFind.trim().toLowerCase();
    const groups = pgPickerGroups();
    if (!q) return groups;
    return groups
      .map((g) => ({
        label: g.label,
        options: g.options.filter((o: any) => (o.label + ' ' + o.value + ' ' + (o.meta || '')).toLowerCase().includes(q)),
      }))
      .filter((g) => g.options.length);
  }

  function pgPickFlat(): string[] {
    return pgPickGroups().flatMap((g) => g.options.map((o: any) => o.value));
  }

  function pgPickCount(): number {
    return pgPickFlat().length;
  }

  function pgPickOptionId(value: string): string {
    return 'pg-po-' + String(value).replace(/[^a-zA-Z0-9._-]+/g, '_');
  }

  function pgPickListId(): string {
    return 'pg-pick-listbox';
  }

  function pgActiveDesc(): string {
    const cur = pgPickCursor;
    if (!cur || !pgPickFlat().includes(cur)) return '';
    return pgPickOptionId(cur);
  }

  function pgPickClose() {
    pg.pgPickOpen = false;
    pgPickFind = '';
    pgPickCursor = '';
  }

  function pgPickFindChanged() {
    tick().then(() => {
      const flat = pgPickFlat();
      if (pgPickFind.trim() && !flat.includes(pgPickCursor)) {
        pgPickCursor = flat[0] || '';
      }
      const list = pgPickListEl;
      if (!list) return;
      const behavior = list.style.scrollBehavior;
      list.style.scrollBehavior = 'auto';
      list.scrollTop = 0;
      list.style.scrollBehavior = behavior;
    });
  }

  function pgPickSetFind(value: string) {
    pgPickFind = value;
    pgPickFindChanged();
  }

  function pgPickSetModality(value: string) {
    pgPickModality = value;
    pgPickFindChanged();
  }

  function pgPickToggle() {
    if (pg.pgSending || !pgTargetCount()) return;
    pg.pgPickOpen = !pg.pgPickOpen;
    if (!pg.pgPickOpen) {
      pgPickClose();
      return;
    }
    pgPickFind = '';
    pgPickCursor = pg.pgTarget;
    pgPickFindChanged();
    tick().then(() => pgPickFindEl && pgPickFindEl.focus());
  }

  function pgPickMove(step: number) {
    const flat = pgPickFlat();
    if (!flat.length) return;
    const at = flat.indexOf(pgPickCursor);
    const next = at < 0 ? (step > 0 ? 0 : flat.length - 1) : at + step;
    pgPickCursor = flat[Math.min(flat.length - 1, Math.max(0, next))];
    tick().then(() => {
      const list = pgPickListEl;
      const row = list && list.querySelector('.pg-pick-opt.is-cur');
      if (row) row.scrollIntoView({ block: 'nearest' });
    });
  }

  function pgPickCommit() {
    if (pgPickCursor) pgPickChoose(pgPickCursor);
  }

  function pgTargetStale(): boolean {
    const target = (pg.pgTarget || '').trim();
    if (!target) return false;
    return !pgRoutableRows().some((r) => r.value === target);
  }

  function pgFirstRoutable(): any {
    return pgRoutableRows()[0] || null;
  }

  function pgFirstRoutableLabel(): string {
    const first = pgFirstRoutable();
    return first ? first.label : '';
  }

  async function pgPickFirstRoutable() {
    const first = pgFirstRoutable();
    if (first) await pgPickChoose(first.value);
  }

  async function pgPickChoose(value: string) {
    if (!value) return;
    pg.pgTarget = value;
    pgPickClose();
    await pgSyncSessionTarget();
  }

  function pgInit() {
    const mq = window.matchMedia('(max-width: 639px)');
    const apply = () => { pgIsSheet = mq.matches; };
    apply();
    if (mq.addEventListener) mq.addEventListener('change', apply);
    else mq.addListener(apply);
  }

  function pgBindJumpKey() {
    if (journalJumpKeyBound) return;
    journalJumpKeyBound = true;
    window.addEventListener('keydown', jumpKeyHandler);
  }
  function jumpKeyHandler(e: KeyboardEvent) {
    if (e.key !== 'End' || !e.ctrlKey || e.shiftKey || e.altKey || e.metaKey) return;
    if (dash.tab !== 'playground') return;
    e.preventDefault();
    pgJumpDown();
  }

  async function openPlayground() {
    pgBooting = true;
    try {
      pgBindJumpKey();
      if (!providersState.providers.length) await loadProviders();
      if (!pg.pgTarget) {
        const first = pgFirstRoutable();
        if (first) pg.pgTarget = first.value;
      }
      if (!pg.pgSessions.length) await pgLoadSessions();
      if (pg.pgSessionId) return;
      const wanted = Number(localStorage.getItem('raprouter_pg_session'));
      const open = pg.pgSessions.find((s) => s.id === wanted) || pg.pgSessions[0];
      if (open) await pgOpenSession(open.id);
      else await pgNewSession();
    } finally {
      pgBooting = false;
    }
  }

  function togglePgRail() {
    pg.pgRailOpen = !pg.pgRailOpen;
    localStorage.setItem('raprouter_pg_rail', pg.pgRailOpen ? '1' : '0');
  }

  function pgDismissRail() {
    if (window.matchMedia('(max-width: 900px)').matches) pg.pgRailOpen = false;
  }

  function pgSessionMeta(s: any): string {
    const n = s.message_count || 0;
    const bits = [n === 0 ? 'empty' : n + (n === 1 ? ' message' : ' messages')];
    if (s.updated_at) bits.push(pgAgo(s.updated_at));
    return bits.join(' · ');
  }

  function pgSessionTip(s: any): string {
    const line = String(s.last_message || '').replace(/\s+/g, ' ').trim();
    const head = (s.title || 'New chat') + ' · ' + pgSessionMeta(s);
    if (!line) return head;
    return head + ' · ' + (line.length > 120 ? line.slice(0, 120) + '…' : line);
  }

  function pgAgo(ts: string): string {
    const ms = Date.parse(String(ts).replace(' ', 'T') + '+07:00');
    if (!ms) return formatDateTime(ts);
    const secs = Math.max(0, Math.round((Date.now() - ms) / 1000));
    if (secs < 45) return 'just now';
    const mins = Math.round(secs / 60);
    if (mins < 60) return mins + 'm ago';
    const hours = Math.round(mins / 60);
    if (hours < 24) return hours + 'h ago';
    return formatDate(ts);
  }

  async function pgLoadSessions(): Promise<boolean> {
    const q = pgRailFind.trim();
    pgRailSearching = true;
    try {
      const url = '/api/playground/sessions' + (q ? '?q=' + encodeURIComponent(q) : '');
      const r = await fetch(url);
      if (!r.ok) return false;
      const d = await r.json();
      pg.pgSessions = (unwrap(d) as any[]) || [];
      pgRailQuery = q;
      return true;
    } catch {
      return false;
    } finally {
      pgRailSearching = false;
    }
  }

  function pgDraftKey(): string {
    return 'raprouter_pg_draft_' + (pg.pgSessionId || 'new');
  }

  function pgSaveDraft() {
    const text = pg.pgInput;
    const key = pgDraftKey();
    try {
      if (text) localStorage.setItem(key, text);
      else localStorage.removeItem(key);
    } catch {
      /* ignore */
    }
  }

  function pgRestoreDraft(sessionId: string | number | null) {
    pgSaveDraft();
    pg.pgSessionId = sessionId || null;
    let text = '';
    try {
      text = localStorage.getItem(pgDraftKey()) || '';
    } catch {
      text = '';
    }
    pg.pgInput = text;
    tick().then(() => pgAutoGrow());
  }

  function pgRailInput() {
    if (pgRailTimer) clearTimeout(pgRailTimer);
    pgRailTimer = setTimeout(() => {
      pgRailTimer = null;
      pgLoadSessions();
    }, 220);
  }

  function pgRailClearFind() {
    if (pgRailTimer) clearTimeout(pgRailTimer);
    pgRailTimer = null;
    pgRailFind = '';
    pgLoadSessions();
  }

  async function pgNewSession() {
    if (pg.pgSending) return;
    if (pg.pgSessionId && pg.pgMessages.length === 0) return;
    try {
      const r = await fetch('/api/playground/sessions', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          title: '',
          model: pg.pgTarget,
          system_prompt: pg.pgSystem,
        }),
      });
      const d = await r.json().catch(() => ({}));
      if (!r.ok) {
        showToast(apiError(d, 'Cannot start a chat'), 'error');
        return;
      }
      pg.pgTitle = d.title || '';
      pg.pgSessionModel = d.model || pg.pgTarget;
      pg.pgSessionSystem = d.system_prompt || pg.pgSystem;
      pg.pgMessages = [];
      pgRestoreDraft(d.id);
      localStorage.setItem('raprouter_pg_session', String(d.id));
      await pgLoadSessions();
      pgDismissRail();
      tick().then(() => pgScroll(true));
    } catch (e) {
      showToast('Cannot start a chat: ' + ((e as Error).message || 'network error'), 'error');
    }
  }

  async function pgOpenSession(id: string | number) {
    if (!id || pg.pgSending) return;
    pg.pgSessionBusy = true;
    try {
      const r = await fetch('/api/playground/sessions/' + id);
      const d = await r.json().catch(() => ({}));
      if (!r.ok) {
        showToast(apiError(d, 'Cannot open that chat'), 'error');
        await pgLoadSessions();
        return;
      }
      pg.pgTitle = d.title || '';
      pg.pgSessionModel = d.model || '';
      pg.pgSessionSystem = d.system_prompt || '';
      if (pg.pgSessionModel) pg.pgTarget = pg.pgSessionModel;
      pg.pgSystem = pg.pgSessionSystem;
      pgRestoreDraft(d.id);
      pg.pgMessages = ((d.messages || []) as any[]).map((row) => pgTurnFromRow(row));
      localStorage.setItem('raprouter_pg_session', String(d.id));
      pgDismissRail();
      tick().then(() => pgScroll(true));
    } catch (e) {
      showToast('Cannot open that chat: ' + ((e as Error).message || 'network error'), 'error');
    } finally {
      pg.pgSessionBusy = false;
    }
  }

  function pgTurnFromRow(row: any): Turn {
    return {
      role: row.role,
      content: pgContentIn(row),
      attachments: row.attachments || [],
      reasoning: row.reasoning || '',
      model: row.model || null,
      usage: row.usage || null,
      latency_ms: row.latency_ms || 0,
      error: row.error || null,
      stopped: false,
      pending: false,
      showReasoning: pg.pgShowReasoning,
      audioUrl: null,
      tool_calls: (row.tool_calls || []).map((call: any) => pgToolCard(call)),
      tool_parts: [],
      rowList: row.rowList || null,
      tool_call_id: row.tool_call_id || null,
      finish_reason: row.finish_reason || null,
      persisted: true,
    };
  }

  async function pgPostMessage(role: string, msg: Turn): Promise<boolean> {
    if (!pg.pgSessionId) return false;
    const attachments = (msg.attachments || []).map((a: any) => a.id).filter((id: any) => !!id);
    try {
      const r = await fetch('/api/playground/sessions/' + pg.pgSessionId + '/messages', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          role,
          content: pgContentStore(msg.content),
          attachments,
          reasoning: msg.reasoning || '',
          model: msg.model || null,
          usage: msg.usage || null,
          latency_ms: msg.latency_ms || null,
          error: msg.error || null,
          tool_calls: (msg.tool_calls || []).map((c: Card) => c.call).filter(Boolean),
          tool_call_id: msg.tool_call_id || null,
          finish_reason: msg.finish_reason || null,
        }),
      });
      if (!r.ok) {
        const d = await r.json().catch(() => ({}));
        showToast('History not saved: ' + pgErrorText(d, r.status), 'error');
        return false;
      }
      return true;
    } catch (e) {
      showToast('History not saved: ' + ((e as Error).message || 'network error'), 'error');
      return false;
    }
  }

  async function pgSaveTitle() {
    if (!pg.pgSessionId) return;
    const title = pg.pgTitle.trim();
    try {
      const r = await fetch('/api/playground/sessions/' + pg.pgSessionId, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ title }),
      });
      if (!r.ok) {
        const d = await r.json().catch(() => ({}));
        showToast(apiError(d, 'Rename failed'), 'error');
        return;
      }
      await pgLoadSessions();
    } catch (e) {
      showToast('Rename failed: ' + ((e as Error).message || 'network error'), 'error');
    }
  }

  async function pgSyncSessionTarget() {
    if (!pg.pgSessionId) return;
    if (pg.pgTarget === pg.pgSessionModel && pg.pgSystem === pg.pgSessionSystem) return;
    try {
      const r = await fetch('/api/playground/sessions/' + pg.pgSessionId, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          model: pg.pgTarget,
          system_prompt: pg.pgSystem,
        }),
      });
      if (!r.ok) return;
      pg.pgSessionModel = pg.pgTarget;
      pg.pgSessionSystem = pg.pgSystem;
    } catch {
      /* ignore */
    }
  }

  function pgSaveReasoningPref() {
    try {
      localStorage.setItem('raprouter_pg_reasoning', pg.pgShowReasoning ? '1' : '0');
    } catch {
      /* ignore */
    }
    for (const m of pg.pgMessages) {
      if (m.reasoning && !m.pending) m.showReasoning = pg.pgShowReasoning;
    }
  }

  function pgNiceModel(modelStr: string): string {
    if (!modelStr) return '';
    const rows = modelsState.allModels as any[];
    let row = rows.find((r) =>
      (r.provider_name + '/' + ((r.alias || '').trim() || r.model_id)) === modelStr);
    if (!row) row = rows.find((r) => (r.provider_name + '/' + r.model_id) === modelStr);
    if (!row) row = rows.find((r) => r.model_id === modelStr);
    if (!row) row = rows.find((r) => (r.alias || '').trim() === modelStr);
    if (!row) return modelStr;
    const alias = (row.alias || '').trim();
    return alias || row.model_id;
  }

  function pgMetaText(m: Turn): string {
    if (!m) return '';
    const bits: string[] = [];
    const u = m.usage;
    if (u && (u.total_tokens || u.prompt_tokens || u.completion_tokens)) {
      const total = u.total_tokens || ((u.prompt_tokens || 0) + (u.completion_tokens || 0));
      let tokens = formatNumber(total) + ' token';
      if (u.prompt_tokens != null && u.completion_tokens != null) {
        tokens += ' (' + formatNumber(u.prompt_tokens) + ' in · ' + formatNumber(u.completion_tokens) + ' out)';
      }
      bits.push(tokens);
    }
    if (m.latency_ms) {
      bits.push(m.latency_ms < 1000
        ? Math.round(m.latency_ms) + 'ms'
        : (m.latency_ms / 1000).toFixed(1) + 's');
    }
    if (m.model) bits.push(pgNiceModel(m.model));
    return bits.join(' · ');
  }

  async function pgDeleteSession(id: string | number) {
    if (pg.pgSending || pgDeletingSession) return;
    const row = pg.pgSessions.find((s) => s.id === id);
    const name = (row && row.title) || 'New chat';
    const ok = await showConfirm(
      'Delete chat',
      'Delete "' + name + '", its messages, and the files you attached? This cannot be undone.',
    );
    if (!ok) return;
    pgDeletingSession = id;
    try {
      const r = await fetch('/api/playground/sessions/' + id, { method: 'DELETE' });
      if (!r.ok) {
        const d = await r.json().catch(() => ({}));
        showToast(apiError(d, 'Delete failed'), 'error');
        return;
      }
      const wasOpen = pg.pgSessionId === id;
      try {
        localStorage.removeItem('raprouter_pg_draft_' + id);
      } catch {
        /* ignore */
      }
      await pgLoadSessions();
      if (!wasOpen) return;
      pg.pgSessionId = null;
      const next = pg.pgSessions[0];
      if (next) await pgOpenSession(next.id);
      else await pgNewSession();
    } catch (e) {
      showToast('Delete failed: ' + ((e as Error).message || 'network error'), 'error');
    } finally {
      pgDeletingSession = null;
    }
  }

  async function pgClearHistory() {
    const n = pg.pgSessions.length;
    if (!n) return;
    const ok = await showConfirm(
      'Delete all chats',
      'Delete all ' + n + ' chats, every message in them, and every file you '
        + 'attached? This cannot be undone.',
    );
    if (!ok) return;
    try {
      const r = await fetch('/api/playground/sessions', { method: 'DELETE' });
      const d = await r.json().catch(() => ({}));
      if (!r.ok) {
        showToast('Delete failed: ' + pgErrorText(d, r.status), 'error');
        return;
      }
      pgReleaseAudio();
      pg.pgSessionId = null;
      localStorage.removeItem('raprouter_pg_session');
      try {
        for (const key of Object.keys(localStorage)) {
          if (key.startsWith('raprouter_pg_draft_')) localStorage.removeItem(key);
        }
      } catch {
        /* ignore */
      }
      await pgLoadSessions();
      await pgNewSession();
      showToast('Deleted ' + (d.deleted || 0) + ' chats', 'success');
    } catch (e) {
      showToast('Delete failed: ' + ((e as Error).message || 'network error'), 'error');
    }
  }

  function pgAutoGrow() {
    const el = pgInputEl;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = Math.min(el.scrollHeight, 168) + 'px';
    el.style.overflowY = el.scrollHeight > 168 ? 'auto' : 'hidden';
  }

  function pgQueueDraft() {
    if (pgDraftTimer) clearTimeout(pgDraftTimer);
    pgDraftTimer = setTimeout(() => pgSaveDraft(), 400);
  }

  function pgInputChanged() {
    pgAutoGrow();
    pgQueueDraft();
  }

  function pgOnFilesEvent(event: Event) {
    const input = event && event.target as HTMLInputElement;
    if (!input || !input.files) return;
    pgOnFiles(input.files);
    input.value = '';
  }

  function pgOnPaste(ev: ClipboardEvent) {
    const dt = ev && ev.clipboardData;
    if (!dt) return;
    const files = Array.from(dt.files || []).filter((f) => f && f.size);
    if (!files.length) return;
    ev.preventDefault();
    for (const file of files) pgUpload(file);
  }

  function pgHint(): string {
    if (!pgAttachments.length) return '';
    const n = pgReadyAttachments().length;
    return n + ' file' + (n === 1 ? '' : '') + ' will be sent with this prompt';
  }

  function pgScroll(force?: boolean) {
    const log = pgLogEl;
    if (!log || (!force && !pgAtBottom)) return;
    log.scrollTop = log.scrollHeight;
    pgAtBottom = true;
  }

  function pgOnLogScroll() {
    const log = pgLogEl;
    if (!log) return;
    pgAtBottom = log.scrollHeight - log.scrollTop - log.clientHeight <= 48;
  }

  function pgJumpDown() {
    const log = pgLogEl;
    if (!log) return;
    if (log.scrollHeight - log.scrollTop - log.clientHeight <= 48) {
      pgAtBottom = true;
      return;
    }
    log.scrollTo({ top: log.scrollHeight, behavior: 'smooth' });
  }

  function pgCanSend(): boolean {
    return !pg.pgSending
      && !!pg.pgTarget
      && (!!pg.pgInput.trim() || pgReadyAttachments().length > 0);
  }

  function pgReadyAttachments(): any[] {
    return pgAttachments.filter((a) => a.id && !a.failed);
  }

  function pgRequestMessages(): any[] {
    const msgs: any[] = [];
    const sys = pg.pgSystem.trim();
    if (sys) msgs.push({ role: 'system', content: sys });
    for (const m of pg.pgMessages) {
      const wire = pgWireTurn(m);
      if (wire) msgs.push(wire);
    }
    return msgs;
  }

  // The estimate mirrors what would be sent now: session turns plus the draft
  // still sitting in the composer.
  function pgEstimateMessages(): any[] {
    const msgs = pgRequestMessages();
    const draft = pg.pgInput.trim();
    if (draft) msgs.push({ role: 'user', content: draft });
    return msgs;
  }

  function pgEstimateWanted(): boolean {
    return !!(pg.pgTarget || '').trim() && pgEstimateMessages().length > 0;
  }

  function pgUsd(micro: unknown): string {
    const m = Math.max(0, Math.round(Number(micro) || 0));
    return '$' + Math.floor(m / 1_000_000) + '.' + String(m % 1_000_000).padStart(6, '0');
  }

  function pgEstimateBest(): number | null {
    const opts: any[] = (pgEstimate && pgEstimate.options) || [];
    let best: number | null = null;
    for (const opt of opts) {
      if (typeof opt.total_micro_usd !== 'number') continue;
      if (best === null || opt.total_micro_usd < best) best = opt.total_micro_usd;
    }
    return best;
  }

  async function pgFetchEstimate(model: string, messages: any[], key: string) {
    pgEstimateAbort?.abort();
    const ac = new AbortController();
    pgEstimateAbort = ac;
    try {
      const r = await fetch('/api/estimate', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ model, messages }),
        signal: ac.signal,
      });
      if (!r.ok || ac.signal.aborted) return;
      const d = await r.json().catch(() => null);
      if (!d || !d.data || ac.signal.aborted) return;
      pgEstimate = d.data;
      pgEstimateKey = key;
    } catch {
      /* best effort: a failed estimate never blocks sending */
    } finally {
      if (pgEstimateAbort === ac) {
        pgEstimateAbort = null;
        pgEstimateLoading = false;
      }
    }
  }

  $effect(() => {
    const model = (pg.pgTarget || '').trim();
    const messages = pgEstimateMessages();
    if (pg.pgSending || !model || !messages.length) {
      if (pgEstimateTimer) {
        clearTimeout(pgEstimateTimer);
        pgEstimateTimer = null;
      }
      pgEstimateLoading = false;
      if (!model || !messages.length) {
        pgEstimate = null;
        pgEstimateKey = '';
      }
      return;
    }
    const key = model + '\n' + JSON.stringify(messages);
    if (key === pgEstimateKey) return;
    if (pgEstimateTimer) clearTimeout(pgEstimateTimer);
    pgEstimateAbort?.abort();
    pgEstimateAbort = null;
    pgEstimateLoading = true;
    pgEstimateTimer = setTimeout(() => {
      pgEstimateTimer = null;
      void pgFetchEstimate(model, messages, key);
    }, 400);
  });

  function pgWireTurn(m: Turn): any {
    if (m.role === 'tool') {
      if (!m.tool_call_id) return null;
      return {
        role: 'tool',
        tool_call_id: m.tool_call_id,
        content: pgContentOut(m.content),
      };
    }
    if (m.role !== 'user' && m.role !== 'assistant') return null;
    const content = pgContentOut(m.content);
    const calls = (m.tool_calls || []).map((c: Card) => c.call).filter(Boolean);
    if (calls.length) {
      return { role: 'assistant', content: content || '', tool_calls: calls };
    }
    if (!content) return null;
    return { role: m.role, content };
  }

  async function pgBuildMessages(): Promise<any[]> {
    const hasAttachments = pg.pgMessages.some((m) => (m.attachments || []).length);
    if (!hasAttachments) return pgRequestMessages();
    const msgs: any[] = [];
    const sys = pg.pgSystem.trim();
    if (sys) msgs.push({ role: 'system', content: sys });
    for (const m of pg.pgMessages) {
      const atts = m.attachments || [];
      if (!atts.length) {
        const wire = pgWireTurn(m);
        if (wire) msgs.push(wire);
        continue;
      }
      const parts: any[] = [];
      const text = pgContentOut(m.content);
      if (text) parts.push({ type: 'text', text });
      for (const a of atts) {
        const part = await pgAttachmentPart(a);
        if (part) parts.push(part);
      }
      msgs.push({ role: m.role, content: parts.length ? parts : text });
    }
    return msgs;
  }

  async function pgAttachmentPart(a: any): Promise<any> {
    if (a.kind === 'image') {
      const url = await pgAttachmentDataUrl(a.id);
      if (!url) return null;
      return { type: 'image_url', image_url: { url } };
    }
    if (a.kind === 'text') {
      const text = await pgAttachmentText(a.id);
      if (text == null) return null;
      return {
        type: 'text',
        text: '\n\n--- file: ' + a.name + ' ---\n' + text + '\n--- end of ' + a.name + ' ---\n',
      };
    }
    return {
      type: 'text',
      text: '\n\n(attached file "' + a.name + '", ' + (a.mime || 'unknown type') + ', '
        + pgBytes(a.bytes) + ', this format cannot be read as text, it is only listed)',
    };
  }

  function turn(i: number): Turn {
    return pg.pgMessages[i];
  }

  function pgTakeComposer(): any {
    const text = pg.pgInput.trim();
    const staged = pgReadyAttachments();
    if (!text && !staged.length) return null;
    const taken = new Set(staged);
    pgAttachments = pgAttachments.filter((a) => !taken.has(a));
    pgUploading = pgAttachments.some((a) => a.uploading);
    pg.pgInput = '';
    pgSaveDraft();
    tick().then(() => pgAutoGrow());
    return {
      text,
      staged: staged.map((a) => ({
        id: a.id, name: a.name, mime: a.mime, kind: a.kind, bytes: a.bytes,
      })),
    };
  }

  function pgStart(spec: any): Promise<void> {
    if (pgInflight) return pgInflight;
    const run = pgRunSend(spec);
    pgInflight = run
      .finally(() => { pgInflight = null; })
      .finally(() => { pgDriveQueue(); });
    return pgInflight;
  }

  function pgSend(): Promise<void> {
    if (pgInflight) return pgInflight;
    const spec = pgTakeComposer();
    if (!spec) return Promise.resolve();
    return pgStart(spec);
  }

  function pgPreemptSend() {
    const spec = pgTakeComposer();
    if (!spec) return;
    if (pgPreempt) pgQueue = [pgPreempt].concat(pgQueue);
    pgPreempt = spec;
    pgStop();
  }

  async function pgRegenerate(idx: number) {
    if (pg.pgSending || pgInflight) return;
    const turnRow = turn(idx);
    if (!turnRow || turnRow.role !== 'assistant') return;
    if (pg.pgSending) return;
    if (!pg.pgSessionId || !pg.pgTarget) return;
    await pgDropTurnsFrom(idx);
    await pgStart({ text: '', staged: [], regen: true });
  }

  async function pgContinue(idx: number) {
    const turnRow = pg.pgMessages[idx];
    if (!turnRow || turnRow.role !== 'assistant' || pg.pgSending) return;
    if (idx !== pg.pgMessages.length - 1) return;
    if (!pg.pgSessionId || !pg.pgTarget) return;
    await pgStart({
      text: 'Continue exactly where you left off. Do not repeat what you already wrote.',
      staged: [],
      cont: true,
    });
  }

  function pgStartEdit(idx: number) {
    const turnRow = turn(idx);
    if (!turnRow || turnRow.role !== 'user' || pg.pgSending) return;
    pgEditIdx = idx;
    pgEditText = pgContentOut(turnRow.content);
    tick().then(() => {
      const box = pgLogEl && pgLogEl.querySelector('.pg-edit-box') as HTMLTextAreaElement | null;
      if (box) box.focus();
    });
  }

  function pgCancelEdit() {
    pgEditIdx = null;
    pgEditText = '';
  }

  async function pgSaveEdit(idx: number) {
    const turnRow = turn(idx);
    if (!turnRow || turnRow.role !== 'user') return;
    const text = pgEditText.trim();
    pgEditIdx = null;
    if (!text || text === pgContentOut(turnRow.content)) return;
    if (pg.pgSending || pgInflight || !pg.pgTarget) return;
    const atts = turnRow.attachments || [];
    await pgDropTurnsFrom(idx);
    await pgStart({ text, staged: atts.map((a: any) => ({ ...a })), edit: true });
  }

  async function pgDropTurnsFrom(idx: number) {
    if (!pg.pgSessionId) return;
    const doomed = pg.pgMessages.slice(idx);
    pg.pgMessages = pg.pgMessages.slice(0, idx);
    for (const m of doomed) {
      if (!m.id) continue;
      try {
        await fetch('/api/playground/sessions/' + pg.pgSessionId + '/messages/' + m.id, {
          method: 'DELETE',
        });
      } catch {
        /* ignore */
      }
    }
  }

  function pgQueueSend() {
    const spec = pgTakeComposer();
    if (!spec) return;
    if (pg.pgSending || pgInflight) {
      pgQueue = pgQueue.concat([spec]);
      return;
    }
    pgStart(spec);
  }

  function pgUnqueue(i: number) {
    pgQueue = pgQueue.filter((_, qi) => qi !== i);
  }

  function pgQueueLabel(q: any): string {
    const line = String(q.text || '').replace(/\s+/g, ' ').trim();
    const files = q.staged.length;
    const head = line.length > 60 ? line.slice(0, 60) + '…' : line;
    if (!files) return head;
    return (head ? head + ' · ' : '') + files + ' file';
  }

  async function pgDriveQueue() {
    if (pgQueueDriving) return;
    pgQueueDriving = true;
    try {
      for (;;) {
        if (pg.pgSending || pgInflight) return;
        let spec = pgPreempt;
        if (spec) pgPreempt = null;
        else if (pgQueue.length) {
          spec = pgQueue[0];
          pgQueue = pgQueue.slice(1);
        }
        if (!spec) return;
        await pgStart(spec);
      }
    } finally {
      pgQueueDriving = false;
    }
  }

  function pgComposerKeys(ev: KeyboardEvent) {
    if (ev.isComposing) return;
    if ((ev.key === 'q' || ev.key === 'Q') && ev.ctrlKey && !ev.shiftKey && !ev.altKey) {
      ev.preventDefault();
      pgQueueSend();
      return;
    }
    if (ev.key !== 'Enter') return;
    if (ev.ctrlKey || ev.altKey || ev.metaKey || ev.shiftKey) return;
    ev.preventDefault();
    if (pg.pgSending) pgPreemptSend();
    else pgSend();
  }

  async function pgRunSend(spec: any) {
    const text = spec.text;
    const carried = spec.staged;
    const regen = !!spec.regen;
    if ((!text && !carried.length && !regen) || pg.pgSending) return;
    if (!pg.pgTarget) {
      showToast('Pick a model first', 'error');
      return;
    }
    if (!pg.pgSessionId) {
      await pgNewSession();
      if (!pg.pgSessionId) return;
    }
    await pgSyncSessionTarget();
    if (regen) {
      pg.pgMessages = pg.pgMessages.concat([pgBlankTurn()]);
    } else {
      pg.pgMessages = pg.pgMessages.concat([
        { role: 'user', content: text, attachments: carried, reasoning: '', model: null, usage: null, latency_ms: 0, error: null, stopped: false, pending: false, showReasoning: true, tool_calls: [], tool_call_id: null, persisted: true },
        pgBlankTurn(),
      ]);
    }
    pg.pgSending = true;
    const controller = new AbortController();
    pgAbort = controller;
    tick().then(() => { pgScroll(true); pgAutoGrow(); });
    if (!regen) await pgPostMessage('user', { content: text, attachments: carried });
    try {
      await pgRunRounds(controller);
    } catch (e) {
      if (e && (e as Error).name === 'AbortError') {
        const turnRow = turn(pg.pgMessages.length - 1);
        if (turnRow) turnRow.stopped = true;
      } else {
        pgFail(
          pg.pgMessages.length - 1,
          e && (e as Error).message ? (e as Error).message : 'request failed',
        );
      }
    } finally {
      for (let i = 0; i < pg.pgMessages.length; i++) {
        await pgSettleOpenToolCalls(i);
      }
      await pgPersistTurn(pg.pgMessages.length - 1);
      pg.pgSending = false;
      pgAbort = null;
      pgReleaseToolWaits();
      tick().then(() => pgScroll());
      await pgLoadSessions();
    }
  }

  async function pgRunRounds(controller: AbortController) {
    for (let round = 0; round < PG_TOOL_ROUNDS; round++) {
      const idx = pg.pgMessages.length - 1;
      const roundStarted = Date.now();
      const res = await fetch('/api/playground/chat', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          model: pg.pgTarget,
          stream: true,
          stream_options: { include_usage: true },
          tools: PG_TOOLS,
          tool_choice: 'auto',
          messages: await pgBuildMessages(),
        }),
        signal: controller.signal,
      });
      if (!res.ok) {
        const detail = await res.json().catch(() => null);
        pgFail(idx, pgErrorText(detail, res.status));
        return;
      }
      await pgReadStream(res, idx);
      const turnRow = turn(idx);
      if (!turnRow) return;
      turnRow.latency_ms = Date.now() - roundStarted;
      pgFinalizeToolCalls(turnRow);
      if (!turnRow.tool_calls.length) return;
      await pgPersistTurn(idx);
      const outcome = await pgRunToolCalls(idx, controller);
      pg.pgMessages = pg.pgMessages.concat([pgBlankTurn()]);
      if (outcome === 'stopped') return;
    }
    showToast('Stopped after ' + PG_TOOL_ROUNDS + ' tool rounds', 'error');
  }

  async function pgRunToolCalls(idx: number, controller: AbortController): Promise<string> {
    const cards = pg.pgMessages[idx].tool_calls;
    for (const card of cards) {
      if (controller.signal.aborted) {
        card.state = 'stopped';
        await pgAppendToolResult(card);
        return 'stopped';
      }
      if (card.state !== 'waiting' && card.state !== 'queued') continue;
      if (card.name === 'web_search') await pgExecSearch(idx, cards.indexOf(card));
      else {
        card.state = 'error';
        card.error = 'model requested an unknown tool: ' + card.name;
      }
      await pgAppendToolResult(card);
    }
    return 'ran';
  }

  async function pgExecSearch(turnIndex: number, callIndex: number) {
    const card = pg.pgMessages[turnIndex].tool_calls[callIndex];
    card.state = 'running';
    card.output = '';
    const started = Date.now();
    tick().then(() => pgScroll());
    try {
      const r = await fetch('/api/playground/research', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          query: card.command,
          max_results: card.searchMax || undefined,
        }),
      });
      const d = await r.json().catch(() => null);
      if (!r.ok) {
        card.state = 'error';
        card.error = pgErrorText(d, r.status);
      } else {
        const rows = (d && Array.isArray(d.data)) ? d.data : [];
        card.rowList = rows.filter((r: any) => /^https?:/i.test((r && r.url) || ''));
        card.output = card.rowList.length
          ? card.rowList.map((row: any, i: number) =>
            (i + 1) + '. ' + (row.title || '(no title)') + ' - ' + row.url
            + (row.snippet ? '\n   ' + row.snippet : '')
          ).join('\n')
          : '(no results)';
        card.state = 'done';
      }
    } catch (e) {
      card.state = 'error';
      card.error = (e as Error).message || 'network error';
    }
    card.duration_ms = Date.now() - started;
  }

  async function pgSettleOpenToolCalls(idx: number) {
    const turnRow = turn(idx);
    if (!turnRow || !(turnRow.tool_calls || []).length) return;
    for (const card of turnRow.tool_calls) {
      if (card.state !== 'queued' && card.state !== 'waiting' && card.state !== 'pending') continue;
      card.state = 'stopped';
      await pgAppendToolResult(card);
    }
  }

  async function pgAppendToolResult(card: Card) {
    const idx = pg.pgMessages.length;
    pg.pgMessages = pg.pgMessages.concat([
      {
        role: 'tool',
        content: pgToolResultText(card),
        toolCallName: card.name,
        rowList: card.name === 'web_search' ? (card.rowList || []) : null,
        tool_call_id: card.id,
        reasoning: '',
        model: null,
        usage: null,
        latency_ms: card.duration_ms || 0,
        error: card.state === 'error' ? card.error : null,
        stopped: false,
        pending: false,
        attachments: [],
        audioUrl: null,
        tool_calls: [],
        tool_parts: [],
        persisted: false,
      },
    ]);
    await pgPersistTurn(idx);
  }

  function pgToolResultText(card: Card): string {
    const lines = ['web_search: ' + card.command];
    if (card.state === 'stopped') lines.push('(not run: operator stopped execution)');
    else if (card.state === 'error') lines.push('(failed: ' + (card.error || 'unknown error') + ')');
    if (card.output) lines.push(card.output);
    return lines.join('\n');
  }

  async function pgPersistTurn(idx: number) {
    const turnRow = turn(idx);
    if (!turnRow || turnRow.persisted) return;
    turnRow.pending = false;
    if (!turnRow.content && !turnRow.reasoning && !turnRow.error && !(turnRow.tool_calls || []).length
      && !(turnRow.attachments || []).length) return;
    turnRow.persisted = true;
    if (!(await pgPostMessage(turnRow.role, turnRow))) turnRow.persisted = false;
  }

  function pgToggleReasoning(idx: number) {
    const turnRow = turn(idx);
    if (turnRow) turnRow.showReasoning = !turnRow.showReasoning;
  }

  function pgFail(idx: number, message: string) {
    const turnRow = turn(idx);
    if (turnRow) turnRow.error = message;
    showToast('Playground: ' + message, 'error');
  }

  async function pgReadStream(res: Response, idx: number) {
    if (!res.body || !res.body.getReader) {
      pgApplyResponse(await res.json().catch(() => null), idx);
      return;
    }
    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    let buf = '';
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      buf += decoder.decode(value, { stream: true }).replace(/\r\n/g, '\n');
      const frames = buf.split('\n\n');
      buf = frames.pop() || '';
      for (const frame of frames) pgApplyFrame(frame, idx);
      tick().then(() => pgScroll());
    }
    if (buf.trim()) pgApplyFrame(buf, idx);
  }

  function pgApplyFrame(frame: string, idx: number) {
    for (const rawLine of frame.split('\n')) {
      const line = rawLine.trim();
      if (!line.startsWith('data:')) continue;
      const data = line.slice(5).trim();
      if (!data || data === '[DONE]') continue;
      let chunk: any;
      try {
        chunk = JSON.parse(data);
      } catch {
        continue;
      }
      pgApplyChunk(chunk, idx);
    }
  }

  function pgApplyChunk(chunk: any, idx: number) {
    if (!chunk) return;
    if (chunk.error) {
      pgFail(idx, pgErrorText(chunk, 200));
      return;
    }
    const turnRow = turn(idx);
    if (!turnRow) return;
    if (chunk.model) turnRow.model = chunk.model;
    if (chunk.usage) turnRow.usage = chunk.usage;
    const choice = (chunk.choices || [])[0];
    if (!choice) return;
    const delta = choice.delta || choice.message || {};
    if (typeof delta.reasoning_content === 'string') turnRow.reasoning += delta.reasoning_content;
    if (choice.finish_reason) turnRow.finish_reason = choice.finish_reason;
    pgAppendContent(turnRow, delta.content);
    if (Array.isArray(delta.tool_calls)) pgAppendToolCalls(turnRow, delta.tool_calls);
  }

  function pgApplyResponse(data: any, idx: number) {
    if (!data) {
      pgFail(idx, 'empty response');
      return;
    }
    if (data.error) {
      pgFail(idx, pgErrorText(data, 200));
      return;
    }
    const turnRow = turn(idx);
    if (!turnRow) return;
    const choice = (data.choices || [])[0];
    if (data.model) turnRow.model = data.model;
    if (data.usage) turnRow.usage = data.usage;
    if (!choice) return;
    const message = choice.message || choice;
    if (choice.finish_reason) turnRow.finish_reason = choice.finish_reason;
    if (typeof message.reasoning_content === 'string') turnRow.reasoning = message.reasoning_content;
    turnRow.content = pgNormalizeContent(message.content);
    if (Array.isArray(message.tool_calls)) {
      turnRow.tool_parts = [];
      pgAppendToolCalls(turnRow, message.tool_calls);
    }
  }

  function pgStop() {
    pgReleaseToolWaits();
    if (pgAbort) pgAbort.abort();
  }

  function pgReleaseToolWaits() {
    pgToolWait = {};
  }

  function pgPickFiles() {
    if (pgFilesEl) pgFilesEl.click();
  }

  async function pgOnFiles(files: FileList) {
    if (!files) return;
    for (const file of Array.from(files)) await pgUpload(file);
  }

  async function pgOnDrop(ev: DragEvent) {
    pgDragOver = false;
    const dt = ev && ev.dataTransfer;
    if (!dt) return;
    for (const file of Array.from(dt.files || [])) await pgUpload(file);
  }

  async function pgUpload(file: File) {
    if (!file.name) {
      const ext = (String(file.type || '').split('/')[1] || 'bin').replace('+xml', '');
      const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19);
      file = new File([file], 'pasted-' + stamp + '.' + ext, { type: file.type || 'application/octet-stream' });
    }
    const tmp = 'f' + Date.now() + Math.random().toString(36).slice(2, 7);
    pgAttachments.push({
      tmp,
      name: file.name,
      mime: file.type || 'application/octet-stream',
      bytes: file.size,
      kind: 'binary',
      chars: 0,
      truncated: false,
      id: null,
      uploading: true,
      failed: null,
    });
    pgUploading = true;
    const row = () => pgAttachments.find((a) => a.tmp === tmp);
    try {
      const query = '?name=' + encodeURIComponent(file.name)
        + (pg.pgSessionId ? '&session_id=' + pg.pgSessionId : '');
      const r = await fetch('/api/playground/attachments' + query, {
        method: 'POST',
        headers: { 'Content-Type': file.type || 'application/octet-stream' },
        body: file,
      });
      const d = await r.json().catch(() => ({}));
      const entry = row();
      if (!entry) return;
      if (!r.ok) {
        entry.failed = apiError(d, 'HTTP ' + r.status);
        showToast('Attach failed: ' + entry.failed, 'error');
        return;
      }
      entry.id = d.id;
      entry.name = d.name || file.name;
      entry.mime = d.mime || entry.mime;
      entry.bytes = d.bytes ?? entry.bytes;
      entry.kind = d.kind || 'binary';
      entry.chars = d.chars || 0;
      entry.truncated = !!d.truncated;
      if (entry.kind === 'binary') {
        showToast('"' + entry.name + '" saved, but this format cannot be embedded; the model will only see its name.', 'info');
      }
    } catch (e) {
      const entry = row();
      if (entry) entry.failed = e && (e as Error).message ? (e as Error).message : 'upload failed';
      showToast('Attach failed: ' + (e && (e as Error).message ? (e as Error).message : 'network error'), 'error');
    } finally {
      const entry = row();
      if (entry) entry.uploading = false;
      pgUploading = pgAttachments.some((a) => a.uploading);
      tick().then(() => pgAutoGrow());
    }
  }

  async function pgRemoveAttachment(i: number) {
    const entry = pgAttachments[i];
    if (!entry) return;
    pgAttachments.splice(i, 1);
    if (!entry.id) return;
    try {
      await fetch('/api/playground/attachments/' + entry.id, { method: 'DELETE' });
    } catch {
      /* ignore */
    }
  }

  async function pgAttachmentText(id: string): Promise<string | null> {
    try {
      const r = await fetch('/api/playground/attachments/' + id);
      if (!r.ok) return null;
      const d = await r.json();
      return typeof d.text === 'string' ? d.text : '';
    } catch {
      return null;
    }
  }

  async function pgAttachmentDataUrl(id: string): Promise<string | null> {
    try {
      const r = await fetch('/api/playground/attachments/' + id + '/raw');
      if (!r.ok) return null;
      const blob = await r.blob();
      return await new Promise<string>((resolve, reject) => {
        const fr = new FileReader();
        fr.onload = () => resolve(String(fr.result));
        fr.onerror = () => reject(fr.error);
        fr.readAsDataURL(blob);
      });
    } catch {
      return null;
    }
  }

  function pgParts(m: Turn): any[] {
    const out: any[] = [];
    const pushText = (text: string) => {
      if (!text) return;
      out.push({ kind: 'text', html: pgHtml({ content: text, pending: m.pending }) });
    };
    const pushImage = (url: string, n: number) => {
      if (!url) return;
      if (!/^(https?:|data:)/i.test(url)) return;
      const mime = (/^data:([^;,]+)/.exec(url) || [])[1] || 'image/png';
      const ext = (mime.split('/')[1] || 'png').replace('jpeg', 'jpg').split('+')[0];
      out.push({ kind: 'image', url, alt: 'Generated image ' + n, name: 'image-' + n + '.' + ext });
    };
    const content = m.content;
    if (typeof content === 'string') {
      pushText(content);
      return out;
    }
    if (!Array.isArray(content)) return out;
    let text = '';
    let images = 0;
    for (const part of content) {
      if (typeof part === 'string') {
        text += part;
        continue;
      }
      if (!part) continue;
      if (part.type === 'text' && typeof part.text === 'string') {
        text += part.text;
        continue;
      }
      if (part.type === 'image_url') {
        const url = part.image_url && (part.image_url.url || part.image_url);
        if (url) {
          pushText(text);
          text = '';
          pushImage(url, ++images);
        }
      }
    }
    pushText(text);
    return out;
  }

  async function pgSpeak(m: Turn) {
    if (m.audioUrl) {
      URL.revokeObjectURL(m.audioUrl);
      m.audioUrl = null;
      return;
    }
    const input = pgContentOut(m.content).trim();
    if (!input) return;
    const model = (pg.pgTarget || '').trim();
    if (!model) {
      showToast('Pick a model for speech first', 'error');
      return;
    }
    m.speaking = true;
    try {
      const r = await fetch('/api/playground/speech', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ model, input, voice: '', format: '' }),
      });
      if (!r.ok) {
        const d = await r.json().catch(() => ({}));
        showToast('Speech: ' + pgErrorText(d, r.status), 'error');
        return;
      }
      const blob = await r.blob();
      if (!blob.size) {
        showToast('Speech: provider returned no audio', 'error');
        return;
      }
      m.audioUrl = URL.createObjectURL(blob);
    } catch (e) {
      showToast('Speech: ' + (e && (e as Error).message ? (e as Error).message : 'network error'), 'error');
      m.speaking = false;
    }
  }

  function pgReleaseAudio() {
    for (const m of pg.pgMessages) {
      if (m.audioUrl) {
        URL.revokeObjectURL(m.audioUrl);
        m.audioUrl = null;
      }
    }
  }

  onMount(() => {
    pgInit();
    openPlayground();
  });

  onDestroy(() => {
    window.removeEventListener('keydown', jumpKeyHandler);
    if (pgEstimateTimer) clearTimeout(pgEstimateTimer);
    pgEstimateAbort?.abort();
  });
</script>

<div class="pg-tab" role="region" aria-label="Playground" class:is-dragging={pgDragOver}
  ondragover={(e) => { e.preventDefault(); pgDragOver = true; }}
  ondragleave={() => (pgDragOver = false)}
  ondrop={(e) => { e.preventDefault(); pgOnDrop(e); }}>
  <div class="pg-shell">
    {#if pg.pgRailOpen}
      <div class="pg-scrim" onclick={() => pgDismissRail()} aria-hidden="true"></div>
      <aside class="pg-rail ui-panel" id="pg-rail" aria-label="Playground sessions">
        <div class="pg-rail-head">
          <div class="pg-rail-id">
            <span class="ui-label-caps">Sessions</span>
            <span class="pg-rail-count">{pg.pgSessions.length}</span>
          </div>
          <div class="pg-rail-acts">
            <button type="button" class="pg-rail-ico" onclick={() => pgNewSession()} disabled={pg.pgSending}
              title="New session" aria-label="New session">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor"
                stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M12 5v14M5 12h14" />
              </svg>
            </button>
            <button type="button" class="pg-rail-ico is-danger" onclick={() => pgClearHistory()}
              disabled={pg.pgSending || !pg.pgSessions.length}
              title="Delete all sessions" aria-label="Delete all sessions">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor"
                stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M3 6h18M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6M10 11v6M14 11v6" />
              </svg>
            </button>
            <button type="button" class="pg-rail-ico" onclick={() => togglePgRail()}
              title="Hide session list" aria-label="Hide session list">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor"
                stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M15 18l-6-6 6-6" />
              </svg>
            </button>
          </div>
        </div>
        {#if pg.pgSessions.length || pgRailFind}
          <div class="pg-rail-find-wrap">
            <svg class="pg-rail-find-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor"
              stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <circle cx="11" cy="11" r="7" /><path d="m20 20-3.5-3.5" /></svg>
            <input type="text" class="pg-rail-find" bind:value={pgRailFind} oninput={() => pgRailInput()}
              placeholder="Search sessions" aria-label="Search sessions">
            {#if pgRailFind}
              <button type="button" class="pg-rail-find-x" tabindex="-1" onclick={() => pgRailClearFind()}
                aria-label="Clear search" title="Clear">
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
                  stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12" /></svg>
              </button>
            {/if}
          </div>
        {/if}
        <div class="pg-rail-list">
          {#if pgRailSearching && !pg.pgSessions.length}
            <div class="pg-rail-skel" role="status" aria-label="Loading sessions">
              {#each Array(5) as _, si (si)}
                <span class="pg-rail-skel-row">
                  <span class="skeleton skeleton-line"></span>
                  <span class="skeleton skeleton-line-sm"></span>
                </span>
              {/each}
            </div>
          {:else}
            {#each pg.pgSessions as s (s.id)}
              <div class="pg-item" class:pg-item-on={s.id === pg.pgSessionId}>
                <button type="button" class="pg-item-open" onclick={() => pgOpenSession(s.id)}
                  disabled={pg.pgSending || pg.pgSessionBusy}
                  aria-current={s.id === pg.pgSessionId ? 'true' : null}
                  title={pgSessionTip(s)}>
                  <span class="pg-item-title">{s.title || 'New session'}</span>
                  <span class="pg-item-meta">{pgSessionMeta(s)}</span>
                </button>
                <button type="button" class="pg-item-del" onclick={(e) => { e.stopPropagation(); pgDeleteSession(s.id); }}
                  class:is-loading={pgDeletingSession === s.id} disabled={pg.pgSending || !!pgDeletingSession}
                  aria-label="Delete session" title="Delete session">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
                    stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M3 6h18M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6" />
                  </svg>
                </button>
              </div>
            {/each}
            {#if !pg.pgSessions.length}
              <div class="pg-rail-empty">
                <span class="state-empty-icon" aria-hidden="true">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
                    stroke-linecap="round" stroke-linejoin="round">
                    <circle cx="12" cy="12" r="8" /><path d="M12 8v4M12 16h.01" />
                  </svg>
                </span>
                <span class="pg-rail-empty-title">{pgRailQuery ? 'No matches' : 'No sessions yet'}</span>
                <span class="pg-rail-empty-text">{pgRailQuery
                  ? 'No sessions match \u201C' + pgRailQuery + '\u201D.'
                  : 'Sessions appear here after the first message is sent.'}</span>
              </div>
            {/if}
          {/if}
        </div>
      </aside>
    {/if}
    <div class="pg-main">
      <header class="ui-page-head pg-head">
        <div class="min-w-0">
          <span class="page-head-kicker">Developer / Playground</span>
          <h1 class="ui-page-title">Playground</h1>
          <p class="ui-page-sub">Test models and routes without leaving the dashboard.</p>
        </div>
        <div class="ui-page-actions pg-head-acts">
          <button type="button" class="ui-btn ui-btn-sm ui-btn-secondary pg-rail-toggle"
            onclick={() => togglePgRail()} aria-expanded={pg.pgRailOpen ? 'true' : 'false'}
            aria-controls={pg.pgRailOpen ? 'pg-rail' : null}
            title={pg.pgRailOpen ? 'Hide session list' : 'Show session list'}>
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
              stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <rect x="3" y="4" width="18" height="16" rx="2" /><path d="M9 4v16" />
            </svg>
            <span>Sessions</span>
            <span class="pg-rail-toggle-n">{pg.pgSessions.length}</span>
          </button>
          <label class="pg-title-field">
            <span class="ui-label-caps">Session title</span>
            <input class="ui-input ui-input-sm pg-title" bind:value={pg.pgTitle} onchange={() => pgSaveTitle()}
              onkeydown={(e) => { if (e.key === 'Enter') { e.preventDefault(); e.currentTarget.blur(); } }}
              placeholder="Untitled session" aria-label="Session title" maxlength="120">
          </label>
        </div>
      </header>
      <div class="pg-chat flex flex-col">
        <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
        <div class="pg-log" role="button" tabindex="0" bind:this={pgLogEl} onclick={(e) => pgCopyCode(e)}
          onkeydown={(e) => { if (e.key === 'Enter') pgCopyCode(e as unknown as MouseEvent); }}
          onscroll={() => pgOnLogScroll()}>
          <div class="pg-thread">
            {#if pgBooting || (pg.pgSessionBusy && !pg.pgMessages.length)}
              <div class="pg-skeleton" role="status" aria-label="Loading conversation">
                <span class="sr-only">Loading conversation…</span>
                <div class="pg-skel-turn">
                  <span class="skeleton skeleton-line-sm"></span>
                  <span class="skeleton skeleton-line"></span>
                  <span class="skeleton skeleton-line"></span>
                </div>
                <div class="pg-skel-turn is-bot">
                  <span class="skeleton skeleton-line-sm"></span>
                  <span class="skeleton skeleton-line"></span>
                  <span class="skeleton skeleton-line"></span>
                  <span class="skeleton skeleton-line"></span>
                </div>
                <div class="pg-skel-turn is-right">
                  <span class="skeleton skeleton-line"></span>
                  <span class="skeleton skeleton-line"></span>
                </div>
              </div>
            {:else if !pg.pgMessages.length}
              <div class="pg-empty state-empty">
                <span class="state-empty-icon" aria-hidden="true">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
                    stroke-linecap="round" stroke-linejoin="round">
                    <path d="M21 15a4 4 0 0 1-4 4H8l-5 3V6a4 4 0 0 1 4-4h10a4 4 0 0 1 4 4z" />
                    <path d="M8 9h8M8 13h5" />
                  </svg>
                </span>
                <h2 class="state-empty-title">Start a conversation</h2>
                <p class="state-empty-text">Pick a model below, write a prompt, then send. Enter sends;
                  Shift+Enter adds a new line.</p>
                <div class="pg-empty-keys">
                  <span class="ui-kbd-row"><kbd>Enter</kbd><span>send</span></span>
                  <span class="ui-kbd-row"><kbd>Shift</kbd><kbd>Enter</kbd><span>new line</span></span>
                  <span class="ui-kbd-row"><kbd>Ctrl</kbd><kbd>Q</kbd><span>queue</span></span>
                </div>
                {#if !pgTargetCount()}
                  <p class="pg-empty-warn" role="alert">No models can be routed.
                    Enable one under Providers first.</p>
                {/if}
              </div>
            {/if}
            {#each pg.pgMessages as m, mi (mi)}
              {#if m.role !== 'tool'}
                <div class="pg-turn" class:pg-turn-user={m.role === 'user'} class:pg-turn-bot={m.role !== 'user'}
                  aria-live={mi === pg.pgMessages.length - 1 ? 'polite' : null}>
                  <div class="pg-turn-head">
                    <span class="pg-role">{m.role === 'user' ? 'You' : 'Gateway'}</span>
                    <div class="pg-acts">
                      {#if m.content}
                        <button onclick={() => pgCopy(m)} class="pg-copy"
                          aria-label={'Copy ' + (m.role === 'user' ? 'prompt ' : 'answer ') + (mi + 1)}
                          title={m.role === 'user' ? 'Copy this prompt' : 'Copy this answer (Markdown source)'}>Copy</button>
                      {/if}
                      {#if m.role === 'assistant' && !m.pending}
                        <button onclick={() => pgRegenerate(mi)} class="pg-copy" disabled={pg.pgSending}
                          aria-label={'Regenerate answer ' + (mi + 1)}
                          title={mi === pg.pgMessages.length - 1
                            ? 'Ask this again, discard this answer'
                            : 'Regenerate this answer, discard every later turn'}>Regenerate</button>
                      {/if}
                      {#if m.role === 'assistant' && mi === pg.pgMessages.length - 1 && (m.finish_reason === 'length' || m.stopped)}
                        <button onclick={() => pgContinue(mi)} class="pg-copy" disabled={pg.pgSending}
                          aria-label={'Continue answer ' + (mi + 1)}
                          title="Ask the model to continue where it left off">Continue</button>
                      {/if}
                      {#if m.role !== 'user' && m.content}
                        <button onclick={() => pgSpeak(m)} class="pg-copy"
                          aria-label={'Read answer ' + (mi + 1) + ' aloud'}
                          title={m.audioUrl ? 'Hide audio' : 'Read this answer aloud (text to speech)'}
                          >{m.audioUrl ? 'Play audio' : 'Read aloud'}</button>
                      {/if}
                    </div>
                  </div>
                  {#if m.reasoning}
                    <div class="pg-think">
                      {#if !m.pending}
                        <button type="button" class="pg-think-lab pg-think-toggle"
                          onclick={() => pgToggleReasoning(mi)}
                          aria-expanded={(m.showReasoning || m.pending) ? 'true' : 'false'}
                          title={m.showReasoning ? 'Hide reasoning trace' : 'Show reasoning trace'}>
                          <span>reasoning</span>
                          <span class="pg-think-chev">{m.showReasoning ? '▾' : '▸'}</span>
                        </button>
                      {/if}
                      {#if m.pending}
                        <span class="pg-think-lab">reasoning</span>
                      {/if}
                      {#if m.pending || m.showReasoning}
                        <span class="pg-think-txt">{m.reasoning}</span>
                      {/if}
                    </div>
                  {/if}
                  {#if (m.attachments || []).length}
                    <div class="pg-atts">
                      {#each m.attachments as a (a.id)}
                        <div class="pg-att-cell">
                          {#if pgIsVideoAtt(a)}
                            <video class="pg-att-video" controls preload="none"
                              src={'/api/playground/attachments/' + a.id + '/raw'}
                              title={(a.mime || '') + ' · ' + pgBytes(a.bytes)}>
                              <track kind="captions" />
                            </video>
                          {:else}
                            <a class="pg-att-chip is-done" href={'/api/playground/attachments/' + a.id + '/raw'}
                              target="_blank" rel="noopener" title={(a.mime || '') + ' · ' + pgBytes(a.bytes)}>
                              <span class="pg-att-kind">{pgAttIcon(a)}</span>
                              <span class="pg-att-name">{a.name}</span>
                              <span class="pg-att-size">{pgBytes(a.bytes)}</span>
                            </a>
                          {/if}
                        </div>
                      {/each}
                    </div>
                  {/if}
                  {#if (m.tool_calls || []).length}
                    <div class="pg-tools">
                      {#each m.tool_calls as c, ci (`${mi}-${ci}`)}
                        <div class={"pg-tool " + pgToolStateClass(mi, c)}>
                          <div class="pg-tool-head">
                            <span class="pg-tool-ic" aria-hidden="true">
                              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
                                stroke-linecap="round" stroke-linejoin="round">
                                <circle cx="11" cy="11" r="7" /><path d="m20 20-3.5-3.5" />
                              </svg>
                            </span>
                            <span class="pg-tool-id">
                              <span class="pg-tool-name">{c.name || 'tool'}</span>
                              <code class="pg-tool-cmd">{c.command || '(no query)'}</code>
                            </span>
                            <span class="pg-tool-state">{pgToolStateLabel(mi, c)}</span>
                          </div>
                          {#if c.name === 'web_search' && pgSearchRows(mi, c).length}
                            <div class="pg-web-out">
                              {#each pgSearchRows(mi, c) as r, ri (`${mi}-${ci}-${ri}`)}
                                <a class="pg-web-row" href={r.url} target="_blank" rel="noopener noreferrer">
                                  <span class="pg-web-n">{(ri + 1) + '.'}</span>
                                  <span class="pg-web-main">
                                    <span class="pg-web-t">{r.title || r.url}</span>
                                    <span class="pg-web-u">{r.url}</span>
                                  </span>
                                </a>
                              {/each}
                            </div>
                          {/if}
                          {#if c.name === 'web_search' && !pgSearchRows(mi, c).length && pgToolBody(mi, c)}
                            <pre class="pg-tool-out" use:toolFollow>{pgToolBody(mi, c)}</pre>
                          {/if}
                        </div>
                      {/each}
                    </div>
                  {/if}
                  {#if m.role === 'user' && pgEditIdx === mi}
                    <div class="pg-edit">
                      <textarea class="pg-edit-box" bind:value={pgEditText} rows="3"
                        onkeydown={(e) => { if (e.key === 'Escape') pgCancelEdit(); }}
                        aria-label="Edit this prompt"></textarea>
                      <div class="pg-edit-acts">
                        <button type="button" class="pg-tool-btn is-run" onclick={() => pgSaveEdit(mi)}>Save &amp; resend</button>
                        <button type="button" class="pg-tool-btn" onclick={() => pgCancelEdit()}>Cancel</button>
                      </div>
                    </div>
                  {/if}
                  {#if m.role === 'user' && pgEditIdx !== mi}
                    <div class="pg-body pg-bubble pg-bubble-edit" tabindex="0" role="button"
                      aria-label="Click to edit this prompt (Enter)"
                      onclick={() => pgStartEdit(mi)}
                      onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); pgStartEdit(mi); } }}
                      title="Click to edit this prompt (Enter)">{m.content}</div>
                  {/if}
                  {#if m.role !== 'user' && pgParts(m).length}
                    <div class="pg-body pg-md">
                      {#each pgParts(m) as p, pi (`${mi}-${pi}`)}
                        <div class="pg-part">
                          {#if p.kind === 'text'}
                            <div>{@html p.html}</div>
                          {/if}
                          {#if p.kind === 'image'}
                            <figure class="pg-figure">
                              <img src={p.url} alt={p.alt} width="1024" height="1024" loading="lazy" referrerpolicy="no-referrer">
                              <figcaption class="pg-figure-bar">
                                <span>{p.alt}</span>
                                <a class="pg-figure-dl" href={p.url} download={p.name} title="Download this image">Download</a>
                              </figcaption>
                            </figure>
                          {/if}
                        </div>
                      {/each}
                    </div>
                  {/if}
                  {#if m.audioUrl}
                    <audio src={m.audioUrl} controls class="pg-audio"></audio>
                  {/if}
                  {#if m.pending}
                    <div class="pg-stream" role="status">
                      <span class="pg-stream-dot" aria-hidden="true"></span>
                      <span>Generating</span>
                      <span class="pg-stream-dots" aria-hidden="true">…</span>
                    </div>
                  {/if}
                  {#if m.role !== 'user' && (pgMetaText(m) || pgTurnFlag(m)) && (!m.pending || m.usage)}
                    <p class="pg-meta">
                      <span>{pgMetaText(m)}</span>
                      {#if pgTurnFlag(m)}
                        <span class="pg-flag">{pgTurnFlag(m)}</span>
                      {/if}
                    </p>
                  {/if}
                  {#if m.error}
                    <div class="inline-error pg-err" role="alert">
                      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <circle cx="12" cy="12" r="9" /><path d="M12 8v5M12 16h.01" />
                      </svg>
                      <span class="inline-error-text">{m.error}</span>
                    </div>
                  {/if}
                </div>
              {/if}
            {/each}
          </div>
          {#if !pgAtBottom}
            <button type="button" class="pg-jump" onclick={() => pgJumpDown()}
              aria-label="Jump to latest message" title="Jump to bottom (Ctrl+End)">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="m6 9 6 6 6-6" /></svg>
            </button>
          {/if}
        </div>
        <div class="pg-compose">
          {#if pgTargetStale()}
            <div class="ui-alert ui-alert-warn pg-note" role="status">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M12 3 2.5 20h19z" /><path d="M12 9v5M12 17h.01" />
              </svg>
              <span class="pg-note-text"><span class="mono-t">{pg.pgTarget}</span> cannot be routed right now.</span>
              <button type="button" class="pg-fix" onclick={() => pgPickFirstRoutable()}
                >{'Switch to ' + pgFirstRoutableLabel()}</button>
            </div>
          {/if}
          {#if pgQueue.length}
            <div class="pg-atts pg-queue" aria-label="Queued prompts">
              {#each pgQueue as q, qi (qi)}
                <span class="pg-att-chip is-queued" title={q.text || 'files only'}>
                  <span class="pg-att-kind">Queued</span>
                  <span class="pg-att-name">{pgQueueLabel(q)}</span>
                  <button type="button" class="pg-att-x" onclick={() => pgUnqueue(qi)}
                    aria-label={'Remove queued prompt ' + (qi + 1)} title="Remove from queue">&#10005;</button>
                </span>
              {/each}
            </div>
          {/if}
          {#if pgAttachments.length}
            <div class="pg-atts pg-atts-draft">
              {#each pgAttachments as a, ai (a.tmp)}
                <span class="pg-att-chip"
                  class:is-busy={a.uploading}
                  class:is-warn={a.kind === 'binary'}
                  class:is-bad={a.failed}
                  title={a.failed ? a.failed : ((a.mime || '') + ' · ' + (a.kind === 'text' ? 'read inline' : a.kind === 'image' ? 'sent as an image' : 'stored, not readable by the model'))}>
                  <span class="pg-att-kind">{pgAttIcon(a)}</span>
                  <span class="pg-att-name">{a.name}</span>
                  <span class="pg-att-size">{a.uploading ? 'uploading…' : pgBytes(a.bytes)}</span>
                  <button type="button" class="pg-att-x" onclick={() => pgRemoveAttachment(ai)}
                    aria-label={'Remove ' + a.name} title="Remove">&#10005;</button>
                </span>
              {/each}
            </div>
          {/if}
          {#if pgEstimateWanted() || (pgEstimate && (pgEstimate.options || []).length)}
            <div class="pg-estimate" class:is-loading={pgEstimateLoading} aria-live="polite">
              <div class="pg-estimate-head">
                <span class="ui-label-caps">Estimated cost</span>
                {#if pgEstimate}
                  <span class="pg-estimate-tokens">{formatNumber(pgEstimate.prompt_tokens || 0)} in · {formatNumber(pgEstimate.output_tokens || 0)} out</span>
                {/if}
                <span class="pg-estimate-note"
                  title="Token counts are estimated locally and provider billing is authoritative, so the actual charge can differ.">estimate · actual billing is reported by the provider</span>
              </div>
              {#if pgEstimate && (pgEstimate.options || []).length}
                <ul class="pg-estimate-list">
                  {#each pgEstimate.options as opt (opt.provider_id + '/' + opt.model)}
                    <li class="pg-estimate-row"
                      class:is-best={typeof opt.total_micro_usd === 'number' && opt.total_micro_usd === pgEstimateBest()}>
                      <span class="pg-estimate-model" title={opt.provider_name + '/' + opt.model}>
                        <span class="pg-estimate-provider">{opt.provider_name}</span>
                        <span class="pg-estimate-model-id">{opt.model}</span>
                      </span>
                      {#if opt.priced}
                        <span class="pg-estimate-cost"
                          title={'input ' + pgUsd(opt.input_micro_usd) + ' · output ' + pgUsd(opt.output_micro_usd)}>{pgUsd(opt.total_micro_usd)}</span>
                      {:else}
                        <span class="pg-estimate-cost is-none"
                          title="No price card is active for this provider model">no price</span>
                      {/if}
                    </li>
                  {/each}
                </ul>
              {:else if pgEstimateLoading}
                <div class="pg-estimate-skel" role="status" aria-label="Estimating cost">
                  <span class="skeleton skeleton-line-sm"></span>
                </div>
              {:else}
                <p class="pg-estimate-empty">Cost estimate unavailable for this target.</p>
              {/if}
            </div>
          {/if}
          <div class="pg-composer" class:is-busy={pg.pgSending}>
            <textarea bind:this={pgInputEl} bind:value={pg.pgInput} rows="1" class="pg-input"
              placeholder="Write a prompt…" aria-label="Prompt"
              title="Enter sends · Shift+Enter adds a new line · while the gateway is answering: Enter stops it then sends this, Ctrl+Q queues it"
              oninput={() => pgInputChanged()} onpaste={(e) => pgOnPaste(e)}
              onkeydown={(e) => pgComposerKeys(e)}></textarea>
            <div class="pg-composer-bar">
              <div class="pg-model-wrap">
                <span class="ui-label-caps">Model</span>
                <div class="pg-model" role="presentation" tabindex="-1" class:is-off={!pgTargetCount()}
                use:clickOutside={() => pgPickClose()}
                onkeydown={(e) => { if (e.key === 'Escape') pgPickClose(); }}>
                <button type="button" class="pg-model-btn"
                  disabled={pg.pgSending || !pgTargetCount()}
                  aria-expanded={pg.pgPickOpen ? 'true' : 'false'} aria-haspopup="listbox"
                  title={pg.pgTarget ? 'Sent as ' + pg.pgTarget : 'No routable model yet'}
                  onclick={() => pgPickToggle()}>
                  <span class={"pg-model-lamp is-" + pgTargetParts().state} aria-hidden="true"></span>
                  <span class="pg-model-name">{pgTargetParts().name}</span>
                  <svg class="pg-chev" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                    stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="m6 9 6 6 6-6" /></svg>
                </button>
                {#if pg.pgPickOpen}
                  <div class="pg-pick" class:ui-sheet={pgIsSheet}>
                    <div class="pg-pick-top">
                      <span class="pg-pick-title">
                        <svg class="pg-pick-title-ico" viewBox="0 0 24 24" fill="none"
                          stroke="currentColor" stroke-width="1.5" stroke-linecap="round"
                          aria-hidden="true">
                          <circle cx="12" cy="12" r="7" /><circle cx="12" cy="12" r="2.5" />
                          <path d="M12 2v3M12 19v3M2 12h3M19 12h3" /></svg>
                        Target
                      </span>
                      <span class="pg-pick-total">{pgPickCount() + ' routes'}</span>
                    </div>
                    <div class="pg-pick-find-wrap">
                      <svg class="pg-pick-find-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                        stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <circle cx="11" cy="11" r="7" /><path d="m20 20-3.5-3.5" /></svg>
                      <input type="text" class="pg-pick-find" bind:this={pgPickFindEl} bind:value={pgPickFind}
                        placeholder="Search" aria-label="Search models"
                        role="combobox" aria-autocomplete="list"
                        aria-expanded={pg.pgPickOpen ? 'true' : 'false'}
                        aria-controls={pgPickListId()}
                        aria-activedescendant={pgActiveDesc() || null}
                        autocomplete="off" spellcheck="false"
                        oninput={() => pgPickFindChanged()}
                        onkeydown={(e) => {
                          if (e.key === 'ArrowDown') { e.preventDefault(); pgPickMove(1); }
                          else if (e.key === 'ArrowUp') { e.preventDefault(); pgPickMove(-1); }
                          else if (e.key === 'Enter') { e.preventDefault(); pgPickCommit(); }
                        }}>
                      {#if pgPickFind}
                        <button type="button" class="pg-pick-clear" tabindex="-1"
                          onclick={() => pgPickSetFind('')} aria-label="Clear search" title="Clear">
                          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
                            stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12" /></svg>
                        </button>
                      {/if}
                    </div>
                    <div class="pg-pick-chips" role="group" aria-label="Filter by output modality">
                      {#each [['', 'All'], ['text', 'Text'], ['vision', 'Vision'], ['image', 'Image'], ['video', 'Video']] as chip (chip[0])}
                        <button type="button" class="pg-pick-chip"
                          class:is-on={pgPickModality === chip[0]}
                          class:is-none={!pgModalityCount(chip[0])}
                          disabled={!pgModalityCount(chip[0]) && pgPickModality !== chip[0]}
                          onclick={() => pgPickSetModality(chip[0])}
                          title={'Show ' + (chip[0] || 'every routable target')}>
                          <span>{chip[1]}</span>
                          {#if pgModalityCount(chip[0]) !== pgTargetCount()}
                            <span class="pg-pick-chip-n">{pgModalityCount(chip[0])}</span>
                          {/if}
                        </button>
                      {/each}
                    </div>
                    <div class="pg-pick-list" role="listbox" aria-label="Model"
                      id={pgPickListId()} bind:this={pgPickListEl}>
                      {#each pgPickGroups() as g (g.label)}
                        <div class="pg-pick-group">
                          <p class="pg-pick-head">
                            <span class="pg-pick-head-label">{g.label}</span>
                            <span class="pg-pick-head-n">{g.options.length}</span>
                          </p>
                          {#each g.options as o (o.value)}
                            <button type="button" role="option" class="pg-pick-opt"
                              id={pgPickOptionId(o.value)}
                              class:is-on={o.value === pg.pgTarget}
                              class:is-cur={o.value === pgPickCursor}
                              aria-selected={o.value === pg.pgTarget ? 'true' : 'false'}
                              title={o.value + (o.meta ? ' · ' + o.meta : '')}
                              onclick={() => pgPickChoose(o.value)}>
                              <span class={"pg-pick-lamp is-" + (o.state || 'idle')} aria-hidden="true"></span>
                              <span class="pg-pick-name">{o.name || o.label}</span>
                              {#if o.meta}
                                <span class="pg-pick-meta">{o.meta}</span>
                              {/if}
                              {#if o.value === pg.pgTarget}
                                <svg class="pg-pick-tick" viewBox="0 0 24 24"
                                  fill="none" stroke="currentColor" stroke-width="1.5"
                                  stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                  <path d="M20 6 9 17l-5-5" /></svg>
                              {/if}
                            </button>
                          {/each}
                        </div>
                      {/each}
                      {#if !pgPickCount()}
                        <p class="pg-pick-empty">{pgPickFind.trim()
                          ? 'No matches for “' + pgPickFind.trim() + '”'
                          : 'No ' + pgModalityLabel() + ' routes here'}</p>
                      {/if}
                    </div>
                    <div class="pg-pick-foot">
                      <span><kbd>↑</kbd><kbd>↓</kbd> move</span>
                      <span><kbd>↵</kbd> select</span>
                      <span><kbd>esc</kbd> close</span>
                    </div>
                  </div>
                {/if}
                </div>
              </div>
              {#if pg.pgSending}
                <span class="ui-status ui-status-info pg-run">Generating</span>
              {/if}
              <div class="pg-opts" role="presentation" tabindex="-1"
                use:clickOutside={() => (pgOptsOpen = false)}
                onkeydown={(e) => { if (e.key === 'Escape') pgOptsOpen = false; }}>
                <button type="button" class="pg-param-btn" class:is-on={!!(pg.pgSystem || '').trim()}
                  onclick={() => (pgOptsOpen = !pgOptsOpen)}
                  aria-expanded={pgOptsOpen ? 'true' : 'false'} aria-haspopup="dialog"
                  title="System prompt, reasoning, and session export">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
                    stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M4 6h10M18 6h2M4 12h4M12 12h8M4 18h10M18 18h2" />
                    <circle cx="16" cy="6" r="2" /><circle cx="10" cy="12" r="2" /><circle cx="16" cy="18" r="2" />
                  </svg>
                  <span>Parameters</span>
                </button>
                {#if pgOptsOpen}
                  <div class="pg-opts-panel" role="dialog" aria-label="Generation parameters">
                    <div class="pg-opts-head">
                      <span class="pg-opts-title">Parameters</span>
                      <button type="button" class="pg-opts-x" onclick={() => (pgOptsOpen = false)} aria-label="Close parameters">&#10005;</button>
                    </div>
                    <section class="pg-opt-sec">
                      <div class="pg-opt-head">
                        <span class="pg-opt-lab">System prompt</span>
                        <button type="button" class="pg-opt-copy" onclick={() => copyText(pg.pgSystem, 'System prompt')}
                          disabled={!(pg.pgSystem || '').trim()} title="Copy system prompt">Copy</button>
                      </div>
                      <textarea class="pg-opt-area" rows="3" bind:value={pg.pgSystem}
                        onchange={() => pgSyncSessionTarget()}
                        placeholder="Instructions sent before every prompt in this session"
                        aria-label="System prompt"></textarea>
                      <label class="pg-opt-check">
                        <input type="checkbox" bind:checked={pg.pgShowReasoning} onchange={() => pgSaveReasoningPref()}>
                        <span>Show reasoning when reopening sessions</span>
                      </label>
                    </section>
                    <div class="pg-opts-foot">
                      <button type="button" class="pg-opt-export" onclick={() => pgExportMarkdown()}
                        disabled={!pg.pgMessages.length}
                        title="Download this conversation as a Markdown file">
                        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3v12"/><path d="m7 10 5 5 5-5"/><path d="M5 21h14"/></svg>
                        Export session (.md)
                      </button>
                    </div>
                  </div>
                {/if}
              </div>
              <div class="pg-composer-end">
                <button type="button" class="pg-icon" class:is-busy={pgUploading}
                  onclick={() => pgPickFiles()} disabled={pgUploading}
                  aria-label="Attach files" title="Attach files, any format">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
                    stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M21.4 11.6 12.6 20.4a6 6 0 0 1-8.5-8.5l8.8-8.8a4 4 0 0 1 5.7 5.7l-8.8 8.8a2 2 0 0 1-2.8-2.8l8.1-8.1" />
                  </svg>
                </button>
                <input type="file" multiple class="pg-file-input" bind:this={pgFilesEl}
                  onchange={(e) => pgOnFilesEvent(e)}>
                {#if !pg.pgSending}
                  <button type="button" class="pg-send" onclick={() => pgSend()}
                    disabled={!pgCanSend()} aria-label="Send prompt" title="Send (Enter)">
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"
                      stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <path d="M12 19V5M5 12l7-7 7 7" /></svg>
                    <span>Send</span>
                  </button>
                {:else}
                  <button type="button" class="pg-send pg-send-stop" onclick={() => pgStop()}
                    aria-label="Stop generation" title="Stop generation">
                    <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                      <rect x="7" y="7" width="10" height="10" rx="1.5" /></svg>
                    <span>Stop</span>
                  </button>
                {/if}
              </div>
            </div>
          </div>
          <div class="pg-composer-foot">
            <div class="pg-keys">
              <span><kbd>Enter</kbd> send</span>
              <span><kbd>Shift</kbd><kbd>Enter</kbd> new line</span>
              <span><kbd>Ctrl</kbd><kbd>Q</kbd> queue</span>
            </div>
            {#if pgAttachments.length}
              <p class="pg-hint">{pgHint()}</p>
            {/if}
          </div>
        </div>
      </div>
    </div>
  </div>
</div>

