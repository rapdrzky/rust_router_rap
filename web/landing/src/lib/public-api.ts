export type PageId = 'home' | 'bansos' | 'status' | 'logs';

export interface UptimeDay {
  day: string;
  up_secs: number;
  down_secs: number;
  unknown_secs: number;
}

export interface UptimeHour {
  hour: string;
  up_secs: number;
  down_secs: number;
  unknown_secs: number;
}

export interface UptimeIncident {
  from: string;
  to: string;
  secs: number;
}

export interface ServerResources {
  cpu_percent: number;
  mem_used_bytes: number;
  mem_total_bytes: number;
  cpu_cores: number;
}

export interface PublicStatus {
  status: 'operational' | 'degraded';
  uptime_secs: number;
  started_at: string | null;
  db_ok: boolean;
  db_latency_ms: number;
  server_latency_ms: number;
  providers_configured: number;
  resources: ServerResources | null;
  /** First day with recorded run history, `YYYY-MM-DD`; null when there is none. */
  history_start: string | null;
  days: UptimeDay[];
  hours: UptimeHour[];
  incidents: UptimeIncident[];
}

export interface PublicLogAttempt {
  provider: string;
  outcome: 'ok' | 'retryable' | 'error';
  status: number | null;
}

export interface PublicLog {
  timestamp: string;
  provider_name: string | null;
  model: string;
  /** Name the provider answered with, only when it differs from `model`. */
  model_actual: string | null;
  status_code: number;
  latency_ms: number;
  ttft_ms: number | null;
  prompt_tokens: number;
  completion_tokens: number;
  cached_tokens: number;
  /** Provider chain in call order; empty when no fallback was involved. */
  attempts: PublicLogAttempt[];
}

export interface BansosLimits {
  rpm: number | null;
  daily_quota: number | null;
  concurrency: number | null;
  token_limit: number | null;
  expires_at: string | null;
}

export interface Bansos {
  available: boolean;
  reason?: string;
  active_keys?: number;
  key?: string;
  limits?: BansosLimits;
  usage?: { requests_today: number; tokens_today: number };
}

export interface LogsResult {
  data: PublicLog[];
  total: number;
  limit: number;
  offset: number;
  has_more: boolean;
}

async function getJson<T>(url: string, signal?: AbortSignal): Promise<T> {
  const res = await fetch(url, { signal, headers: { accept: 'application/json' } });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return (await res.json()) as T;
}

export async function fetchStatus(signal?: AbortSignal): Promise<PublicStatus> {
  const body = await getJson<{ data: PublicStatus }>('/api/public/status', signal);
  return body.data;
}

export async function fetchBansos(signal?: AbortSignal): Promise<Bansos> {
  const body = await getJson<{ data: Bansos }>('/api/public/bansos', signal);
  return body.data;
}

export async function fetchLogs(
  params: {
    limit: number;
    offset: number;
    period: string;
    status: string;
  },
  signal?: AbortSignal,
): Promise<LogsResult> {
  const query = new URLSearchParams({
    limit: String(params.limit),
    offset: String(params.offset),
    period: params.period,
    status: params.status,
  });
  return getJson<LogsResult>(`/api/public/logs?${query}`, signal);
}

const numberFmt = new Intl.NumberFormat('id-ID');

export function fmtNumber(value: number): string {
  return numberFmt.format(value);
}

export function fmtUptime(seconds: number): string {
  const days = Math.floor(seconds / 86_400);
  const hours = Math.floor((seconds % 86_400) / 3_600);
  const minutes = Math.floor((seconds % 3_600) / 60);
  if (days > 0) return `${days}d ${hours}h`;
  if (hours > 0) return `${hours}h ${minutes}m`;
  return `${minutes}m`;
}

export function fmtBytes(bytes: number): string {
  const gib = bytes / 1024 ** 3;
  if (gib >= 1) return `${gib.toFixed(1)} GB`;
  return `${Math.round(bytes / 1024 ** 2)} MB`;
}

export function fmtDuration(ms: number): string {
  if (ms < 1_000) return `${Math.round(ms)} ms`;
  const secs = Math.round(ms / 100) / 10;
  if (secs < 60) return `${secs} sec`;
  return `${Math.round(ms / 6_000) / 10} min`;
}

export function fmtClock(timestamp: string): string {
  return timestamp.length >= 19 ? timestamp.slice(11, 19) : timestamp;
}

export function fmtDate(timestamp: string): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})/.exec(timestamp);
  return match ? `${match[3]}-${match[2]}-${match[1]}` : timestamp;
}
