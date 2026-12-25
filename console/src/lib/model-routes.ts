import type { ModelRoute, Provider } from "@/api/types"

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
