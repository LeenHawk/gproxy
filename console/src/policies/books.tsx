import { Plus, Trash2 } from "lucide-react"
import { useState } from "react"
import { RoundingValues } from "@/api/generated"
import type { ConfigDocument, Edition, Price, PriceAdjustment, PriceBook, PriceCard, PriceCondition, Rounding } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { Button, IconButton, NumberField, SelectField, TextField, Toggle } from "@/ui/controls"
import { useOperation } from "./condition"
import { AmountField, CurrencyField, Form, IdField, Kept, MetricField, Notice, Picks, useMetric } from "./fields"
import { always, currencies, editAccounting, fromNanos, isAlways, move, nativeModels, OPERATIONS, publicModels, putEdition } from "./model"
import { useText } from "./text"
import { useNextVersion } from "./version"

const MILLION = 1_000_000
/** The usual amounts a price is quoted for. */
const quantities = (metric: string) =>
  metric.endsWith("_tokens") || metric === "audio_characters" ? [MILLION, 1000, 1]
    : metric.endsWith("_milliseconds") ? [60_000, 1000, 3_600_000] : [1, 1000]

function usePer() {
  const { say } = useText()
  const format = useFormat()
  return (metric: string, per: number): string => {
    const time = metric.endsWith("_milliseconds") && ({ 1000: "per_second", 60_000: "per_minute", 3_600_000: "per_hour" } as const)[per]
    return time ? say(time) : per === 1 ? say("per_one") : say("per_many", { count: format.number(per) })
  }
}

/** Prices and adjustments in words, with their exact amounts. */
export function useBookText() {
  const { say } = useText()
  const metric = useMetric()
  const per = usePer()
  const format = useFormat()
  const when = ({ service_tiers: tiers, sizes, qualities, min_context: context }: PriceCondition): string => [
    ...(tiers ? [say("when_tiers", { list: tiers.join(", ") })] : []),
    ...(sizes ? [say("when_sizes", { list: sizes.join(", ") })] : []),
    ...(qualities ? [say("when_qualities", { list: qualities.join(", ") })] : []),
    ...(context === null ? [] : [say("when_context", { count: format.number(context) })]),
  ].join(", ")
  const suffix = (condition: PriceCondition) => (isAlways(condition) ? "" : ` (${when(condition)})`)
  return {
    price: (price: Price, currency: string): string => {
      const { rate } = price
      const amount = (nanos: number) => `${fromNanos(nanos)} ${currency}`
      const bands = typeof rate === "object" && "flat" in rate ? null : "whole" in rate ? rate.whole : rate.graduated
      const text = "flat" in rate ? amount(rate.flat)
        : `${say("whole" in rate ? "bands_whole" : "bands_graduated")}: ${bands!.map((band) => say("band", { from: format.number(band.from), amount: amount(band.nanos) })).join("; ")}`
      return `${metric(price.metric)}: ${text} ${per(price.metric, price.per)}${suffix(price.when)}${price.increment ? `, ${say("increment", { count: format.number(price.increment) })}` : ""}`
    },
    adjustment: ({ multiplier, metrics, when: condition }: PriceAdjustment): string =>
      `${say("adjustment", { factor: multiplier, list: metrics ? metrics.map(metric).join(", ") : say("every_price") })}${suffix(condition)}`,
  }
}

const STEPS = [1, 1_000, 1_000_000, 10_000_000]

export function BookForm({ document, edit, edition, published, onClose }: {
  document: ConfigDocument
  edit: Edit
  edition: Edition<PriceBook>
  published: boolean
  onClose: () => void
}) {
  const { say } = useText()
  const { books } = document.accounting
  const [id, setId] = useState(edition.id)
  const [terms, setTerms] = useState(edition.terms)
  const isNew = edition.version === 0
  const version = useNextVersion(books, edition, published)
  const { settlement } = terms
  const set = (next: Partial<PriceBook>) => setTerms({ ...terms, ...next })
  const [cardKeys, setCardKeys] = useState(() => terms.cards.map((_, index) => index))
  const setCards = (cards: PriceCard[], keys = cardKeys) => {
    set({ cards })
    setCardKeys(keys)
  }
  const add = () => setCards([...terms.cards, {
    models: terms.cards.length ? [] : null, operations: null, adjustments: [], minimum: 0, context: ["input_tokens", "cache_read_tokens", "cache_write_tokens"], mixed_cache: "review",
    prices: (["input_tokens", "output_tokens"] as const).map((metric) => ({ metric, when: always(), rate: { flat: 0 }, per: MILLION, increment: null })),
  }], [...cardKeys, Math.max(-1, ...cardKeys) + 1])
  const incomplete = !terms.cards.length || terms.cards.some(({ models, operations }) => models?.length === 0 || operations?.length === 0)
  return (
    <Form title={isNew ? say("book_add") : say("book_edit", { id: edition.id })} onClose={onClose}
      problem={version.problem ?? (incomplete ? say(terms.cards.length ? "choose_missing" : "cards_missing") : undefined)}
      onSave={() => version.unchanged(terms) || editAccounting(edit, (accounting) => ({ books: putEdition(accounting.books, version.finish(id, terms)) }))}>
      <div className="form-grid">
        <IdField value={id} isNew={isNew} taken={books.some((item) => item.id === id)} hint={say("book_id_hint")} onChange={setId} />
        <CurrencyField value={terms.currency} known={currencies(document)} onChange={(currency) => set({ currency })} />
        <SelectField label={say("rounding_step")} hint={say("rounding_hint")} value={String(settlement.quantum)}
          options={[...new Set([...STEPS, settlement.quantum])].sort((a, b) => a - b).map((step) => ({ value: String(step), label: `${fromNanos(step)} ${terms.currency}` }))}
          onChange={(quantum) => set({ settlement: { ...settlement, quantum: Number(quantum) } })} />
        <SelectField label={say("rounding")} value={settlement.rounding} options={RoundingValues.map((value) => ({ value, label: say(`rounding_${value}`) }))}
          onChange={(rounding) => set({ settlement: { ...settlement, rounding: rounding as Rounding } })} />
      </div>
      <Toggle label={say("subscription")} hint={say("subscription_hint")} checked={terms.subscription} onChange={(subscription) => set({ subscription })} />
      <h3>{say("cards")}</h3>
      <p className="hint">{say("cards_note")}</p>
      {terms.cards.map((card, index) => (
        <CardFields key={cardKeys[index]} document={document} currency={terms.currency} number={index + 1} value={card}
          onChange={(next) => setCards(terms.cards.map((item, i) => (i === index ? next : item)))}
          onUp={index ? () => setCards(move(terms.cards, index, -1), move(cardKeys, index, -1)) : undefined}
          onRemove={() => setCards(terms.cards.filter((_, i) => i !== index), cardKeys.filter((_, i) => i !== index))} />
      ))}
      <Button className="policy-inline" onClick={add}><Plus size={14} aria-hidden />{say("card_add")}</Button>
      {version.fields}
      {version.problem && <Notice>{version.problem}</Notice>}
    </Form>
  )
}

function CardFields({ document, currency, number, value, onChange, onUp, onRemove }: {
  document: ConfigDocument
  currency: string
  number: number
  value: PriceCard
  onChange: (value: PriceCard) => void
  onUp?: () => void
  onRemove: () => void
}) {
  const { say } = useText()
  const { adjustment } = useBookText()
  const operation = useOperation()
  const [keys, setKeys] = useState(() => value.prices.map((_, index) => index))
  const set = (next: Partial<PriceCard>) => onChange({ ...value, ...next })
  const names = [...new Set([...publicModels(document), ...nativeModels(document)])].sort()
  const setPrices = (prices: Price[], nextKeys = keys) => {
    set({ prices })
    setKeys(nextKeys)
  }
  const mode = (list: string[] | null) => (list ? "only" : "all")
  const modes = (["all", "only"] as const).map((item) => ({ value: item, label: say(`mode_${item}`) }))
  return (
    <fieldset className="policy-card">
      <legend>{say("card", { number })}</legend>
      <div className="policy-card-tools">
        {onUp && <Button variant="quiet" onClick={onUp}>{say("up")}</Button>}
        <Button variant="quiet" onClick={onRemove}>{say("card_remove")}</Button>
      </div>
      <div className="form-grid">
        <div className="policy-part">
          <SelectField label={say("card_models")} hint={say("card_models_hint")} value={mode(value.models)} options={modes} onChange={(next) => set({ models: next === "only" ? [] : null })} />
          {value.models && <Picks label={say("card_models")} free={say("model_id")} error={value.models.length ? undefined : say("choose_one")} value={value.models}
            options={names.map((name) => ({ value: name, label: name }))} onChange={(models) => set({ models })} />}
        </div>
        <div className="policy-part">
          <SelectField label={say("part_operations")} value={mode(value.operations)} options={modes} onChange={(next) => set({ operations: next === "only" ? [] : null })} />
          {value.operations && <Picks label={say("part_operations")} free={say("operation_id")} error={value.operations.length ? undefined : say("choose_one")} value={value.operations}
            options={OPERATIONS.map((name) => ({ value: name, label: operation(name) }))} onChange={(operations) => set({ operations })} />}
        </div>
      </div>
      {value.prices.map((price, index) => (
        <PriceFields key={keys[index]} currency={currency} number={index + 1} value={price}
          onChange={(next) => setPrices(value.prices.map((item, i) => (i === index ? next : item)))}
          onUp={index ? () => setPrices(move(value.prices, index, -1), move(keys, index, -1)) : undefined}
          onRemove={() => setPrices(value.prices.filter((_, i) => i !== index), keys.filter((_, i) => i !== index))} />
      ))}
      <Button className="policy-inline" onClick={() => setPrices(
        [...value.prices, { metric: "cache_read_tokens", when: always(), rate: { flat: 0 }, per: MILLION, increment: null }],
        [...keys, Math.max(-1, ...keys) + 1],
      )}><Plus size={14} aria-hidden />{say("price_add")}</Button>
      <div className="form-grid">
        <AmountField label={say("card_minimum")} currency={currency} value={value.minimum} onChange={(minimum) => set({ minimum: minimum ?? 0 })} />
      </div>
      <Kept items={value.adjustments.map(adjustment)} />
    </fieldset>
  )
}

const words = (text: string) => {
  const list = text.split(",").map((item) => item.trim()).filter(Boolean)
  return list.length ? list : null
}

function PriceFields({ currency, number, value, onChange, onUp, onRemove }: {
  currency: string
  number: number
  value: Price
  onChange: (value: Price) => void
  onUp?: () => void
  onRemove: () => void
}) {
  const { say } = useText()
  const metric = useMetric()
  const per = usePer()
  const { price } = useBookText()
  const [tiers, setTiers] = useState(value.when.service_tiers?.join(", ") ?? "")
  const { rate, when } = value
  const conditional = !isAlways(when)
  const setWhen = (next: Partial<PriceCondition>) => onChange({ ...value, when: { ...when, ...next } })
  if (!("flat" in rate) || when.sizes || when.qualities) {
    return (
      <div className="policy-price" role="group" aria-label={say("price", { number })}>
        <p>{price(value, currency)} <small>{say("price_kept")}</small></p>
        <IconButton icon={Trash2} label={say("price_remove", { metric: metric(value.metric) })} onClick={onRemove} />
      </div>
    )
  }
  return (
    <div className="policy-price" role="group" aria-label={say("price", { number })}>
      <div>
        <MetricField label={say("quantity")} value={value.metric} onChange={(next) => onChange({
          ...value, metric: next, per: quantities(next).includes(value.per) ? value.per : quantities(next)[0]!,
        })} />
        <AmountField label={say("amount")} currency={currency} value={rate.flat} onChange={(nanos) => onChange({ ...value, rate: { flat: nanos ?? 0 } })} />
        <SelectField label={say("per")} value={String(value.per)} onChange={(next) => onChange({ ...value, per: Number(next) })}
          options={[...new Set([...quantities(value.metric), value.per])].map((count) => ({ value: String(count), label: per(value.metric, count) }))} />
      </div>
      <IconButton icon={Trash2} label={say("price_remove", { metric: metric(value.metric) })} onClick={onRemove} />
      <details open={conditional || undefined}>
        <summary>{say("price_conditions")}</summary>
        <div className="form-grid">
          <NumberField min={1} label={say("min_context")} hint={say("min_context_hint")} value={when.min_context} onChange={(min_context) => setWhen({ min_context })} />
          <TextField code label={say("tiers")} hint={say("tiers_hint")} value={tiers} onChange={(text) => {
            setTiers(text)
            setWhen({ service_tiers: words(text) })
          }} />
          <NumberField min={1} label={say("price_increment")} hint={say("price_increment_hint")} value={value.increment} onChange={(increment) => onChange({ ...value, increment })} />
        </div>
        {onUp && <Button variant="quiet" onClick={onUp}>{say("price_up")}</Button>}
      </details>
    </div>
  )
}
