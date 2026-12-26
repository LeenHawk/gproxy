import type { ClientProfile, ConfigDocument, NetworkBinding, NetworkSettings as NetworkConfig } from "@/api/types"
import type { Edit } from "@/lib/draft"
import type { Format } from "@/lib/format"
import { to } from "@/lib/router"
import { identityName } from "./identity"
import type { Say } from "./text"

export const BACKENDS = { reqwest: "reqwest · Rustls", wreq: "wreq · BoringSSL", reqwest_native: "reqwest · native TLS" } as const
export const ENCODINGS = ["gzip", "brotli", "deflate", "zstd"] as const

/** The client without another selection. It is not stored while everything is left to the channel. */
export const CHANNEL = "channel"

/** Without the default client. */
export const sortedNames = (entries: object) => Object.keys(entries).filter((name) => name !== CHANNEL).sort((a, b) => a.localeCompare(b))

/** Copies without unset fields, because an undefined one counts as a change of the draft. */
export const defined = <T extends object>(value: T): T =>
  Object.fromEntries(Object.entries(value).filter(([, item]) => item !== undefined)) as T

export function editNetwork(edit: Edit, change: (network: NetworkConfig) => NetworkConfig) {
  edit((document) => ({ ...document, network: change(document.network) }))
}

/** For a provider or a credential, which has no `network` while it inherits everything. */
export function withBinding<T extends { network?: NetworkBinding }>(owner: T, profile: string | undefined): T {
  const next = { ...owner }
  if (profile) next.network = { profile }
  else delete next.network
  return next
}

export interface Reference {
  label: string
  /** Null for the system defaults, which are on the same page. */
  to: string | null
}

export function references({ network, providers }: ConfigDocument, name: string, say: Say): Reference[] {
  const found: Reference[] = network.defaults.profile === name ? [{ label: say("defaults"), to: null }] : []
  for (const provider of providers) {
    const label = provider.name || provider.id
    const path = to("providers", provider.id) + "?view=network"
    if (provider.network?.profile === name) found.push({ label, to: path })
    for (const credential of provider.credentials) {
      if (credential.network?.profile === name) found.push({ label: `${label} · ${credential.id}`, to: path })
    }
  }
  return found
}

export function nameProblem(name: string, entries: object, say: Say): string | undefined {
  if (!name) return say("name_empty")
  if (name === CHANNEL) return say("name_reserved")
  return Object.hasOwn(entries, name) ? say("name_taken") : undefined
}

/** What a profile sets, in one line. */
export function describeProfile(profile: ClientProfile, say: Say, format: Format): string {
  const on = ENCODINGS.filter((name) => profile[name])
  const off = ENCODINGS.filter((name) => profile[name] === false)
  const { backend, retry, emulation, connect_timeout_ms: connect, pool_idle_timeout_ms: idle, pool_max_idle_per_host: perHost } = profile
  return [
    !profile.proxy ? null : typeof profile.proxy === "string" ? say(profile.proxy) : profile.proxy.explicit.address,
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
