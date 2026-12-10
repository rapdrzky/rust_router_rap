import { marked } from 'marked';
import DOMPurify from 'dompurify';
import hljs from '@highlightjs/cdn-assets/highlight.min.js';
import renderMathInElement from 'katex/contrib/auto-render';
import { copyText, showToast } from '../../lib/ui.svelte.ts';
import { playgroundState as pg } from '../../lib/dash.svelte.ts';

// Pure helpers for the playground tab: markdown/content rendering pipeline, tool-call
// card read-model, and byte/attachment formatters. They read only function parameters,
// the shared `playgroundState` rune store, or DOM/localStorage - never the owning
// component's local state - so they stay reactive when called from the template.
export const PG_PURIFY = {
  ALLOWED_TAGS: [
    'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'p', 'br', 'hr',
    'ul', 'ol', 'li', 'blockquote', 'pre', 'code',
    'strong', 'em', 'del', 's', 'sup', 'sub', 'mark', 'kbd',
    'a', 'img', 'table', 'thead', 'tbody', 'tfoot', 'tr', 'th', 'td', 'caption',
    'dl', 'dt', 'dd', 'abbr', 'details', 'summary',
  ],
  ALLOWED_ATTR: [
    'href', 'title', 'class', 'align', 'colspan', 'rowspan', 'start', 'type',
    'src', 'alt', 'width', 'height', 'id',
  ],
  ALLOWED_URI_REGEXP: /^(?:https?:|mailto:|tel:|#|data:image\/)/i,
  FORBID_ATTR: ['style'],
  ALLOW_DATA_ATTR: false,
  KEEP_CONTENT: true,
};

export type Turn = Record<string, any>;
export type Card = Record<string, any>;

export function pgContentIn(row: any): any {
  const raw = row.content;
  if (row.role !== 'assistant' || typeof raw !== 'string' || raw[0] !== '[') return raw || '';
  try {
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed) && parsed.some((p) => p && typeof p === 'object' && typeof p.type === 'string')) {
      return parsed;
    }
  } catch {
    /* ignore */
  }
  return raw;
}

export function pgContentStore(content: any): string {
  if (typeof content === 'string') return content;
  if (Array.isArray(content)) {
    try {
      return JSON.stringify(content);
    } catch {
      return pgContentOut(content);
    }
  }
  return '';
}

export function pgContentOut(content: any): string {
  if (typeof content === 'string') return content;
  if (!Array.isArray(content)) return '';
  return content
    .filter((p) => p && p.type === 'text' && typeof p.text === 'string')
    .map((p) => p.text)
    .join('');
}

export function pgToolState(mi: number, card: Card): string {
  if (card.state && card.state !== 'queued') return card.state;
  const row = pgToolResult(mi, card.id);
  if (row) return row.error ? 'error' : 'done';
  return card.state || 'queued';
}

export function pgToolResult(mi: number, callId: string): Turn | null {
  for (let i = mi + 1; i < pg.pgMessages.length; i++) {
    const row = pg.pgMessages[i];
    if (row.role !== 'tool') return null;
    if (row.tool_call_id === callId) return row;
  }
  return null;
}

export function pgToolBody(mi: number, card: Card): string {
  const row = pgToolResult(mi, card.id);
  if (!row) return card.output || '';
  const text = String(pgContentOut(row.content) || '');
  const at = text.indexOf('\n');
  return at === -1 ? '' : text.slice(at + 1);
}

export function pgSearchRows(mi: number, card: Card): any[] {
  if (card.rowList && card.rowList.length) return card.rowList;
  const row = pgToolResult(mi, card.id);
  if (row && row.rowList && row.rowList.length) return row.rowList;
  const text = String((row && pgContentOut(row.content)) || '').replace(/^[^\n]*\n/, '');
  const out: any[] = [];
  for (const line of text.split('\n')) {
    let at = line.indexOf(' - http');
    if (!/^\d+\. /.test(line) || at < 0) continue;
    const title = line.slice(3, at);
    let url = line.slice(at + 3).trim();
    if (url) {
      try {
        url = new URL(url).href;
      } catch {
        continue;
      }
      out.push({ title, url, snippet: '' });
    }
  }
  return out;
}

export function pgToolStateLabel(mi: number, card: Card): string {
  switch (pgToolState(mi, card)) {
    case 'waiting': return 'waiting…';
    case 'queued': return 'not run';
    case 'pending': return 'needs your approval';
    case 'running': return 'running…';
    case 'done': return 'done';
    case 'skipped': return 'skipped';
    case 'stopped': return 'stopped';
    default: return 'failed';
  }
}

export function pgToolStateClass(mi: number, card: Card): string {
  switch (pgToolState(mi, card)) {
    case 'pending': return 'is-pending';
    case 'running': return 'is-running';
    case 'done': return 'is-done';
    case 'skipped':
    case 'stopped': return 'is-off';
    case 'waiting':
    case 'queued': return '';
    default: return 'is-failed';
  }
}

export function pgAppendToolCalls(turn: Turn, deltas: any[]) {
  for (const piece of deltas) {
    if (!piece) continue;
    const at = Number.isInteger(piece.index) ? piece.index : turn.tool_parts.length;
    while (turn.tool_parts.length <= at) {
      turn.tool_parts.push({ id: '', type: 'function', function: { name: '', arguments: '' } });
    }
    const slot = turn.tool_parts[at];
    if (piece.id) slot.id = piece.id;
    if (piece.type) slot.type = piece.type;
    const fn = piece.function || {};
    if (typeof fn.name === 'string' && fn.name) slot.function.name += fn.name;
    if (typeof fn.arguments === 'string') slot.function.arguments += fn.arguments;
  }
}

export function pgFinalizeToolCalls(turn: Turn) {
  const parts = turn.tool_parts || [];
  turn.tool_parts = [];
  if (!parts.length) return;
  turn.tool_calls = parts
    .filter((p: any) => p && p.function && (p.function.name || p.function.arguments))
    .map((p: any) => pgToolCard(p));
}

export function pgToolCard(raw: any): Card {
  const fn = raw.function || {};
  let args: any = {};
  try { args = JSON.parse(fn.arguments || '{}') || {}; } catch { /* ignore */ }
  const name = fn.name || '';
  const isSearch = name === 'web_search';
  const command = isSearch && typeof args.query === 'string' ? args.query : '';
  const card: Card = {
    id: raw.id || 'call_' + Math.random().toString(36).slice(2, 10),
    call: { id: raw.id || '', type: raw.type || 'function', function: { name, arguments: fn.arguments || '{}' } },
    name, command, searchMax: Number.isFinite(args.max_results) ? args.max_results : null,
    state: 'queued', error: null, output: '', exit_code: null, truncated: false,
    timed_out: false, duration_ms: 0,
  };
  if (!isSearch) {
    card.state = 'error';
    card.error = 'model requested an unknown tool: ' + name;
  } else if (!command.trim()) {
    card.state = 'error';
    card.error = 'model requested a search without a query';
  }
  return card;
}

export function pgBlankTurn(): Turn {
  return {
    role: 'assistant',
    content: '',
    reasoning: '',
    model: null,
    usage: null,
    latency_ms: 0,
    error: null,
    stopped: false,
    pending: true,
    showReasoning: true,
    attachments: [],
    audioUrl: null,
    tool_parts: [],
    tool_calls: [],
    persisted: false,
    tool_call_id: null,
    finish_reason: null,
  };
}

export function pgErrorText(detail: any, status: number): string {
  const err = detail && detail.error ? detail.error : null;
  if (typeof err === 'string') return err;
  if (err && typeof err.message === 'string') return err.message;
  return 'HTTP ' + status;
}

export function pgAppendContent(turn: Turn, content: any) {
  if (content === null || content === undefined) return;
  if (typeof content === 'string') {
    if (typeof turn.content === 'string') turn.content += content;
    else turn.content.push({ type: 'text', text: content });
    return;
  }
  if (!Array.isArray(content) || !content.length) return;
  if (typeof turn.content === 'string') {
    turn.content = turn.content ? [{ type: 'text', text: turn.content }] : [];
  }
  for (const part of content) {
    if (typeof part === 'string') {
      turn.content.push({ type: 'text', text: part });
    } else if (part && typeof part === 'object') {
      turn.content.push(part);
    }
  }
}

export function pgNormalizeContent(content: any): any {
  if (typeof content === 'string') return content;
  if (Array.isArray(content)) {
    const parts: any[] = [];
    for (const part of content) {
      if (typeof part === 'string') parts.push({ type: 'text', text: part });
      else if (part && typeof part === 'object') parts.push(part);
    }
    const onlyText = parts.every((p) => p.type === 'text');
    return onlyText ? parts.map((p) => p.text).join('') : parts;
  }
  return '';
}

let markedReady = false;

export function pgMarked() {
  if (!markedReady && marked) {
    marked.setOptions({ gfm: true, breaks: true });
    markedReady = true;
  }
}

export function pgHtml(m: any): string {
  const text = (m && m.content) || '';
  if (!text) return '';
  if (!marked || !DOMPurify) return pgEscape(text);
  pgMarked();
  let html: string;
  try {
    html = marked.parse(text) as string;
  } catch {
    return pgEscape(text);
  }
  return pgDecorate(String(DOMPurify.sanitize(html, PG_PURIFY as any)), !m.pending);
}

export function pgEscape(text: any): string {
  return String(text)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;');
}

export function pgDecorate(html: string, finished: boolean): string {
  const box = document.createElement('div');
  box.innerHTML = html;
  for (const pre of Array.from(box.querySelectorAll('pre'))) {
    const code = pre.querySelector('code');
    let lang = '';
    if (code) {
      for (const cls of Array.from(code.classList)) {
        if (cls.startsWith('language-')) { lang = cls.slice(9); break; }
      }
    }
    if (finished && code && hljs) {
      try {
        const res = lang && hljs.getLanguage(lang)
          ? hljs.highlight(code.textContent, { language: lang })
          : hljs.highlightAuto(code.textContent);
        code.innerHTML = res.value;
        code.classList.add('hljs');
      } catch {
        /* ignore */
      }
    }
    const wrap = document.createElement('div');
    wrap.className = 'pg-code';
    const head = document.createElement('div');
    head.className = 'pg-code-head';
    const label = document.createElement('span');
    label.className = 'pg-code-lang';
    label.textContent = lang || 'code';
    const copy = document.createElement('button');
    copy.type = 'button';
    copy.className = 'pg-code-copy';
    copy.textContent = 'Copy';
    head.append(label, copy);
    pre.replaceWith(wrap);
    wrap.append(head, pre);
  }
  for (const table of Array.from(box.querySelectorAll('table'))) {
    const wrap = document.createElement('div');
    wrap.className = 'pg-table-wrap';
    table.replaceWith(wrap);
    wrap.append(table);
  }
  for (const a of Array.from(box.querySelectorAll('a'))) {
    a.target = '_blank';
    a.rel = 'noopener noreferrer';
  }
  for (const img of Array.from(box.querySelectorAll('img'))) {
    img.setAttribute('referrerpolicy', 'no-referrer');
    img.setAttribute('loading', 'lazy');
  }
  if (finished && renderMathInElement) {
    try {
      renderMathInElement(box, {
        delimiters: [
          { left: '$$', right: '$$', display: true },
          { left: '\\[', right: '\\]', display: true },
          { left: '\\(', right: '\\)', display: false },
          { left: '$', right: '$', display: false },
        ],
        ignoredTags: ['script', 'noscript', 'style', 'textarea', 'pre', 'code'],
        throwOnError: false,
      });
    } catch {
      /* ignore */
    }
  }
  return box.innerHTML;
}

export function pgCopyCode(ev: MouseEvent) {
  const target = ev.target as HTMLElement;
  const btn = target.closest && target.closest('.pg-code-copy');
  if (!btn) return;
  const block = btn.closest('.pg-code');
  const code = block && block.querySelector('code');
  if (!code) return;
  copyText(code.textContent, 'Code');
}

export function pgTurnFlag(m: Turn): string {
  if (!m || m.role === 'user' || m.pending) return '';
  if (m.stopped) return '· stopped';
  if (m.finish_reason === 'length') return '· truncated (max_tokens)';
  return '';
}

export function pgExportMarkdown() {
  const title = (pg.pgTitle || '').trim() || 'Playground chat';
  const out = ['# ' + title, ''];
  if (pg.pgTarget) out.push('**Target:** `' + pg.pgTarget + '`', '');
  if (pg.pgSessionId) out.push('_Session ' + pg.pgSessionId + ' · exported ' + new Date().toISOString() + '_', '');
  for (const m of pg.pgMessages) {
    if (m.role === 'tool') continue;
    out.push(m.role === 'user' ? '## You' : '## Gateway', '');
    if (m.reasoning) {
      out.push('<details><summary>reasoning</summary>', '', m.reasoning, '', '</details>', '');
    }
    const text = pgContentOut(m.content);
    if (text) out.push(text, '');
    for (const a of m.attachments || []) {
      out.push('- file: `' + a.name + '` (' + (a.mime || 'unknown') + ', ' + pgBytes(a.bytes) + ')');
    }
    if ((m.attachments || []).length) out.push('');
    for (const c of m.tool_calls || []) {
      const body = pgToolBody(pg.pgMessages.indexOf(m), c);
      out.push('```sh', c.command || '', '```', '');
      if (body) out.push('```', body, '```', '');
    }
    if (m.error) out.push('> error: ' + m.error, '');
    if (m.stopped) out.push('> (stopped by operator)', '');
    if (m.finish_reason === 'length') out.push('> (truncated: model hit the token limit)', '');
  }
  const name = title.replace(/[^A-Za-z0-9._-]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 60)
    || 'playground-chat';
  const blob = new Blob([out.join('\n')], { type: 'text/markdown;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = name + '.md';
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  showToast('Exported ' + name + '.md', 'success');
}

export function pgCopy(msg: Turn) {
  copyText(pgContentOut(msg.content), 'Answer');
}

export function pgBytes(n: number): string {
  const bytes = Number(n) || 0;
  if (bytes < 1024) return bytes + ' B';
  if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(bytes < 10240 ? 1 : 0) + ' KB';
  return (bytes / (1024 * 1024)).toFixed(1) + ' MB';
}

export function pgIsVideoAtt(a: any): boolean {
  return String(a && a.mime || '').startsWith('video/');
}

export function pgAttIcon(a: any): string {
  if (a.kind === 'image') return 'Img';
  if (a.kind === 'text') return 'Txt';
  return 'File';
}
