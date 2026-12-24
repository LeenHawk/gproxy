import type { Channel, CredentialField as Part, CredentialForm as Kind } from "@/api/types"

export type { Part, Kind }

export type Method = { id: "sign_in" } | ({ id: string } & Kind)

export const isKind = (method: Method): method is Kind => method.id !== "sign_in"

/** Every way to give the gateway an account of this vendor, the usual one first. */
export function methodsOf(channel: Channel): Method[] {
  const kinds: Method[] = [...channel.credentialForms]
  if (!channel.loginModes.some((mode) => mode !== "api_key")) return kinds
  const at = kinds.findIndex((method) => method.id === "oauth")
  kinds.splice(at < 0 ? kinds.length : at, 0, { id: "sign_in" })
  return kinds
}

type Dict = Record<string, unknown>
const isDict = (value: unknown): value is Dict => typeof value === "object" && value !== null && !Array.isArray(value)
const snake = (name: string) => name.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`)

/** Names the vendors' own files use for the same thing. */
const SAME: Record<string, string> = { account_id: "chatgpt_account_id" }

/** Reads the fields of a vendor's file. Null if it has none of them. */
export function readFile(text: string, kind: Kind): Record<string, string> | null {
  let parsed: unknown
  try {
    parsed = JSON.parse(text)
  } catch {
    return null
  }
  if (!isDict(parsed)) return null
  const known = new Set(kind.parts.map((part) => part.name))
  const found: Record<string, string> = {}
  const collect = (source: Dict, depth: number) => {
    for (const [name, value] of Object.entries(source)) {
      if (isDict(value) && depth < 2) collect(value, depth + 1)
      const field = [snake(name), SAME[snake(name)]].find((item) => item && known.has(item))
      if (field && typeof value === "string" && value.trim()) found[field] ??= value
    }
  }
  collect(parsed, 0)
  return Object.keys(found).length ? found : null
}

/** Turns a Cookie-Editor export into a Cookie header. Other text is returned as it is. */
export function cookieHeader(text: string): string {
  if (!text.trim().startsWith("[")) return text.trim()
  try {
    const rows = JSON.parse(text) as { name?: unknown; value?: unknown; domain?: unknown }[]
    return rows
      .filter(({ name, value, domain }) => typeof name === "string" && typeof value === "string"
        && (typeof domain !== "string" || /(^|\.)google\.com$/.test(domain)))
      .map(({ name, value }) => `${String(name)}=${String(value)}`).join("; ")
  } catch {
    return text.trim()
  }
}

export type PartIssue = "required" | "prefix" | "spaces" | "cookie" | "pem"

export function partIssue(channel: string, part: Part, value: string): PartIssue | null {
  const text = value.trim()
  if (!text) return part.required ? "required" : null
  if (part.prefix && !text.startsWith(part.prefix) && !(part.name === "workspace_id" && text === "default")) return "prefix"
  if (part.name === "private_key") return text.includes("PRIVATE KEY-----") ? null : "pem"
  if (part.name === "cookie") {
    const header = cookieHeader(text)
    // Google signs requests with the SAPISID cookies, next to the session itself.
    const names = channel === "playground" ? [/(^|[;\s:])(SID|__Secure-[13]PSID)=/, /(^|[;\s:])(SAPISID|__Secure-[13]PAPISID)=/] : [/=/]
    return names.every((name) => name.test(header)) ? null : "cookie"
  }
  return part.secret && /\s/.test(text) ? "spaces" : null
}

/** What is sent: trimmed, without empty fields. */
export function fieldsOf(kind: Kind, values: Record<string, string>): Record<string, string> {
  return Object.fromEntries(kind.parts.flatMap(({ name }) => {
    const text = values[name]?.trim()
    return text ? [[name, name === "cookie" ? cookieHeader(text) : text]] : []
  }))
}

export interface FederationKey {
  private_key: string
  key_id: string
  /** Registered with Anthropic. Not a secret. */
  jwk: string
}

/** Needs HTTPS or loopback, like every use of `crypto.subtle`. */
export async function createFederationKey(): Promise<FederationKey> {
  const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"])
  const der = new Uint8Array(await crypto.subtle.exportKey("pkcs8", pair.privateKey))
  const { x, y } = await crypto.subtle.exportKey("jwk", pair.publicKey)
  const key_id = `gpmux-${Array.from(crypto.getRandomValues(new Uint8Array(8)), (byte) => byte.toString(16).padStart(2, "0")).join("")}`
  const lines = btoa(String.fromCharCode(...der)).match(/.{1,64}/g) ?? []
  return {
    private_key: `-----BEGIN PRIVATE KEY-----\n${lines.join("\n")}\n-----END PRIVATE KEY-----\n`,
    key_id,
    jwk: JSON.stringify({ kty: "EC", crv: "P-256", x, y, kid: key_id, alg: "ES256", use: "sig" }, null, 2),
  }
}
