import type { ConfigDocument } from "@/api/types"
import { routeOf, type RouteMember } from "@/lib/model-routes"
import { followModels } from "./variants"

/** Settings follow the public models of a provider. `renamed` maps old names to new ones. */
export function changeModels(document: ConfigDocument, id: string, change: (entries: [string, string][]) => [string, string][], renamed: Record<string, string> = {}): ConfigDocument {
  const before = document.providers.find((provider) => provider.id === id)
  if (!before) return document
  const models = Object.fromEntries(change(Object.entries(before.models)))
  const routes = Object.fromEntries(Object.entries(before.model_routes ?? {}).map(([name, route]) => [renamed[name] ?? name, route]).filter(([name]) => Object.hasOwn(models, name as string)))
  const next = followModels(document, before, models)
  return { ...next, providers: next.providers.map((provider) => {
    if (provider.id !== id) return provider
    const { model_routes: _, ...others } = provider
    return { ...others, models, ...(Object.keys(routes).length && { model_routes: routes }) }
  }) }
}

export const withoutModel = (document: ConfigDocument, provider: string, name: string) =>
  changeModels(document, provider, (entries) => entries.filter(([key]) => key !== name))

/** `before` is the name of the route so far. Providers without a member stop serving it. */
export function saveRoute(document: ConfigDocument, before: string | null, name: string, members: RouteMember[]): ConfigDocument {
  return document.providers.reduce((current, { id, models }) => {
    const own = members.filter(({ provider }) => provider === id)
    let next = current
    if (before !== null && before !== name && Object.hasOwn(models, before)) {
      if (own.length) {
        next = withoutModel(next, id, name)
        next = changeModels(next, id, (entries) => entries.map(([key, value]) => [key === before ? name : key, value]), { [before]: name })
      } else next = withoutModel(next, id, before)
    }
    if (!own.length) return Object.hasOwn(models, name) ? withoutModel(next, id, name) : next
    // An entry of its own tells a route with one model from an ordinary model.
    const route = routeOf(own) ?? (members.length === 1 ? { tier: 0 } : undefined)
    return { ...next, providers: next.providers.map((provider) => {
      if (provider.id !== id) return provider
      const { model_routes: { [name]: _, ...others } = {}, ...rest } = provider
      const routes = route ? { ...others, [name]: route } : others
      return { ...rest, models: { ...rest.models, [name]: own[0]!.model }, ...(Object.keys(routes).length && { model_routes: routes }) }
    }) }
  }, document)
}

/** The member that serves its own name, with or without a prefix. It stays an ordinary model when the route goes. */
export const keeperOf = (name: string, members: RouteMember[]) => members.find(({ model }) => name === model || name.endsWith(`/${model}`))

export function removeRoute(document: ConfigDocument, name: string, members: RouteMember[]): ConfigDocument {
  const keeper = keeperOf(name, members)
  const next = saveRoute(document, name, name, keeper ? [{ ...keeper, tier: 0, weight: null }] : [])
  return { ...next, providers: next.providers.map((provider) => {
    if (provider.id !== keeper?.provider) return provider
    const { model_routes: { [name]: _, ...routes } = {}, ...rest } = provider
    return { ...rest, ...(Object.keys(routes).length && { model_routes: routes }) }
  }) }
}
