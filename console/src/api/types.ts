// The JSON of /admin/api. Rust sources: gpmux-axum/src/{management,operator}.rs
// and the types they return. Absent quantities are unknown, never zero.

export interface Page<T> {
  items: T[]
  next_cursor: string | null
}

export interface Versioned<T> {
  revision: number
  value: T
}

export interface Publish<T> {
  expected_revision: number
  value: T
  reason: string
}

// Configuration. Sections without a form stay opaque and round-trip unchanged.

export interface CredentialRef {
  id: string
  weight: number | null
  slots: number | null
}

export interface Provider {
  id: string
  name: string
  enabled: boolean
  channel: string
  pool: string
  weight: number | null
  credentials: CredentialRef[]
  /** Native model by public model. */
  models: Record<string, string>
  profile: string | null
}

export interface CredentialPolicy {
  disabled: boolean
  allow_paid_usage: boolean
  /** Used share in millionths by dimension. */
  max_used: Record<string, number>
}

export interface SideCapture {
  metadata: boolean
  body: boolean
}

export interface Execution {
  deadline_secs: number
  resource_ttl_secs: number
  upload_base_url?: string
  stream_idle_secs: number
  attempts: number
  max_exchanges: number
  event_limit: number
  document_limit: number
}

export interface Retention {
  bodies_secs: number | null
  records_secs: number | null
  usage_secs: number | null
  max_body_bytes: number | null
  abandoned_after_secs: number | null
}

export interface Accounting {
  rules: { ceilings: Record<string, unknown> } & Record<string, unknown>
  credentials: Record<string, CredentialPolicy>
  [section: string]: unknown
}

export interface ConfigDocument {
  providers: Provider[]
  session_ttl_secs: number
  accounting: Accounting
  execution: Execution
  capture: { downstream: SideCapture; upstream: SideCapture }
  trace: boolean
  retention: Retention
  [section: string]: unknown
}

export interface ConfigStatus {
  active_revision: number
  stored_revision: number
  rejected_revision: number | null
}

export interface ConfigPreview {
  base_revision: number
  changed_sections: string[]
  affected_organizations: string[]
  global: boolean
  added: string[]
  changed: string[]
  removed: string[]
  enabled_providers: number
  credentials: number
}

export interface ConfigRevision {
  revision: number
  author: string
  reason: string
  created_at_ms: number
}

export interface ProviderSummary {
  id: string
  name: string
  channel: string
  enabled: boolean
}

// Channels and upstream credentials

export type LoginMode = "authorization_code" | "device_code" | "api_key"

export interface Channel {
  id: string
  displayName: string
  loginModes: LoginMode[]
  loginVariants: { id: string; label: string; mode: LoginMode }[]
  credentialKinds: string[]
  capabilities: Record<ChannelCapability, boolean>
  configKeys: {
    name: string
    kind: string
    required: boolean
    description: string
    placeholder: string | null
  }[]
}

export const CHANNEL_CAPABILITIES = [
  "refresh", "quotaQuery", "quotaReset", "services", "websocket", "paidUsage",
] as const
export type ChannelCapability = (typeof CHANNEL_CAPABILITIES)[number]

export interface CredentialView {
  id: string
  /** Null if the configuration names a credential that is not stored. */
  version: number | null
  enabled: boolean
  providers: string[]
}

export interface CredentialVersion {
  id: string
  version: number
}

export type Level =
  | "unknown"
  | { used: number }
  | { quota: { unit: string; remaining: number; limit: number } }
  | { balance: { unit: string; remaining: number } }

export interface Reading {
  kind: "allowance" | "rate"
  dimension: string
  scope: {
    models: "all" | { only: string[] } | { except: string[] } | { families: string[] }
    operations: string[] | null
  }
  window_secs: number | null
  level: Level
  exhausted: boolean | null
  end: { resets: number } | { expires: number } | null
  overage: boolean
  source: "headers" | "query" | "refusal"
  sent_at_ms: number
  received_at_ms: number
}

export interface UpstreamLimit {
  shared: boolean
  reading: Reading
  conflict: boolean
  check_at_ms: number | null
}

export interface Upstream {
  credential_id: string
  enabled: boolean
  invalid: string | null
  failures: { operation: string; model: string | null; streak: number; failed_at_ms: number }[]
  limits: UpstreamLimit[]
}

export type Challenge =
  | { mode: "authorization_code"; authorize_url: string; redirect_uri: string }
  | {
      mode: "device_code"
      user_code: string
      verification_uri: string
      verification_uri_complete: string | null
      interval_secs: number
      expires_at_ms: number | null
    }

export interface LoginStarted {
  session: string
  challenge: Challenge
}

export type LoginProgress =
  | { status: "pending"; interval_secs: number }
  | { status: "ready"; credential: CredentialVersion }

type Decimal = number | string | null

export interface QuotaEntry {
  id: string
  label: string | null
  subject: string
  value:
    | {
        kind: "window" | "rate_limit" | "budget"
        used: Decimal
        limit: Decimal
        remaining: Decimal
        used_percent: Decimal
        unlimited: boolean | null
        unit: string | null
        period_start_ms: number | null
        period_end_ms: number | null
      }
    | { kind: "balance"; remaining: Decimal; unit: string | null }
    | { kind: "breakdown"; rows: { key: string; label: string | null; percent: Decimal }[] }
}

export interface QuotaSnapshot {
  observed_at_ms: number
  entries: QuotaEntry[]
}

// Accounts

export type Role = "owner" | "admin" | "billing" | "member"
export const ROLES: Role[] = ["owner", "admin", "billing", "member"]

export interface Organization {
  id: string
  name: string
  enabled: boolean
}

export interface AccountView {
  account: { user_id: string; organization_id: string | null }
  role: Role | null
  organizations: { organization: Organization; role: Role }[]
}

export interface Member {
  organization_id: string
  user_id: string
  role: Role
}

export interface Key {
  id: string
  user_id: string
  organization_id: string | null
  name: string
  hint: string
  policy_id: string | null
  created_at_ms: number
  expires_at_ms: number | null
  revoked: boolean
}

export interface KeySettings {
  name: string
  policy_id: string | null
  expires_at_ms: number | null
}

// Records

export interface Identity {
  user_id: string | null
  key_id: string | null
  organization_id?: string | null
  grant_id?: string | null
}

export interface Timing {
  sent_at_ms: number | null
  headers_at_ms: number | null
  first_output_at_ms: number | null
  last_output_at_ms: number | null
}

export type LogSide = "downstream" | "upstream"
export type Outcome = "in_progress" | "succeeded" | "failed" | "cancelled"
export const OUTCOMES: Outcome[] = ["succeeded", "failed", "cancelled", "in_progress"]

export interface HttpExchange {
  method: string
  url: string
  request_headers: [string, string][]
  status: number | null
  response_headers: [string, string][]
}

export type Exchange =
  | ({ type: "http" } & HttpExchange)
  | { type: "web_socket"; handshake: HttpExchange; close_code: number | null }
  | { type: "turn"; connection_id: string; ordinal: number }

export interface TraceEvent {
  at_ms: number
  stage: string
  action: { action: string; rule?: string; step?: string; reason?: string }
}

export interface LogRecord {
  id: string
  side: LogSide
  identity: Identity
  exchange: Exchange
  operation: string | null
  model: string | null
  provider: string | null
  credential_id: string | null
  attempt: { id: string; ordinal: number } | null
  started_at_ms: number
  first_byte_at_ms: number | null
  timing: Timing
  traffic: { request_bytes: number; response_bytes: number }
  trace?: { events: TraceEvent[]; omitted: number }
  ended_at_ms: number | null
  outcome: Outcome
  error: { kind: string; stage: string | null; message: string } | null
}

export type Direction = "request" | "response"

export interface BodyInfo {
  direction: Direction
  turn: number
  state: "complete" | "partial" | "withheld" | "pruned"
  size: number
}

export interface LogEntry {
  record: LogRecord
  bodies: BodyInfo[]
}

export interface LogDetail extends LogEntry {
  links: string[]
}

export type Decoded =
  | "media"
  | { json: unknown }
  | { text: string }
  | { close: { code: number; reason: string } }
  | { withheld: { size: number } }

export interface LogBody {
  content:
    | { single: Decoded }
    | { events: { sequence: number; at_ms: number; name: string | null; data: Decoded }[] }
    | { multipart: { name: string; file_name: string | null; data: Decoded }[] }
  media: unknown[]
}

export interface UsageRecord {
  id: string
  upstream_id: string
  downstream_ids: string[]
  identity: Identity
  provider: string
  credential_id: string
  operation: string
  model: string | null
  started_at_ms: number
  ended_at_ms: number
  timing: Timing
  usage: {
    quantities: Record<string, number>
    completeness: "missing" | "partial" | "complete"
  }
}

// Billing. Amounts are billionths of the currency's main unit.

export type Dimension =
  | "user" | "organization" | "key" | "provider" | "model" | "operation" | "price_rule" | "outcome"
  | { time: { width_ms: number; offset_ms: number } }

export interface Amounts {
  confirmed: number
  contract: number
  estimated: number
  adjusted: number
}

export interface BillingStats {
  key: string | null
  units: number
  pending: number
  succeeded: number
  partial: number
  failed: number
  cancelled: number
  rejected: number
  unknown: number
  unpriced: number
  unmeasured: number
  amounts: Record<string, Amounts>
  quantities: Record<string, number>
}

export type LedgerSide = "sale" | "cost"
export type PendingState = "unknown" | "sent" | "open"

export interface LedgerUnit {
  side: LedgerSide
  id: string
  call_id: string | null
  purpose: string | null
  identity: { user_id: string; organization_id: string | null } | null
  provider: string | null
  credential_id: string | null
  model: string | null
  operation: string
  quote: { rule_id: string } | null
  opened_at_ms: number
  state: string
  outcome: string | null
  note: string | null
  currency: string | null
  settled_nanos: number
  adjusted_nanos: number
}
