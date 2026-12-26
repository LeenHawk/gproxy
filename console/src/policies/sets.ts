import type { ConfigDocument, Provider, RewriteEdit } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { equal } from "@/lib/document"
import { rewriteSources } from "./model"
import { adopt, type Picked } from "./presets"

// Reading and changing the rule sets of a configuration document.

export type RuleSet = ConfigDocument["rule_sets"][number]
export type RewriteGroup = RuleSet["groups"][number]
export type Binding = ConfigDocument["provider_rule_sets"][string][number]

export const bindingsOf = (document: ConfigDocument, provider: string): Binding[] => document.provider_rule_sets[provider] ?? []

export const rewritesOf = (set: RuleSet): string[] => set.groups.flatMap(({ rewrites }) => rewrites)

export const usersOf = (document: ConfigDocument, set: string): Provider[] =>
  document.providers.filter(({ id }) => bindingsOf(document, id).some((binding) => binding.rule_set === set))

/** The rewrites that reach a provider through a rule set. */
export function boundRewrites(document: ConfigDocument): string[] {
  const used = new Set(Object.values(document.provider_rule_sets).flat().filter(({ enabled }) => enabled).map((binding) => binding.rule_set))
  return document.rule_sets.filter((set) => set.enabled && used.has(set.id)).flatMap(rewritesOf)
}

export function withBindings(document: ConfigDocument, provider: string, change: (bindings: Binding[]) => Binding[]): ConfigDocument {
  const { [provider]: current = [], ...others } = document.provider_rule_sets
  const next = change(current)
  return { ...document, provider_rule_sets: next.length ? { ...others, [provider]: next } : others }
}

export const editSet = (edit: Edit, id: string, change: (set: RuleSet) => Partial<RuleSet>) =>
  edit((document) => ({ ...document, rule_sets: document.rule_sets.map((set) => (set.id === id ? { ...set, ...change(set) } : set)) }))

export const editGroup = (edit: Edit, id: string, index: number, change: (group: RewriteGroup) => Partial<RewriteGroup>) =>
  editSet(edit, id, ({ groups }) => ({ groups: groups.map((group, i) => (i === index ? { ...group, ...change(group) } : group)) }))

/** The rewrites of a set, or of one of its groups, that nothing else uses. */
export function ownRewrites(document: ConfigDocument, id: string, group?: number): string[] {
  const groups = document.rule_sets.find((set) => set.id === id)?.groups ?? []
  const going = groups.filter((_, index) => group === undefined || index === group)
  const own = new Set(going.flatMap(({ rewrites }) => rewrites))
  const rules = new Map(document.rewrites.map((rule) => [rule.name, rule]))
  const used = [
    ...document.rule_sets.filter((set) => set.id !== id).flatMap(rewritesOf),
    ...groups.filter((item) => !going.includes(item)).flatMap(({ rewrites }) => rewrites),
    ...document.accounting.rules.rewrites.flatMap(({ then }) => then),
    ...Object.values(document.offers).flatMap(({ rewrites }) => rewrites),
    ...document.rewrites.filter(({ name }) => !own.has(name)).flatMap(rewriteSources),
  ]
  // A rewrite that stays keeps those it reads from.
  for (let name = used.pop(); name !== undefined; name = used.pop()) {
    const rule = own.delete(name) && rules.get(name)
    if (rule) used.push(...rewriteSources(rule))
  }
  return [...own].filter((name) => rules.has(name))
}

/** The set disappears from every provider, together with the rewrites only it used. */
export function withoutSet(document: ConfigDocument, id: string): ConfigDocument {
  const own = new Set(ownRewrites(document, id))
  const bindings = Object.entries(document.provider_rule_sets)
    .map(([provider, list]) => [provider, list.filter((binding) => binding.rule_set !== id)] as const)
    .filter(([, list]) => list.length)
  return {
    ...document,
    rewrites: document.rewrites.filter(({ name }) => !own.has(name)),
    rule_sets: document.rule_sets.filter((set) => set.id !== id),
    provider_rule_sets: Object.fromEntries(bindings),
  }
}

/** The group disappears with the rewrites only it used. */
export function withoutGroup(document: ConfigDocument, id: string, index: number): ConfigDocument {
  const own = new Set(ownRewrites(document, id, index))
  return {
    ...document,
    rewrites: document.rewrites.filter(({ name }) => !own.has(name)),
    rule_sets: document.rule_sets.map((set) => (set.id === id ? { ...set, groups: set.groups.filter((_, i) => i !== index) } : set)),
  }
}

/** An empty set, or one from a preset. A set with the same rewrites is used again. */
export function withSet(document: ConfigDocument, name: string, picked?: Picked): { document: ConfigDocument; id: string } {
  const { document: current, groups } = picked ? adopt(document, picked) : { document, groups: [] }
  const names = groups.flatMap(({ rewrites }) => rewrites)
  const same = picked && current.rule_sets.find((set) => equal(rewritesOf(set), names))
  if (same) return { document: current, id: same.id }
  let number = 1
  while (current.rule_sets.some((set) => set.id === `rules-${number}`)) number += 1
  const id = `rules-${number}`
  return { id, document: { ...current, rule_sets: [...current.rule_sets, { id, name, enabled: true, groups }] } }
}

/** The groups of a preset, after those the set has. Rewrites already in the set are not repeated. */
export function withPreset(document: ConfigDocument, id: string, picked: Picked): ConfigDocument {
  const { document: current, groups } = adopt(document, picked)
  return { ...current, rule_sets: current.rule_sets.map((set) => {
    if (set.id !== id) return set
    const present = new Set(rewritesOf(set))
    const added = groups.map((group) => ({ ...group, rewrites: group.rewrites.filter((name) => !present.has(name)) })).filter(({ rewrites }) => rewrites.length)
    return { ...set, groups: [...set.groups, ...added] }
  }) }
}

/** Every rewrite of the group applies under this condition. */
export function withCondition(document: ConfigDocument, id: string, index: number, when: string | undefined): ConfigDocument {
  const names = new Set(document.rule_sets.find((set) => set.id === id)?.groups[index]?.rewrites)
  const change = ({ when: _, ...others }: RewriteEdit): RewriteEdit => (when ? { ...others, when } : others)
  return { ...document, rewrites: document.rewrites.map((rule) => (!names.has(rule.name) ? rule
    : "request" in rule ? { ...rule, request: change(rule.request) } : { ...rule, response: change(rule.response) })) }
}
