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

export const basePrice = ({ prices }: CatalogEntry, metric: string) => prices.find(([name, , context]) => name === metric && !context)?.[1]

function cardOf({ prices }: CatalogEntry, models: string[]): PriceCard {
  return {
    models, operations: null, adjustments: [], context: ["input_tokens", "cache_read_tokens", "cache_write_tokens"], mixed_cache: "total",
    prices: prices.map(([metric, amount, context]) => ({
      metric, when: { ...always(), min_context: context ?? null }, rate: { flat: toNanos(amount)! }, per: metric === "web_searches" ? 1 : 1_000_000, increment: null,
    }) as Price),
  }
}

const ID = "catalog"

/** Puts the chosen prices into one price book, and one rule in front of those that applied before. */
export function applyOffers(document: ConfigDocument, offers: Offer[]): ConfigDocument {
  const { accounting } = document
  const chosen = offers.flatMap(({ provider, model, found }) => (found ? [{ provider, model, entry: found.entry }] : []))
  if (!chosen.length) return document
  const usable = (terms?: PriceBook) => !terms || (terms.currency === "USD" && !terms.subscription)
  const termsOf = (id: string) => accounting.books.find((book) => book.id === id)?.terms
  let id = ID
  for (let number = 2; !usable(termsOf(id)); number++) id = `${ID}-${number}`

  const names = new Set(chosen.map(({ model }) => model))
  const cards = (termsOf(id)?.cards ?? []).flatMap((card) => {
    if (!card.models || card.operations) return [card]
    const models = card.models.filter((model) => !names.has(model))
    return models.length ? [{ ...card, models }] : []
  })
  const added: PriceCard[] = []
  for (const { model, entry } of chosen) {
    const card = cardOf(entry, [model])
    const same = added.find((item) => equal({ ...item, models: null }, { ...card, models: null }))
    if (!same) added.push(card)
    else if (!same.models!.includes(model)) same.models!.push(model)
  }
  const books = put(accounting.books, { id, terms: { currency: "USD", subscription: false, cards: [...added, ...cards] } })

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
    id: own?.id ?? freeId(document, "price-catalog"), disabled: false,
    when: { ...anyRequest(), upstream_models: { ...(own?.when.upstream_models ?? selectAll<{ provider: string; model: string }>()), ids } },
    then: { book: id },
  }
  return { ...document, accounting: { ...accounting, books, rules: { ...accounting.rules, prices: [...others.slice(0, at), rule, ...others.slice(at)] } } }
}
