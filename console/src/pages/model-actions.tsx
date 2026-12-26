import { BadgeDollarSign, CopyPlus, Info, Pencil, Play, Split, Trash2 } from "lucide-react"
import { lazy, Suspense, useState } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument, Provider } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { routeMembers } from "@/lib/model-routes"
import { LeaveRoute, RouteNote } from "@/model-routes/note"
import { fromNanos } from "@/policies/model"
import { cardsOf, perMillion, priceOf } from "@/policies/price-catalog"
import { variantOf, variantText } from "@/policies/variants"
import { IconButton, Menu, type MenuItem } from "@/ui/controls"
import "@/ui/provider-forms.css"
import { CredentialTest } from "./credential-test"
import { ModelFactsDialog } from "./model-facts"

const Variant = lazy(() => import("@/policies").then(({ ModelVariant }) => ({ default: ModelVariant })))
const RouteDialog = lazy(() => import("@/model-routes/dialog").then((module) => ({ default: module.RouteDialog })))
const ModelPrice = lazy(() => import("@/policies").then((module) => ({ default: module.ModelPrice })))

interface Props {
  document: ConfigDocument
  edit: Edit
  provider: Provider
  name: string
  native: string
  /** The row has a mistake and is not part of the configuration. */
  incomplete?: boolean
  readOnly?: boolean
  onEdit: () => void
  onRemove: () => void
}

/** What can be done with a model of a provider. */
export function ModelActions({ document, edit, provider, name, native, incomplete, readOnly, onEdit, onRemove }: Props) {
  const { t } = useTranslation()
  const [open, setOpen] = useState<"price" | "test" | "variant" | "facts" | "route" | "leave" | null>(null)
  const close = () => setOpen(null)
  const credentials = provider.credentials.map(({ id }) => id)
  const isVariant = !!variantOf(document, provider.id, name)
  const price = { icon: BadgeDollarSign, label: t("provider.priceModel", { name: native }), disabled: incomplete || readOnly, onSelect: () => setOpen("price") }
  const test = { icon: Play, label: t("provider.testModel", { name: native }), disabled: incomplete || !credentials.length, onSelect: () => setOpen("test") }
  const more: MenuItem[] = [
    { icon: CopyPlus, label: t(isVariant ? "provider.editVariant" : "provider.addVariant", { name }), disabled: incomplete || readOnly, onSelect: () => setOpen("variant") },
    { icon: Split, label: t("provider.routeModel", { name }), disabled: incomplete || readOnly, onSelect: () => setOpen("route") },
    { icon: Info, label: t("models.metadataOf", { name: native }), disabled: incomplete, onSelect: () => setOpen("facts") },
  ]
  return (
    <>
      <div className="flex shrink-0 items-center justify-end">
        {[price, test].map(({ onSelect, ...button }) => <span key={button.label} className="flex max-sm:hidden"><IconButton {...button} onClick={onSelect} /></span>)}
        <IconButton icon={Pencil} label={t("provider.editModel", { name })} disabled={readOnly} onClick={onEdit} />
        <IconButton className="icon-button remove" icon={Trash2} label={t("provider.removeModel", { name })} disabled={readOnly} onClick={() => (routeMembers(document.providers, name).length > 1 ? setOpen("leave") : onRemove())} />
        <span className="flex max-sm:hidden"><Menu label={t("provider.actionsFor", { name })} items={more} /></span>
        <span className="flex sm:hidden"><Menu label={t("provider.actionsFor", { name })} items={[price, test, ...more]} /></span>
      </div>
      {open && <div className="contents text-start text-foreground whitespace-normal"><Suspense fallback={null}>
        {open === "price" && <ModelPrice provider={provider} model={native} onClose={close} />}
        {open === "variant" && <Variant provider={provider} name={name} onClose={close} />}
        {open === "test" && <CredentialTest credentials={credentials} model={native} onClose={close} />}
        {open === "route" && <RouteDialog document={document} edit={edit} name={name} onClose={close} />}
        {open === "leave" && <LeaveRoute provider={provider} name={name} run={onRemove} onClose={close} />}
        {open === "facts" && <ModelFactsDialog provider={provider.id} model={native} onClose={close} />}
      </Suspense></div>}
    </>
  )
}

/** The settings of a variant, and what a million tokens cost. */
export function ModelNote({ document, provider, name, native, renaming }: Pick<Props, "document" | "provider" | "name" | "native"> & { renaming?: boolean }) {
  const { t } = useTranslation()
  const variant = variantOf(document, provider.id, name)
  const { tariff, terms } = priceOf(document, provider, native)
  const amount = (metric: string) => {
    const rate = terms && cardsOf(terms, native)[0]?.prices.map(perMillion).find((price) => price.metric === metric && price.per === 1_000_000 && Object.values(price.when).every((value) => value === null))?.rate
    return rate && "flat" in rate ? fromNanos(rate.flat) : undefined
  }
  const [input, output] = [amount("input_tokens"), amount("output_tokens")]
  const price = tariff === "free" ? t("priceCatalog.free")
    : input !== undefined || output !== undefined ? `${t("priceCatalog.amounts", { input: input ?? "–", output: output ?? "–" })} ${terms!.currency}` : ""
  const text = [variant && variantText(variant), price].filter(Boolean).join(" · ")
  return <>
    {text && <span className="text-xs text-muted-foreground [overflow-wrap:anywhere]">{text}</span>}
    <Suspense fallback={null}><RouteNote document={document} provider={provider} name={name} renaming={renaming} /></Suspense>
  </>
}
