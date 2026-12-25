import type { LogRecord, Provider, UsageRecord } from "@/api/types"
import { membersOf } from "./model-routes"

// Which public models reach which providers and credentials, and how many
// metered calls took each way.

export interface RouteLink {
  model: string
  provider: string
  native: string[]
  calls: number
}

export interface RouteCredential {
  id: string
  provider: string
  calls: number
}

export interface RouteProvider {
  id: string
  name: string
  channel: string
  enabled: boolean
  /** Used in the period, but no longer part of the configuration. */
  gone: boolean
  calls: number
}

export interface RouteTable {
  models: { name: string; calls: number }[]
  providers: RouteProvider[]
  credentials: RouteCredential[]
  links: RouteLink[]
  calls: number
  /** Calls whose public model cannot be told from the loaded records. */
  unattributed: number
}

export function buildRoutes(configured: Provider[], usage: UsageRecord[], requests: LogRecord[]): RouteTable {
  const products = new Map(requests.map((record) => [record.id, record.model]))
  const providers = new Map<string, RouteProvider>()
  const credentials = new Map<string, RouteCredential>()
  const links = new Map<string, RouteLink>()
  const models = new Map<string, number>()
  let unattributed = 0

  const link = (model: string, provider: string) => {
    const key = JSON.stringify([model, provider])
    const found = links.get(key) ?? { model, provider, native: [], calls: 0 }
    links.set(key, found)
    models.set(model, models.get(model) ?? 0)
    return found
  }
  const credential = (id: string, provider: string) => {
    const key = JSON.stringify([id, provider])
    const found = credentials.get(key) ?? { id, provider, calls: 0 }
    credentials.set(key, found)
    return found
  }

  for (const { id, name, channel, enabled, credentials: list, models: names, model_routes } of configured) {
    providers.set(id, { id, name, channel, enabled, gone: false, calls: 0 })
    for (const item of list) credential(item.id, id)
    for (const [model, native] of Object.entries(names)) {
      link(model, id).native.push(...membersOf(native, model_routes?.[model]).map((member) => member.model))
    }
  }
  for (const record of usage) {
    const id = record.provider
    const provider = providers.get(id) ?? { id, name: id, channel: "", enabled: false, gone: true, calls: 0 }
    providers.set(id, provider)
    provider.calls += 1
    credential(record.credential_id, id).calls += 1

    let product = record.downstream_ids.map((parent) => products.get(parent)).find(Boolean)
    if (!product) {
      // Without the client's record an alias is only certain if it is unique.
      const aliases = [...links.values()].filter((item) => item.provider === id && item.native.includes(record.model ?? ""))
      if (aliases.length === 1) product = aliases[0]!.model
    }
    if (!product) {
      unattributed += 1
      continue
    }
    const used = link(product, id)
    if (record.model && !used.native.includes(record.model)) used.native.push(record.model)
    used.calls += 1
    models.set(product, (models.get(product) ?? 0) + 1)
  }

  // Order both sides so that tracks cross as little as possible.
  const ordered = [...providers.values()].sort((a, b) => Number(a.gone) - Number(b.gone) || b.calls - a.calls)
  const position = new Map(ordered.map((provider, i) => [provider.id, i]))
  const center = (model: string) => {
    let [sum, weight] = [0, 0]
    for (const item of links.values()) {
      if (item.model !== model) continue
      const share = item.calls + 0.1
      sum += position.get(item.provider)! * share
      weight += share
    }
    return sum / weight
  }
  const centers = new Map([...models.keys()].map((model) => [model, center(model)]))
  return {
    models: [...models].map(([name, calls]) => ({ name, calls }))
      .sort((a, b) => centers.get(a.name)! - centers.get(b.name)! || b.calls - a.calls),
    providers: ordered,
    credentials: [...credentials.values()]
      .sort((a, b) => position.get(a.provider)! - position.get(b.provider)! || b.calls - a.calls),
    links: [...links.values()],
    calls: usage.length,
    unattributed,
  }
}
