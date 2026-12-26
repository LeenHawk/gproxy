-- The columns of v4.4 that are read, for older databases that lack some of them.
CREATE TABLE latest.api_keys (
    id varchar NOT NULL,
    user_id varchar NOT NULL,
    organization_id varchar,
    team_id varchar,
    name varchar NOT NULL,
    kind varchar(16) NOT NULL DEFAULT 'user',
    key_hash varchar NOT NULL,
    prefix varchar NOT NULL,
    secret varbinary_blob,
    expires_at_ms INTEGER,
    enabled boolean NOT NULL DEFAULT TRUE,
    management boolean NOT NULL DEFAULT FALSE
);
CREATE TABLE latest.connection_profiles (
    id varchar NOT NULL,
    name varchar NOT NULL,
    backend varchar(16) NOT NULL DEFAULT 'reqwest',
    emulation json_text,
    gzip boolean NOT NULL DEFAULT FALSE,
    brotli boolean NOT NULL DEFAULT FALSE,
    deflate boolean NOT NULL DEFAULT FALSE,
    zstd boolean NOT NULL DEFAULT FALSE,
    redirect_max_hops INTEGER NOT NULL DEFAULT 0,
    retry varchar(16) NOT NULL DEFAULT 'never',
    connect_timeout_ms INTEGER NOT NULL DEFAULT 30000,
    pool_idle_timeout_ms INTEGER NOT NULL DEFAULT 90000,
    pool_max_idle_per_host INTEGER NOT NULL DEFAULT 32,
    created_at_ms INTEGER NOT NULL
);
CREATE TABLE latest.credential_cycles (
    credential_id varchar NOT NULL,
    closed_at_ms INTEGER,
    id varchar NOT NULL,
    open_key varchar,
    window_id varchar NOT NULL,
    dimension_id varchar,
    scope json_text NOT NULL,
    starts_at_ms INTEGER NOT NULL,
    ends_at_ms INTEGER,
    boundary varchar(16) NOT NULL,
    opened_by varchar(16) NOT NULL,
    cost_usd INTEGER NOT NULL,
    sample_used_percent INTEGER,
    sample_used INTEGER,
    sample_limit INTEGER,
    sample_cost_usd INTEGER,
    sample_at_ms INTEGER
);
CREATE TABLE latest.credentials (
    id varchar NOT NULL,
    provider_id varchar NOT NULL,
    organization_id varchar,
    team_id varchar,
    user_id varchar,
    label varchar,
    auth_kind varchar NOT NULL,
    secret varbinary_blob NOT NULL,
    version INTEGER NOT NULL DEFAULT 0,
    connection_profile_id varchar,
    proxy json_text,
    metadata json_text NOT NULL,
    expires_at_ms INTEGER,
    status varchar(16) NOT NULL DEFAULT 'active',
    status_reason varchar,
    enabled boolean NOT NULL DEFAULT TRUE
);
CREATE TABLE latest.file_objects (
    id varchar NOT NULL,
    storage_name varchar NOT NULL,
    object_key TEXT NOT NULL,
    filename varchar,
    mime varchar,
    size_bytes INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER
);
CREATE TABLE latest.mcp_scopes (
    id varchar NOT NULL,
    user_id varchar,
    api_key_id varchar,
    scope varchar NOT NULL,
    action varchar NOT NULL,
    priority INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE latest.mcp_tool_natures (
    id varchar NOT NULL,
    provider_id varchar NOT NULL,
    tool varchar NOT NULL,
    nature varchar NOT NULL
);
CREATE TABLE latest.models (
    id varchar NOT NULL,
    name varchar NOT NULL,
    metadata json_text NOT NULL,
    vocabulary_file_id varchar
);
CREATE TABLE latest.oauth_clients (
    id varchar NOT NULL,
    name varchar NOT NULL,
    redirect_uris json_text NOT NULL,
    enabled boolean NOT NULL DEFAULT TRUE,
    deleted_at_ms INTEGER
);
CREATE TABLE latest.operation_endpoints (
    id varchar NOT NULL,
    provider_id varchar NOT NULL,
    operation varchar(64) NOT NULL,
    dialect varchar(64) NOT NULL,
    transport varchar(16) NOT NULL DEFAULT 'http',
    url TEXT NOT NULL,
    enabled boolean NOT NULL DEFAULT TRUE
);
CREATE TABLE latest.operation_rules (
    id varchar NOT NULL,
    provider_id varchar NOT NULL,
    operation varchar NOT NULL,
    action varchar NOT NULL,
    target json_text
);
CREATE TABLE latest.organization_members (
    organization_id varchar NOT NULL,
    user_id varchar NOT NULL,
    role varchar(16) NOT NULL DEFAULT 'member'
);
CREATE TABLE latest.organizations (
    id varchar NOT NULL,
    name varchar NOT NULL,
    oauth_client_allowlist json_text,
    created_at_ms INTEGER NOT NULL
);
CREATE TABLE latest.permissions (
    id varchar NOT NULL,
    user_id varchar,
    api_key_id varchar,
    provider_id varchar,
    model_pattern varchar NOT NULL,
    operation varchar,
    action varchar NOT NULL,
    priority INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE latest.price_rates (
    id varchar NOT NULL,
    price_rule_id varchar NOT NULL,
    metric varchar NOT NULL,
    unit varchar(16) NOT NULL,
    unit_quantity INTEGER NOT NULL,
    value INTEGER NOT NULL,
    conditions json_text,
    priority INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE latest.price_rules (
    id varchar NOT NULL,
    provider_id varchar,
    model_pattern varchar NOT NULL,
    operation varchar,
    priority INTEGER NOT NULL DEFAULT 0,
    currency varchar NOT NULL,
    enabled boolean NOT NULL DEFAULT TRUE
);
CREATE TABLE latest.price_tiers (
    id varchar NOT NULL,
    price_rule_id varchar NOT NULL,
    service_tier varchar,
    min_prompt_tokens INTEGER NOT NULL DEFAULT 0,
    priority INTEGER NOT NULL DEFAULT 0,
    multiplier INTEGER,
    input_per_million INTEGER,
    output_per_million INTEGER,
    cache_read_per_million INTEGER,
    cache_creation_per_million json_text,
    cache_creation_5m_per_million INTEGER,
    cache_creation_30m_per_million INTEGER,
    cache_creation_1h_per_million INTEGER,
    reasoning_per_million INTEGER,
    image_input_per_million INTEGER,
    image_output_per_million INTEGER,
    audio_input_per_million INTEGER,
    cached_audio_input_per_million INTEGER,
    audio_output_per_million INTEGER,
    video_input_per_million INTEGER,
    video_per_million INTEGER
);
CREATE TABLE latest.provider_models (
    id varchar NOT NULL,
    provider_id varchar NOT NULL,
    upstream_name varchar NOT NULL,
    model_id varchar,
    metadata json_text NOT NULL,
    enabled boolean NOT NULL DEFAULT TRUE
);
CREATE TABLE latest.provider_rewrite_rule_sets (
    id varchar NOT NULL,
    provider_id varchar NOT NULL,
    rule_set_id varchar NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0,
    enabled boolean NOT NULL DEFAULT TRUE,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE latest.providers (
    id varchar NOT NULL,
    name varchar NOT NULL,
    display_name varchar,
    channel varchar NOT NULL,
    base_url TEXT,
    connection_profile_id varchar,
    request_timeout_ms INTEGER,
    stream_idle_timeout_ms INTEGER,
    proxy json_text,
    config json_text NOT NULL,
    enabled boolean NOT NULL DEFAULT TRUE,
    created_at_ms INTEGER NOT NULL
);
CREATE TABLE latest.quota_windows (
    id varchar NOT NULL,
    quota_id varchar NOT NULL,
    starts_at_ms INTEGER NOT NULL,
    ends_at_ms INTEGER,
    used INTEGER NOT NULL,
    quota_snapshot json_text NOT NULL
);
CREATE TABLE latest.quotas (
    id varchar NOT NULL,
    owner_kind varchar NOT NULL,
    owner_id varchar NOT NULL,
    window_key varchar NOT NULL,
    metric varchar NOT NULL,
    unit varchar NOT NULL,
    limit_value INTEGER NOT NULL,
    period varchar NOT NULL,
    period_seconds INTEGER,
    anchor_at_ms INTEGER,
    model_pattern varchar,
    enabled boolean NOT NULL DEFAULT TRUE
);
CREATE TABLE latest.rate_limits (
    id varchar NOT NULL,
    user_id varchar,
    api_key_id varchar,
    metric varchar NOT NULL,
    limit_value INTEGER NOT NULL,
    period_seconds INTEGER NOT NULL,
    model_pattern varchar,
    scope varchar NOT NULL DEFAULT 'shared',
    enabled boolean NOT NULL DEFAULT TRUE
);
CREATE TABLE latest.rewrite_rule_sets (
    id varchar NOT NULL,
    name varchar NOT NULL,
    description TEXT,
    enabled boolean NOT NULL DEFAULT TRUE,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE latest.rewrite_rules (
    id varchar NOT NULL,
    rule_set_id varchar NOT NULL,
    phase varchar NOT NULL DEFAULT 'request',
    action varchar NOT NULL DEFAULT 'replace',
    target varchar(16) NOT NULL DEFAULT 'body',
    target_name varchar,
    paths json_text,
    pattern TEXT NOT NULL,
    replacement TEXT NOT NULL,
    filter_operation_keys json_text,
    filter_model_pattern TEXT,
    filter_header_pattern TEXT,
    filter_event_pattern TEXT,
    filter_body json_text,
    filter_header json_text,
    sort_order INTEGER NOT NULL DEFAULT 0,
    enabled boolean NOT NULL DEFAULT TRUE,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE latest.route_members (
    id varchar NOT NULL,
    route_id varchar NOT NULL,
    provider_id varchar NOT NULL,
    upstream_model varchar NOT NULL,
    tier INTEGER NOT NULL DEFAULT 0,
    weight INTEGER NOT NULL DEFAULT 100,
    enabled boolean NOT NULL DEFAULT TRUE
);
CREATE TABLE latest.routes (
    id varchar NOT NULL,
    name varchar NOT NULL,
    strategy varchar(16) NOT NULL DEFAULT 'round_robin',
    session_affinity boolean NOT NULL DEFAULT FALSE,
    max_attempts INTEGER NOT NULL DEFAULT 6,
    enabled boolean NOT NULL DEFAULT TRUE
);
CREATE TABLE latest.settings (
    id INTEGER NOT NULL DEFAULT 1,
    instance_name varchar NOT NULL DEFAULT 'default',
    footer_text TEXT,
    footer_url TEXT,
    oauth_client_allowlist json_text,
    public_base_url TEXT,
    allowed_headers json_text NOT NULL DEFAULT ('[]'),
    connection_profile_id varchar,
    proxy json_text,
    cors_origins json_text NOT NULL DEFAULT ('[]'),
    trusted_proxies json_text NOT NULL DEFAULT ('[]'),
    always_secure_cookie boolean NOT NULL DEFAULT FALSE,
    max_attempts INTEGER NOT NULL DEFAULT 6,
    enable_settlement boolean NOT NULL DEFAULT TRUE,
    enable_usage boolean NOT NULL DEFAULT TRUE,
    config_revision INTEGER NOT NULL DEFAULT 0,
    request_timeout_ms INTEGER NOT NULL DEFAULT 1200000,
    stream_idle_timeout_ms INTEGER NOT NULL DEFAULT 300000,
    max_request_body_bytes INTEGER NOT NULL DEFAULT 134217728,
    max_upload_body_bytes INTEGER NOT NULL DEFAULT 536870912,
    max_response_body_bytes INTEGER NOT NULL DEFAULT 268435456,
    max_stream_event_bytes INTEGER NOT NULL DEFAULT 33554432,
    max_ws_frame_bytes INTEGER NOT NULL DEFAULT 33554432,
    max_multipart_parts INTEGER NOT NULL DEFAULT 64,
    enable_tokenizer_vocabs boolean NOT NULL DEFAULT TRUE,
    enable_tokenizer_download boolean NOT NULL DEFAULT FALSE,
    default_vocabulary_file_id varchar,
    tokenizer_auth_token varbinary_blob,
    enable_downstream_log boolean NOT NULL DEFAULT FALSE,
    enable_downstream_log_body boolean NOT NULL DEFAULT FALSE,
    enable_upstream_log boolean NOT NULL DEFAULT FALSE,
    enable_upstream_log_body boolean NOT NULL DEFAULT FALSE,
    disable_log_redaction boolean NOT NULL DEFAULT FALSE,
    enable_tracing boolean NOT NULL DEFAULT TRUE,
    log_level varchar NOT NULL DEFAULT 'info',
    log_format varchar NOT NULL DEFAULT 'text',
    request_header_blacklist json_text NOT NULL DEFAULT ('[]'),
    response_header_blacklist json_text NOT NULL DEFAULT ('[]'),
    query_parameter_blacklist json_text NOT NULL DEFAULT ('[]'),
    retention_days INTEGER,
    usage_retention_days INTEGER,
    capture_payload_retention_days INTEGER DEFAULT 7,
    capture_payload_max_mb INTEGER DEFAULT 2048,
    quota_observation_retention_days INTEGER DEFAULT 90,
    max_database_size_mb INTEGER,
    update_channel varchar,
    update_source varchar,
    update_verify_signature boolean,
    enable_auto_update_check boolean NOT NULL DEFAULT TRUE,
    portal_recent_requests_enabled boolean NOT NULL DEFAULT TRUE
);
CREATE TABLE latest.team_members (
    team_id varchar NOT NULL,
    user_id varchar NOT NULL,
    role varchar(16) NOT NULL DEFAULT 'member'
);
CREATE TABLE latest.teams (
    id varchar NOT NULL,
    organization_id varchar NOT NULL,
    name varchar NOT NULL,
    oauth_client_allowlist json_text,
    created_at_ms INTEGER NOT NULL
);
CREATE TABLE latest.usage_records (
    user_id varchar,
    started_at_ms INTEGER NOT NULL,
    request_id varchar NOT NULL,
    api_key_id varchar,
    model varchar NOT NULL,
    operation varchar NOT NULL,
    provider_id varchar,
    credential_id varchar,
    attempt_id varchar,
    attempt_ordinal INTEGER,
    input_tokens INTEGER,
    output_tokens INTEGER,
    cached_input_tokens INTEGER,
    cache_creation json_text,
    cache_creation_5m_tokens INTEGER,
    cache_creation_30m_tokens INTEGER,
    cache_creation_1h_tokens INTEGER,
    reasoning_tokens INTEGER,
    image_input_tokens INTEGER,
    image_output_tokens INTEGER,
    image_outputs INTEGER,
    audio_input_tokens INTEGER,
    cached_audio_input_tokens INTEGER,
    audio_output_tokens INTEGER,
    audio_seconds INTEGER,
    audio_characters INTEGER,
    video_input_tokens INTEGER,
    video_tokens INTEGER,
    video_seconds INTEGER,
    video_outputs INTEGER,
    search_units INTEGER,
    web_searches INTEGER,
    web_fetches INTEGER,
    file_searches INTEGER,
    code_interpreter_sessions INTEGER,
    tool_calls INTEGER,
    requests INTEGER,
    state varchar,
    completeness varchar,
    actual_service_tier varchar,
    response_model varchar,
    metrics json_text NOT NULL,
    cost INTEGER,
    ended_at_ms INTEGER,
    duration_ms INTEGER,
    ttft_ms INTEGER
);
CREATE TABLE latest.users (
    id varchar NOT NULL,
    name varchar NOT NULL,
    password_hash TEXT,
    role varchar NOT NULL,
    enabled boolean NOT NULL DEFAULT TRUE,
    oauth_client_allowlist json_text,
    created_at_ms INTEGER NOT NULL
);
