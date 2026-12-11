-- Rap Router SQLite schema. Applied idempotently at boot (db::init_db).

CREATE TABLE IF NOT EXISTS providers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    type TEXT NOT NULL,
    api_key TEXT NOT NULL,
    base_url TEXT,
    priority_weight INTEGER DEFAULT 1,
    is_active BOOLEAN DEFAULT 1,
    is_valid BOOLEAN,
    validated_at DATETIME,
    proxy_id TEXT,
    proxy_pool_id TEXT,
    system_prompt TEXT,
    rpm INTEGER,
    timeout_secs INTEGER,
    custom_headers TEXT,
    response_footer TEXT,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS proxies (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    url TEXT NOT NULL,
    is_active BOOLEAN DEFAULT 1,
    is_valid BOOLEAN,
    validated_at DATETIME,
    exit_ip TEXT,
    exit_country TEXT,
    latency_ms INTEGER,
    error_message TEXT,
    kind TEXT NOT NULL DEFAULT 'forward',
    relay_token_sealed TEXT,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS provider_api_keys (
    id TEXT PRIMARY KEY,
    provider_id TEXT NOT NULL,
    api_key TEXT NOT NULL,
    label TEXT,
    last_used_at INTEGER,
    is_active INTEGER NOT NULL DEFAULT 1,
    UNIQUE(provider_id, api_key)
);

CREATE TABLE IF NOT EXISTS provider_models (
    id TEXT PRIMARY KEY,
    provider_id TEXT NOT NULL,
    model_id TEXT NOT NULL,
    display_name TEXT,
    is_valid BOOLEAN,
    latency_ms INTEGER,
    error_message TEXT,
    tested_at DATETIME,
    fetched_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    context_length INTEGER,
    max_input INTEGER,
    max_output INTEGER,
    alias TEXT,
    clone_of TEXT,
    upstream_echo TEXT,
    system_prompt TEXT,
    enabled BOOLEAN NOT NULL DEFAULT 1,
    response_footer TEXT,
    modality TEXT,
    source TEXT NOT NULL DEFAULT 'fetch',
    FOREIGN KEY(provider_id) REFERENCES providers(id) ON DELETE CASCADE,
    UNIQUE(provider_id, model_id)
);

CREATE TABLE IF NOT EXISTS oauth_connections (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    name TEXT NOT NULL,
    email TEXT,
    project_id TEXT,
    access_token TEXT NOT NULL,
    refresh_token TEXT,
    id_token TEXT,
    expires_at DATETIME,
    tokens_json TEXT NOT NULL DEFAULT '{}',
    is_active BOOLEAN DEFAULT 1,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    refreshed_at DATETIME,
    response_footer TEXT
);

CREATE TABLE IF NOT EXISTS oauth_pending (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    device_code TEXT NOT NULL,
    user_code TEXT,
    verification_url TEXT,
    state TEXT,
    status TEXT NOT NULL DEFAULT 'pending',
    tokens_json TEXT,
    error_message TEXT,
    session_hash TEXT,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS oauth_models (
    id TEXT PRIMARY KEY,
    connection_id TEXT NOT NULL,
    model_id TEXT NOT NULL,
    display_name TEXT,
    fetched_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    is_valid BOOLEAN,
    latency_ms INTEGER,
    error_message TEXT,
    tested_at DATETIME,
    alias TEXT,
    system_prompt TEXT,
    enabled BOOLEAN NOT NULL DEFAULT 1,
    response_footer TEXT,
    modality TEXT,
    UNIQUE(connection_id, model_id),
    FOREIGN KEY(connection_id) REFERENCES oauth_connections(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS api_keys (
    id TEXT PRIMARY KEY,
    key_hash TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    is_active BOOLEAN DEFAULT 1,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    daily_quota INTEGER,
    expires_at DATETIME,
    token_limit INTEGER,
    rpm INTEGER,
    concurrency INTEGER,
    key_prefix TEXT,
    key_sealed TEXT,
    response_footer TEXT,
    last_used_at DATETIME
);

CREATE TABLE IF NOT EXISTS api_key_providers (
    key_id TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    PRIMARY KEY (key_id, provider_id),
    FOREIGN KEY(key_id) REFERENCES api_keys(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS api_key_models (
    key_id TEXT NOT NULL,
    model_id TEXT NOT NULL,
    PRIMARY KEY (key_id, model_id),
    FOREIGN KEY(key_id) REFERENCES api_keys(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS gateway_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS dashboard_sessions (
    id TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    last_seen_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    expires_at DATETIME NOT NULL,
    revoked_at DATETIME,
    ip TEXT,
    user_agent TEXT,
    role TEXT NOT NULL DEFAULT 'admin',
    key_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_dashboard_sessions_hash ON dashboard_sessions(token_hash);
CREATE INDEX IF NOT EXISTS idx_dashboard_sessions_expires ON dashboard_sessions(expires_at);

CREATE TABLE IF NOT EXISTS api_key_catalog_overrides (
    id TEXT PRIMARY KEY,
    key_id TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    model_id TEXT NOT NULL,
    alias TEXT,
    system_prompt TEXT,
    response_footer TEXT,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(key_id, provider_id, model_id)
);

CREATE TABLE IF NOT EXISTS usage_logs (
    id TEXT PRIMARY KEY,
    timestamp DATETIME DEFAULT CURRENT_TIMESTAMP,
    model_requested TEXT,
    model_actual TEXT,
    provider_name TEXT,
    provider_id TEXT,
    prompt_tokens INTEGER DEFAULT 0,
    completion_tokens INTEGER DEFAULT 0,
    cached_tokens INTEGER DEFAULT 0,
    latency_ms INTEGER DEFAULT 0,
    ttft_ms INTEGER,
    status_code INTEGER DEFAULT 200,
    error_message TEXT,
    client_name TEXT,
    key_id TEXT,
    client_ip TEXT,
    user_ip TEXT,
    connection TEXT,
    is_stream INTEGER DEFAULT 0,
    client_region TEXT,
    reasoning_tokens INTEGER NOT NULL DEFAULT 0,
    cost_micro_usd INTEGER NOT NULL DEFAULT 0,
    usage_estimated INTEGER NOT NULL DEFAULT 0,
    tag TEXT,
    attempts TEXT
);
CREATE INDEX IF NOT EXISTS idx_usage_logs_tag ON usage_logs(tag);

CREATE TABLE IF NOT EXISTS response_cache (
    key TEXT PRIMARY KEY,
    model TEXT NOT NULL,
    response_json TEXT NOT NULL,
    prompt_tokens INTEGER NOT NULL,
    completion_tokens INTEGER NOT NULL,
    cached_tokens INTEGER NOT NULL DEFAULT 0,
    response_kind TEXT NOT NULL DEFAULT 'json',
    last_used_at DATETIME,
    hit_count INTEGER NOT NULL DEFAULT 0,
    model_actual TEXT,
    key_id TEXT,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    expires_at DATETIME
);

CREATE TABLE IF NOT EXISTS playground_sessions (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL DEFAULT '',
    model TEXT NOT NULL DEFAULT '',
    system_prompt TEXT NOT NULL DEFAULT '',
    temperature REAL,
    top_p REAL,
    max_tokens INTEGER,
    project_id TEXT REFERENCES playground_projects(id) ON DELETE SET NULL,
    folder_id TEXT REFERENCES playground_folders(id) ON DELETE SET NULL,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    key_id TEXT
);

CREATE TABLE IF NOT EXISTS playground_projects (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL DEFAULT '',
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    key_id TEXT
);

CREATE TABLE IF NOT EXISTS playground_folders (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL DEFAULT '',
    project_id TEXT REFERENCES playground_projects(id) ON DELETE CASCADE,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    key_id TEXT
);

CREATE TABLE IF NOT EXISTS playground_messages (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES playground_sessions(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL DEFAULT '',
    reasoning TEXT NOT NULL DEFAULT '',
    model TEXT,
    usage_json TEXT,
    latency_ms INTEGER,
    error TEXT,
    attachments TEXT,
    tool_calls TEXT,
    tool_call_id TEXT,
    finish_reason TEXT,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS playground_attachments (
    id TEXT PRIMARY KEY,
    session_id TEXT REFERENCES playground_sessions(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    mime TEXT NOT NULL DEFAULT 'application/octet-stream',
    bytes INTEGER NOT NULL DEFAULT 0,
    kind TEXT NOT NULL DEFAULT 'binary',
    text_content TEXT NOT NULL DEFAULT '',
    stored_path TEXT NOT NULL,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS idx_usage_logs_key_id ON usage_logs(key_id);
CREATE INDEX IF NOT EXISTS idx_usage_logs_key_timestamp ON usage_logs(key_id, timestamp);
CREATE INDEX IF NOT EXISTS idx_usage_logs_timestamp ON usage_logs(timestamp);
CREATE INDEX IF NOT EXISTS idx_usage_logs_timestamp_id ON usage_logs(timestamp, id);
CREATE INDEX IF NOT EXISTS idx_usage_logs_client_ip ON usage_logs(client_ip);

CREATE INDEX IF NOT EXISTS idx_providers_proxy_id ON providers(proxy_id);

CREATE INDEX IF NOT EXISTS idx_provider_api_keys_provider ON provider_api_keys(provider_id);

CREATE INDEX IF NOT EXISTS idx_oauth_connections_expires_at ON oauth_connections(expires_at);

CREATE INDEX IF NOT EXISTS idx_response_cache_created_at ON response_cache(created_at);
CREATE INDEX IF NOT EXISTS idx_response_cache_key_id ON response_cache(key_id);

CREATE INDEX IF NOT EXISTS idx_playground_messages_session
    ON playground_messages(session_id, id);
CREATE INDEX IF NOT EXISTS idx_playground_attachments_session
    ON playground_attachments(session_id);

CREATE TABLE IF NOT EXISTS usage_daily (
    day TEXT NOT NULL,
    key_id TEXT NOT NULL DEFAULT '',
    provider_name TEXT NOT NULL DEFAULT '',
    model TEXT NOT NULL DEFAULT '',
    requests INTEGER NOT NULL DEFAULT 0,
    prompt_tokens INTEGER NOT NULL DEFAULT 0,
    completion_tokens INTEGER NOT NULL DEFAULT 0,
    cached_tokens INTEGER NOT NULL DEFAULT 0,
    cost_micro_usd INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, key_id, provider_name, model)
);
CREATE INDEX IF NOT EXISTS idx_usage_daily_day ON usage_daily(day);

CREATE TABLE IF NOT EXISTS audit_logs (
    id TEXT PRIMARY KEY,
    ts DATETIME NOT NULL,
    severity TEXT NOT NULL,
    category TEXT NOT NULL,
    action TEXT NOT NULL,
    outcome TEXT NOT NULL,
    message TEXT NOT NULL,
    reason TEXT,
    key_name TEXT,
    client_ip TEXT,
    client_region TEXT,
    method TEXT,
    path TEXT,
    details_json TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX IF NOT EXISTS idx_audit_logs_ts ON audit_logs(ts);

CREATE TABLE IF NOT EXISTS proxy_pools (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    strategy TEXT NOT NULL DEFAULT 'round_robin',
    is_active BOOLEAN DEFAULT 1,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS proxy_pool_members (
    id TEXT PRIMARY KEY,
    pool_id TEXT NOT NULL,
    proxy_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    FOREIGN KEY(pool_id) REFERENCES proxy_pools(id) ON DELETE CASCADE,
    FOREIGN KEY(proxy_id) REFERENCES proxies(id) ON DELETE CASCADE,
    UNIQUE(pool_id, position)
);

CREATE INDEX IF NOT EXISTS idx_providers_proxy_pool_id ON providers(proxy_pool_id);

CREATE TABLE IF NOT EXISTS prompt_library (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    content TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX IF NOT EXISTS idx_prompt_library_enabled ON prompt_library(enabled, id);


CREATE TABLE IF NOT EXISTS breaker_state (
    provider_id TEXT PRIMARY KEY,
    open_until INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sync_targets (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    url TEXT NOT NULL,
    enabled BOOLEAN NOT NULL DEFAULT 1,
    last_sync_at DATETIME,
    last_status TEXT,
    last_error TEXT,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);


CREATE TABLE IF NOT EXISTS model_prices (
    id TEXT PRIMARY KEY,
    provider_id TEXT NOT NULL,
    model_id TEXT NOT NULL,
    input_micro_per_mtok INTEGER NOT NULL DEFAULT 0,
    output_micro_per_mtok INTEGER NOT NULL DEFAULT 0,
    cached_input_micro_per_mtok INTEGER,
    reasoning_micro_per_mtok INTEGER,
    effective_from DATETIME NOT NULL,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(provider_id, model_id, effective_from)
);
CREATE INDEX IF NOT EXISTS idx_model_prices_lookup
    ON model_prices(provider_id, model_id, effective_from);

CREATE TABLE IF NOT EXISTS notifications (
    id TEXT PRIMARY KEY,
    ts DATETIME NOT NULL,
    kind TEXT NOT NULL,
    severity TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    link TEXT,
    meta_json TEXT NOT NULL DEFAULT '{}',
    read_at DATETIME
);
CREATE INDEX IF NOT EXISTS idx_notifications_ts ON notifications(ts);
CREATE INDEX IF NOT EXISTS idx_notifications_unread ON notifications(read_at, ts);

CREATE TABLE IF NOT EXISTS server_runs (
    id TEXT PRIMARY KEY,
    started_at DATETIME NOT NULL,
    last_seen_at DATETIME NOT NULL,
    stopped_at DATETIME
);
