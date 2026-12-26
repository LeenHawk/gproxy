import type { ConfigDocument, Provider, RewriteRule } from "@/api/types"
import { equal } from "@/lib/document"
import { rewriteEdit } from "./model"
import { place, PRESETS, withModel, withModelGroup, type Preset } from "./presets"
import { bindingsOf, ownRewrites, withBindings, withoutGroup, withoutSet } from "./sets"

// A variant is a further name of an upstream model with settings of its own. Every
// provider has one rule set for them, with a group for each name.

export type Picks = Record<string, string[]>

const setOf = (provider: string) => `variants-${provider}`

/** The settings that a model name can bring along. */
export const SETTINGS = PRESETS.filter(({ choices }) => choices)

export const rewritesFor = (picks: Picks): RewriteRule[] =>
  SETTINGS.flatMap((preset) => (picks[preset.id]?.length ? preset.groups(picks[preset.id]!).flatMap(({ rewrites }) => rewrites) : []))

function find(document: ConfigDocument, provider: string, name: string) {
  const set = document.rule_sets.find(({ id }) => id === setOf(provider))
  const index = set?.groups.findIndex((group) => group.name === name) ?? -1
  if (!set || index < 0) return undefined
  const rules = document.rewrites.filter((rule) => set.groups[index]!.rewrites.includes(rule.name))
  const scope = rules.map((rule) => /^model\.groups\.(\w+)/.exec(rewriteEdit(rule).when ?? "")?.[1]).find(Boolean)
  return { index, rules, scope }
}

/** What the presets would write for this choice, found among the rewrites. Null if a part is missing. */
function match(rules: RewriteRule[], preset: Preset, choice: string[], scope: string): string[] | null {
  const names = preset.groups(choice).flatMap(({ rewrites }) => rewrites).map((wanted) => {
    const { when, ...edit } = rewriteEdit(wanted)
    const scoped = { ...edit, when: [`model.groups.${scope}`, when].filter(Boolean).join(" && ") }
    return rules.find((rule) => "request" in rule === "request" in wanted && equal(rewriteEdit(rule), scoped))?.name
  })
  return names.every((name) => name !== undefined) ? names : null
}

export interface Variant { picks: Picks; matched: string[] }

/** The settings of a model name. Undefined if it is not a variant. */
export function variantOf(document: ConfigDocument, provider: string, name: string): Variant | undefined {
  const found = find(document, provider, name)
  if (!found) return undefined
  const { rules, scope } = found
  const picks: Picks = {}
  const matched: string[] = []
  if (scope) for (const preset of SETTINGS) {
    const lists = preset.many
      ? rules.map((rule) => rewriteEdit(rule).action).flatMap((action) => (typeof action === "object" && "set" in action && Array.isArray(action.set) && action.set.every((item) => typeof item === "string") ? [action.set as string[]] : []))
      : preset.choices!.map((choice) => [choice])
    for (const choice of lists) {
      const names = match(rules, preset, choice, scope)
      if (!names) continue
      picks[preset.id] = choice
      matched.push(...names)
      break
    }
  }
  return { picks, matched }
}

export const variantText = ({ picks }: Variant) =>
  SETTINGS.filter(({ id }) => picks[id]).map(({ id, name }) => `${name as string}: ${picks[id]!.join(", ")}`).join(" · ")

/** Changes the settings of a variant, or adds it next to the model `like`. Rewrites added by hand stay. */
export function withVariant(document: ConfigDocument, provider: string, name: string, picks: Picks, title: string, like?: string): ConfigDocument {
  const id = setOf(provider)
  let current = like === undefined ? document : withModel(document, provider, name, like)
  if (!current.rule_sets.some((set) => set.id === id)) {
    current = { ...current, rule_sets: [...current.rule_sets, { id, name: title, enabled: true, groups: [] }] }
  }
  if (!bindingsOf(current, provider).some((binding) => binding.rule_set === id)) {
    current = withBindings(current, provider, (list) => [...list, { rule_set: id, enabled: true }])
  }
  const found = find(current, provider, name)
  let scope = found?.scope
  if (!scope) ({ document: current, id: scope } = withModelGroup(current, name))
  const matched = new Set(variantOf(current, provider, name)?.matched)
  if (found && matched.size) {
    const own = new Set(ownRewrites(current, id, found.index).filter((item) => matched.has(item)))
    current = { ...current, rewrites: current.rewrites.filter((rule) => !own.has(rule.name)) }
  }
  const placed = place(current, rewritesFor(picks), `model.groups.${scope}`)
  return { ...placed.document, rule_sets: placed.document.rule_sets.map((set) => {
    if (set.id !== id) return set
    if (!found) return { ...set, groups: [...set.groups, { name, rewrites: placed.names }] }
    return { ...set, groups: set.groups.map((group, index) => (index !== found.index ? group
      : { ...group, rewrites: [...group.rewrites.filter((item) => !matched.has(item)), ...placed.names] })) }
  }) }
}

function withoutVariant(document: ConfigDocument, provider: string, name: string): ConfigDocument {
  const found = find(document, provider, name)
  if (!found) return document
  const id = setOf(provider)
  const last = document.rule_sets.find((set) => set.id === id)?.groups.length === 1
  const next = last ? withoutSet(document, id) : withoutGroup(document, id, found.index)
  const { rules } = next.accounting
  const rest = { ...next, accounting: { ...next.accounting, rules: { ...rules, groups: { ...rules.groups, public_models: rules.groups.public_models.filter((group) => group.id !== found.scope) } } } }
  return new RegExp(`("|model\\.groups\\.)${found.scope}\\b`).test(JSON.stringify(rest)) ? next : rest
}

/** Settings follow a model that is renamed, and go with one that is removed. */
export function followModels(document: ConfigDocument, before: Provider, models: Record<string, string>): ConfigDocument {
  const gone = Object.keys(before.models).filter((name) => !Object.hasOwn(models, name))
  const added = Object.keys(models).filter((name) => !Object.hasOwn(before.models, name))
  const [from, to] = [gone[0], added[0]]
  if (gone.length !== 1 || added.length !== 1 || models[to!] !== before.models[from!]) {
    return gone.reduce((current, name) => withoutVariant(current, before.id, name), document)
  }
  const found = find(document, before.id, from!)
  if (!found) return document
  const { rules } = document.accounting
  return {
    ...document,
    accounting: { ...document.accounting, rules: { ...rules, groups: { ...rules.groups, public_models: rules.groups.public_models.map((group) =>
      (group.id === found.scope && equal(group.members, [{ id: from }]) ? { ...group, name: to!, members: [{ id: to! }] } : group)) } } },
    rule_sets: document.rule_sets.map((set) => (set.id !== setOf(before.id) ? set
      : { ...set, groups: set.groups.map((group, index) => (index === found.index ? { ...group, name: to! } : group)) })),
  }
}
