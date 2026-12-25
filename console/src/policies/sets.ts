import type { ConfigDocument, Provider } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { equal } from "@/lib/document"
import { adopt, type Preset } from "./presets"

// Reading and changing the rule sets of a configuration document.

export type RuleSet = ConfigDocument["rule_sets"][number]
export type Binding = ConfigDocument["provider_rule_sets"][string][number]

export const bindingsOf = (document: ConfigDocument, provider: string): Binding[] => document.provider_rule_sets[provider] ?? []

export const usersOf = (document: ConfigDocument, set: string): Provider[] =>
  document.providers.filter(({ id }) => bindingsOf(document, id).some((binding) => binding.rule_set === set))

/** The rewrites that reach a provider through a rule set. */
export function boundRewrites(document: ConfigDocument): string[] {
  const used = new Set(Object.values(document.provider_rule_sets).flat().filter(({ enabled }) => enabled).map((binding) => binding.rule_set))
  return document.rule_sets.filter((set) => set.enabled && used.has(set.id)).flatMap((set) => set.rewrites)
}

export function withBindings(document: ConfigDocument, provider: string, change: (bindings: Binding[]) => Binding[]): ConfigDocument {
  const { [provider]: current = [], ...others } = document.provider_rule_sets
  const next = change(current)
  return { ...document, provider_rule_sets: next.length ? { ...others, [provider]: next } : others }
}

export const editSet = (edit: Edit, id: string, change: (set: RuleSet) => Partial<RuleSet>) =>
  edit((document) => ({ ...document, rule_sets: document.rule_sets.map((set) => (set.id === id ? { ...set, ...change(set) } : set)) }))

/** The set disappears from every provider with it. Its rewrites stay. */
export function withoutSet(document: ConfigDocument, id: string): ConfigDocument {
  const bindings = Object.entries(document.provider_rule_sets)
    .map(([provider, list]) => [provider, list.filter((binding) => binding.rule_set !== id)] as const)
    .filter(([, list]) => list.length)
  return { ...document, rule_sets: document.rule_sets.filter((set) => set.id !== id), provider_rule_sets: Object.fromEntries(bindings) }
}

/** An empty set, or one from a preset. A set with the same rewrites is used again. */
export function withSet(document: ConfigDocument, name: string, preset?: Preset): { document: ConfigDocument; id: string } {
  const { rewrites, names } = preset ? adopt(document, preset) : { rewrites: document.rewrites, names: [] }
  const same = preset && document.rule_sets.find((set) => equal(set.rewrites, names))
  if (same) return { document, id: same.id }
  let number = 1
  while (document.rule_sets.some((set) => set.id === `rules-${number}`)) number += 1
  const id = `rules-${number}`
  return { id, document: { ...document, rewrites, rule_sets: [...document.rule_sets, { id, name, enabled: true, rewrites: names }] } }
}
