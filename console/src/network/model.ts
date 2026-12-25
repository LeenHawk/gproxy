import type { ClientProfile, ConfigDocument, NetworkBinding, NetworkSettings as NetworkConfig } from "@/api/types"
import type { Edit } from "@/lib/draft"
import type { Format } from "@/lib/format"
import { to } from "@/lib/router"
import { identityName } from "./identity"
import type { Say } from "./text"

export type Axis = keyof NetworkBinding

/** Values with a fixed meaning, which no entry may take as its name. */
export const RESERVED = { proxy: ["direct", "system"], profile: ["channel"] } as const

export const BACKENDS = { reqwest: "reqwest · Rustls", wreq: "wreq · BoringSSL", reqwest_native: "reqwest · native TLS" } as const
export const ENCODINGS = ["gzip", "brotli", "deflate", "zstd"] as const

export const entriesOf = (network: NetworkConfig, axis: Axis) => (axis === "proxy" ? network.proxies : network.profiles)
export const sortedNames = (entries: object) => Object.keys(entries).sort((a, b) => a.localeCompare(b))

/** Copies without unset fields, because an undefined one counts as a change of the draft. */
export const defined = <T extends object>(value: T): T =>
  Object.fromEntries(Object.entries(value).filter(([, item]) => item !== undefined)) as T

/** The first level that decides this axis. */
export const inherited = (axis: Axis, above: NetworkBinding[]) => above.find((binding) => binding[axis] !== undefined)?.[axis]

export function editNetwork(edit: Edit, change: (network: NetworkConfig) => NetworkConfig) {
  edit((document) => ({ ...document, network: change(document.network) }))
}

/** For a provider or a credential, which has no `network` while it inherits everything. */
export function withBinding<T extends { network?: NetworkBinding }>(owner: T, axis: Axis, value: string | undefined): T {
  const network = defined({ ...owner.network, [axis]: value })
  const next = { ...owner }
  if (Object.keys(network).length) next.network = network
  else delete next.network
  return next
}

export interface Reference {
  label: string
  /** Null for the system defaults, which are on the same page. */
  to: string | null
}

export function references({ network, providers }: ConfigDocument, axis: Axis, name: string, say: Say): Reference[] {
  const found: Reference[] = network.defaults[axis] === name ? [{ label: say("defaults"), to: null }] : []
  for (const provider of providers) {
    const label = provider.name || provider.id
    const path = to("providers", provider.id) + "?view=network"
    if (provider.network?.[axis] === name) found.push({ label, to: path })
    for (const credential of provider.credentials) {
      if (credential.network?.[axis] === name) found.push({ label: `${label} · ${credential.id}`, to: path })
    }
  }
  return found
}

export function nameProblem(axis: Axis, name: string, entries: object, say: Say): string | undefined {
  if (!name) return say("name_empty")
  if ((RESERVED[axis] as readonly string[]).includes(name)) return say("name_reserved")
  return Object.hasOwn(entries, name) ? say("name_taken") : undefined
}

/** What a profile sets, in one line. */
export function describeProfile(profile: ClientProfile, say: Say, format: Format): string {
  const on = ENCODINGS.filter((name) => profile[name])
  const off = ENCODINGS.filter((name) => profile[name] === false)
  const { backend, retry, emulation, connect_timeout_ms: connect, pool_idle_timeout_ms: idle, pool_max_idle_per_host: perHost } = profile
  return [
    backend && BACKENDS[backend],
    emulation !== undefined && identityName(emulation, say),
    retry && say(`retry_${retry}`),
    on.join(", "),
    off.length > 0 && say("without", { names: off.join(", ") }),
    connect !== undefined && say("connect_short", { value: format.duration(connect) }),
    idle !== undefined && say("idle_short", { value: format.duration(idle) }),
    perHost !== undefined && say("per_host_short", { value: format.number(perHost) }),
  ].filter(Boolean).join(" · ") || say("channel_default")
}

const PORTS = { http: 80, https: 443, socks5: 1080, socks5h: 1080 } as const
export type Scheme = keyof typeof PORTS
export const SCHEMES = Object.keys(PORTS) as Scheme[]

export interface ProxyForm {
  scheme: Scheme
  host: string
  port: number | null
  username: string
  password: string
}

export function readProxy(text: string): ProxyForm | null {
  try {
    const url = new URL(text.trim())
    const scheme = SCHEMES.find((name) => url.protocol === `${name}:`)
    if (!scheme || !url.hostname) return null
    return {
      scheme, host: url.hostname, port: Number(url.port) || PORTS[scheme],
      username: decodeURIComponent(url.username), password: decodeURIComponent(url.password),
    }
  } catch {
    return null
  }
}

/** Null if the host is not one. */
export function proxyUrl({ scheme, host, port, username, password }: ProxyForm): string | null {
  const name = host.trim()
  if (!name || /[\s/\\?#@]/.test(name)) return null
  try {
    // Bracketing everything with a colon also refuses `host:port`.
    const { hostname } = new URL(`http://${name.includes(":") && !name.startsWith("[") ? `[${name}]` : name}`)
    const login = username || password ? `${encodeURIComponent(username)}:${encodeURIComponent(password)}@` : ""
    return `${scheme}://${login}${hostname}:${port ?? PORTS[scheme]}`
  } catch {
    return null
  }
}
