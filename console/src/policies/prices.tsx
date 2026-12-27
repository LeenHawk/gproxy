import { useQuery } from "@tanstack/react-query"
import { ArrowDown, ArrowUp, Pencil, Plus, Power, PowerOff } from "lucide-react"
import { useMemo, useState } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument, PolicyRules, Price, PriceBook, Priced, Tariff } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { useParams } from "@/lib/router"
import { Button, Field, IconButton } from "@/ui/controls"
import { Section } from "@/ui/page"
import { SearchBox } from "@/ui/provider-parts"
import { SearchableSelect } from "@/ui/searchable-select"
import { Table, type Column } from "@/ui/table"
import { BookForm, useBookText } from "./books"
import { NumberCell } from "./cell"
import { ConditionFields, useConditionText, type Part } from "./condition"
import { AddButton, Form, IdField, Rows, type Row } from "./fields"
import { anyRequest, chargedCurrencies, currencies, editAccounting, editRules, freeId, fromNanos, idTaken, move, neverMatches, put, toNanos } from "./model"
import { ModelPriceForm } from "./model-price"
import {
  applyOffers, basePrice, cardsOf, columnPrice, contextsOf, exactOffer, isPlain, loadCatalog, pricedModels, pruneBooks, setColumn, type PriceColumn, type PricedModel,
} from "./price-catalog"
import { PriceCatalog } from "./price-catalog-dialog"
import { useText } from "./text"

type PriceRule = PolicyRules["prices"][number]
interface Props { document: ConfigDocument; edit: Edit }

const bookOf = (tariff: Tariff) => (tariff === "free" ? null : tariff.book)

const TOKENS = ["input_tokens", "output_tokens", "cache_read_tokens", "cache_write", "cache_write1h_tokens"] as const

export function Prices({ document, edit }: Props) {
  const { t } = useTranslation()
  const { say } = useText()
  const [catalog, setCatalog] = useState(false)
  const [chosen, setChosen] = useState<PricedModel | null>(null)
  const [params, update] = useParams()
  const [search, setSearch] = useState("")
  const published = useQuery({ queryKey: ["price-catalog"], queryFn: loadCatalog, staleTime: Infinity, gcTime: Infinity })
  const extras = useExtras()
  const format = useFormat()
  const all = useMemo(() => pricedModels(document), [document])
  const missing = all.filter(({ tariff }) => tariff === null).length
  const only = params.get("unpriced") === "1"
  const provider = document.providers.some(({ id }) => id === params.get("provider")) ? params.get("provider")! : ""
  const words = search.toLowerCase().trim()
  const rows = all.filter((row) => (!only || row.tariff === null) && (!provider || row.provider.id === provider)
    && (!words || `${row.model} ${row.provider.name}`.toLowerCase().includes(words)))
  const currency = chargedCurrencies(document)[0] ?? "USD"
  const nameOf = ({ provider: { id, name } }: PricedModel) => name || id
  const amount = (row: PricedModel, column: PriceColumn) => {
    const price = columnPrice(row, column)
    return price && "flat" in price.rate ? price.rate.flat : null
  }
  const columns: Column<PricedModel>[] = [
    { id: "model", label: say("part_public_models"), primary: true, sort: ({ model }) => model, cell: (row) => <div className="cell-lines">
      <code>{row.model}</code>
      {contextsOf(row).slice(1).map((context) => <small key={context}>{say("from_context", { count: format.compact(context!) })}</small>)}
    </div> },
    { id: "provider", label: say("part_providers"), aside: true, sort: nameOf, cell: nameOf },
    ...TOKENS.map((column): Column<PricedModel> => ({
      id: column, label: say(`column_${column}`), numeric: true, sort: (row) => amount(row, column),
      cell: (row) => <div className="cell-lines">{contextsOf(row).map((context) => {
        const at = context === null ? undefined : `≥ ${format.compact(context)}`
        const price = columnPrice(row, column, context)
        const stepped = price && (!("flat" in price.rate) || price.per !== 1_000_000)
        const value = price && "flat" in price.rate ? price.rate.flat : null
        return <div key={context} data-context={at}>{stepped
          ? <Button variant="quiet" onClick={() => setChosen(row)}>{say("stepped")}</Button>
          : <NumberCell key={value} label={`${row.model}: ${say(`column_${column}`)}${context === null ? "" : `, ${say("from_context", { count: format.compact(context) })}`}`} value={value === null ? "" : fromNanos(value)}
          placeholder={row.tariff === "free" ? say("free") : "–"} parse={toNanos}
          onChange={(nanos) => edit((current) => setColumn(current, row.provider, row.model, column, nanos, context))} />}</div>
      })}</div>,
    })),
    { id: "more", label: say("column_more"), cell: (row) => {
      const offer = row.tariff === null && published.data ? exactOffer(published.data, row.provider, row.model) : undefined
      const entry = offer?.found?.entry
      return <span className="cell-more">
        {entry
          ? <Button variant="quiet" onClick={() => edit((current) => applyOffers(current, [offer]))}>
              {say("fill_published", { input: basePrice(entry, "input_tokens") ?? "–", output: basePrice(entry, "output_tokens") ?? "–" })}</Button>
          : <span>{[...(row.terms && row.terms.currency !== currency ? [row.terms.currency] : []), ...extras(row)].join(" · ")}</span>}
        <IconButton icon={Pencil} label={say("edit_item", { id: row.model })} onClick={() => setChosen(row)} />
      </span>
    } },
  ]
  return (
    <>
      <div className="mb-4 flex flex-wrap items-center gap-3">
        <SearchBox className="w-60" label={t("provider.searchModels")} value={search} onChange={setSearch} />
        <div className="w-52"><SearchableSelect id="price-provider" label={say("part_providers")} value={provider} onChange={(next) => update({ provider: next || null })}
          options={[{ value: "", label: say("every_provider") }, ...document.providers.map(({ id, name }) => ({ value: id, label: name || id }))]} /></div>
        {(missing > 0 || only) && <Button aria-pressed={only} onClick={() => update({ unpriced: only ? null : "1" })}>{say("unpriced_only", { count: missing })}</Button>}
        <span className="ml-auto text-muted-foreground">{say("per_million", { currency })}</span>
        <Button onClick={() => setCatalog(true)}>{t("priceCatalog.open")}</Button>
      </div>
      <Table label={say("part_public_models")} columns={columns} rows={rows} rowKey={(row) => `${row.provider.id} ${row.model}`} scope={`${words}\n${provider}\n${only}`} />
      <SpecialPrices document={document} edit={edit} />
      {catalog && <PriceCatalog document={document} providers={document.providers} edit={edit} onClose={() => setCatalog(false)} />}
      {chosen && <ModelPriceForm document={document} edit={edit} provider={chosen.provider} model={chosen.model} onClose={() => setChosen(null)} />}
    </>
  )
}

/** What a price has beyond the columns. */
function useExtras() {
  const { say } = useText()
  return ({ model, terms }: PricedModel): string[] => {
    if (!terms) return []
    const cards = cardsOf(terms, model)
    const prices = cards.flatMap((card) => card.prices).filter(({ rate }) => !("flat" in rate) || rate.flat > 0)
    const has = (test: (price: Price) => boolean) => prices.some(test)
    return ([
      ["subscription", terms.subscription],
      ["tiers", has(({ when }) => !!when.service_tiers)],
      ["sizes", has(({ when }) => !!when.sizes || !!when.qualities)],
      ["images", has(({ metric }) => metric.startsWith("image") || metric === "cached_image_input_tokens")],
      ["audio", has(({ metric }) => metric.includes("audio"))],
      ["video", has(({ metric }) => metric.startsWith("video"))],
      ["search", has(({ metric }) => metric.includes("search"))],
      ["operations", cards.some(({ operations }) => !!operations)],
    ] as const).filter(([, shown]) => shown).map(([name]) => say(`extra_${name}`))
  }
}

/** Rules for certain callers, whole providers or groups. The others are the table. */
function SpecialPrices({ document, edit }: Props) {
  const { say } = useText()
  const describe = useConditionText(document)
  const [rule, setRule] = useState<{ rule: PriceRule; isNew: boolean } | null>(null)
  const { books, rules: { prices } } = document.accounting
  const text = useBookText()
  const rows = prices.flatMap((item, index): Row[] => {
    if (isPlain(item)) return []
    const terms = books.find(({ id }) => id === bookOf(item.then))?.terms
    const setRules = (change: (list: PriceRule[]) => PriceRule[]) => editAccounting(edit, ({ rules }) => ({ rules: { ...rules, prices: change(rules.prices) } }))
    return [{
      id: item.id,
      title: terms ? terms.cards[0]?.prices.slice(0, 2).map((price) => text.price(price, terms.currency)).join(" · ") || bookOf(item.then) : say("free"),
      details: [describe.all(item.when).join(" · ") || say("every_request")],
      notes: neverMatches(item.when) ? [say("never_matches")] : [],
      disabled: item.disabled,
      managedBy: item.managed_by,
      edit: item.managed_by ? undefined : () => setRule({ rule: item, isNew: false }),
      items: [
        { icon: ArrowUp, label: say("up"), disabled: index === 0, onSelect: () => setRules((list) => move(list, index, -1)) },
        { icon: ArrowDown, label: say("down"), disabled: index === prices.length - 1, onSelect: () => setRules((list) => move(list, index, 1)) },
        ...(item.managed_by ? [] : [{ icon: item.disabled ? Power : PowerOff, label: say(item.disabled ? "enable" : "disable"), onSelect: () => setRules((list) => put(list, { ...item, disabled: !item.disabled })) }]),
      ],
      remove: item.managed_by ? undefined : {
        body: say("price_rule_delete"),
        run: () => editAccounting(edit, (accounting) => {
          const left = accounting.rules.prices.filter(({ id }) => id !== item.id)
          return { books: pruneBooks(accounting.books, accounting.rules.prices, left), rules: { ...accounting.rules, prices: left } }
        }),
      },
    }]
  })
  return (
    <Section title={say("price_rules")} tools={<AddButton onClick={() => setRule({
      isNew: true, rule: { id: freeId(document, "price"), disabled: false, when: anyRequest(), then: "free" },
    })}>{say("price_rule_add")}</AddButton>}>
      {rows.length > 0 && <Rows label={say("price_rules")} rows={rows} />}
      {rule && <PriceRuleForm {...rule} document={document} edit={edit} onClose={() => setRule(null)} />}
    </Section>
  )
}

const RULE_PARTS: Part[] = ["providers", "upstream_models", "credentials", "operations", "public_models", "scope", "users", "keys"]

function PriceRuleForm({ document, edit, rule, isNew, onClose }: Props & { rule: PriceRule; isNew: boolean; onClose: () => void }) {
  const { say } = useText()
  const [value, setValue] = useState(rule)
  const [book, setBook] = useState<{ item: Priced<PriceBook>; isNew: boolean } | null>(null)
  const chosen = bookOf(value.then)
  const stored = document.accounting.books.find(({ id }) => id === chosen)
  const books = [...new Set([...document.accounting.books.map(({ id }) => id), ...(chosen === null ? [] : [chosen])])]
  return (
    <Form title={say(isNew ? "price_rule_add" : "price_rule_edit")} onClose={onClose} problem={neverMatches(value.when) ? say("choose_missing") : undefined}
      onSave={() => editRules(edit, "prices", (rules) => put(rules, value))}>
      <Field label={say("price_of")}>
        {(field) => <div className="with-action">
          <SearchableSelect {...field} label={say("price_of")} value={chosen === null ? "" : `b:${chosen}`}
            options={[{ value: "", label: say("free") }, ...books.map((id) => ({ value: `b:${id}`, label: id }))]}
            onChange={(next) => setValue({ ...value, then: next ? { book: next.slice(2) } : "free" })} />
          {stored && <IconButton icon={Pencil} label={say("edit_item", { id: stored.id })} onClick={() => setBook({ item: stored, isNew: false })} />}
          <IconButton icon={Plus} label={say("book_add")} onClick={() => setBook({
            isNew: true, item: { id: "", terms: { currency: currencies(document)[0] ?? "USD", subscription: false, cards: [] } },
          })} />
        </div>}
      </Field>
      {book && <BookForm {...book} document={document} edit={edit} onSaved={(id) => setValue({ ...value, then: { book: id } })} onClose={() => setBook(null)} />}
      <h3>{say("applies_to")}</h3>
      <ConditionFields document={document} value={value.when} onChange={(when) => setValue({ ...value, when })} parts={RULE_PARTS} />
      <IdField value={value.id} isNew={isNew} taken={idTaken(document, value.id)} onChange={(id) => setValue({ ...value, id })} />
    </Form>
  )
}
