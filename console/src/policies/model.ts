import type {
  AccountScope, Condition, ConfigDocument, JsonValue, OrganizationChoices, PolicyRules, PriceCondition, RewriteEdit, RewriteRule, Selector,
} from "@/api/types"
import { survives } from "@/lib/document"
import type { Edit } from "@/lib/draft"
import { upstreamModels } from "@/lib/model-routes"
import { namesOnly } from "./applies"

// Reading and changing the policy parts of a configuration document.

export const METRICS = [
  "input_tokens", "output_tokens", "cache_read_tokens", "cache_write_tokens", "cache_write5m_tokens", "cache_write30m_tokens",
  "cache_write1h_tokens", "cache_write12h_tokens", "reasoning_tokens", "image_input_tokens", "image_output_tokens", "video_input_tokens",
  "video_output_tokens", "audio_input_tokens", "cached_audio_input_tokens", "cached_image_input_tokens", "audio_output_tokens", "tool_input_tokens",
  "search_units", "web_searches", "web_fetches", "file_searches", "code_interpreter_sessions", "tool_calls", "images", "videos",
  "audio_characters", "live_milliseconds", "audio_milliseconds", "video_milliseconds", "requests",
]

/** The usual ones. Others can be typed. */
export const OPERATIONS = [
  "generate_content", "count_tokens", "compact_content", "list_models", "get_model", "create_embedding", "rerank", "web_search",
  "create_image", "edit_image", "create_video", "create_speech", "create_transcription", "create_translation", "create_moderation",
  "connect_realtime", "connect_live", "upload_file",
]

/** What the tools of MCP servers do. Only access rules know them. */
export const TOOL_OPERATIONS = ["mcp_read", "mcp_write", "mcp_destructive"]

/** What client programs do with the vendor account beside model calls. Only access rules and key policies know them. */
export const ACCOUNT_OPERATIONS = ["vendor_service", "vendor_service_change"]

// Rules

export const selectAll = <T = string>(): Selector<T> => ({ exclude: { ids: [], groups: [] } })
export const anyRequest = (): Condition => ({
  scope: "any", users: selectAll(), public_models: selectAll(), providers: selectAll(), upstream_models: selectAll(),
})

export type SelectorMode = "all" | "only" | "except"
export const hasExclusions = ({ exclude }: Selector<unknown>) => exclude.ids.length + exclude.groups.length > 0
export const selectorMode = (selector: Selector<unknown>): SelectorMode =>
  selector.ids || selector.groups ? "only" : hasExclusions(selector) ? "except" : "all"

export type ScopeMode = "any" | "personal" | "only" | "except"
export const scopeMode = (scope: AccountScope): ScopeMode =>
  typeof scope === "string" ? scope : "only" in scope ? "only" : "except"
export const scopeIds = (scope: AccountScope): string[] =>
  typeof scope === "string" ? [] : "only" in scope ? scope.only : scope.except

/** Chosen as "only these", but without any, so it could never match. */
export const nothingSelected = (selector: Selector<unknown>) =>
  selectorMode(selector) === "only" && !selector.ids?.length && !selector.groups?.length
export const scopeEmpty = (scope: AccountScope) => typeof scope !== "string" && !scopeIds(scope).length

export function neverMatches(when: Condition): boolean {
  return scopeEmpty(when.scope)
    || [when.users, when.public_models, when.providers, when.upstream_models].some((item) => nothingSelected(item as Selector<unknown>))
    || [when.keys, when.operations, when.credentials].some((list) => list?.length === 0)
}

/** The part of the rules for one organization or user. With `own` the administrators of an organization edit the rules they maintain. */
export interface Within {
  id: string
  own?: OrganizationChoices
  /** It is a user, who is in these groups. */
  groups?: string[]
}
/** Selects the texts about it. */
export const subjectOf = ({ groups }: Within) => (groups ? "user" : "organization")
interface Owned { managed_by?: string }

export const isEditable = (rule: Owned, within?: Within) => (rule.managed_by ?? undefined) === (within?.own ? within.id : undefined)
export const isOnly = (scope: AccountScope, id: string) => scopeMode(scope) === "only" && scopeIds(scope).length === 1 && scopeIds(scope)[0] === id
/** The rule names nobody else, so it need not repeat whom it is for. */
export const scopeGiven = (scope: AccountScope, within?: Within) => !!within && !within.groups && isOnly(scope, within.id)
export const usersGiven = (users: Selector, within?: Within) => !!within?.groups && namesOnly(users, within.id) && !hasExclusions(users)
export function concerns({ managed_by, when: { scope, users } }: Owned & { when: { scope: AccountScope; users: Selector } }, within?: Within): boolean {
  if (!within) return true
  if (within.groups) return !!users.ids?.includes(within.id) || !!users.groups?.some((id) => within.groups?.includes(id))
  return managed_by === within.id || (scopeMode(scope) === "only" && scopeIds(scope).includes(within.id))
}
/** What a new rule starts with. */
export const ownership = (within?: Within): Owned => (within?.own ? { managed_by: within.id } : {})
export const startsWith = (within?: Within): Pick<Condition, "scope" | "users"> => ({
  scope: within && !within.groups ? { only: [within.id] } : "any",
  users: within?.groups ? { ...selectAll(), ids: [within.id] } : selectAll(),
})
export const idWithin = (prefix: string, within?: Within) => (within ? `${within.id}-${within.own ? "own-" : ""}${prefix}` : prefix)

export type RuleList = "permissions" | "management" | "rewrites" | "prices" | "limits"

export function editRules<K extends RuleList>(edit: Edit, list: K, change: (rules: PolicyRules[K]) => PolicyRules[K]): void {
  edit((document) => {
    const { accounting } = document
    return { ...document, accounting: { ...accounting, rules: { ...accounting.rules, [list]: change(accounting.rules[list]) } } }
  })
}

export const editAccounting = (edit: Edit, change: (accounting: ConfigDocument["accounting"]) => Partial<ConfigDocument["accounting"]>) =>
  edit((document) => ({ ...document, accounting: { ...document.accounting, ...change(document.accounting) } }))

export const put = <T extends { id: string }>(list: T[], item: T): T[] =>
  list.some(({ id }) => id === item.id) ? list.map((old) => (old.id === item.id ? item : old)) : [...list, item]

export function move<T>(list: T[], index: number, by: -1 | 1): T[] {
  const next = [...list]
  next.splice(index + by, 0, ...next.splice(index, 1))
  return next
}

/** Rules of every kind and delegations share one set of IDs. */
function ruleIds({ accounting: { rules, constraints } }: ConfigDocument): Set<string> {
  const lists = [rules.delegations, rules.permissions, rules.management, rules.rewrites, rules.prices, rules.limits]
  return new Set([...lists.flatMap((list) => list.map(({ id }) => id)), ...Object.keys(constraints)])
}

export function freeId(document: ConfigDocument, prefix: string): string {
  const used = ruleIds(document)
  let number = 1
  while (used.has(`${prefix}-${number}`)) number += 1
  return `${prefix}-${number}`
}
export const idTaken = (document: ConfigDocument, id: string) => ruleIds(document).has(id)

const unique = (values: string[]) => [...new Set(values)].sort()
export const publicModels = ({ providers }: ConfigDocument) => unique(providers.flatMap(({ models }) => Object.keys(models)))
export const nativeModels = ({ providers }: ConfigDocument) => unique(providers.flatMap(upstreamModels))

// Money, in billionths of the main unit

/** Null unless the text is a plain decimal that a nano count represents exactly. */
export function toNanos(text: string): number | null {
  const match = /^(\d+)(?:\.(\d{1,9}))?$/.exec(text.trim())
  if (!match) return null
  const digits = (match[1] + (match[2] ?? "").padEnd(9, "0")).replace(/^0+(?=\d)/, "")
  const nanos = Number(digits)
  return nanos < 2 ** 63 && survives(digits) ? nanos : null
}

export function fromNanos(nanos: number): string {
  const digits = String(Math.abs(nanos)).padStart(10, "0")
  const decimals = digits.slice(-9).replace(/0+$/, "")
  return `${nanos < 0 ? "-" : ""}${digits.slice(0, -9)}${decimals && `.${decimals}`}`
}

export const always = (): PriceCondition => ({ service_tiers: null, sizes: null, qualities: null, min_context: null })
export const isAlways = (when: PriceCondition) => Object.values(when).every((value) => value === null)

/** Currencies of the price books. */
export const currencies = ({ accounting: { books } }: ConfigDocument): string[] => unique(books.map(({ terms }) => terms.currency))

/** Those that the price rules select. A money budget must use one of them. */
export function chargedCurrencies({ accounting: { books, rules } }: ConfigDocument): string[] {
  const used = new Set(rules.prices.flatMap(({ disabled, then }) => (disabled || then === "free" ? [] : [then.book])))
  return unique(books.filter(({ id }) => used.has(id)).map(({ terms }) => terms.currency))
}

// Rewrites

export const rewriteEdit = (rule: RewriteRule): RewriteEdit => ("request" in rule ? rule.request : rule.response)

export type Scalar = string | number | boolean | null
export interface Clause {
  field: string
  op: string
  value: Scalar
}

const TERM = /\s*(!?)([A-Za-z][\w.]*)(?:\s*(==|=~|!=|<=|>=|<|>)\s*("(?:[^"\\]|\\.)*"|-?\d+(?:\.\d+)?|true|false|null))?\s*(&&|$)/y
const HAS = /\s*(!?has)\(\s*([A-Za-z][\w.]*)\s*\)\s*(&&|$)/y

/** Comparisons and `has` tests joined by "and". Null for any expression beyond that. */
export function parseClauses(source: string): Clause[] | null {
  const clauses: Clause[] = []
  let at = 0
  for (;;) {
    HAS.lastIndex = TERM.lastIndex = at
    const has = HAS.exec(source)
    if (has) {
      clauses.push({ field: has[2]!, op: has[1]!, value: null })
      if (!has[3]) return clauses
      at += has[0].length
      continue
    }
    const match = TERM.exec(source)
    if (!match) return null
    const [text, not, field = "", op, literal = "", next] = match
    if ((not && op) || /^(true|false|null)$/.test(field) || (op === "=~" && !literal.startsWith('"'))) return null
    try {
      clauses.push({ field, op: op ?? "==", value: op ? JSON.parse(literal) as Scalar : !not })
    } catch {
      return null
    }
    if (next !== "&&") return clauses
    at += text.length
  }
}

export const formatClauses = (clauses: Clause[]): string =>
  clauses.map(({ field, op, value }) => (op.endsWith("has") ? `${op}(${field})` : `${field} ${op} ${JSON.stringify(value)}`)).join(" && ")

export type ValueKind = "text" | "number" | "boolean" | "null" | "list" | "other"
export function valueKind(value: JsonValue): ValueKind {
  if (value === null) return "null"
  if (Array.isArray(value)) return value.every((item) => typeof item === "string") ? "list" : "other"
  return typeof value === "string" ? "text" : typeof value === "object" ? "other" : typeof value as "number" | "boolean"
}

const MENTIONS = /\b(?:changed|original|vars)\.(?:\w+\.)?(\w+)(?![\w.])/g

/** The rewrites whose results this one reads. */
export function rewriteSources(rule: RewriteRule): string[] {
  const { when, action } = rewriteEdit(rule)
  const source = typeof action === "string" ? "" : "restore" in action ? action.restore : "set_from" in action ? action.set_from : ""
  return [...(source ? [source.split(".").at(-1)!] : []), ...[...(when ?? "").matchAll(MENTIONS)].map((match) => match[1]!)]
}

/** Where a rewrite is named, apart from the rules that apply it. */
export function rewriteUses(document: ConfigDocument, name: string): string[] {
  const mentions = new RegExp(`\\b(changed|original|vars)\\.(\\w+\\.)?${name}(?![\\w.])`)
  const rewrites = document.rewrites.filter((rule) => {
    const { when, action } = rewriteEdit(rule)
    const source = typeof action === "string" ? "" : "restore" in action ? action.restore : "set_from" in action ? action.set_from : ""
    return rule.name !== name && (source.split(".").at(-1) === name || (when && mentions.test(when)))
  }).map((rule) => rule.name)
  const offers = Object.entries(document.offers).filter(([, offer]) => offer.rewrites.includes(name)).map(([organization]) => organization)
  return [...rewrites, ...offers]
}
