import type { Say } from "./text"

// The JSON of `EmulationConfig` in gproxy-client. The gateway refuses unknown
// fields, so they are pointed out before the draft is reviewed.

/** The path of the first problem. */
type Check = (value: unknown, path: string) => string | null

const is = (test: (value: unknown) => boolean): Check => (value, path) => (test(value) ? null : path)
const flag = is((value) => typeof value === "boolean")
const text = is((value) => typeof value === "string")
const integer = (max: number) => is((value) => Number.isInteger(value) && (value as number) >= 0 && (value as number) <= max)
const one = (...names: string[]) => is((value) => names.includes(value as string))
const optional = (check: Check): Check => (value, path) => (value === null ? null : check(value, path))

function first<T>(items: T[], check: (item: T, index: number) => string | null): string | null {
  for (const [index, item] of items.entries()) {
    const problem = check(item, index)
    if (problem) return problem
  }
  return null
}

const list = (check: Check): Check => (value, path) =>
  Array.isArray(value) ? first(value, (item, index) => check(item, `${path}[${index}]`)) : path

const object = (fields: Record<string, Check>, required: string[] = []): Check => (value, path) => {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return path
  const at = (key: string) => (path ? `${path}.${key}` : key)
  const missing = required.find((key) => !Object.hasOwn(value, key))
  if (missing) return at(missing)
  return first(Object.entries(value), ([key, item]) => (Object.hasOwn(fields, key) ? fields[key]!(item, at(key)) : at(key)))
}

const U32 = 2 ** 32 - 1
const size = optional(integer(U32))
const toggle = optional(flag)
const words = optional(text)
const tls = optional(one("tls10", "tls11", "tls12", "tls13"))

const preset = object(
  { kind: one("preset"), profile: text, platform: text, http2: flag, headers: flag },
  ["profile", "platform", "http2", "headers"],
)

const cli = object({
  kind: one("cli"),
  profile: one("claude", "codex", "kiro", "copilot", "devin_grok", "gemini", "command_code", "kimi_code"),
}, ["profile"])

const custom = object({
  kind: one("custom"),
  alpn: list(one("http1", "http2", "http3")),
  disable_alpn: toggle, min_tls: tls, max_tls: tls,
  cipher_list: words, curves_list: words, sigalgs_list: words,
  preserve_tls13_cipher_list: toggle, grease: toggle, ech_grease: toggle,
  extension_permutation: optional(list(integer(65535))),
  ocsp_stapling: toggle, signed_cert_timestamps: toggle, session_ticket: toggle, psk_dhe_ke: toggle,
  http2: optional(object({
    enable_push: toggle, initial_window_size: size, initial_connection_window_size: size, max_frame_size: size,
    max_header_list_size: size, header_table_size: size, max_concurrent_streams: size,
    pseudo_header_order: optional(list(one("method", "scheme", "authority", "path"))),
    settings_order: optional(list(one(
      "header_table_size", "enable_push", "max_concurrent_streams", "initial_window_size", "max_frame_size", "max_header_list_size",
    ))),
    headers_priority: optional(object(
      { dependency_id: integer(U32), weight: integer(255), exclusive: flag },
      ["dependency_id", "weight", "exclusive"],
    )),
  })),
})

/** The field at fault, or null. Throws if the text is not JSON. */
export function identityProblem(source: string): string | null {
  const value: unknown = JSON.parse(source)
  if (value === null) return null
  if (typeof value !== "object" || Array.isArray(value)) return "kind"
  const { kind, headers } = value as Record<string, unknown>
  const named = kind === "custom"
  if (named ? headers !== undefined : headers === true) return "headers"
  return (named ? custom : kind === "cli" ? cli : preset)(value, "")
}

export const PRESET = { kind: "preset", profile: "chrome_133", platform: "linux", http2: true, headers: false }
export const CUSTOM = {
  kind: "custom", alpn: ["http2", "http1"], min_tls: "tls12", max_tls: "tls13", grease: true,
  http2: { enable_push: false, initial_window_size: 6291456, pseudo_header_order: ["method", "authority", "scheme", "path"] },
}

export const pretty = (value: unknown) => JSON.stringify(value, null, 2)

/** Stored text is shown as it is if it cannot be read. */
export function prettySource(source: string): string {
  try {
    return pretty(JSON.parse(source))
  } catch {
    return source
  }
}

export function identityName(source: string, say: Say): string {
  try {
    const value = JSON.parse(source) as { profile?: unknown } | null
    if (value === null) return say("identity_off")
    if (typeof value.profile === "string") return value.profile
  } catch {
    // Named like any other fingerprint. The form shows what is wrong.
  }
  return say("identity_custom")
}
