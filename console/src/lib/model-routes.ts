import type { ModelRoute, Provider, Upstream } from "@/api/types"

/** One native model of a provider behind a public model. */
export interface Member {
  model: string
  tier: number
  weight: number | null
}

export function membersOf(native: string, route?: ModelRoute | null): Member[] {
  const member = (model: string, { tier = 0, weight = null }: { tier?: number; weight?: number | null }) => ({ model, tier, weight })
  return [member(native, route ?? {}), ...(route?.alternatives ?? []).map((other) => member(other.model, other))]
}

/** Nothing if the plain mapping says it all. The shape is the one the gateway stores. */
export function routeOf([first, ...others]: Member[]): ModelRoute | undefined {
  if (!first || (!first.tier && first.weight === null && !others.length)) return undefined
  const settings = ({ tier, weight }: Member) => ({ tier, ...(weight === null ? {} : { weight }) })
  return {
    ...settings(first),
    ...(others.length ? { alternatives: others.map((other) => ({ model: other.model, ...settings(other) })) } : {}),
  }
}

/** Every native model that requests to this provider can reach. */
export const upstreamModels = ({ models, model_routes }: Pick<Provider, "models" | "model_routes">): string[] =>
  [...new Set(Object.entries(models).flatMap(([name, native]) => membersOf(native, model_routes?.[name]).map(({ model }) => model)))]

export interface RouteMember extends Member {
  provider: string
}

export interface PublicRoute {
  name: string
  /** By tier. */
  members: RouteMember[]
}

/** Everything that serves a public model, in the order it is tried. */
export const routeMembers = (providers: Provider[], name: string): RouteMember[] =>
  providers.flatMap((provider) => {
    const native = Object.hasOwn(provider.models, name) ? provider.models[name] : undefined
    return native === undefined ? [] : membersOf(native, provider.model_routes?.[name]).map((member) => ({ ...member, provider: provider.id }))
  }).sort((a, b) => a.tier - b.tier)

/** Public models with several members, or with settings of their own. */
export function routesOf(providers: Provider[]): PublicRoute[] {
  const count = new Map<string, number>()
  for (const { models, model_routes } of providers) {
    for (const name of Object.keys(models)) count.set(name, (count.get(name) ?? 0) + (model_routes?.[name] ? 2 : 1))
  }
  return [...count].filter(([, number]) => number > 1).map(([name]) => ({ name, members: routeMembers(providers, name) }))
    .sort((a, b) => a.name.localeCompare(b.name))
}

export function findRoute(providers: Provider[], name: string): PublicRoute | undefined {
  const members = routeMembers(providers, name)
  return members.length > 1 || providers.some(({ models, model_routes }) => Object.hasOwn(models, name) && model_routes?.[name]) ? { name, members } : undefined
}

/** The place of each tier: 0 is the main one. Unused numbers between tiers do not count. */
export function placesOf(members: Member[]): number[] {
  const tiers = [...new Set(members.map(({ tier }) => tier))].sort((a, b) => a - b)
  return members.map(({ tier }) => tiers.indexOf(tier))
}

/** The gateway reports no state for credentials of an unpublished provider. */
export const usableCredential = ({ credentials }: Provider, upstreams: Upstream[] = []) => credentials.find(({ id }) => {
  const upstream = upstreams.find((item) => item.credential_id === id)
  return !upstream || (upstream.enabled && upstream.invalid === null)
})
