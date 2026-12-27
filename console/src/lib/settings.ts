import type { Channel } from "@/api/types"

// A channel descriptor names its settings, but declares closed enums as plain
// strings and five shapes as "json". This table adds what the vendor sources
// say. A key without an entry gets a control for its declared type.

export type Group = "connection" | "requests" | "quota" | "identity" | "servers" | "headers"
export const GROUPS: Group[] = ["connection", "requests", "quota", "identity", "servers", "headers"]
/** Only needed by few, so they start folded. */
export const FOLDED: Group[] = ["quota", "identity", "servers", "headers"]

export type Shape =
  | "text" | "long" | "url" | "secret" | "integer" | "switch"
  | "choice" | "choices" | "list" | "pairs" | "headers" | "routing" | "modelRouting" | "json"

interface Rule {
  shape?: Shape
  group?: Group
  options?: string[]
  /** What the channel does without a value. */
  initial?: string | boolean
  max?: number
}

export interface Setting extends Rule {
  name: string
  shape: Shape
  group: Group
  required: boolean
  /** The vendor's own English text, for keys without a translated one. */
  description: string
  placeholder: string | null
}

const server: Rule = { shape: "url", group: "servers" }
const identity: Rule = { group: "identity" }
const requests: Rule = { group: "requests" }
const quota: Rule = { group: "quota" }

const RULES: Record<string, Rule> = {
  headers: { group: "headers", shape: "headers" },
  allowed_headers: { group: "headers", shape: "list" },
  dialects: { shape: "choices" },
  edition: { shape: "choice", initial: "personal" },
  account_type: { shape: "choice" },
  product: { shape: "choice" },
  oauth_provider: { shape: "choice" },
  sso_start_url: { shape: "url" },
  login_provider: { shape: "choice", initial: "github" },

  client_identity: { ...requests, shape: "choice", initial: "cli" },
  identity_system_block: requests,
  synthesize_cli_identity: { ...requests, initial: true },
  function_tools_only: { ...requests, shape: "switch" },
  zero_data_retention: requests,
  enable_claude_magic_cache: requests,
  enable_openai_magic_cache: requests,
  enable_gemini_magic_tool_delivery: requests,
  usage_accounting: { ...requests, initial: true },
  normalize_service_tier: { ...requests, initial: true },
  fallback_mode: { ...requests, shape: "choice", initial: "off" },
  fallback_models: { ...requests, shape: "list", max: 3 },
  provider: { ...requests, shape: "routing" },
  model_providers: { ...requests, shape: "modelRouting" },
  models: { ...requests, shape: "pairs" },
  api_providers: { ...requests, shape: "pairs" },
  agent_kind: { ...requests, shape: "choice", initial: "custom_agent" },
  prompt: { ...requests, shape: "long" },
  anthropic_version: requests,
  max_tokens: requests,
  max_newlines: requests,
  timezone: requests,
  referer: { ...requests, shape: "url" },
  title: requests,

  quota_api_key: { ...quota, shape: "secret" },
  quota_team_id: quota,
  quota_base_url: { ...quota, shape: "url" },
  usage_base_url: { ...quota, shape: "url" },

  agent_intent: identity,
  originator: identity,
  user_agent: identity,
  cli_version: identity,
  client_name: identity,
  client_version: identity,
  device_model: identity,
  device_name: identity,
  ide_name: identity,
  ide_type: identity,
  ide_version: identity,
  locale: identity,
  os: identity,
  os_version: identity,
  project_slug: identity,

  client_id: { group: "servers" },
  client_secret: { group: "servers", shape: "secret" },
  scope: { group: "servers" },
  endpoints: { group: "servers", shape: "pairs" },
  authorize_url: server,
  auth_base_url: server,
  console_base_url: server,
  control_base_url: server,
  device_authorization_url: server,
  github_api_url: server,
  issuer: server,
  management_base_url: server,
  media_base_url: server,
  oauth_device_code_url: server,
  oauth_host: server,
  oauth_token_url: server,
  site_url: server,
  speech_base_url: server,
  token_url: server,
  workos_base_url: server,
}

const BY_KIND: Record<string, Shape> = { string: "text", bool: "switch", integer: "integer", header_list: "headers", json: "json" }

export function settingsOf(channel: Channel): Setting[] {
  return channel.configKeys
    .filter(({ name }) => name !== "base_url")
    .map(({ name, kind, required, description, placeholder }): Setting => {
      const rule = RULES[name]
      return {
        ...rule, name, required, description, placeholder, options: channel.choices[name],
        shape: rule?.shape ?? BY_KIND[kind] ?? "json", group: rule?.group ?? "connection",
      }
    })
}

/** What someone has to know or decide to connect at all. These come first, in this order. */
const ESSENTIAL: Record<string, string[]> = {
  aws_bedrock: ["region"],
  azure: ["resource", "base_url", "deployment", "api_version"],
  copilotcli: ["account_type"],
  custom: ["base_url", "dialects"],
  kiro: ["region", "sso_start_url", "login_provider"],
  orcaterm: ["international", "oauth_provider"],
  trae: ["international"],
  vertex: ["project", "location"],
  vertexexpress: ["location"],
  volcengine_agent: ["edition"],
  volcengine_coding: ["edition"],
  workbuddy: ["international"],
}

/** Position in the form. Settings that nobody has to look at keep their own order after these. */
export function rankOf(channel: Channel, name: string): number {
  const at = ESSENTIAL[channel.id]?.indexOf(name) ?? -1
  return at < 0 ? 99 : at
}

export type Category = "subscription" | "api" | "cloud" | "gateway" | "custom"
export const CATEGORIES: Category[] = ["subscription", "api", "cloud", "gateway", "custom"]

const CATEGORY: Record<string, Category> = {
  custom: "custom",
  aws_bedrock: "cloud", azure: "cloud", vertex: "cloud", vertexexpress: "cloud",
  cloudflare_ai_gateway: "gateway", opencodezen: "gateway", opendesign: "gateway", openrouter: "gateway", vercel: "gateway",
  claudeapi: "api", kimi: "api", xai: "api",
  claudeweb: "subscription", glmcode: "subscription", opencodego: "subscription", playground: "subscription",
  volcengine_agent: "subscription", volcengine_coding: "subscription",
}

/** A channel this console does not know is sorted by how one gets in. */
export const categoryOf = (channel: Channel): Category =>
  CATEGORY[channel.id] ?? (channel.loginModes.some((mode) => mode !== "api_key") ? "subscription" : "api")

/** Regions of a vendor that differ only in their address. The first one is the default. */
export const ADDRESSES: Record<string, string[]> = {
  antigravity: ["https://daily-cloudcode-pa.googleapis.com", "https://cloudcode-pa.googleapis.com"],
  dashscope: ["https://dashscope.aliyuncs.com", "https://dashscope-intl.aliyuncs.com"],
  factory: ["https://api.factory.ai", "https://api.eu.factory.ai"],
  glm: ["https://open.bigmodel.cn", "https://api.z.ai"],
  glmcode: ["https://open.bigmodel.cn", "https://api.z.ai"],
  minimax: ["https://api.minimax.io", "https://api.minimaxi.com"],
}

export type Values = Record<string, unknown>

/** Fill the {region} of an address with what the form has. */
export function placeholderOf(template: string | null, values: Values, settings: Setting[]): string | undefined {
  if (!template) return undefined
  if (values.location === "global") template = template.replace("{location}-", "")
  return template.replace(/{(\w+)}/g, (token, name: string) =>
    String(values[name] || settings.find((item) => item.name === name)?.placeholder || (name === "region" ? "us-east-1" : token)))
}

export type Issue =
  | "required" | "url" | "https" | "integer" | "header" | "headerValue" | "tooMany"
  | "resourceOrAddress" | "apiVersion" | "fallbackEmpty" | "segment" | "json"

const HEADER = /^[!#$%&'*+.^`|~\w-]+$/

function urlIssue(text: string): Issue | null {
  let url
  try {
    url = new URL(text)
  } catch {
    return "url"
  }
  return /^https?:$/.test(url.protocol) && !url.username && !url.password ? null : "url"
}

/** The rules of `trusted` in crates/gyrcora/src/standard.rs. */
export function addressIssue(text: string): Issue | null {
  const issue = urlIssue(text)
  if (issue) return issue
  const url = new URL(text)
  if (text.includes("?") || text.includes("#")) return "url"
  const loopback = /^(localhost|127(\.\d+){3}|\[::1\])$/.test(url.hostname)
  return url.protocol === "https:" || loopback ? null : "https"
}

/** An address of one operation. Sockets have their own schemes. */
export const isEndpoint = (text: string, websocket: boolean): boolean =>
  websocket ? /^wss?:/.test(text) && !addressIssue(text.replace(/^ws/, "http")) : !addressIssue(text)

function issueOf({ name, shape, required, max }: Setting, value: unknown): Issue | null {
  if (value === undefined) return required ? "required" : null
  // Emptied inputs are undefined. This is a stored value about to be replaced.
  if (value === "" || (shape === "headers" && !Object.keys(value as object).length)) return "required"
  switch (shape) {
    case "url": return name === "referer" ? urlIssue(String(value)) : addressIssue(String(value))
    case "integer": return Number.isSafeInteger(value) && Number(value) >= 0 ? null : "integer"
    case "headers": {
      const entries = Object.entries(value as Record<string, string>)
      if (!entries.every(([key]) => HEADER.test(key))) return "header"
      return entries.every(([, text]) => /^[\t\x20-\x7e]*$/.test(text)) ? null : "headerValue"
    }
    case "list":
      if (max && (value as string[]).length > max) return "tooMany"
      return name !== "allowed_headers" || (value as string[]).every((item) => HEADER.test(item)) ? null : "header"
    default:
      if (name === "auth_header") return HEADER.test(String(value)) ? null : "header"
      if (name === "region" || name === "location") return /^[a-z0-9-]+$/.test(String(value)) ? null : "segment"
      return null
  }
}

export interface Connection {
  /** Takes plain keys and OAuth JSON, with or without a token address. */
  generic: boolean
  /** Typed JSON that cannot be read yet, by setting. */
  unparsed: Record<string, string>
  token_url: string
  base_url: string
  websocket: boolean
  services: "off" | "read" | "full"
  /** Upstream addresses by operation key. */
  endpoints: Record<string, string>
  values: Values
}

/** Problems by field. `masked` values exist, but the gateway does not show them. */
export function issues(channel: Channel, connection: Connection, masked: string[]): Record<string, Issue> {
  const { values, base_url: address } = connection
  const found: Record<string, Issue> = {}
  const add = (name: string, issue: Issue | null) => {
    if (issue) found[name] = issue
  }
  const key = channel.configKeys.find((item) => item.name === "base_url")
  add("base_url", address ? addressIssue(address) : key?.required || connection.generic || connection.token_url ? "required" : null)
  if (connection.token_url) add("token_url", addressIssue(connection.token_url))
  for (const setting of settingsOf(channel)) {
    if (!masked.includes(setting.name)) add(setting.name, issueOf(setting, values[setting.name]))
  }
  if (channel.id === "azure") {
    if (!address && !values.resource) add("resource", "resourceOrAddress")
    if (values.deployment && !values.api_version) add("api_version", "apiVersion")
  }
  if (values.fallback_mode === "models" && !(values.fallback_models as string[] | undefined)?.length) add("fallback_models", "fallbackEmpty")
  for (const name of Object.keys(connection.unparsed)) add(name, "json")
  return found
}
