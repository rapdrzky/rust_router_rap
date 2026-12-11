<script lang="ts">
  import { onMount, onDestroy, tick } from 'svelte';
  import { request, unwrap } from '../../lib/api';
  import { dash, statsState, calState, flowState, providersState, keysState, modelDisplayName } from '../../lib/dash.svelte.ts';
  import { copyText } from '../../lib/ui.svelte.ts';
  import { number, ttft, date, dateTime, connName, usdMicro } from '../../lib/format';
  import type { Provider, ProviderModel } from '../../lib/types';

  // ---------------------------------------------------------------- stats ---
  let logsInterval: ReturnType<typeof setInterval> | null = null;
  let logsFetching = false;

  async function loadRecentUsages() {
    if (logsFetching) return;
    logsFetching = true;
    try {
      const d = unwrap(await request('/api/usages'));
      const rows = (Array.isArray(d) ? d : []) as unknown[];
      statsState.recentUsages.splice(0, statsState.recentUsages.length, ...rows.slice(0, 5) as never[]);
    } catch {
      /* ignore */
    } finally {
      logsFetching = false;
    }
  }

  function retryStats() {
    statsState.statsError = '';
    statsState.streamTick++;
  }

  function setDashPeriod(p: string) {
    if (p === 'custom') {
      if (statsState.dashPeriod === 'custom') toggleCal();
      else openCal();
      statsState.dashPeriod = 'custom';
      return;
    }
    statsState.dashPeriod = p;
    calState.calOpen = false;
  }

  function syncLogsInterval() {
    const wanted = statsState.activeUsers.length > 0 && !document.hidden;
    if (wanted && !logsInterval) {
      logsInterval = setInterval(() => void loadRecentUsages(), 1000);
    } else if (!wanted && logsInterval) {
      clearInterval(logsInterval);
      logsInterval = null;
      logsFetching = false;
    }
  }

  $effect(() => {
    statsState.activeUsers.length;
    syncLogsInterval();
  });

  // ------------------------------------------------------------- calendar ---
  let calYearBase = $state(0);
  let calTrigger = $state<HTMLButtonElement | undefined>(undefined);
  let calPanel = $state<HTMLDivElement | undefined>(undefined);
  let calRoot = $state<HTMLDivElement | undefined>(undefined);

  function _wibToday(): string {
    return _ymd(new Date(Date.now() + 7 * 3600 * 1000));
  }
  function _ymd(d: Date): string {
    return (
      d.getUTCFullYear() + '-' +
      String(d.getUTCMonth() + 1).padStart(2, '0') + '-' +
      String(d.getUTCDate()).padStart(2, '0')
    );
  }
  function _dmy(ymd: string): string {
    return ymd ? ymd.slice(8, 10) + '/' + ymd.slice(5, 7) + '/' + ymd.slice(0, 4) : '';
  }
  function _wibDayLabel(ymd: string): string {
    if (!ymd) return '';
    const [y, m, d] = ymd.split('-').map(Number);
    const names = ['January', 'February', 'March', 'April', 'May', 'June',
      'July', 'August', 'September', 'October', 'November', 'December'];
    return d + ' ' + names[m - 1] + ' ' + y;
  }
  function _parseDmy(txt: string): string {
    const d = (txt || '').replace(/\D/g, '');
    if (d.length !== 8) return '';
    const dd = +d.slice(0, 2), mm = +d.slice(2, 4), yy = +d.slice(4, 8);
    if (yy < 1970 || mm < 1 || mm > 12 || dd < 1) return '';
    const ymd = yy + '-' + String(mm).padStart(2, '0') + '-' + String(dd).padStart(2, '0');
    if (_ymd(new Date(Date.UTC(yy, mm - 1, dd))) !== ymd) return '';
    if (ymd > _wibToday()) return '';
    return ymd;
  }
  function _syncCalText() {
    calState.calFromText = _dmy(calState.calFrom);
    calState.calToText = _dmy(calState.calTo);
    calState.calFromBad = false;
    calState.calToBad = false;
  }

  function calType(e: Event, which: 'from' | 'to') {
    const el = e.target as HTMLInputElement;
    const it = (e as InputEvent).inputType || '';
    if (!it.startsWith('delete')) {
      const d = el.value.replace(/\D/g, '').slice(0, 8);
      let out = d;
      if (d.length > 4) out = d.slice(0, 2) + '/' + d.slice(2, 4) + '/' + d.slice(4);
      else if (d.length > 2) out = d.slice(0, 2) + '/' + d.slice(2);
      el.value = out;
      el.setSelectionRange(out.length, out.length);
    }
    const txt = el.value;
    const ymd = _parseDmy(txt);
    const complete = txt.replace(/\D/g, '').length === 8;
    const bad = complete && !ymd;
    if (which === 'from') {
      calState.calFromText = txt;
      calState.calFromBad = bad;
      if (ymd) calState.calFrom = ymd;
      else if (!txt.replace(/\D/g, '')) calState.calFrom = '';
    } else {
      calState.calToText = txt;
      calState.calToBad = bad;
      if (ymd) calState.calTo = ymd;
      else if (!txt.replace(/\D/g, '')) calState.calTo = '';
    }
    if (ymd) {
      calState.calView = 'days';
      calState.calMonth = ymd.slice(0, 7);
    }
  }
  function calBlur(which: 'from' | 'to') {
    if (which === 'from') {
      if (calState.calFromBad || (calState.calFromText && !calState.calFrom)) {
        calState.calFromText = _dmy(calState.calFrom);
        calState.calFromBad = false;
      }
    } else if (calState.calToBad || (calState.calToText && !calState.calTo)) {
      calState.calToText = _dmy(calState.calTo);
      calState.calToBad = false;
    }
  }
  function closeCal() {
    if (!calState.calOpen) return;
    calState.calOpen = false;
    void tick().then(() => calTrigger?.focus());
  }
  function toggleCal() {
    if (calState.calOpen) closeCal();
    else openCal();
  }
  function openCal() {
    if (!calState.calFrom && !calState.calTo) {
      calState.calFrom = statsState.rangeFrom;
      calState.calTo = statsState.rangeTo;
    }
    calState.calAnchor = '';
    calState.calHover = '';
    calState.calView = 'days';
    calState.calMonth = (calState.calFrom || statsState.rangeFrom || _wibToday()).slice(0, 7);
    _syncCalText();
    calState.calOpen = true;
    void tick().then(() => {
      const first = calPanel?.querySelector('button');
      if (first) (first as HTMLButtonElement).focus();
    });
  }
  function calMonthLabel(): string {
    const [y, m] = calState.calMonth.split('-').map(Number);
    if (!y || !m) return '';
    return new Date(Date.UTC(y, m - 1, 1))
      .toLocaleDateString('en-US', { month: 'long', year: 'numeric', timeZone: 'UTC' });
  }
  function calYear(): number {
    return +calState.calMonth.slice(0, 4);
  }
  function calOpenMonths() {
    calState.calView = calState.calView === 'days' ? 'months' : (calState.calView === 'months' ? 'years' : 'days');
    if (calState.calView === 'years') calYearBase = Math.floor(calYear() / 12) * 12;
  }
  function calMonths() {
    const [y] = calState.calMonth.split('-').map(Number);
    const cur = _wibToday().slice(0, 7);
    const names = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
    return names.map((n, i) => {
      const ym = y + '-' + String(i + 1).padStart(2, '0');
      return { ym, label: n, cls: ym === calState.calMonth ? 'cal-cell-on' : '', disabled: ym > cur };
    });
  }
  function calPickMonth(ym: string) {
    calState.calMonth = ym;
    calState.calView = 'days';
  }
  function calYears() {
    const cur = +_wibToday().slice(0, 4);
    const out: { y: number; cls: string; disabled: boolean }[] = [];
    for (let i = 0; i < 12; i++) {
      const y = calYearBase + i;
      out.push({ y, cls: y === calYear() ? 'cal-cell-on' : '', disabled: y > cur });
    }
    return out;
  }
  function calPickYear(y: number) {
    calState.calMonth = y + '-' + calState.calMonth.slice(5, 7);
    calState.calView = 'months';
  }
  function calShift(delta: number) {
    if (calState.calView === 'years') {
      const cur = +_wibToday().slice(0, 4);
      if (calYearBase + delta > Math.floor(cur / 12) * 12) return;
      calYearBase += delta;
      return;
    }
    const step = calState.calView === 'months' ? 12 * delta : delta;
    const [y, m] = calState.calMonth.split('-').map(Number);
    const next = _ymd(new Date(Date.UTC(y, m - 1 + step, 1))).slice(0, 7);
    if (next > _wibToday().slice(0, 7)) return;
    calState.calMonth = next;
  }
  function calPrevDisabled(): boolean {
    if (calState.calView === 'years') return calYearBase <= 1970;
    return calState.calMonth <= '2020-01';
  }
  function calNextDisabled(): boolean {
    if (calState.calView === 'years') return calYearBase + 12 > +_wibToday().slice(0, 4);
    if (calState.calView === 'months') return calYear() >= +_wibToday().slice(0, 4);
    return calState.calMonth >= _wibToday().slice(0, 7);
  }
  function calGrid() {
    const [y, m] = calState.calMonth.split('-').map(Number);
    if (!y || !m) return [];
    const lead = (new Date(Date.UTC(y, m - 1, 1)).getUTCDay() + 6) % 7;
    const start = Date.UTC(y, m - 1, 1 - lead);
    const today = _wibToday();
    let lo = calState.calFrom, hi = calState.calTo;
    if (lo && hi && hi < lo) { const t = lo; lo = hi; hi = t; }
    if (calState.calAnchor && calState.calHover) {
      lo = calState.calHover < calState.calAnchor ? calState.calHover : calState.calAnchor;
      hi = calState.calHover < calState.calAnchor ? calState.calAnchor : calState.calHover;
    }
    const cells: { ymd: string; day: number; cls: string; disabled: boolean; label: string }[] = [];
    for (let i = 0; i < 42; i++) {
      const d = new Date(start + i * 86400000);
      const ymd = _ymd(d);
      const cls: string[] = [];
      if (d.getUTCMonth() !== m - 1) cls.push('cal-day-out');
      if (ymd === today) cls.push('cal-day-today');
      if (lo && hi && ymd >= lo && ymd <= hi) cls.push('cal-day-in');
      if (ymd === lo || ymd === hi) cls.push('cal-day-edge');
      let label = _wibDayLabel(ymd);
      if (lo && hi && ymd >= lo && ymd <= hi) {
        label += ymd === lo || ymd === hi ? ', selected' : ', in range';
      }
      cells.push({ ymd, day: d.getUTCDate(), cls: cls.join(' '), disabled: ymd > today, label });
    }
    return cells;
  }
  function calGridKeydown(e: KeyboardEvent) {
    const grid = e.currentTarget as HTMLElement;
    const btns = Array.from(grid.querySelectorAll('button.cal-day')) as HTMLButtonElement[];
    const i = btns.indexOf(document.activeElement as HTMLButtonElement);
    if (i < 0) return;
    let delta = 0;
    switch (e.key) {
      case 'ArrowLeft': delta = -1; break;
      case 'ArrowRight': delta = 1; break;
      case 'ArrowUp': delta = -7; break;
      case 'ArrowDown': delta = 7; break;
      case 'Home': delta = -(i % 7); break;
      case 'End': delta = 6 - (i % 7); break;
      default: return;
    }
    e.preventDefault();
    let n = i + delta;
    if (e.key === 'Home' || e.key === 'End') {
      if (btns[n]) btns[n].focus();
      return;
    }
    while (n >= 0 && n < btns.length && btns[n].disabled) n += delta > 0 ? 1 : -1;
    if (n < 0 || n >= btns.length) return;
    btns[n].focus();
  }
  function calPick(ymd: string) {
    if (!calState.calAnchor) {
      calState.calAnchor = ymd;
      calState.calFrom = ymd;
      calState.calTo = '';
      _syncCalText();
      return;
    }
    const a = calState.calAnchor;
    calState.calFrom = ymd < a ? ymd : a;
    calState.calTo = ymd < a ? a : ymd;
    calState.calAnchor = '';
    calState.calHover = '';
    _syncCalText();
  }
  function calSummary(): string {
    if (!calState.calFrom) return 'No range selected';
    if (!calState.calTo) return 'Pick the end date';
    const lo = calState.calTo < calState.calFrom ? calState.calTo : calState.calFrom;
    const hi = calState.calTo < calState.calFrom ? calState.calFrom : calState.calTo;
    return date(lo) + ' → ' + date(hi);
  }
  function calReady(): boolean {
    return !!(calState.calFrom && calState.calTo);
  }
  function calReset() {
    calState.calFrom = '';
    calState.calTo = '';
    calState.calAnchor = '';
    calState.calHover = '';
    _syncCalText();
  }
  function calApply() {
    if (!calReady()) return;
    const lo = calState.calTo < calState.calFrom ? calState.calTo : calState.calFrom;
    const hi = calState.calTo < calState.calFrom ? calState.calFrom : calState.calTo;
    statsState.rangeFrom = lo;
    statsState.rangeTo = hi;
    closeCal();
  }
  function calLabel(): string {
    return statsState.rangeFrom && statsState.rangeTo
      ? date(statsState.rangeFrom) + ' → ' + date(statsState.rangeTo)
      : 'dd / mm / yyyy';
  }

  // Click-outside for the calendar panel (Alpine @click.outside).
  $effect(() => {
    if (!calState.calOpen) return;
    const onClick = (e: MouseEvent) => {
      if (calRoot && !calRoot.contains(e.target as Node)) closeCal();
    };
    document.addEventListener('click', onClick);
    return () => document.removeEventListener('click', onClick);
  });

  // ----------------------------------------------------------------- flow ---
  interface FlowEdge { key: string; d: string; tail: string; arrow: string; leg: string; opacity: number; animated: boolean }
  interface NodeRect { x1: number; y1: number; x2: number; y2: number; cy: number; h: number }
  interface FlowConn { src: NodeRect; tgt: NodeRect; sKey: string; key: string; leg: string }
  interface ActiveLegRow { client_name: string; provider_name: string; model: string }
  interface FlowUser { client_name: string; count: number }
  interface FlowProviderNode extends Provider { count: number }
  interface FlowModelNode { model_id: string; provider_id: string | number | null; label: string; count: number; [k: string]: unknown }
  type FlowNode = FlowUser | FlowProviderNode | FlowModelNode;

  const flowEdgeCache = new WeakMap<object, { hash: string; tick: number; edges: FlowEdge[] }>();
  const flowCacheKey = {};
  let wrap = $state<HTMLElement | undefined>(undefined);
  let svg = $state<SVGSVGElement | undefined>(undefined);

  function flowActiveLegs(): ActiveLegRow[] {
    return statsState.activeUsers as unknown as ActiveLegRow[];
  }
  function flowHasLegs(): boolean {
    return flowActiveLegs().length > 0;
  }
  function flowLegCounts() {
    const byClient = new Map<string, number>();
    const byProvider = new Map<string, number>();
    const byModel = new Map<string, number>();
    for (const leg of flowActiveLegs()) {
      const cn = leg.client_name || 'anonymous';
      byClient.set(cn, (byClient.get(cn) || 0) + 1);
      byProvider.set(leg.provider_name, (byProvider.get(leg.provider_name) || 0) + 1);
      byModel.set(leg.model, (byModel.get(leg.model) || 0) + 1);
    }
    return { byClient, byProvider, byModel };
  }
  function flowProviderByName(name: string | null | undefined): Provider | { id: string; name: string; oauth: boolean } | null {
    const pname = String(name || '').trim();
    if (!pname) return null;
    const p = providersState.providers.find((x) => x.name === pname);
    if (p) return p;
    return { id: 'oauth-' + pname, name: pname, oauth: true };
  }
  function flowUserNodes(): FlowUser[] {
    const seen = new Set<string>();
    const out: FlowUser[] = [];
    for (const u of flowActiveLegs()) {
      const name = u.client_name || 'anonymous';
      if (seen.has(name)) continue;
      seen.add(name);
      out.push({ client_name: name, count: flowLegCounts().byClient.get(name) || 0 });
    }
    out.sort((a, b) => b.count - a.count || a.client_name.localeCompare(b.client_name));
    return out;
  }
  function flowProviderNodes(): FlowProviderNode[] {
    const seen = new Set<string>();
    const out: FlowProviderNode[] = [];
    for (const leg of flowActiveLegs()) {
      const p = flowProviderByName(leg.provider_name);
      if (!p || seen.has(String(p.id))) continue;
      seen.add(String(p.id));
      out.push({ ...p, count: flowLegCounts().byProvider.get(leg.provider_name) || 0 } as FlowProviderNode);
    }
    out.sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
    return out;
  }
  function flowModelNodes(): FlowModelNode[] {
    const seen = new Set<string>();
    const out: FlowModelNode[] = [];
    const counts = flowLegCounts();
    for (const leg of flowActiveLegs()) {
      const p = flowProviderByName(leg.provider_name);
      const modelId = leg.model;
      if (!modelId) continue;
      const key = (p ? p.id : '?') + ':' + modelId;
      if (seen.has(key)) continue;
      seen.add(key);
      const known = p && (providersState.providerModels[String(p.id)] || []).find((m) => m.model_id === modelId);
      const node: FlowModelNode = known
        ? { ...(known as ProviderModel), model_id: modelId, provider_id: p ? String(p.id) : null, label: '', count: 0 }
        : { id: 'x-' + key, model_id: modelId, provider_id: p ? String(p.id) : null, label: '', count: 0 };
      node.label = modelDisplayName(modelId, leg.provider_name);
      node.count = counts.byModel.get(modelId) || 0;
      out.push(node);
    }
    const provOrder = new Map(flowProviderNodes().map((p, idx) => [String(p.id), idx]));
    out.sort((a, b) => {
      const pa = provOrder.get(String(a.provider_id)) ?? 0;
      const pb = provOrder.get(String(b.provider_id)) ?? 0;
      return pa - pb || b.count - a.count || String(a.label).localeCompare(String(b.label));
    });
    return out;
  }
  function flowNodeName(kind: string, node: FlowNode | null): string {
    if (kind === 'gateway') return 'raprouter';
    if (kind === 'client') return (node as FlowUser).client_name;
    if (kind === 'provider') return (node as FlowProviderNode).name;
    return (node as FlowModelNode).label || (node as FlowModelNode).model_id;
  }
  function flowNodeTitle(kind: string, node: FlowNode | null): string {
    const name = flowNodeName(kind, node);
    const count = kind === 'gateway' ? statsState.activeUsers.length : ((node as FlowNode).count || 0);
    const parts = [name, count + ' running'];
    if (kind === 'model' && (node as FlowModelNode).label !== (node as FlowModelNode).model_id) {
      parts.push((node as FlowModelNode).model_id);
    }
    return parts.join(' · ');
  }
  function flowEdges(): FlowEdge[] {
    const users = flowUserNodes();
    const providers = flowProviderNodes();
    const models = flowModelNodes();
    const newHash = [
      users.map((u) => u.client_name + ':' + u.count).join(','),
      providers.map((p) => p.id + ':' + p.count).join(','),
      models.map((m) => m.model_id + ':' + m.provider_id + ':' + m.label + ':' + m.count).join(','),
    ].join('|');
    const cached = flowEdgeCache.get(flowCacheKey);
    if (cached && cached.hash === newHash && cached.tick === flowState.flowTick) return cached.edges;
    if (!wrap || !svg) return [];
    const wb = wrap.getBoundingClientRect();
    if (wb.width === 0 || wb.height === 0) return [];
    svg.style.width = wrap.scrollWidth + 'px';
    svg.style.height = wrap.scrollHeight + 'px';
    const sl = wrap.scrollLeft;
    const st = wrap.scrollTop;
    const center = (sel: string): NodeRect | null => {
      const esc = String(sel).replace(/\\/g, '\\\\').replace(/"/g, '\\"');
      const el = wrap?.querySelector(`[data-flow-id="${esc}"]`);
      if (!el) return null;
      const r = el.getBoundingClientRect();
      const top = r.top - wb.top + st;
      return {
        x1: r.left - wb.left + sl,
        y1: top,
        x2: r.right - wb.left + sl,
        y2: top + r.height,
        cy: top + r.height / 2,
        h: r.height,
      };
    };
    const ARROW_LEN = 8, ARROW_HALF = 4.5, TIP_INSET = 0.5, NOSE = 6;
    const CONTROL_FRACTION = 0.35, CONTROL_MAX = 140, CONTROL_MIN = 24;
    const FAN_SPACING = 16;
    const routeBezier = (conns: FlowConn[]): FlowEdge[] => {
      if (!conns.length) return [];
      const sorted = [...conns].sort((a, b) => a.src.cy - b.src.cy || a.tgt.cy - b.tgt.cy);
      const bySrc = new Map<string, FlowConn[]>();
      for (const c of sorted) {
        if (!bySrc.has(c.sKey)) bySrc.set(c.sKey, []);
        bySrc.get(c.sKey)!.push(c);
      }
      const out: FlowEdge[] = [];
      for (const group of bySrc.values()) {
        const m = group.length;
        group.forEach((c, i) => {
          const sx = c.src.x2, sy = c.src.cy;
          const tx = c.tgt.x1, ty = c.tgt.cy;
          const tipX = tx - TIP_INSET;
          const baseX = tipX - ARROW_LEN;
          const span = baseX - sx;
          const off = Math.min(Math.max(span * CONTROL_FRACTION, CONTROL_MIN), CONTROL_MAX);
          const fan = m === 1 ? 0 : (i - (m - 1) / 2) * FAN_SPACING;
          const d = `M ${sx} ${sy} C ${sx + off} ${sy + fan}, ${baseX - off} ${ty}, ${baseX} ${ty}`;
          const tail = `M ${sx} ${sy} L ${sx + NOSE} ${sy}`;
          const arrow = `M ${tipX} ${ty} L ${tipX - ARROW_LEN} ${ty - ARROW_HALF} L ${tipX - ARROW_LEN} ${ty + ARROW_HALF} Z`;
          out.push({ key: c.key, d, tail, arrow, leg: c.leg, opacity: 1, animated: true });
        });
      }
      return out;
    };
    const connections: FlowConn[] = [];
    const gw = center('gateway');
    if (gw) {
      for (const u of users) {
        const un = center('user-' + u.client_name);
        if (un) connections.push({ src: un, tgt: gw, sKey: 'u-' + u.client_name, key: 'e-u-' + u.client_name + '-gw', leg: 'client' });
      }
    }
    const gwProviders = new Set<string>();
    for (const u of users) {
      const providerNames = new Set(
        flowActiveLegs().filter((a) => (a.client_name || 'anonymous') === u.client_name).map((a) => a.provider_name),
      );
      for (const pname of providerNames) {
        if (gwProviders.has(pname)) continue;
        gwProviders.add(pname);
        const p = flowProviderByName(pname);
        if (!p) continue;
        const pn = center('prov-' + p.id);
        if (pn && gw) connections.push({ src: gw, tgt: pn, sKey: 'gw', key: 'e-gw-p' + p.id, leg: 'provider' });
      }
    }
    for (const m of models) {
      const n = center('model-' + m.provider_id + ':' + m.model_id);
      if (!n || m.provider_id == null) continue;
      const pn = center('prov-' + m.provider_id);
      if (!pn) continue;
      connections.push({ src: pn, tgt: n, sKey: 'p-' + m.provider_id, key: 'e-m-' + m.provider_id + '-' + m.model_id, leg: 'model' });
    }
    const edges: FlowEdge[] = [];
    const byLeg = new Map<string, FlowConn[]>();
    for (const c of connections) {
      if (!byLeg.has(c.leg)) byLeg.set(c.leg, []);
      byLeg.get(c.leg)!.push(c);
    }
    for (const legConns of byLeg.values()) edges.push(...routeBezier(legConns));
    flowEdgeCache.set(flowCacheKey, { hash: newHash, tick: flowState.flowTick, edges });
    return edges;
  }
  function flowPathJoin(leg?: string): string {
    const es = leg ? flowEdges().filter((e) => (e.leg || 'model') === leg) : flowEdges();
    return es.map((e) => e.d).join(' ');
  }
  function flowEndArrows(leg?: string): string {
    const es = leg ? flowEdges().filter((e) => (e.leg || 'model') === leg) : flowEdges();
    return es.map((e) => (e.tail || '') + ' ' + (e.arrow || '')).join(' ');
  }

  // ---------------------------------------------------------------- table ---
  interface UsageLike extends Pick<import('../../lib/types').UsageRow, 'id' | 'timestamp' | 'client_name' | 'user_ip' | 'key_masked' | 'provider_name' | 'model_actual' | 'model_requested' | 'connection' | 'prompt_tokens' | 'completion_tokens' | 'cached_tokens' | 'ttft_ms'> {
    status_code?: number;
    error_message?: string | null;
  }
  function sc(u: UsageLike): number {
    return u.status_code ?? 200;
  }
  function em(u: UsageLike): string | null {
    return u.error_message || null;
  }
  function usageTokens(u: UsageLike): number {
    return (u.prompt_tokens ?? 0) + (u.completion_tokens ?? 0);
  }

  // ------------------------------------------------------------------ kpi ---
  const PERIOD_LABELS: Record<string, string> = {
    daily: 'Daily',
    weekly: 'Weekly',
    monthly: 'Monthly',
    yearly: 'Yearly',
    custom: 'Custom',
  };
  function periodLabel(): string {
    return PERIOD_LABELS[statsState.dashPeriod] || 'Daily';
  }
  function periodRange(): string {
    if (statsState.dashPeriod !== 'custom' || !statsState.rangeFrom || !statsState.rangeTo) return '';
    return date(statsState.rangeFrom) + ' → ' + date(statsState.rangeTo);
  }
  function statFailed(): number | null {
    return typeof statsState.periodStats.failed === 'number' ? statsState.periodStats.failed : null;
  }
  function statAborted(): number | null {
    return typeof statsState.periodStats.aborted === 'number' ? statsState.periodStats.aborted : null;
  }
  function requestsNote(): string {
    const parts: string[] = [number(statsState.periodStats.success) + ' succeeded'];
    const failed = statFailed();
    if (failed != null && failed > 0) parts.push(number(failed) + ' failed');
    return parts.join(' · ');
  }
  function errorNote(): string {
    const failed = statFailed();
    if (failed == null) return 'status ≥ 400';
    if (failed === 0) return 'No errors';
    const parts: string[] = [];
    const rate = statErrorRate();
    const aborted = statAborted();
    if (rate != null) parts.push(rate + '% of requests');
    if (aborted != null && aborted > 0) parts.push(aborted + ' aborted');
    return parts.length ? parts.join(' · ') : 'status ≥ 400';
  }
  function statErrorRate(): string | null {
    const failed = statFailed();
    const requests = statsState.periodStats.requests;
    if (failed == null || !requests) return null;
    return ((failed * 100) / requests).toFixed(1).replace('.', ',');
  }
  function statMs(key: 'latency_p50_ms' | 'latency_p95_ms'): string {
    const value = statsState.periodStats[key];
    return typeof value === 'number' ? number(value) : '-';
  }
  function latestTtft(): number | null {
    for (const u of statsState.recentUsages) {
      if (typeof u.ttft_ms === 'number' && Number.isFinite(u.ttft_ms)) return u.ttft_ms;
    }
    return null;
  }
  function statusTone(code: number): 'ok' | 'warn' | 'danger' {
    if (code >= 500) return 'danger';
    if (code >= 400) return 'warn';
    return 'ok';
  }

  // ------------------------------------------------------------ first run ---
  // A fresh gateway is defined by traffic: stats have landed with an empty
  // window, no live requests and no recent usage. Provider presence never
  // hides the checklist; step 1 reads as done when an active upstream exists.
  const ENDPOINT_PATH = '/v1/chat/completions';

  function endpointUrl(): string {
    return dash.baseEndpoint + '/chat/completions';
  }
  function providersKnown(): boolean {
    return providersState.providerLoadError === '';
  }
  function hasActiveProvider(): boolean {
    return providersState.providers.some((p) => p.is_active);
  }
  function providerDone(): boolean {
    return providersKnown() && hasActiveProvider();
  }
  function firstRun(): boolean {
    if (statsState.statsLoading || statsState.statsError) return false;
    if (statsState.periodStats.requests > 0) return false;
    if (statsState.recentUsages.length > 0) return false;
    if (statsState.activeUsers.length > 0) return false;
    return true;
  }

  // Key presence is unknown on a gateway that never served a request. Fetch
  // the first page once when the checklist becomes visible; a populated
  // keysState already answers the question. No polling.
  let keyProbe = $state<'idle' | 'loading' | 'done'>('idle');
  let keyExists = $state(false);
  async function probeKeys() {
    if (keyProbe !== 'idle') return;
    keyProbe = 'loading';
    try {
      const rows = unwrap(await request('/api/keys?limit=1&offset=0'));
      keyExists = Array.isArray(rows) && rows.length > 0;
    } catch {
      /* ignore */
    } finally {
      keyProbe = 'done';
    }
  }
  function keyDone(): boolean {
    return keysState.apiKeys.length > 0 || keyExists;
  }
  $effect(() => {
    if (firstRun() && keysState.apiKeys.length === 0) void probeKeys();
  });
  function copyEndpoint() {
    copyText(endpointUrl(), 'Endpoint');
  }

  // -------------------------------------------------------------- lifecycle --
  onMount(() => {
    let ro: ResizeObserver | null = null;
    if (wrap && typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(() => { flowState.flowTick++; });
      ro.observe(wrap);
    }
    const onResize = () => { flowState.flowTick++; };
    window.addEventListener('resize', onResize);
    const onVis = () => syncLogsInterval();
    document.addEventListener('visibilitychange', onVis);
    for (let i = 0; i < 3; i++) requestAnimationFrame(() => { flowState.flowTick++; });

    return () => {
      ro?.disconnect();
      window.removeEventListener('resize', onResize);
      document.removeEventListener('visibilitychange', onVis);
      if (logsInterval) {
        clearInterval(logsInterval);
        logsInterval = null;
      }
    };
  });

  onDestroy(() => {
    if (logsInterval) {
      clearInterval(logsInterval);
      logsInterval = null;
    }
  });
</script>

<div class="ui-page ui-page--flow">
  <header class="ui-page-head ov-head">
    <div class="min-w-0">
      <span class="page-head-kicker">Dashboard</span>
      <h1 class="ui-page-title">Traffic <span class="ov-title-accent">overview</span></h1>
      <p class="ui-page-sub">Requests, tokens, and direct routing.</p>
    </div>
    <div class="ui-page-actions">
      <div class="ui-toolbar-group ov-period-group">
        <div class="ui-seg ov-period" role="group" aria-label="Summary period">
          <button type="button" onclick={() => setDashPeriod('daily')} aria-pressed={statsState.dashPeriod === 'daily'}>Daily</button>
          <button type="button" onclick={() => setDashPeriod('weekly')} aria-pressed={statsState.dashPeriod === 'weekly'}>Weekly</button>
          <button type="button" onclick={() => setDashPeriod('monthly')} aria-pressed={statsState.dashPeriod === 'monthly'}>Monthly</button>
          <button type="button" onclick={() => setDashPeriod('yearly')} aria-pressed={statsState.dashPeriod === 'yearly'}>Yearly</button>
          <button type="button" onclick={() => setDashPeriod('custom')} aria-pressed={statsState.dashPeriod === 'custom'}
            title={statsState.dashPeriod === 'custom' && statsState.rangeFrom && statsState.rangeTo ? 'Range: ' + date(statsState.rangeFrom) + ' → ' + date(statsState.rangeTo) : null}>Custom</button>
        </div>
        {#if statsState.dashPeriod === 'custom'}
        <!-- svelte-ignore a11y_no_static_element_interactions a11y_no_noninteractive_element_interactions -->
        <div class="cal" bind:this={calRoot} onkeydown={(e) => { if (e.key === 'Escape') closeCal(); }}>
          <button type="button" class="cal-trigger" class:cal-trigger-on={calState.calOpen} bind:this={calTrigger}
            onclick={toggleCal} aria-expanded={calState.calOpen} aria-haspopup="dialog"
            title="Select date range">
            <svg class="cal-trigger-ic" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true">
              <rect x="3" y="5" width="18" height="16" rx="2"/><path d="M3 10h18M8 3v4M16 3v4"/>
            </svg>
            <span class="cal-trigger-txt" class:cal-trigger-empty={!statsState.rangeFrom}>{calLabel()}</span>
            <svg class="cal-trigger-caret" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg>
          </button>
          {#if calState.calOpen}
          <div class="cal-panel" bind:this={calPanel} role="dialog" aria-label="Select date range">
            <div class="cal-fields">
              <label class="cal-field">
                <span class="cal-field-lab">From</span>
                <input type="text" class="cal-input"
                  class:cal-input-bad={calState.calFromBad}
                  placeholder="dd/mm/yyyy" inputmode="numeric" autocomplete="off"
                  spellcheck="false" maxlength="10"
                  value={calState.calFromText}
                  aria-describedby="calFromHelp"
                  oninput={(e) => calType(e, 'from')} onblur={() => calBlur('from')}
                  onfocus={(e) => (e.target as HTMLInputElement).select()}>
                <span id="calFromHelp" class="ui-help">Format: dd/mm/yyyy</span>
              </label>
              <span class="cal-field-arrow" aria-hidden="true">→</span>
              <label class="cal-field">
                <span class="cal-field-lab">To</span>
                <input type="text" class="cal-input"
                  class:cal-input-bad={calState.calToBad}
                  placeholder="dd/mm/yyyy" inputmode="numeric" autocomplete="off"
                  spellcheck="false" maxlength="10"
                  value={calState.calToText}
                  aria-describedby="calToHelp"
                  oninput={(e) => calType(e, 'to')} onblur={() => calBlur('to')}
                  onfocus={(e) => (e.target as HTMLInputElement).select()}>
                <span id="calToHelp" class="ui-help">Format: dd/mm/yyyy</span>
              </label>
            </div>
            <div class="cal-head">
              <button type="button" class="cal-nav" onclick={() => calShift(-1)} disabled={calPrevDisabled()} aria-label="Previous" title="Previous">
                <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m15 18-6-6 6-6"/></svg>
              </button>
              <button type="button" class="cal-month" onclick={calOpenMonths}
                title={calState.calView === 'days' ? 'Select month or year' : (calState.calView === 'months' ? 'Select year' : 'Back to calendar')}>
                <span>{calState.calView === 'years' ? (calYearBase + ' - ' + (calYearBase + 11)) : (calState.calView === 'months' ? calYear() : calMonthLabel())}</span>
                <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" class:cal-month-caret-up={calState.calView !== 'days'}><path d="m6 9 6 6 6-6"/></svg>
              </button>
              <button type="button" class="cal-nav" onclick={() => calShift(1)} disabled={calNextDisabled()} aria-label="Next" title="Next">
                <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m9 18 6-6-6-6"/></svg>
              </button>
            </div>
            {#if calState.calView === 'days'}
            <div>
              <div class="cal-dow" aria-hidden="true">
                <span>Mo</span><span>Tu</span><span>We</span><span>Th</span><span>Fr</span><span>Sa</span><span>Su</span>
              </div>
              <!-- svelte-ignore a11y_no_static_element_interactions a11y_no_noninteractive_element_interactions -->
              <div class="cal-grid" onmouseleave={() => (calState.calHover = '')} onkeydown={calGridKeydown}>
                {#each calGrid() as c (c.ymd)}
                <button type="button" class={`cal-day ${c.cls}`}
                  disabled={c.disabled}
                  data-ymd={c.ymd}
                  aria-label={c.label}
                  aria-pressed={c.ymd === calState.calFrom || c.ymd === calState.calTo}
                  onclick={() => calPick(c.ymd)}
                  onmouseenter={() => { calState.calHover = calState.calAnchor ? c.ymd : ''; }}>{c.day}</button>
                {/each}
              </div>
            </div>
            {/if}
            {#if calState.calView === 'months'}
            <div class="cal-cells cal-cells-month">
              {#each calMonths() as mo (mo.ym)}
              <button type="button" class={`cal-cell ${mo.cls}`} disabled={mo.disabled}
                onclick={() => calPickMonth(mo.ym)}>{mo.label}</button>
              {/each}
            </div>
            {/if}
            {#if calState.calView === 'years'}
            <div class="cal-cells cal-cells-year">
              {#each calYears() as yr (yr.y)}
              <button type="button" class={`cal-cell ${yr.cls}`} disabled={yr.disabled}
                onclick={() => calPickYear(yr.y)}>{yr.y}</button>
              {/each}
            </div>
            {/if}
            <div class="cal-foot">
              <span class="cal-sum" class:cal-sum-idle={!calState.calFrom || !calState.calTo}>{calSummary()}</span>
              <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={calReset}>Clear</button>
              <button type="button" class="ui-btn ui-btn-primary ui-btn-sm" class:is-loading={calState.calApplying} disabled={!calReady()}
                onclick={calApply}>Apply</button>
            </div>
          </div>
          {/if}
        </div>
        {/if}
      </div>
      <div class="ui-toolbar-group">
        <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm ov-refresh" onclick={retryStats}
          aria-busy={statsState.statsLoading}
          aria-label="Reload stats" title="Reload stats">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/>
          </svg>
          <span class="ov-refresh-label">Refresh</span>
        </button>
      </div>
      <div class="ui-toolbar-group">
        <span class="ui-status"
          class:ui-status-ok={!statsState.statsError && statsState.sseOpen}
          class:ui-status-warn={!statsState.statsError && !statsState.sseOpen}
          class:ui-status-danger={!!statsState.statsError}
          role="status">
          {statsState.statsError ? 'Stream error' : statsState.sseOpen ? 'Live' : 'Reconnecting'}
        </span>
      </div>
    </div>
  </header>

  {#if !statsState.sseOpen}
  <div class="ov-stream-note" role="status">
    <span class="ui-status ui-status-warn">Reconnecting</span>
    <p class="ov-stream-note-text">Realtime updates paused. The latest snapshot is still shown.</p>
  </div>
  {/if}

  {#if statsState.statsError}
  <div class="inline-error ov-stats-error" role="alert">
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <circle cx="12" cy="12" r="9"/><path d="M12 8v5M12 16.5v.5"/>
    </svg>
    <span class="inline-error-text">{statsState.statsError}</span>
    <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={retryStats}>Try again</button>
  </div>
  {/if}

  {#if firstRun()}
  <section class="ui-panel ov-firstrun" aria-labelledby="ov-firstrun-title">
    <div class="ui-panel-body ov-firstrun-body">
      <div class="ov-firstrun-intro">
        <span class="ov-firstrun-kicker">First run</span>
        <h2 id="ov-firstrun-title" class="ov-firstrun-title">Route your first request</h2>
        <p class="ov-firstrun-lede">
          This gateway has no traffic yet. Connect an upstream, mint a key, then send
          one request to confirm the whole path works.
        </p>
      </div>

      <ol class="ov-firstrun-steps">
        <li class="ov-firstrun-step" class:is-done={providerDone()}>
          {#if providerDone()}
          <span class="ov-firstrun-num is-done" aria-hidden="true">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="m5 12 5 5 9-10"/></svg>
          </span>
          {:else}
          <span class="ov-firstrun-num" aria-hidden="true">1</span>
          {/if}
          <div class="ov-firstrun-step-body">
            <h3 class="ov-firstrun-step-title">
              Add a provider
              {#if providerDone()}<span class="ui-badge ui-badge-ok ov-firstrun-done">Done</span>{/if}
            </h3>
            <p class="ov-firstrun-step-text">
              {#if providerDone()}A provider is connected. Review or edit it any time.
              {:else}Connect an upstream account with at least one enabled model.{/if}
            </p>
            <button type="button" class="ui-btn ui-btn-sm" class:ui-btn-primary={!providerDone()}
              class:ui-btn-secondary={providerDone()} onclick={() => dash.switchTab('providers')}>
              {providerDone() ? 'Manage providers' : 'Add a provider'}
            </button>
          </div>
        </li>
        <li class="ov-firstrun-step" class:is-done={keyDone()}>
          {#if keyDone()}
          <span class="ov-firstrun-num is-done" aria-hidden="true">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="m5 12 5 5 9-10"/></svg>
          </span>
          {:else}
          <span class="ov-firstrun-num" aria-hidden="true">2</span>
          {/if}
          <div class="ov-firstrun-step-body">
            <h3 class="ov-firstrun-step-title">
              Create an API key
              {#if keyDone()}<span class="ui-badge ui-badge-ok ov-firstrun-done">Done</span>{/if}
            </h3>
            <p class="ov-firstrun-step-text">
              {#if keyDone()}A key exists. Review or create another.
              {:else}Issue a secret for the client that will call the gateway.{/if}
            </p>
            <button type="button" class="ui-btn ui-btn-sm" class:ui-btn-primary={!keyDone()}
              class:ui-btn-secondary={keyDone()} onclick={() => dash.switchTab('apikeys')}>
              {keyDone() ? 'Manage API keys' : 'Create an API key'}
            </button>
          </div>
        </li>
        <li class="ov-firstrun-step">
          <span class="ov-firstrun-num" aria-hidden="true">3</span>
          <div class="ov-firstrun-step-body">
            <h3 class="ov-firstrun-step-title">Send a test request</h3>
            <p class="ov-firstrun-step-text">Run one prompt from the Playground and watch it land here.</p>
            <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={() => dash.switchTab('playground')}>
              Send a test request
            </button>
          </div>
        </li>
      </ol>

      <div class="ov-firstrun-endpoint">
        <div class="ov-firstrun-endpoint-id">
          <span class="ui-label-caps">Endpoint</span>
          <a class="ov-firstrun-url" href={endpointUrl()} target="_blank" rel="noopener" title="Open the chat completions endpoint">
            {ENDPOINT_PATH}
          </a>
        </div>
        <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={copyEndpoint}
          title="Copy the full endpoint URL to the clipboard">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="8" y="2" width="8" height="4" rx="1"/><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/>
          </svg>
          Copy endpoint
        </button>
      </div>
    </div>
  </section>
  {:else}

  <section class="ui-panel ov-kpi" aria-labelledby="ov-kpi-title" aria-busy={statsState.statsLoading}>
    <div class="ui-panel-head">
      <div>
        <h2 id="ov-kpi-title" class="ui-panel-title">Period summary</h2>
        <p class="ui-panel-sub">{#if periodRange()}{periodRange()}{:else}<span class="mono-t">usage_logs</span> · live updates{/if}</p>
      </div>
      <span class="ui-badge ui-badge-neutral">{periodLabel()}</span>
    </div>
    <div class="ui-panel-body ov-kpi-body">
      <div class="ov-kpi-primary">
        <span class="ui-label-caps">Requests</span>
        {#if statsState.statsLoading}
        <span class="skeleton ov-kpi-skel ov-kpi-skel-lg" aria-hidden="true"></span>
        {:else}
        <span class="ov-kpi-value">{number(statsState.periodStats.requests)}</span>
        {/if}
        <span class="ov-kpi-note">
          {#if statsState.statsLoading}Loading period stats
          {:else}{requestsNote()}{/if}
        </span>
      </div>
      <dl class="ov-kpi-metrics">
        <div class="ov-kpi-metric">
          <dt class="ui-label-caps">Error</dt>
          <dd class="ov-kpi-measure">
            {#if statsState.statsLoading}
            <span class="skeleton skeleton-line ov-kpi-skel" aria-hidden="true"></span>
            {:else}
            <span class="ov-kpi-num" class:is-danger={(statFailed() ?? 0) > 0}>{statFailed() ?? '-'}</span>
            {#if statFailed() != null}<span class="ov-kpi-unit">failed</span>{/if}
            {/if}
          </dd>
          <span class="ov-kpi-note">{errorNote()}</span>
        </div>
        <div class="ov-kpi-metric">
          <dt class="ui-label-caps">Latency p50</dt>
          <dd class="ov-kpi-measure">
            {#if statsState.statsLoading}
            <span class="skeleton skeleton-line ov-kpi-skel" aria-hidden="true"></span>
            {:else}
            <span class="ov-kpi-num">{statMs('latency_p50_ms')}</span>
            {#if typeof statsState.periodStats.latency_p50_ms === 'number'}<span class="ov-kpi-unit">ms</span>{/if}
            {/if}
          </dd>
          <span class="ov-kpi-note">median</span>
        </div>
        <div class="ov-kpi-metric">
          <dt class="ui-label-caps">Latency p95</dt>
          <dd class="ov-kpi-measure">
            {#if statsState.statsLoading}
            <span class="skeleton skeleton-line ov-kpi-skel" aria-hidden="true"></span>
            {:else}
            <span class="ov-kpi-num">{statMs('latency_p95_ms')}</span>
            {#if typeof statsState.periodStats.latency_p95_ms === 'number'}<span class="ov-kpi-unit">ms</span>{/if}
            {/if}
          </dd>
          <span class="ov-kpi-note">95th percentile</span>
        </div>
        <div class="ov-kpi-metric">
          <dt class="ui-label-caps">TTFT</dt>
          <dd class="ov-kpi-measure">
            {#if statsState.statsLoading}
            <span class="skeleton skeleton-line ov-kpi-skel" aria-hidden="true"></span>
            {:else}
            <span class="ov-kpi-num">{latestTtft() == null ? '-' : number(latestTtft())}</span>
            {#if latestTtft() != null}<span class="ov-kpi-unit">ms</span>{/if}
            {/if}
          </dd>
          <span class="ov-kpi-note">first byte · latest sample</span>
        </div>
        <div class="ov-kpi-metric">
          <dt class="ui-label-caps">Cost</dt>
          <dd class="ov-kpi-measure">
            {#if statsState.statsLoading}
            <span class="skeleton skeleton-line ov-kpi-skel" aria-hidden="true"></span>
            {:else}
            <span class="ov-kpi-num ov-kpi-cost" title={number(statsState.periodStats.cost_micro_usd) + ' micro-USD'}>{usdMicro(statsState.periodStats.cost_micro_usd)}</span>
            {/if}
          </dd>
          <span class="ov-kpi-note">USD · recorded usage</span>
        </div>
      </dl>
    </div>
    <div class="ui-panel-foot ov-kpi-foot">
      <span class="ui-toolbar-title">Token</span>
      <dl class="ov-token-row">
        <div>
          <dt class="ui-label-caps">Input</dt>
          <dd class="ov-token-num">{#if statsState.statsLoading}<span class="skeleton skeleton-line-sm" aria-hidden="true"></span>{:else}{number(statsState.periodStats.input_tokens)}<span class="ov-kpi-unit">tok</span>{/if}</dd>
        </div>
        <div>
          <dt class="ui-label-caps">Cache</dt>
          <dd class="ov-token-num" title="Prompt-cache tokens reported by the provider for this window (cache_read_input_tokens / prompt_cache_hit_tokens): part of Input, not gateway response cache">{#if statsState.statsLoading}<span class="skeleton skeleton-line-sm" aria-hidden="true"></span>{:else}{number(statsState.periodStats.cached_tokens)}<span class="ov-kpi-unit">tok</span>{/if}</dd>
        </div>
        <div>
          <dt class="ui-label-caps">Output</dt>
          <dd class="ov-token-num">{#if statsState.statsLoading}<span class="skeleton skeleton-line-sm" aria-hidden="true"></span>{:else}{number(statsState.periodStats.output_tokens)}<span class="ov-kpi-unit">tok</span>{/if}</dd>
        </div>
        <div>
          <dt class="ui-label-caps">Total</dt>
          <dd class="ov-token-num">{#if statsState.statsLoading}<span class="skeleton skeleton-line-sm" aria-hidden="true"></span>{:else}{number((statsState.periodStats.input_tokens ?? 0) + (statsState.periodStats.output_tokens ?? 0))}<span class="ov-kpi-unit">tok</span>{/if}</dd>
        </div>
      </dl>
    </div>
  </section>

  <section class="ui-panel atlas-plate ov-traffic-panel" aria-labelledby="ov-flow-title">
    <div class="ui-panel-head ov-traffic-head">
      <div>
        <h2 id="ov-flow-title" class="ui-panel-title">Traffic routes</h2>
        <p class="ui-panel-sub">Client → gateway → provider → model</p>
      </div>
      <span class="ui-status" class:ui-status-ok={statsState.activeUsers.length > 0} class:ui-status-idle={statsState.activeUsers.length === 0}>
        {statsState.activeUsers.length ? statsState.activeUsers.length + ' running' : 'Idle'}
      </span>
      <span class="sr-only" aria-live="polite" aria-atomic="true"
        >{statsState.activeUsers.length ? statsState.activeUsers.length + ' running requests' : 'No running requests'}</span>
    </div>
    <div class="atlas-field no-scrollbar" class:ov-flow-quiet={statsState.activeUsers.length === 0} bind:this={wrap}>
      {#if flowHasLegs()}
      <svg bind:this={svg} class="absolute inset-0 w-full h-full pointer-events-none z-0" aria-hidden="true">
        <g class="flow-leg flow-leg-client">
          <path d={flowPathJoin('client')} fill="none" stroke-width="1.6" stroke-linecap="round" class="flow-edge-base"/>
          <path d={flowPathJoin('client')} fill="none" stroke-width="2" stroke-linecap="round" class="flow-edge-comet"/>
        </g>
        <g class="flow-leg flow-leg-provider">
          <path d={flowPathJoin('provider')} fill="none" stroke-width="1.6" stroke-linecap="round" class="flow-edge-base"/>
          <path d={flowPathJoin('provider')} fill="none" stroke-width="2" stroke-linecap="round" class="flow-edge-comet"/>
        </g>
        <g class="flow-leg flow-leg-model">
          <path d={flowPathJoin('model')} fill="none" stroke-width="1.6" stroke-linecap="round" class="flow-edge-base"/>
          <path d={flowPathJoin('model')} fill="none" stroke-width="2" stroke-linecap="round" class="flow-edge-comet"/>
        </g>
      </svg>
      {/if}
      <div class="flow-rail" class:is-settling={flowState.flowSettling}>
        {#if flowUserNodes().length > 0}
        <div class="flow-col">
          <div class="flow-stack">
            {#each flowUserNodes() as u ('fu-' + u.client_name)}
            <div data-flow-id={'user-' + u.client_name}
              class="flow-node flow-node-client"
              title={flowNodeTitle('client', u)}>
              <span class="flow-node-ico" aria-hidden="true">
                <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="7" cy="12" r="4"/><path d="M11 12h10"/><path d="M17 12v3"/><path d="M20 12v4"/></svg>
              </span>
              <span class="flow-node-label">{u.client_name}</span>
              <span class="flow-node-count" aria-hidden="true">{u.count}</span>
            </div>
            {/each}
          </div>
        </div>
        {/if}
        {#if flowHasLegs()}
        <div class="flow-col flow-col-gateway">
          <div class="flow-stack">
            <div data-flow-id="gateway" class="flow-node flow-node-gateway" title={flowNodeTitle('gateway', null)}>
              <span class="flow-node-ico" aria-hidden="true">
                <svg width="16" height="16" viewBox="0 0 64 64" fill="none"><rect width="64" height="64" rx="16" fill="var(--accent)"/><path d="M32 13V44M32 35C25 35 18 30 18 18M32 35C39 35 46 30 46 18" stroke="var(--surface-1)" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"/><circle cx="32" cy="54.5" r="3.3" fill="var(--surface-1)"/></svg>
              </span>
              <span class="flow-node-label">raprouter</span>
              <span class="flow-node-count" aria-hidden="true">{statsState.activeUsers.length}</span>
            </div>
          </div>
        </div>
        {/if}
        {#if flowProviderNodes().length > 0}
        <div class="flow-col">
          <div class="flow-stack">
            {#each flowProviderNodes() as p ('fp-' + p.id)}
            <div data-flow-id={'prov-' + p.id}
              class="flow-node flow-node-provider"
              title={flowNodeTitle('provider', p)}>
              <span class="flow-node-ico" aria-hidden="true">
                <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="2" width="20" height="8" rx="1" ry="1"/><rect x="2" y="14" width="20" height="8" rx="1" ry="1"/><line x1="6" y1="6" x2="6.01" y2="6"/><line x1="6" y1="18" x2="6.01" y2="18"/></svg>
              </span>
              <span class="flow-node-label">{p.name}</span>
              <span class="flow-node-count" aria-hidden="true">{p.count}</span>
            </div>
            {/each}
          </div>
        </div>
        {/if}
        {#if flowModelNodes().length > 0}
        <div class="flow-col">
          <div class="flow-stack flow-stack-models">
            {#each flowModelNodes() as m ('fum-' + m.provider_id + '-' + m.model_id)}
            <div data-flow-id={'model-' + m.provider_id + ':' + m.model_id}
              class="flow-node flow-node-model"
              title={flowNodeTitle('model', m)}>
              <span class="flow-node-ico" aria-hidden="true">
                <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m7.5 4.27 9 5.15"/><path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z"/><path d="m3.3 7 8.7 5 8.7-5"/><path d="M12 22V12"/></svg>
              </span>
              <span class="flow-node-label">{m.label}</span>
              <span class="flow-node-count" aria-hidden="true">{m.count}</span>
            </div>
            {/each}
          </div>
        </div>
        {/if}
      </div>
      {#if statsState.activeUsers.length === 0}
      <div class="state-empty ov-flow-empty">
        <span class="state-empty-icon" aria-hidden="true">
          <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">
            <path d="M3 12h5l2-6 3 12 3-9 2 3h5"/>
          </svg>
        </span>
        <p class="state-empty-title">No running requests</p>
        <p class="state-empty-text">Send a request or configure a provider to see traffic here.</p>
      </div>
      {/if}
    </div>
  </section>

  <section class="ui-panel" aria-labelledby="ov-activity-title">
    <div class="ui-panel-head">
      <div>
        <h2 id="ov-activity-title" class="ui-panel-title">Recent requests</h2>
        <p class="ui-panel-sub">Newest first · last 5 events</p>
      </div>
      <span class="ui-badge ui-badge-neutral">{statsState.recentUsages.length} events</span>
    </div>
    <div class="ui-table-wrap ov-usage-wrap">
      <table class="ui-table ov-usage-table" aria-busy={statsState.statsLoading}>
        <thead>
          <tr>
            <th scope="col">Timestamp</th>
            <th scope="col">User</th>
            <th scope="col" class="hidden md:table-cell">IP</th>
            <th scope="col" class="hidden lg:table-cell">Secret</th>
            <th scope="col">Provider</th>
            <th scope="col">Model</th>
            <th scope="col" class="hidden md:table-cell">Connection</th>
            <th scope="col" class="num">Input</th>
            <th scope="col" class="hidden lg:table-cell num">Cache</th>
            <th scope="col" class="num">Output</th>
            <th scope="col" class="hidden md:table-cell num">Total</th>
            <th scope="col" class="num">Cost</th>
            <th scope="col" class="hidden xl:table-cell">Tag</th>
            <th scope="col" class="hidden xl:table-cell num">Reasoning</th>
            <th scope="col">Status</th>
            <th scope="col" class="hidden lg:table-cell num">TTFT</th>
          </tr>
        </thead>
        <tbody>
          {#if statsState.recentUsages.length}
          {#each statsState.recentUsages as u ('ru-' + u.id)}
          <tr>
            <td class="cell-mono ov-cell-when" data-label="Timestamp">{dateTime(u.timestamp)}</td>
            <td class="text-xs" data-label="User">{u.client_name || 'anonymous'}</td>
            <td class="cell-mono hidden md:table-cell" data-label="IP">{u.user_ip || '-'}</td>
            <td class="cell-mono hidden lg:table-cell" data-label="Secret">{u.key_masked || '-'}</td>
            <td class="text-xs text-fg-muted" data-label="Provider">{u.provider_name || '-'}</td>
            <td class="font-mono text-xs text-fg/80 ov-cell-model" data-label="Model"
              title={u.model_actual && u.model_actual !== u.model_requested ? 'requested: ' + u.model_requested : undefined}>{modelDisplayName(u.model_actual || u.model_requested, u.provider_name ?? undefined)}</td>
            <td class="text-xs hidden md:table-cell" data-label="Connection" title={u.connection ? 'Via ' + u.connection : 'Direct'}>{connName(u.connection)}</td>
            <td class="is-num text-xs text-fg/80" data-label="Input">{number(u.prompt_tokens)}</td>
            <td class="is-num cell-mono hidden lg:table-cell" data-label="Cache">{number(u.cached_tokens)}</td>
            <td class="is-num text-xs text-fg/80" data-label="Output">{number(u.completion_tokens)}</td>
            <td class="is-num text-xs text-fg/80 hidden md:table-cell" data-label="Total">{number(usageTokens(u as unknown as UsageLike))}</td>
            <td class="is-num text-xs text-fg/80" data-label="Cost" title={String(u.cost_micro_usd ?? 0) + ' micro-USD'}>{usdMicro(u.cost_micro_usd ?? 0)}</td>
            <td class="cell-mono hidden xl:table-cell ov-card-show" data-label="Tag">{u.tag || '-'}</td>
            <td class="is-num cell-mono hidden xl:table-cell ov-card-show" data-label="Reasoning">{number(u.reasoning_tokens ?? 0)}</td>
            <td class="ov-cell-status" data-label="Status">
              <span class={`ui-status ui-status-${statusTone(sc(u as unknown as UsageLike))}`} title={em(u as unknown as UsageLike)}>{sc(u as unknown as UsageLike) + (sc(u as unknown as UsageLike) < 400 ? ' OK' : ' Failed')}</span>
            </td>
            <td class="is-num cell-mono hidden lg:table-cell ov-card-show" data-label="TTFT">{ttft(u.ttft_ms)}</td>
          </tr>
          {/each}
          {:else if statsState.statsLoading}
          {#each ['satu', 'dua', 'tiga'] as key (key)}
          <tr class="ov-skeleton-row">
            <td colspan="16"><span class="skeleton skeleton-line" aria-hidden="true"></span></td>
          </tr>
          {/each}
          {:else}
          <tr class="ov-empty-row">
            <td colspan="16">
              <div class="state-empty">
                <span class="state-empty-icon" aria-hidden="true">
                  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">
                    <path d="M3 12h5l2-6 3 12 3-9 2 3h5"/>
                  </svg>
                </span>
                <p class="state-empty-title">No requests recorded yet</p>
                <p class="state-empty-text">Send your first request to the <span class="mono-t">/v1/chat/completions</span> endpoint to see events here.</p>
              </div>
            </td>
          </tr>
          {/if}
        </tbody>
      </table>
    </div>
  </section>
  {/if}
</div>
