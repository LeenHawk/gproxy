import type { ConfigDocument, Constraint, Tariff } from "@/api/types"
import { equal, type Change } from "@/lib/document"
import { fromNanos } from "./model"
import { cardsOf, columnPrice, contextsOf, isPlain, pricedModels, type PriceColumn, type PricedModel } from "./price-catalog"

// Changes of prices and limits as their tables show them.

const COLUMNS: PriceColumn[] = ["input_tokens", "output_tokens", "cache_read_tokens", "cache_write", "cache_write1h_tokens"]

const amount = (row: PricedModel | undefined, column: PriceColumn, context: number | null) => {
  const price = row && columnPrice(row, column, context)
  if (!price) return undefined
  const { rate } = price
  const bands = "flat" in rate ? [{ from: 0, nanos: rate.flat }] : "whole" in rate ? rate.whole : rate.graduated
  return `${bands.map(({ from, nanos }) => `${from ? `≥ ${from}: ` : ""}${fromNanos(nanos)}`).join(", ")} ${row.terms!.currency}`
}
const termsOf = (row?: PricedModel) => {
  if (!row?.terms) return row?.tariff ?? null
  const { currency, subscription } = row.terms
  return { currency, subscription, cards: cardsOf(row.terms, row.model).map((card) => ({ ...card, models: null })) }
}

interface PriceChange {
  provider: string
  model: string
  /** The columns that differ. Empty if only other prices do. */
  columns: { column: PriceColumn; context: number | null; before?: string; after?: string }[]
  before: Tariff | null
  after: Tariff | null
}

/** Models whose price differs, and the changes that this does not explain. */
function priceChanges(before: ConfigDocument, after: ConfigDocument, changes: Change[]): { prices: PriceChange[]; rest: Change[] } {
  const touches = ({ path }: Change) => path[0] === "accounting" && (path[1] === "books" || (path[1] === "rules" && path[2] === "prices"))
  if (!changes.some(touches)) return { prices: [], rest: changes }
  const rules = [...before.accounting.rules.prices, ...after.accounting.rules.prices]
  const special = new Set(rules.filter((rule) => !isPlain(rule)).map(({ id }) => id))
  const kept = new Set(rules.flatMap((rule) => (isPlain(rule) || rule.then === "free" ? [] : [rule.then.book])))
  const order = (document: ConfigDocument) => document.accounting.rules.prices.filter(({ id }) => special.has(id)).map(({ id }) => id)
  const rest = changes.filter((change) => !touches(change)
    || (change.path[1] === "books" ? kept.has(String(change.path[2])) : change.path.length > 3 ? special.has(String(change.path[3])) : !equal(order(before), order(after))))
  const keyOf = ({ provider, model }: PricedModel) => JSON.stringify([provider.id, model])
  const old = new Map(pricedModels(before).map((row) => [keyOf(row), row]))
  const next = new Map(pricedModels(after).map((row) => [keyOf(row), row]))
  const prices = [...new Set([...old.keys(), ...next.keys()])].flatMap((key): PriceChange[] => {
    const [a, b] = [old.get(key), next.get(key)]
    if (equal(termsOf(a), termsOf(b))) return []
    const { provider, model } = (b ?? a)!
    return [{
      provider: provider.name || provider.id, model, before: a?.tariff ?? null, after: b?.tariff ?? null,
      columns: [...new Set([a, b].flatMap((row) => (row ? contextsOf(row) : [])))].flatMap((context) =>
        COLUMNS.map((column) => ({ column, context, before: amount(a, column, context), after: amount(b, column, context) }))).filter((item) => item.before !== item.after),
    }]
  })
  return { prices, rest }
}

/** Only the limit tables name limits like this, after the one subject they are for. */
const NAMED = /-(budget|rate|concurrent)-\d+$/

export interface Explained {
  prices: PriceChange[]
  /** IDs of limits with another value. */
  limits: string[]
  rest: Change[]
}

/** The changes an operator made, instead of every place of the document that they touch. */
export function explain(before: ConfigDocument, after: ConfigDocument, changes: Change[]): Explained {
  const { prices, rest } = priceChanges(before, after, changes)
  const isLimit = ({ path }: Change) => path[0] === "accounting" && path[1] === "constraints" && path.length > 2
  const limits = [...new Set(rest.filter(isLimit).map(({ path }) => String(path[2])))]
  return {
    prices, limits,
    rest: rest.filter((change) => {
      const { path } = change
      const rule = path[0] === "accounting" && path[1] === "rules" && path[2] === "limits" && path.length === 4 ? String(path[3]) : null
      return !isLimit(change) && !(rule && NAMED.test(rule) && limits.includes(rule))
    }),
  }
}

type Period = "minute" | "day" | "week" | "month" | "total" | "custom"

/** The number of a limit and what it counts for. */
export function limitText({ kind }: Constraint): { kind: "budget" | "rate" | "concurrent"; amount: string; period?: Period; seconds?: number } {
  if ("rate" in kind) return { kind: "rate", amount: String(kind.rate.maximum), ...(kind.rate.seconds === 60 ? { period: "minute" } : { seconds: kind.rate.seconds }) }
  if ("concurrent" in kind) return { kind: "concurrent", amount: String(kind.concurrent.maximum) }
  const { measure, maximum, window } = kind.budget
  const calendar = "calendar" in window ? window.calendar : null
  return {
    kind: "budget", amount: "money" in measure ? `${fromNanos(maximum)} ${measure.money}` : `${maximum} ${measure.quantity}`,
    period: calendar === "total" ? "total" : calendar && !("fixed" in calendar) ? Object.keys(calendar)[0] as Period : "custom",
  }
}
