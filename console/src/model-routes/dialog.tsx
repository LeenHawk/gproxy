import { ArrowDown, ArrowUp, Trash2 } from "lucide-react"
import { Suspense, use, useState } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument, Provider } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { findRoute, placesOf, routeMembers, upstreamModels, type RouteMember } from "@/lib/model-routes"
import { saveRoute } from "@/policies/model-names"
import { Button, IconButton, NumberField, TextField, Toggle } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { SearchableSelect } from "@/ui/searchable-select"
import { ErrorText } from "@/ui/states"
import { Status } from "@/ui/status"
import { MemberState } from "./state"
import { loadTexts, say } from "./text"

/** `joined` puts it on the same tier as the one above. */
type Row = Omit<RouteMember, "tier"> & { joined: boolean }

interface Props {
  document: ConfigDocument
  edit: Edit
  /** The public model to start from. */
  name?: string
  onClose: () => void
}

const keyOf = ({ provider, model }: { provider: string; model: string }) => JSON.stringify([provider, model])
const rowsOf = (members: RouteMember[]): Row[] =>
  members.map(({ tier, ...member }, index) => ({ ...member, joined: index > 0 && members[index - 1]!.tier === tier }))
const membersOf = (rows: Row[]): RouteMember[] => {
  let tier = 0
  return rows.map(({ joined, ...member }, index) => ({ ...member, tier: index && !joined ? ++tier : tier }))
}

export function RouteDialog(props: Props) {
  return <Suspense fallback={null}><Editor {...props} /></Suspense>
}

function Editor({ document, edit, name: from, onClose }: Props) {
  const { t, i18n } = useTranslation()
  const text = say(use(loadTexts(i18n.language)))
  const { providers } = document
  const [name, setName] = useState(from ?? "")
  const [rows, setRows] = useState(() => (from === undefined ? [] : rowsOf(routeMembers(providers, from))))
  const [checked, setChecked] = useState(false)
  const existing = from !== undefined && !!findRoute(providers, from)
  const id = name.trim()
  const taken = id !== from && !!findRoute(providers, id)
  const known = new Map(providers.map((provider) => [provider.id, provider]))
  const title = (provider: Provider | undefined, key: string) => provider?.name || key
  const chosen = new Set(rows.map(keyOf))
  // An ordinary model of this name would be redirected.
  const served = !id || id === from || taken ? [] : routeMembers(providers, id).filter((member) => !chosen.has(keyOf(member)))
  const options = [...providers].sort((a, b) => Number(b.enabled) - Number(a.enabled)).flatMap((provider) => upstreamModels(provider).map((model) => ({ value: keyOf({ provider: provider.id, model }), label: `${model} · ${title(provider, provider.id)}` })))
    .filter(({ value }) => !chosen.has(value))
  const members = membersOf(rows)
  const places = placesOf(members)
  const weightOf = ({ provider, weight }: { provider: string; weight: number | null }) => weight ?? known.get(provider)?.weight ?? 1

  // The first of a tier takes its place in the order, so the shape stays when members swap.
  const swap = (index: number, other: number) => setRows(rows.map((row, i) => {
    const source = i === index ? rows[other]! : i === other ? rows[index]! : row
    return { ...source, joined: row.joined }
  }))
  const remove = (index: number) => setRows(rows.filter((_, i) => i !== index).map((row, i) => (
    i === index && !rows[index]!.joined ? { ...row, joined: false } : row)))
  const set = (index: number, next: Partial<Row>) => setRows(rows.map((row, i) => (i === index ? { ...row, ...next } : row)))

  // An ordinary model keeps its own name when a route starts from it.
  const { busy, error, submit } = useSubmit(() => edit((current) => saveRoute(current, existing ? from : null, id, members)), onClose)

  return (
    <Dialog wide title={existing ? text("edit", { name: from }) : text("new")} onClose={onClose}
      onSubmit={() => {
        setChecked(true)
        if (!id || taken || !rows.length) return
        submit()
      }}
      footer={<>
        <Button onClick={onClose}>{t("action.cancel")}</Button>
        <Button type="submit" variant="primary" busy={busy}>{t("action.save")}</Button>
      </>}>
      <div className="grid gap-5">
        <div className="max-w-md">
          <TextField code label={text("name")} value={name} placeholder="opus" onChange={setName}
            error={taken ? text("taken") : checked && !id ? text("required") : undefined} />
        </div>
        {served.length > 0 && (
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
            <Status tone="caution">{text("served", { name: id, source: [...new Set(served.map(({ provider }) => title(known.get(provider), provider)))].join(", ") })}</Status>
            <Button variant="quiet" onClick={() => setRows([...rows, ...served.map(({ tier: _, ...member }) => ({ ...member, joined: false }))])}>{text("include")}</Button>
          </div>
        )}
        <section className="grid gap-3" aria-label={text("models")}>
          <h3>{text("models")}</h3>
          {rows.length > 0 && <ol className="border-y border-border">
            {rows.map((row, index) => {
              const provider = known.get(row.provider)
              const peers = rows.filter((_, i) => places[i] === places[index])
              const total = peers.reduce((sum, peer) => sum + weightOf(peer), 0)
              const place = places[index] ? text("backup", { number: places[index] }) : text("main")
              return (
                <li key={keyOf(row)} className="grid grid-cols-[minmax(0,1fr)_auto] items-start gap-x-4 gap-y-2 border-b border-border py-3 last:border-b-0 sm:grid-cols-[4rem_minmax(0,1fr)_auto]">
                  <span className="font-medium max-sm:col-span-2 sm:pt-1.5">{row.joined ? <span className="text-muted-foreground">{place}</span> : place}</span>
                  <div className="grid min-w-0 gap-1.5 sm:pt-1.5">
                    <code className="[overflow-wrap:anywhere]">{row.model}</code>
                    <span className="flex flex-wrap items-center gap-x-3 text-muted-foreground">{title(provider, row.provider)} <MemberState provider={provider} /></span>
                    {index > 0 && <Toggle label={text("joined")} checked={row.joined} onChange={(joined) => set(index, { joined })} />}
                    {peers.length > 1 && <div className="flex items-end gap-3">
                      <div className="w-28"><NumberField label={text("weight")} value={row.weight} placeholder={String(weightOf({ ...row, weight: null }))} onChange={(weight) => set(index, { weight })} /></div>
                      {total > 0 && <span className="pb-2 text-muted-foreground tabular-nums">{text("share", { percent: Math.round((weightOf(row) / total) * 100) })}</span>}
                    </div>}
                  </div>
                  <div className="flex">
                    <IconButton icon={ArrowUp} label={text("up", { name: row.model })} disabled={!index} onClick={() => swap(index, index - 1)} />
                    <IconButton icon={ArrowDown} label={text("down", { name: row.model })} disabled={index === rows.length - 1} onClick={() => swap(index, index + 1)} />
                    <IconButton icon={Trash2} label={text("remove", { name: row.model })} onClick={() => remove(index)} />
                  </div>
                </li>
              )
            })}
          </ol>}
          <div className="max-w-md">
            <SearchableSelect id="route-member" label={text("add")} value={text("add")} options={options}
              onChange={(value) => {
                const [provider, model] = JSON.parse(value) as [string, string]
                setRows([...rows, { provider, model, weight: null, joined: false }])
              }} />
          </div>
          {checked && !rows.length && <p role="alert" className="error-text"><Status tone="fault">{text("needed")}</Status></p>}
        </section>
        <ErrorText error={error} />
      </div>
    </Dialog>
  )
}
