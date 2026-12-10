// Shared domain shapes for the gateway API. Field names mirror the backend JSON.

export interface Provider {
  id: string | number;
  name: string;
  provider_type: string;
  api_key?: string;
  base_url?: string;
  is_active: boolean;
  is_valid?: boolean | null;
  system_prompt?: string;
  response_footer?: string;
  rpm?: number | null;
  timeout_secs?: number | null;
  custom_headers?: { name: string; value: string }[];
  created_at?: string;
}

export interface ProviderModel {
  model_id: string;
  alias?: string;
  display_name?: string;
  enabled?: boolean;
  is_valid?: boolean;
  modality?: string;
  latency_ms?: number | null;
  error?: string;
  [k: string]: unknown;
}

export interface BreakerState {
  state: 'open' | 'half_open' | 'closed';
  remaining_secs?: number | null;
}

export interface ApiKey {
  id: string | number;
  name?: string;
  masked?: string;
  role?: string;
  is_active?: boolean;
  limited?: boolean;
  api_key?: string;
  key_prefix?: string | null;
  expires?: string | null;
  status?: string;
  secret_class?: string;
  providers?: (string | number)[];
  models?: string[];
  usage?: {
    requests?: number;
    tokens?: number;
    last_used_at?: string | null;
    failed?: number;
    input_tokens?: number;
    output_tokens?: number;
    cached_tokens?: number;
    avg_latency_ms?: number;
    last_client_ip?: string | null;
    last_client_region?: string | null;
  };
  created_at?: string;
}

export interface ProxyRow {
  id: string | number;
  name?: string;
  kind?: 'proxy' | 'relay';
  target?: string;
  url?: string;
  is_active?: boolean;
  is_valid?: boolean;
  connection?: string;
  error_message?: string | null;
  exit_ip?: string | null;
  exit_country?: string | null;
  latency_ms?: number | null;
  created_at?: string;
  [k: string]: unknown;
}

export interface UsageRow {
  id: string | number;
  timestamp: string;
  client_name?: string;
  user_ip?: string | null;
  key_masked?: string | null;
  provider_name?: string | null;
  model_actual?: string | null;
  model_requested?: string | null;
  connection?: string | null;
  prompt_tokens?: number;
  completion_tokens?: number;
  cached_tokens?: number;
  reasoning_tokens?: number;
  cost_micro_usd?: number;
  tag?: string | null;
  success?: boolean;
  latency_ms?: number | null;
  ttft_ms?: number | null;
  status?: string;
}

export interface PeriodStats {
  requests: number;
  input_tokens: number;
  output_tokens: number;
  cached_tokens: number;
  cost_micro_usd: number;
  avg_latency_ms: number;
  success: number;
  latency_p50_ms?: number;
  latency_p95_ms?: number;
  failed?: number;
  aborted?: number;
}

export interface ActiveUser {
  client_name: string;
  count: number;
}

export interface SessionRow {
  id: string | number;
  title?: string;
  model?: string;
  updated_at?: string;
  message_count?: number;
  messages?: unknown[];
}

export interface ChatMessage {
  id: string | number;
  role: 'user' | 'assistant' | 'system' | 'tool';
  content?: string;
  model?: string;
  reasoning?: string;
  error?: string;
  created_at?: string;
  [k: string]: unknown;
}
