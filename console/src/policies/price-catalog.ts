import type { Condition, ConfigDocument, Price, PriceBook, PriceCard, Provider, Tariff } from "@/api/types"
import { equal } from "@/lib/document"
import { upstreamModels } from "@/lib/model-routes"
import { reaches } from "./applies"
import { always, anyRequest, freeId, put, selectAll, selectorMode, toNanos } from "./model"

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
  const others = rules.filter((rule) => rule !== own)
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
  return { ...document, accounting: { ...accounting, books, rules: { ...accounting.rules, prices: [...others.slice(0, at), rule, ...others.slice(at)] } } }
}
