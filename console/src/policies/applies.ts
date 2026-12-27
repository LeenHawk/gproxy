import type { Condition, ConfigDocument, ModelMember, PolicyRules, Provider, QuotaScope, Selector } from "@/api/types"
import { upstreamModels } from "@/lib/model-routes"

// Which limits reach a provider. The same rules as gyrcora-billing/src/policy/condition.rs.

export type LimitRule = PolicyRules["limits"][number]

/** These count what goes upstream. The others count callers. */
export const isUpstream = (scope: QuotaScope): scope is Extract<QuotaScope, "provider" | "credential" | "account"> =>
  scope === "provider" || scope === "credential" || scope === "account"

function selects<T>(selector: Selector<T>, same: (id: T) => boolean, groups: string[]): boolean {
  const any = (ids: T[] = [], chosen: string[] = []) => ids.some(same) || chosen.some((id) => groups.includes(id))
  return ((!selector.ids && !selector.groups) || any(selector.ids, selector.groups)) && !any(selector.exclude.ids, selector.exclude.groups)
}

export function allows({ accounting }: ConfigDocument, { providers }: Condition, { id, channel }: Provider): boolean {
  const groups = accounting.rules.groups.providers.filter(({ members }) => members.some((item) => ("id" in item ? item.id === id : item.channel === channel)))
  return selects(providers, (item) => item === id, groups.map((group) => group.id))
}

function modelTest(member: ModelMember): (model: string) => boolean {
  if ("id" in member) return (model) => model === member.id
  if ("prefix" in member) return (model) => model.startsWith(member.prefix)
  const pattern = member.glob.replace(/[\\^$.+()[\]{}|]/g, "\\$&").replaceAll("*", ".*").replaceAll("?", ".")
  const whole = new RegExp(`^${pattern}$`, "su")
  return (model) => whole.test(model)
}

export function reaches(document: ConfigDocument, when: Condition, provider: Provider): boolean {
  const { id, credentials } = provider
  if (!allows(document, when, provider)) return false
  if (when.credentials && !credentials.some((item) => when.credentials?.includes(item.id))) return false
  const { ids, groups, exclude } = when.upstream_models
  if (!ids && !groups && !exclude.ids.length && !exclude.groups.length) return true
  const tests = document.accounting.rules.groups.upstream_models.map((group) => ({
    id: group.id, tests: group.members.filter((item) => item.provider === id).map((item) => modelTest(item.model)),
  }))
  return upstreamModels(provider).some((model) => selects(
    when.upstream_models,
    (item) => item.provider === id && item.model === model,
    tests.filter((group) => group.tests.some((test) => test(model))).map((group) => group.id),
  ))
}

export const namesOnly = ({ ids, groups }: Selector, id: string) => ids?.length === 1 && ids[0] === id && !groups?.length

/** Whatever else is configured, the rule never leaves this provider. */
function belongsTo(document: ConfigDocument, { when, then }: LimitRule, provider: Provider): boolean {
  if (namesOnly(when.providers, provider.id)) return true
  const { ids, groups } = when.upstream_models
  const bound = (!!ids?.length && !groups?.length && ids.every((item) => item.provider === provider.id))
    || (then === "upstream" && !!when.credentials?.length && when.credentials.every((id) => provider.credentials.some((item) => item.id === id)))
  return bound && allows(document, when, provider)
}

/** Limits on callers are left out unless they are made for this provider. */
export function limitsOf(document: ConfigDocument, provider: Provider): { own: LimitRule[]; broader: LimitRule[] } {
  const all = document.accounting.rules.limits
  const own = all.filter((rule) => belongsTo(document, rule, provider))
  return { own, broader: all.filter((rule) => rule.then === "upstream" && !own.includes(rule) && reaches(document, rule.when, provider)) }
}
