import { useQuery } from "@tanstack/react-query"
import { useState } from "react"
import type { ConfigDocument, Price, Provider } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { Button, Toggle } from "@/ui/controls"
import { PriceList } from "./books"
import { CurrencyField, Form } from "./fields"
import { always, currencies } from "./model"
import { applyPrices, cardsOf, inOrder, listed, loadCatalog, perMillion, priceOf } from "./price-catalog"
import { useText } from "./text"

const blank = (metric: string): Price => ({ metric, when: always(), rate: { flat: 0 }, per: 1_000_000, increment: null }) as Price

/** The prices of one upstream model at one provider. */
export function ModelPriceForm({ document, edit, provider, model, onClose }: { document: ConfigDocument; edit: Edit; provider: Provider; model: string; onClose: () => void }) {
  const { say } = useText()
  const catalog = useQuery({ queryKey: ["price-catalog"], queryFn: loadCatalog, staleTime: Infinity, gcTime: Infinity })
  const [{ terms, tariff }] = useState(() => priceOf(document, provider, model))
  const [cards] = useState(() => (terms ? cardsOf(terms, model) : []))
  const [currency, setCurrency] = useState(terms?.currency ?? "USD")
  const [subscription, setSubscription] = useState(terms?.subscription ?? false)
  const [prices, setPrices] = useState<Price[]>(() => cards[0]?.prices.map(perMillion) ?? [blank("input_tokens"), blank("output_tokens")])
  const [filled, setFilled] = useState(0)
  const found = catalog.data && listed(catalog.data, model)
  const save = () => edit((current) => applyPrices(current, [{
    provider, model,
    // The first card has the prices of this form. The others are for operations of their own and go before it.
    cards: [...cards.slice(1), { ...(cards[0] ?? { operations: null, adjustments: [], context: ["input_tokens", "cache_read_tokens", "cache_write_tokens"], mixed_cache: "total" }), models: [model], prices: inOrder(prices) }],
  }], { id: `models-${provider.id}`, currency, subscription }))
  return (
    <Form title={say("model_price", { model })} onClose={onClose} onSave={save} problem={prices.length ? undefined : say("model_price_missing")}>
      {tariff === "free" && <p className="hint">{say("model_price_free")}</p>}
      {found && <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <Button onClick={() => {
          setPrices(found.card.prices)
          setCurrency("USD")
          setFilled(filled + 1)
        }}>{say("model_price_fill", { name: found.name })}</Button>
        <a className="link text-[13px]" href={found.source} target="_blank" rel="noreferrer">{new URL(found.source).hostname}</a>
      </div>}
      <div className="form-grid">
        <CurrencyField value={currency} known={currencies(document)} onChange={setCurrency} />
      </div>
      <PriceList key={filled} currency={currency} value={prices} onChange={setPrices} />
      <Toggle label={say("subscription")} hint={say("subscription_hint")} checked={subscription} onChange={setSubscription} />
    </Form>
  )
}
