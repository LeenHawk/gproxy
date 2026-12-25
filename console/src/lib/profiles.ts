import { useQuery } from "@tanstack/react-query"
import { call, session } from "@/api/client"
import { queryClient } from "@/api/queries"
import type { Channel, CredentialVersion, NetworkBinding, ProfileView, Provider, SaveProfile } from "@/api/types"
import { equal } from "./document"
import type { Connection, Values } from "./settings"
import { createStore } from "./store"

// The settings of a provider. The gateway stores every save as a new snapshot
// with a name of its own, so a published revision keeps the settings it was
// tested with. The pages never show these names. Secrets are only ever sent,
// never read back.

export const useProfiles = (enabled = true) =>
  useQuery({ enabled, queryKey: ["profiles"], queryFn: ({ signal }) => call("GET /operator/profiles", { signal }) })

/** Only what was changed, so it also applies to a newer snapshot. */
export interface Edits {
  base_url?: string
  token_url?: string
  websocket?: boolean
  services?: Connection["services"]
  /** Upstream addresses by operation key. Undefined removes one. */
  endpoints?: Record<string, string | undefined>
  /** Undefined removes the setting. */
  values: Values
  /** Typed JSON that cannot be read yet, by setting. It keeps the connection from being saved. */
  unparsed?: Record<string, string>
}

/** The place in `unparsed` of the JSON of all settings. */
export const ALL_SETTINGS = ""

export const NO_EDITS: Edits = { values: {} }

/**
 * Unsaved settings by provider. They can hold header values and client
 * secrets, so they stay in memory and go with the session.
 */
export const connectionEdits = createStore<Record<string, Edits>>({})
session.subscribe(() => {
  if (!session.get()) connectionEdits.set({})
})

export function setConnectionEdits(provider: string, edits: Edits): void {
  const { [provider]: _, ...others } = connectionEdits.get()
  connectionEdits.set(isEdited(edits) ? { ...others, [provider]: edits } : others)
}

export const isEdited = ({ values, ...edits }: Edits) => Object.keys(edits).length > 0 || Object.keys(values).length > 0

const defined = <T>(record: Record<string, T | undefined>) =>
  Object.fromEntries(Object.entries(record).filter(([, value]) => value !== undefined)) as Record<string, T>

export function applyEdits(view: ProfileView | null, { values, endpoints, ...edits }: Edits): Connection {
  return {
    generic: view?.generic ?? false,
    unparsed: {},
    token_url: view?.token_url ?? "",
    base_url: view?.base_url ?? "",
    websocket: view?.websocket ?? false,
    services: view?.services ?? "read",
    ...edits,
    endpoints: defined({ ...view?.endpoints, ...endpoints }),
    values: defined<unknown>({ ...view?.settings, ...view?.advanced, ...values }),
  }
}

/** An edit back to the stored value is no edit. */
export function editConnection(view: ProfileView | null, edits: Edits, change: Omit<Edits, "values" | "endpoints" | "unparsed">): Edits {
  const stored = applyEdits(view, NO_EDITS)
  const next: Edits = { ...edits, ...change }
  for (const name of ["base_url", "token_url", "websocket", "services"] as const) if (next[name] === stored[name]) delete next[name]
  return next
}

export function editValue(view: ProfileView | null, edits: Edits, name: string, value: unknown): Edits {
  const stored = view?.settings[name] ?? view?.advanced[name]
  const { [name]: _, ...others } = edits.values
  const same = !view?.redacted.includes(name) && equal(stored, value)
  return { ...edits, values: same ? others : { ...others, [name]: value } }
}

/** Without a text, the JSON of this setting can be read again. */
export function editUnparsed({ unparsed, ...edits }: Edits, name: string, text?: string): Edits {
  const { [name]: _, ...others } = unparsed ?? {}
  const next = text === undefined ? others : { ...others, [name]: text }
  return Object.keys(next).length ? { ...edits, unparsed: next } : edits
}

/** Goes back to the stored value. */
export function keepValue(edits: Edits, name: string): Edits {
  const { [name]: _, ...values } = edits.values
  return editUnparsed({ ...edits, values }, name)
}

/** Masked settings nobody touched. They are kept by not sending them. */
export const keptSecrets = (view: ProfileView | null, edits: Edits) =>
  (view?.redacted ?? []).filter((name) => !(name in edits.values))

/** What the typed part of a profile holds. Everything deeper is sent as `advanced`. */
function isFlat(value: unknown): boolean {
  const isText = (item: unknown) => typeof item === "string"
  const isList = (item: unknown) => Array.isArray(item) && item.every(isText)
  if (typeof value !== "object") return isText(value) || typeof value === "boolean" || Number.isSafeInteger(value)
  if (value === null || Array.isArray(value)) return isList(value)
  const items = Object.values(value)
  return items.every(isText) || items.every(isList)
}

/**
 * `source` is the newest snapshot whose credentials the new one takes over. It
 * differs from `view` if a setup is submitted again after an error.
 */
export async function saveProfile(provider_id: string, channel: Channel, view: ProfileView | null, edits: Edits, credentials: string[],
  source: ProfileView | null = view, setup_network?: NetworkBinding): Promise<ProfileView> {
  const { values, base_url, generic: _, unparsed: __, ...connection } = applyEdits(view, edits)
  const kept = keptSecrets(view, edits)
  const settings: Values = {}
  const advanced: Values = {}
  for (const [name, value] of Object.entries(values)) {
    if (!kept.includes(name)) (isFlat(value) ? settings : advanced)[name] = value
  }
  const body = {
    ...connection,
    setup_network: setup_network ?? source?.setup_network ?? null,
    token_url: connection.token_url.trim() || null,
    provider_id,
    source: source?.name ?? null,
    channel: channel.id,
    credential_ids: credentials,
    base_url: base_url.trim() || null,
    settings,
    advanced,
    clear: (source?.redacted ?? []).filter((name) => !kept.includes(name) && !(name in settings) && !(name in advanced)),
  } as SaveProfile
  const saved = await call("POST /operator/profiles", { body })
  queryClient.setQueryData<ProfileView[]>(["profiles"], (list) => [...(list ?? []).filter((item) => item.name !== saved.name), saved])
  return saved
}

/** Saves `patch` alone. Other unsaved edits stay, as they also apply to the new snapshot. */
export async function savePatch(provider: Provider, channel: Channel, view: ProfileView, patch: Edits): Promise<string> {
  const saved = await saveProfile(provider.id, channel, view, patch, ownedCredentials(view, provider.credentials.map(({ id }) => id)))
  const pending = connectionEdits.get()[provider.id]
  if (pending) {
    const rest = (all: object, used: object) => Object.fromEntries(Object.entries(all).filter(([name]) => !(name in used)))
    setConnectionEdits(provider.id, { ...rest(pending, patch), values: rest(pending.values, patch.values) })
  }
  return saved.name
}

/** A credential belongs to one provider for good, so unassigned ones stay listed. */
export const ownedCredentials = (view: ProfileView | null, attached: string[]) =>
  [...new Set([...attached, ...(view?.credential_ids ?? [])])]

// Credentials

export type Secret =
  /** The vendor's own field names. */
  | { channel: string; auth_kind: string; fields: Record<string, string> }
  /** Text as the vendor's tools write it, or a plain key for a generic profile. */
  | { channel: string | null; secret: string }

/** Without a version the credential is new. */
export async function storeCredential(id: string, version: number | null, secret: Secret): Promise<CredentialVersion> {
  const stored = await (version === null
    ? call("POST /operator/credentials", { body: { id, ...secret } })
    : call("PUT /operator/credentials/{id}", { path: { id }, body: { expected_version: version, ...secret } }))
  refreshCredentials()
  return stored
}

export function refreshCredentials(): void {
  for (const key of ["credentials", "upstreams"]) void queryClient.invalidateQueries({ queryKey: [key] })
}

/** `crypto.randomUUID` is missing on plain HTTP beyond loopback. */
export const randomId = () =>
  Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, "0")).join("")

function numbered(name: string, taken: string[]): string {
  let number = 1
  while (taken.includes(`${name}-${number}`)) number++
  return `${name}-${number}`
}
export const freeProviderId = (name: string, taken: string[]) => (taken.includes(name) ? numbered(name, [...taken, `${name}-1`]) : name)
export const freeCredentialId = (provider: string, taken: string[]) => numbered(provider, taken)
