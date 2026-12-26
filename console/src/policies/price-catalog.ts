import type { Condition, ConfigDocument, PolicyRules, Price, PriceBook, PriceCard, Provider, Tariff } from "@/api/types"
import { equal } from "@/lib/document"
import { upstreamModels } from "@/lib/model-routes"
import { reaches } from "./applies"
import { always, anyRequest, freeId, hasExclusions, isAlways, put, selectAll, selectorMode, toNanos } from "./model"

/** Quantity, USD per million (per search), and the smallest prompt it is for. */
type CatalogPrice = [metric: string, amount: string, context?: number]

export interface CatalogEntry {
  /** The page with the published price. */
  source: string
  prices: CatalogPrice[]
}

interface Catalog {
  fetched_at: string
  models: Record<string, CatalogEntry>
}

export const loadCatalog = async (): Promise<Catalog> => JSON.parse((await import("./price-catalog.json?raw")).default) as Catalog

export interface Offer {
  provider: Provider
  model: string
  /** Null if the catalog has no such model. */
  found: { name: string; entry: CatalogEntry; exact: boolean } | null
  /** What applies to it now. Null without a price rule. */
  current: Tariff | null
}

const VERSION = /^[-@](\d{8}|\d{4}-\d{2}-\d{2})$/

/** Some vendors write 4-5 where others write 4.5. */
const plain = (name: string) => name.toLowerCase().replaceAll(".", "-")

/** The same name, or else the longest one that this name contains. */
function find({ models }: Catalog, model: string): Offer["found"] {
  const name = plain(model.slice(model.lastIndexOf("/") + 1))
  const inside = (item: string) => {
    const at = name.indexOf(item)
    return at >= 0 && !/[a-z0-9]/.test(name.charAt(at - 1) + name.charAt(at + item.length))
  }
  const [best] = Object.keys(models).filter((item) => inside(plain(item))).sort((a, b) => b.length - a.length)
  if (!best) return null
  const rest = name.replace(plain(best), "")
  return { name: best, entry: models[best]!, exact: !rest || (name.startsWith(plain(best)) && VERSION.test(rest)) }
}

/** Rules for some callers or operations are exceptions, which stay in front. */
const isGeneral = ({ scope, users, public_models, keys, operations, credentials }: Condition) =>
  scope === "any" && selectorMode(users) === "all" && selectorMode(public_models) === "all" && !keys && !operations && !credentials

type PriceRule = PolicyRules["prices"][number]

/** It only gives a price to some models of some providers, so the price table shows it. */
export function isPlain({ disabled, managed_by, when }: PriceRule): boolean {
  const { providers, upstream_models: models } = when
  return !disabled && !managed_by && isGeneral(when) && !!models.ids && !models.groups && !hasExclusions(models)
    && !providers.groups && !hasExclusions(providers)
}

const pairOf = (provider: string, model: string) => JSON.stringify([provider, model])

const applies = (document: ConfigDocument, when: Condition, provider: Provider, model: string) =>
  isGeneral(when) && reaches(document, when, { ...provider, models: { [model]: model }, model_routes: {} })

export function offersOf(document: ConfigDocument, catalog: Catalog, providers: Provider[]): Offer[] {
  const { prices } = document.accounting.rules
  return providers.flatMap((provider) => [...new Set(upstreamModels(provider))].sort().map((model) => ({
    provider, model,
    found: find(catalog, model),
    current: prices.find((rule) => !rule.disabled && applies(document, rule.when, provider, model))?.then ?? null,
  })))
}

/** The published price of a model, if its name leaves no doubt. */
export function listed(catalog: Catalog, model: string): { name: string; source: string; card: PriceCard } | undefined {
  const found = find(catalog, model)
  return found ? { name: found.name, source: found.entry.source, card: cardOf(found.entry, [model]) } : undefined
}

/** The same price of tokens, for a million of them. */
export function perMillion(price: Price): Price {
  const { rate, per, metric, increment } = price
  if (!("flat" in rate) || increment || !metric.endsWith("_tokens") || 1_000_000 % per) return price
  const flat = rate.flat * (1_000_000 / per)
  return Number.isSafeInteger(flat) ? { ...price, rate: { flat }, per: 1_000_000 } : price
}

/** What applies to the model of a provider now, with the price book. */
export function priceOf(document: ConfigDocument, provider: Provider, model: string): { tariff: Tariff | null; terms?: PriceBook } {
  const tariff = document.accounting.rules.prices.find((rule) => !rule.disabled && applies(document, rule.when, provider, model))?.then ?? null
  return { tariff, terms: tariff && tariff !== "free" ? document.accounting.books.find(({ id }) => id === tariff.book)?.terms : undefined }
}

export interface PricedModel {
  provider: Provider
  model: string
  tariff: Tariff | null
  terms?: PriceBook
}

/** Every model of every provider with what applies to it, also those that only a price names. */
export function pricedModels(document: ConfigDocument): PricedModel[] {
  const { books, rules } = document.accounting
  const terms = new Map(books.map((book) => [book.id, book.terms]))
  const named = new Map<string, { index: number; model: string; provider: string }>()
  const broad: { index: number; rule: PriceRule }[] = []
  rules.prices.forEach((rule, index) => {
    if (isPlain(rule)) for (const { provider, model } of rule.when.upstream_models.ids!) {
      const key = pairOf(provider, model)
      if (!named.has(key) && (rule.when.providers.ids?.includes(provider) ?? true)) named.set(key, { index, model, provider })
    }
    else if (!rule.disabled && isGeneral(rule.when)) broad.push({ index, rule })
  })
  const extra = new Map<string, string[]>()
  for (const { provider, model } of named.values()) extra.set(provider, [...(extra.get(provider) ?? []), model])
  return document.providers.flatMap((provider) => {
    const models = new Set([...upstreamModels(provider), ...(extra.get(provider.id) ?? [])])
    const priced = [...models].map((model) => {
      const at = named.get(pairOf(provider.id, model))?.index ?? Infinity
      const rule = broad.find(({ index, rule }) => index < at && applies(document, rule.when, provider, model))?.rule ?? rules.prices[at]
      const tariff = rule?.then ?? null
      return { provider, model, tariff, terms: tariff && tariff !== "free" ? terms.get(tariff.book) : undefined }
    })
    return priced.sort((a, b) => Number(!a.tariff) - Number(!b.tariff) || a.model.localeCompare(b.model))
  })
}

const CACHE_WRITES = ["cache_write5m_tokens", "cache_write_tokens", "cache_write30m_tokens"]
const rateOf = ({ rate }: Price) => ("flat" in rate ? rate.flat : null)
/** The price has no other condition than this context size. */
const isAt = ({ when }: Price, context: number | null) => isAlways({ ...when, min_context: null }) && when.min_context === context
const plainPrice = (card: PriceCard | undefined, metric: string, context: number | null) => card?.prices.find((price) => price.metric === metric && isAt(price, context))

/** The card for every operation. */
export const baseCard = ({ terms, model }: PricedModel): PriceCard | undefined =>
  terms && cardsOf(terms, model).find(({ operations }) => !operations)

export type PriceColumn = "input_tokens" | "output_tokens" | "cache_read_tokens" | "cache_write" | "cache_write1h_tokens"

/** The context sizes from which other prices apply, the base first. */
export const contextsOf = (row: PricedModel): (number | null)[] => [null, ...[...new Set((baseCard(row)?.prices ?? [])
  .flatMap((price) => (price.when.min_context !== null && isAt(price, price.when.min_context) ? [price.when.min_context] : [])))].sort((a, b) => a - b)]

/** The price of a column for a million tokens. */
export function columnPrice(row: PricedModel, column: PriceColumn, context: number | null = null): Price | undefined {
  const card = baseCard(row)
  const found = column !== "cache_write" ? plainPrice(card, column, context)
    : CACHE_WRITES.map((metric) => plainPrice(card, metric, context)).find((price) => price && rateOf(price) !== 0) ?? plainPrice(card, "cache_write_tokens", context)
  return found && perMillion(found)
}

/** Changes one price of a model at a provider. Without any price left, the model has none. */
export function setColumn(document: ConfigDocument, provider: Provider, model: string, column: PriceColumn, nanos: number | null, context: number | null = null): ConfigDocument {
  const row = { provider, model, ...priceOf(document, provider, model) }
  const cards = row.terms ? cardsOf(row.terms, model) : []
  const old = baseCard(row)
  const card: PriceCard = old ?? { models: [model], operations: null, adjustments: [], context: ["input_tokens", "cache_read_tokens", "cache_write_tokens"], mixed_cache: "total", prices: [] }
  const before = columnPrice(row, column, context)
  const flat = (metric: string, rate: number) => ({ metric, when: { ...always(), min_context: context }, rate: { flat: rate }, per: 1_000_000, increment: null }) as Price
  // Cache writes of the same price stay equal.
  const same = (price: Price) => isAt(price, context) && (column === "cache_write"
    ? price.metric.startsWith("cache_write") && !!before && rateOf(perMillion(price)) === rateOf(before) : price.metric === column)
  let prices = card.prices.map(perMillion).flatMap((price) => (!same(price) ? [price] : nanos === null ? [] : [{ ...price, rate: { flat: nanos }, per: 1_000_000 }]))
  if (nanos !== null && !card.prices.some(same)) prices.push(flat(column === "cache_write" ? "cache_write_tokens" : column, nanos))
  if (!old) prices = [...prices, ...["input_tokens", "output_tokens"].filter((metric) => metric !== column).map((metric) => flat(metric, 0))]
  if (prices.every((price) => rateOf(price) === 0) && nanos === null) return withoutPrice(document, provider, model)
  const { currency = "USD", subscription = false } = row.terms ?? {}
  return applyPrices(document, [{ provider, model, cards: [...cards.filter((item) => item !== old), { ...card, models: [model], prices: inOrder(prices) }] }],
    { id: `models-${provider.id}`, currency, subscription })
}

/** Leaves these models out of the rules that only name models. */
function strip(rules: PriceRule[], pairs: Set<string>): PriceRule[] {
  return rules.flatMap((rule) => {
    if (!isPlain(rule)) return [rule]
    const models = rule.when.upstream_models
    const ids = models.ids!.filter(({ provider, model }) => !pairs.has(pairOf(provider, model)))
    if (ids.length === models.ids!.length) return [rule]
    return ids.length ? [{ ...rule, when: { ...rule.when, upstream_models: { ...models, ids } } }] : []
  })
}

/** Removes the price books that only the rules before the change used. */
export function pruneBooks(books: ConfigDocument["accounting"]["books"], before: PriceRule[], after: PriceRule[]) {
  const used = (rules: PriceRule[]) => new Set(rules.flatMap(({ then }) => (then === "free" ? [] : [then.book])))
  const [old, now] = [used(before), used(after)]
  return books.filter(({ id }) => !old.has(id) || now.has(id))
}

export function withoutPrice(document: ConfigDocument, provider: Provider, model: string): ConfigDocument {
  const { accounting } = document
  const before = accounting.rules.prices
  const prices = strip(before, new Set([pairOf(provider.id, model)]))
  return { ...document, accounting: { ...accounting, books: pruneBooks(accounting.books, before, prices), rules: { ...accounting.rules, prices } } }
}

/** The published price for exactly this model. */
export function exactOffer(catalog: Catalog, provider: Provider, model: string): Offer | undefined {
  const found = find(catalog, model)
  return found?.exact ? { provider, model, found, current: null } : undefined
}

/** The first price that matches applies, so a price goes before the ones that cover all of its cases. */
export const inOrder = (prices: Price[]): Price[] => {
  const within = (wide: string[] | null, narrow: string[] | null) => wide === null || (narrow !== null && narrow.every((name) => wide.includes(name)))
  const covers = (wide: Price, narrow: Price) => wide.metric === narrow.metric
    && within(wide.when.service_tiers, narrow.when.service_tiers) && within(wide.when.sizes, narrow.when.sizes) && within(wide.when.qualities, narrow.when.qualities)
    && (wide.when.min_context === null || (narrow.when.min_context !== null && narrow.when.min_context >= wide.when.min_context))
  const result: Price[] = []
  for (const price of prices) {
    const index = result.findIndex((item) => covers(item, price) && !covers(price, item))
    result.splice(index < 0 ? result.length : index, 0, price)
  }
  return result
}

/** The cards of a model, with the one for every operation in front. */
export const cardsOf = ({ cards }: PriceBook, model: string): PriceCard[] =>
  cards.filter(({ models }) => !models || models.includes(model)).sort((a, b) => Number(!!a.operations) - Number(!!b.operations))

export const basePrice = ({ prices }: CatalogEntry, metric: string) => prices.find(([name, , context]) => name === metric && !context)?.[1]

function cardOf({ prices }: CatalogEntry, models: string[]): PriceCard {
  return {
    models, operations: null, adjustments: [], context: ["input_tokens", "cache_read_tokens", "cache_write_tokens"], mixed_cache: "total",
    prices: prices.map(([metric, amount, context]) => ({
      metric, when: { ...always(), min_context: context ?? null }, rate: { flat: toNanos(amount)! }, per: metric === "web_searches" ? 1 : 1_000_000, increment: null,
    }) as Price),
  }
}

export const applyOffers = (document: ConfigDocument, offers: Offer[]): ConfigDocument =>
  applyPrices(document, offers.flatMap(({ provider, model, found }) => (found ? [{ provider, model, cards: [cardOf(found.entry, [model])] }] : [])),
    { id: "catalog", currency: "USD", subscription: false })

/** Puts the chosen prices into one price book, and one rule in front of those that applied before. */
export function applyPrices(document: ConfigDocument, chosen: { provider: Provider; model: string; cards: PriceCard[] }[], book: { id: string; currency: string; subscription: boolean }): ConfigDocument {
  const { accounting } = document
  if (!chosen.length) return document
  const { currency, subscription } = book
  const usable = (terms?: PriceBook) => !terms || (terms.currency === currency && terms.subscription === subscription)
  const termsOf = (id: string) => accounting.books.find((book) => book.id === id)?.terms
  let id = book.id
  for (let number = 2; !usable(termsOf(id)); number++) id = `${book.id}-${number}`

  /** A card for some operations stays, unless there is a new one for the same. */
  const replaced = (name: string, { operations }: PriceCard) =>
    chosen.some(({ model, cards: own }) => model === name && (!operations || own.some((card) => equal(card.operations, operations))))
  const cards = (termsOf(id)?.cards ?? []).flatMap((card) => {
    if (!card.models) return [card]
    const models = card.models.filter((model) => !replaced(model, card))
    return models.length ? [{ ...card, models }] : []
  })
  const added: PriceCard[] = []
  for (const { model, card } of chosen.flatMap(({ model, cards: own }) => own.map((card) => ({ model, card: { ...card, models: [model] } })))) {
    const same = added.find((item) => equal({ ...item, models: null }, { ...card, models: null }))
    if (!same) added.push(card)
    else if (!same.models!.includes(model)) same.models!.push(model)
  }
  const books = put(accounting.books, { id, terms: { currency, subscription, cards: [...added, ...cards] } })

  const rules = accounting.rules.prices
  const own = rules.find(({ when, then, disabled, managed_by }) => !disabled && !managed_by && then !== "free" && then.book === id
    && isGeneral(when) && selectorMode(when.providers) === "all" && when.upstream_models.ids && !when.upstream_models.groups)
  const listed = own?.when.upstream_models.ids ?? []
  const pairs = [...listed, ...chosen.map(({ provider, model }) => ({ provider: provider.id, model }))]
  const ids = [...new Map(pairs.map((pair) => [JSON.stringify([pair.provider, pair.model]), pair])).values()]
  const others = strip(rules.filter((rule) => rule !== own), new Set(chosen.map(({ provider, model }) => pairOf(provider.id, model))))
  const first = others.findIndex((rule) => !rule.disabled && ids.some(({ provider, model }) => {
    const found = document.providers.find((item) => item.id === provider)
    return found && applies(document, rule.when, found, model)
  }))
  const at = first < 0 ? others.length : first
  const rule = {
    id: own?.id ?? freeId(document, book.id === "catalog" ? "price-catalog" : `price-${book.id}`), disabled: false,
    when: { ...anyRequest(), upstream_models: { ...(own?.when.upstream_models ?? selectAll<{ provider: string; model: string }>()), ids } },
    then: { book: id },
  }
  const prices = [...others.slice(0, at), rule, ...others.slice(at)]
  return { ...document, accounting: { ...accounting, books: pruneBooks(books, rules, prices), rules: { ...accounting.rules, prices } } }
}
