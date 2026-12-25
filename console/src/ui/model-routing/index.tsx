import { Plus, Trash2 } from "lucide-react"
import { Suspense, use, useState } from "react"
import { useTranslation } from "react-i18next"
import type { ModelRoute, Provider } from "@/api/types"
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table"
import { useDraft } from "@/lib/draft"
import { membersOf, routeOf, upstreamModels, type Member } from "@/lib/model-routes"
import { Button, IconButton, Link, NumberField, TextField } from "../controls"
import { Dialog } from "../dialog"
import { loadTexts, say } from "./text"

const TIERS = 2 ** 32 - 1

const useSay = () => say(use(loadTexts(useTranslation().i18n.language)))

/** What a mapping does beyond naming one model. */
export function RouteSummary({ route }: { route: ModelRoute }) {
  return <Suspense fallback={null}><Summary route={route} /></Suspense>
}

function Summary({ route }: { route: ModelRoute }) {
  const text = useSay()
  const [first, ...others] = membersOf("", route)
  const parts = [
    text("summary_tier", { tier: first!.tier }),
    ...(first!.weight === null ? [] : [text("summary_weight", { weight: first!.weight })]),
    ...others.map(({ model }) => `+ ${model}`),
  ]
  return <p className="px-2 pb-1 text-xs text-muted-foreground [overflow-wrap:anywhere]">{parts.join(" · ")}</p>
}

interface Props {
  provider: Provider
  /** The public model. */
  name: string
  native: string
  route?: ModelRoute | null
  onSave: (native: string, route?: ModelRoute) => void
  onClose: () => void
}

export function ModelRouting(props: Props) {
  return <Suspense fallback={null}><Editor {...props} /></Suspense>
}

function Editor({ provider, name, native, route, onSave, onClose }: Props) {
  const { t } = useTranslation()
  const text = useSay()
  const { document } = useDraft()
  const [members, setMembers] = useState(() => membersOf(native, route))
  const [checked, setChecked] = useState(false)
  const set = (index: number, next: Partial<Member>) =>
    setMembers(members.map((member, i) => (i === index ? { ...member, ...next } : member)))
  const filled = members.map((member) => ({ ...member, model: member.model.trim() }))
  const errors = filled.map(({ model }, index) => !model ? text("required")
    : filled.some((other, i) => i < index && other.model === model) ? text("repeated") : undefined)
  const inherited = (of: Provider) => of.weight ?? 1

  const everyone = (document?.providers ?? []).flatMap((other) => {
    const own = other.id === provider.id
    const first = other.models[name]
    const list = own ? filled : first === undefined ? [] : membersOf(first, other.model_routes?.[name])
    return list.filter(({ model }) => model).map((member) => ({ ...member, own, provider: other }))
  }).sort((a, b) => a.tier - b.tier)

  return (
    <Dialog wide title={text("title", { name })} onClose={onClose}
      onSubmit={() => {
        setChecked(true)
        if (errors.some(Boolean)) return
        onSave(filled[0]!.model, routeOf(filled))
        onClose()
      }}
      footer={<>
        <Button onClick={onClose}>{t("action.cancel")}</Button>
        <Button type="submit" variant="primary">{t("action.save")}</Button>
      </>}>
      <section className="grid gap-3" aria-label={text("own")}>
        <h3>{text("own")}</h3>
        <p className="text-muted-foreground">{text("own_hint")}</p>
        {members.map((member, index) => (
          <div key={index} role="group" aria-label={member.model || `${text("native")} ${index + 1}`}
            className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_var(--control)] items-start gap-2 sm:grid-cols-[minmax(0,1fr)_6rem_9rem_var(--control)]">
            <div className="col-span-3 sm:col-span-1">
              <TextField code label={text("native")} value={member.model} suggestions={upstreamModels(provider)}
                error={checked || member.model ? errors[index] : undefined} onChange={(model) => set(index, { model })} />
            </div>
            <NumberField label={text("tier")} max={TIERS} placeholder="0" value={member.tier || null} onChange={(tier) => set(index, { tier: tier ?? 0 })} />
            <NumberField label={text("weight")} placeholder={text("weight_default", { weight: inherited(provider) })}
              value={member.weight} onChange={(weight) => set(index, { weight })} />
            {index > 0 && (
              <div className="self-end">
                <IconButton icon={Trash2} label={text("remove", { name: member.model })} onClick={() => setMembers(members.filter((_, i) => i !== index))} />
              </div>
            )}
          </div>
        ))}
        <div>
          <Button onClick={() => setMembers([...members, { model: "", tier: 0, weight: null }])}>
            <Plus aria-hidden data-icon="inline-start" />{text("add")}
          </Button>
        </div>
      </section>
      <section className="grid gap-2" aria-label={text("all", { name })}>
        <h3>{text("all", { name })}</h3>
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead scope="col">{text("tier")}</TableHead>
              <TableHead scope="col">{text("provider")}</TableHead>
              <TableHead scope="col">{text("native")}</TableHead>
              <TableHead scope="col">{text("weight")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {everyone.map(({ model, tier, weight, own, provider: other }, index) => (
              <TableRow key={index}>
                <TableCell>{tier}</TableCell>
                <TableCell className="whitespace-normal">
                  {own ? text("this_provider")
                    : <Link to={`/providers/${encodeURIComponent(other.id)}`} onClick={onClose}>{other.name || other.id}</Link>}
                  {!other.enabled && <span className="text-muted-foreground"> ({text("off")})</span>}
                </TableCell>
                <TableCell className="whitespace-normal"><code className="[overflow-wrap:anywhere]">{model}</code></TableCell>
                <TableCell>{weight ?? inherited(other)}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </section>
    </Dialog>
  )
}
