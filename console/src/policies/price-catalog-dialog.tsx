import { useQuery } from "@tanstack/react-query"
import { ListChecks } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument, Provider } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { Button } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { Pager, usePaging } from "@/ui/pager"
import { keepForm, SearchBox } from "@/ui/provider-parts"
import { ErrorText, Loading } from "@/ui/states"
import { toast } from "@/ui/toast"
import { applyOffers, basePrice, loadCatalog, offersOf, type Offer } from "./price-catalog"
import "@/ui/vendor-models/vendor-models.css"

const keyOf = ({ provider, model }: Offer) => JSON.stringify([provider.id, model])

/** Proposes published prices for the configured models of these providers. */
export function PriceCatalog({ document, providers, edit, onClose }: { document: ConfigDocument; providers: Provider[]; edit: Edit; onClose: () => void }) {
  const { t } = useTranslation()
  const format = useFormat()
  const catalog = useQuery({ queryKey: ["price-catalog"], queryFn: loadCatalog, staleTime: Infinity, gcTime: Infinity })
  const [search, setSearch] = useState("")
  const [marked, setMarked] = useState<ReadonlyMap<string, boolean>>(new Map())
  const offers = catalog.data ? offersOf(document, catalog.data, providers) : []
  const words = search.toLowerCase().trim()
  const shown = offers.filter(({ provider, model, found }) => `${model} ${provider.id} ${provider.name} ${found?.name ?? ""}`.toLowerCase().includes(words))
    .sort((a, b) => Number(!a.found) - Number(!b.found))
  const paging = usePaging(shown.length, words)
  const isChosen = (offer: Offer) => !!offer.found
    && (marked.get(keyOf(offer)) ?? (offer.found.exact && (offer.current === null || offer.current === "free")))
  const chosen = offers.filter(isChosen)
  const open = shown.filter((offer) => offer.found && !isChosen(offer))
  const mark = (list: Offer[], on: boolean) => setMarked(new Map([...marked, ...list.map((offer): [string, boolean] => [keyOf(offer), on])]))
  const now = ({ current }: Offer) => current === null ? t("priceCatalog.unpriced") : current === "free" ? t("priceCatalog.free") : t("priceCatalog.current", { book: current.book })
  const amounts = ({ entry }: NonNullable<Offer["found"]>) => [
    t("priceCatalog.amounts", { input: basePrice(entry, "input_tokens") ?? "–", output: basePrice(entry, "output_tokens") ?? "–" }),
    ...(entry.prices.some(([, , context]) => context) ? [t("priceCatalog.tiered")] : []),
  ].join(" · ")
  const { busy, error, submit } = useSubmit(() => edit((current) => applyOffers(current, chosen)), () => {
    toast(t("priceCatalog.added", { count: chosen.length }))
    onClose()
  })
  return (
    <Dialog wide title={t("priceCatalog.title")} onClose={onClose} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button variant="primary" busy={busy} disabled={!chosen.length} onClick={submit}>{t("priceCatalog.apply", { count: chosen.length })}</Button>
    </>}>
      {catalog.data && <p>{t("priceCatalog.note", { date: format.dateTime(Date.parse(catalog.data.fetched_at)) })}</p>}
      <ErrorText error={catalog.error ?? error} />
      {catalog.isPending && <Loading rows={6} />}
      {catalog.data && <>
        <div className="flex items-center gap-1">
          <SearchBox className="flex-1" label={t("provider.searchModels")} value={search} onChange={setSearch} />
          <Button variant="quiet" disabled={!open.length} onClick={() => mark(open, true)}><ListChecks size={16} aria-hidden data-icon="inline-start" />{t("priceCatalog.all")}</Button>
          <Button variant="quiet" disabled={!chosen.length} onClick={() => mark(chosen, false)}>{t("priceCatalog.none")}</Button>
        </div>
        {!shown.length && <p role="status" className="py-6 text-center text-muted-foreground">{t(offers.length ? "provider.noMatch" : "priceCatalog.empty")}</p>}
        {shown.length > 0 && <ul className="vendor-models" aria-label={t("priceCatalog.title")}>
          {shown.slice(paging.start, paging.end).map((offer) => {
            const { provider, model, found } = offer
            return (
              <li key={keyOf(offer)}>
                <label>
                  <input type="checkbox" checked={isChosen(offer)} disabled={!found} onKeyDown={keepForm} onChange={(event) => mark([offer], event.target.checked)} />
                  <span>
                    <code>{model}</code>
                    <small>{provider.name || provider.id} · {now(offer)}</small>
                    {found && !found.exact && <small>{t("priceCatalog.similar", { name: found.name })}</small>}
                  </span>
                  <span className="text-end">
                    <small>{found ? amounts(found) : t("priceCatalog.unknown")}</small>
                    {found && <a className="link text-xs" href={found.entry.source} target="_blank" rel="noreferrer">{new URL(found.entry.source).hostname}</a>}
                  </span>
                </label>
              </li>
            )
          })}
        </ul>}
        <Pager paging={paging} label={t("priceCatalog.title")} />
      </>}
    </Dialog>
  )
}
