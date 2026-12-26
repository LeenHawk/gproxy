import type { Channel } from "@/api/types"
import { cookieHeader, partIssue } from "./material"
import type { Secret } from "./profiles"

export type ImportFormat = "json" | "tokens" | "cookies"
export type ImportIssue = "invalidJson" | "invalidSecret" | "invalidLabel"

export interface ImportItem {
  /** Tells one account from another. It holds secrets, so it never leaves this page. */
  key: string
  label: string | null
  secret: Secret
  /** Line, or place in the list. */
  source: number
}

type Dict = Record<string, unknown>
const isDict = (value: unknown): value is Dict => value !== null && typeof value === "object" && !Array.isArray(value)
const textOf = (value: unknown) => (typeof value === "string" && value.trim() ? value.trim() : null)

/** A null channel is a generic profile, which takes plain keys. */
export function formatsOf(channel: Channel | null): ImportFormat[] {
  const key = channel?.credentialForms.find(({ id }) => id === "api_key")
  const plain = !channel || key?.parts.every(({ name, required }) => name === "api_key" || !required)
  return [...(channel?.id === "playground" ? ["cookies" as const] : []), "json", ...(plain ? ["tokens" as const] : [])]
}

function canonical(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`
  if (isDict(value)) return `{${Object.keys(value).sort().map((name) => `${JSON.stringify(name)}:${canonical(value[name])}`).join(",")}}`
  return JSON.stringify(value)
}

/** Timestamps and names in an export do not make it another account. */
const identity = (secret: Dict) => canonical(textOf(secret.access_token) || textOf(secret.refresh_token)
  ? [secret.api_key ?? null, secret.access_token ?? null, secret.refresh_token ?? null, secret.account_id ?? secret.chatgpt_account_id ?? null]
  : secret)

function toSecret(channel: Channel | null, entry: Dict, secret: Dict): Secret | null {
  const key = textOf(secret.api_key)
  if (!channel) return key && !/\s/.test(key) ? { channel: null, secret: key } : null
  if (key) {
    const part = channel.credentialForms.find(({ id }) => id === "api_key")?.parts.find(({ name }) => name === "api_key")
    if (part && partIssue(channel.id, part, key)) return null
  }
  const kind = textOf(entry.auth_kind)
  // Without an access token the vendor has to issue one before the first use.
  const renew = !kind && !key && !textOf(secret.access_token) && textOf(secret.refresh_token)
  const wrapped = kind || renew ? {
    auth_kind: kind ?? "oauth",
    secret,
    metadata: isDict(entry.metadata) ? entry.metadata : {},
    ...(renew ? { expires_at_ms: 0 } : typeof entry.expires_at_ms === "number" ? { expires_at_ms: entry.expires_at_ms } : {}),
  } : secret
  return { channel: channel.id, secret: JSON.stringify(wrapped) }
}

/** Reads the text in this page. Errors never quote it. */
export function readImport(input: string, format: ImportFormat, channel: Channel | null) {
  const entries: { value: unknown; source: number }[] = []
  const errors: { source: number; issue: ImportIssue }[] = []
  const lines = input.split(/\r?\n/).map((line, index) => ({ line: line.trim(), source: index + 1 })).filter(({ line }) => line && !line.startsWith("#"))
  const list = (values: unknown[]) => entries.push(...values.map((value, index) => ({ value, source: index + 1 })))
  if (format === "cookies") {
    try {
      list(sessionsOf(input))
    } catch {
      errors.push({ source: 1, issue: "invalidSecret" })
    }
  } else if (format === "tokens") {
    entries.push(...lines.map(({ line, source }) => ({ value: { api_key: line }, source })))
  } else if (input.trim()) {
    try {
      const parsed: unknown = JSON.parse(input)
      list(Array.isArray(parsed) ? parsed : [parsed])
    } catch {
      if (input.trimStart().startsWith("[")) errors.push({ source: 1, issue: "invalidJson" })
      else for (const { line, source } of lines) {
        try {
          entries.push({ value: JSON.parse(line), source })
        } catch {
          errors.push({ source, issue: "invalidJson" })
        }
      }
    }
  }
  const items = new Map<string, ImportItem>()
  let duplicates = 0
  for (const { value, source } of entries) {
    const entry = isDict(value) ? value : {}
    const wrapped = Object.hasOwn(entry, "secret")
    const fields = wrapped ? entry.secret : entry
    if (wrapped && entry.label != null && typeof entry.label !== "string") {
      errors.push({ source, issue: "invalidLabel" })
      continue
    }
    const secret = isDict(fields) && Object.keys(fields).length ? toSecret(channel, wrapped ? entry : {}, fields) : null
    if (!secret || !isDict(fields)) {
      errors.push({ source, issue: "invalidSecret" })
      continue
    }
    const key = identity(fields)
    if (items.has(key)) {
      duplicates++
      continue
    }
    const label = (wrapped ? textOf(entry.label) : null)
      ?? textOf(fields.email) ?? textOf(fields.client_email) ?? textOf(fields.account_id) ?? textOf(fields.chatgpt_account_id)
    items.set(key, { key, label, secret, source })
  }
  return { items: [...items.values()], errors, duplicates }
}

// Google browser sessions

const INVALID = "invalid cookies"

/** JSON values written one after another, as when several exports are pasted together. */
function jsonValues(text: string): unknown[] {
  const values: unknown[] = []
  let start = 0
  let depth = 0
  let quoted = false
  for (let at = 0; at < text.length; at++) {
    const char = text[at]!
    if (quoted) {
      if (char === "\\") at++
      else if (char === '"') quoted = false
    } else if (char === '"' && depth) quoted = true
    else if (char === "[" || char === "{") {
      if (depth++ === 0) start = at
    } else if ((char === "]" || char === "}") && depth) {
      if (--depth === 0) values.push(JSON.parse(text.slice(start, at + 1)))
    } else if (!depth && !/[\s,]/.test(char)) throw new Error(INVALID)
  }
  if (depth) throw new Error(INVALID)
  return values
}

const isCookie = (value: unknown) => isDict(value) && typeof value.name === "string" && typeof value.value === "string"

function sessionOf(value: unknown): Dict {
  if (typeof value === "string") {
    const cookie = value.replace(/^cookie:\s*/i, "").trim()
    if (!cookie.includes("=")) throw new Error(INVALID)
    return { cookie }
  }
  if (Array.isArray(value) && value.length && value.every(isCookie)) return { cookie: cookieHeader(JSON.stringify(value)) }
  if (isDict(value) && Array.isArray(value.cookies)) {
    const { cookies, ...others } = value
    return { ...others, ...sessionOf(cookies) }
  }
  if (isDict(value) && typeof value.cookie === "string") return value
  throw new Error(INVALID)
}

const isSession = ({ cookie }: Dict) => /(^|;\s*)(SID|__Secure-[13]PSID)=/.test(String(cookie))

/**
 * Exports of several sessions, or one Cookie header per line. The cookies of
 * accounts.google.com come as an export of their own, without those of the
 * session, and belong to the session beside them.
 */
function sessionsOf(input: string): Dict[] {
  const text = input.trim()
  const values = /^[[{]/.test(text)
    ? jsonValues(text).flatMap((value) => (Array.isArray(value) && !value.every(isCookie) ? value as unknown[] : [value]))
    : text.split(/\r?\n/).filter((line) => line.trim() && !line.trim().startsWith("#"))
  const join = (session: Dict, other: Dict): Dict => ({ ...session, cookie: `${String(session.cookie)}; ${String(other.cookie)}` })
  const sessions: Dict[] = []
  let before: Dict[] = []
  for (const session of values.map(sessionOf)) {
    const last = sessions.pop()
    if (isSession(session)) {
      sessions.push(...(last ? [last] : []), before.reduce(join, session))
      before = []
    } else if (last) sessions.push(join(last, session))
    else before.push(session)
  }
  if (before.length) throw new Error(INVALID)
  return sessions
}
