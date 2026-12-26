import { Plus, Trash2 } from "lucide-react"
import { useState } from "react"
import type { ConfigDocument, Price, PriceAdjustment, PriceBand, PriceBook, PriceCard, PriceCondition, Priced } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { Button, IconButton, NumberField, SelectField, TextField, Toggle } from "@/ui/controls"
import { useOperation } from "./condition"
import { AmountField, CurrencyField, Form, IdField, Kept, MetricField, Picks, useMetric } from "./fields"
import { always, currencies, editAccounting, fromNanos, isAlways, move, nativeModels, OPERATIONS, put } from "./model"
import { inOrder } from "./price-catalog"
import { useText } from "./text"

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

export function BookForm({ document, edit, item, isNew, onSaved, onClose }: {
  document: ConfigDocument
  edit: Edit
  item: Priced<PriceBook>
  isNew: boolean
  onSaved?: (id: string) => void
  onClose: () => void
}) {
  const { say } = useText()
  const { books } = document.accounting
  const [id, setId] = useState(item.id)
  const [terms, setTerms] = useState(item.terms)
  const set = (next: Partial<PriceBook>) => setTerms({ ...terms, ...next })
  const [cardKeys, setCardKeys] = useState(() => terms.cards.map((_, index) => index))
  const setCards = (cards: PriceCard[], keys = cardKeys) => {
    set({ cards })
    setCardKeys(keys)
  }
  const add = () => setCards([...terms.cards, {
    models: terms.cards.length ? [] : null, operations: null, adjustments: [], context: ["input_tokens", "cache_read_tokens", "cache_write_tokens"], mixed_cache: "review",
    prices: (["input_tokens", "output_tokens"] as const).map((metric) => ({ metric, when: always(), rate: { flat: 0 }, per: MILLION, increment: null })),
  }], [...cardKeys, Math.max(-1, ...cardKeys) + 1])
  const incomplete = !terms.cards.length || terms.cards.some(({ models, operations }) => models?.length === 0 || operations?.length === 0)
  return (
    <Form title={isNew ? say("book_add") : say("book_edit", { id: item.id })} onClose={onClose}
      problem={incomplete ? say(terms.cards.length ? "choose_missing" : "cards_missing") : undefined}
      onSave={() => {
        editAccounting(edit, (accounting) => ({ books: put(accounting.books, { id, terms: { ...terms, cards: terms.cards.map((card) => ({ ...card, prices: inOrder(card.prices) })) } }) }))
        onSaved?.(id)
      }}>
      <div className="form-grid">
        <IdField value={id} isNew={isNew} taken={books.some((item) => item.id === id)} hint={say("book_id_hint")} onChange={setId} />
        <CurrencyField value={terms.currency} known={currencies(document)} onChange={(currency) => set({ currency })} />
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
  const set = (next: Partial<PriceCard>) => onChange({ ...value, ...next })
  const names = nativeModels(document)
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
      <PriceList currency={currency} value={value.prices} onChange={(prices) => set({ prices })} />
      <Kept items={value.adjustments.map(adjustment)} />
    </fieldset>
  )
}

export function PriceList({ currency, value, onChange }: { currency: string; value: Price[]; onChange: (value: Price[]) => void }) {
  const { say } = useText()
  const [keys, setKeys] = useState(() => value.map((_, index) => index))
  const set = (prices: Price[], nextKeys = keys) => {
    onChange(prices)
    setKeys(nextKeys)
  }
  return (
    <>
      {value.map((price, index) => (
        <PriceFields key={keys[index]} currency={currency} number={index + 1} value={price}
          onChange={(next) => set(value.map((item, i) => (i === index ? next : item)))}
          onRemove={() => set(value.filter((_, i) => i !== index), keys.filter((_, i) => i !== index))} />
      ))}
      <Button className="policy-inline" onClick={() => set(
        [...value, { metric: "cache_read_tokens", when: always(), rate: { flat: 0 }, per: MILLION, increment: null }],
        [...keys, Math.max(-1, ...keys) + 1],
      )}><Plus size={14} aria-hidden />{say("price_add")}</Button>
    </>
  )
}

const words = (text: string) => {
  const list = text.split(",").map((item) => item.trim()).filter(Boolean)
  return list.length ? list : null
}

function PriceFields({ currency, number, value, onChange, onRemove }: {
  currency: string
  number: number
  value: Price
  onChange: (value: Price) => void
  onRemove: () => void
}) {
  const { say } = useText()
  const metric = useMetric()
  const per = usePer()
  const [texts, setTexts] = useState(() => ({
    service_tiers: value.when.service_tiers?.join(", ") ?? "", sizes: value.when.sizes?.join(", ") ?? "", qualities: value.when.qualities?.join(", ") ?? "",
  }))
  const { rate, when } = value
  const conditional = !isAlways(when) || !("flat" in rate)
  const media = /^(images|videos|image_|video_)/.test(value.metric)
  const setWhen = (next: Partial<PriceCondition>) => onChange({ ...value, when: { ...when, ...next } })
  const kind = "flat" in rate ? "flat" : "whole" in rate ? "whole" : "graduated"
  const bands = "flat" in rate ? null : "whole" in rate ? rate.whole : rate.graduated
  const first = bands ? bands[0]?.nanos ?? 0 : (rate as { flat: number }).flat
  const setBands = (next: PriceBand[]) => onChange({ ...value, rate: kind === "whole" ? { whole: next } : { graduated: next } })
  const setKind = (next: string) => {
    const list = bands ?? [{ from: 0, nanos: first }]
    onChange({ ...value, rate: next === "whole" ? { whole: list } : next === "graduated" ? { graduated: list } : { flat: first } })
  }
  return (
    <div className="policy-price" role="group" aria-label={say("price", { number })}>
      <div>
        <MetricField label={say("quantity")} value={value.metric} onChange={(next) => onChange({
          ...value, metric: next, per: quantities(next).includes(value.per) ? value.per : quantities(next)[0]!,
        })} />
        <AmountField label={say("amount")} currency={currency} value={first} onChange={(nanos) => (bands ? setBands([{ from: 0, nanos: nanos ?? 0 }, ...bands.slice(1)]) : onChange({ ...value, rate: { flat: nanos ?? 0 } }))} />
        <SelectField label={say("per")} value={String(value.per)} onChange={(next) => onChange({ ...value, per: Number(next) })}
          options={[...new Set([...quantities(value.metric), value.per])].map((count) => ({ value: String(count), label: per(value.metric, count) }))} />
      </div>
      <IconButton icon={Trash2} label={say("price_remove", { metric: metric(value.metric) })} onClick={onRemove} />
      {bands && <div className="price-bands">
        {bands.slice(1).map((band, index) => {
          const change = (next: Partial<PriceBand>) => setBands(bands.map((item, i) => (i === index + 1 ? { ...item, ...next } : item)))
          return <div key={index}>
            <NumberField required min={1} label={say("band_from")} value={band.from || null} error={band.from > bands[index]!.from ? undefined : say("band_wrong")} onChange={(from) => change({ from: from ?? 0 })} />
            <AmountField label={say("amount")} currency={currency} value={band.nanos} onChange={(nanos) => change({ nanos: nanos ?? 0 })} />
            <IconButton icon={Trash2} label={say("band_remove")} onClick={() => setBands(bands.filter((_, i) => i !== index + 1))} />
          </div>
        })}
        <Button className="policy-inline" onClick={() => setBands([...bands, { from: (bands.at(-1)?.from ?? 0) * 2 || value.per, nanos: bands.at(-1)?.nanos ?? 0 }])}><Plus size={14} aria-hidden />{say("band_add")}</Button>
      </div>}
      <details open={conditional || undefined}>
        <summary>{say("price_conditions")}</summary>
        <div className="form-grid">
          <NumberField min={1} label={say("min_context")} value={when.min_context} onChange={(min_context) => setWhen({ min_context })} />
          {(["service_tiers", "sizes", "qualities"] as const).map((name) => (name === "service_tiers" || media || when[name]) &&
            <TextField key={name} code label={say(`only_${name}`)} hint={say(`only_${name}_hint`)} value={texts[name]} onChange={(text) => {
              setTexts({ ...texts, [name]: text })
              setWhen({ [name]: words(text) })
            }} />)}
          <SelectField label={say("bands")} value={kind} onChange={setKind}
            options={[{ value: "flat", label: say("bands_none") }, { value: "whole", label: say("bands_whole") }, { value: "graduated", label: say("bands_graduated") }]} />
          <NumberField min={1} label={say("price_increment")} hint={say("price_increment_hint")} value={value.increment} onChange={(increment) => onChange({ ...value, increment })} />
        </div>
      </details>
    </div>
  )
}
