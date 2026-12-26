import { Pencil, Plus, Trash2 } from "lucide-react"
import { use, useState } from "react"
import { useTranslation } from "react-i18next"
import { useUpstreams } from "@/api/queries"
import type { ConfigDocument } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { placesOf, routesOf, type PublicRoute } from "@/lib/model-routes"
import { to } from "@/lib/router"
import { keeperOf, removeRoute } from "@/policies/model-names"
import { Button, IconButton, Link } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { Empty } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { RouteDialog } from "./dialog"
import { DefaultPolicy } from "./defaults"
import { RoutingRules } from "./rules"
import { canServe, MemberState } from "./state"
import { loadTexts, say } from "./text"

/** Names that several models serve, in order. */
export function ModelRoutes({ document, edit }: { document: ConfigDocument; edit: Edit }) {
  const { t, i18n } = useTranslation()
  const text = say(use(loadTexts(i18n.language)))
  const upstreams = useUpstreams()
  const [open, setOpen] = useState<{ name?: string } | null>(null)
  const [removing, setRemoving] = useState<PublicRoute | null>(null)
  const known = new Map(document.providers.map((provider) => [provider.id, provider]))
  const routes = routesOf(document.providers)
  const placeText = (place: number) => (place ? text("backup", { number: place }) : text("main"))
  const source = (id: string) => known.get(id)?.name || id

  const columns: Column<PublicRoute>[] = [
    {
      id: "name", label: text("name"), primary: true, sort: ({ name }) => name,
      cell: ({ name }) => <button type="button" className="link text-start" onClick={() => setOpen({ name })}><code>{name}</code></button>,
    },
    {
      id: "models", label: text("models"),
      cell: ({ members }) => {
        const places = placesOf(members)
        const weightOf = (index: number) => members[index]!.weight ?? known.get(members[index]!.provider)?.weight ?? 1
        return <ol className="grid gap-1">{members.map((member, index) => {
          const peers = members.flatMap((_, i) => (places[i] === places[index] ? [i] : []))
          const total = peers.reduce((sum, i) => sum + weightOf(i), 0)
          return (
            <li key={`${member.provider}\n${member.model}`} className="flex flex-wrap items-baseline gap-x-3">
              <span className="w-14 text-muted-foreground">{placeText(places[index]!)}</span>
              <span><code>{member.model}</code> · <Link to={to("providers", member.provider)}>{source(member.provider)}</Link></span>
              {peers.length > 1 && total > 0 && <span className="text-muted-foreground tabular-nums">{text("share", { percent: Math.round((weightOf(index) / total) * 100) })}</span>}
              <MemberState provider={known.get(member.provider)} />
            </li>
          )
        })}</ol>
      },
    },
    {
      id: "state", label: text("state"), aside: true,
      cell: ({ members }) => {
        const places = placesOf(members)
        const serving = places.filter((_, index) => canServe(known.get(members[index]!.provider), upstreams.data))
        if (!serving.length) return <Status tone="fault">{text("down_all")}</Status>
        const place = Math.min(...serving)
        return place ? <Status tone="caution">{text("on_backup", { place: placeText(place) })}</Status> : <Status tone="clear">{t("models.ready")}</Status>
      },
    },
    {
      id: "actions", label: t("provider.actions"), numeric: true, aside: true,
      cell: (route) => <div className="flex justify-end">
        <IconButton icon={Pencil} label={text("edit", { name: route.name })} onClick={() => setOpen({ name: route.name })} />
        <IconButton icon={Trash2} label={text("delete", { name: route.name })} onClick={() => setRemoving(route)} />
      </div>,
    },
  ]
  const add = <Button variant="primary" onClick={() => setOpen({})}><Plus aria-hidden data-icon="inline-start" />{text("new")}</Button>
  const keeper = removing && keeperOf(removing.name, removing.members)
  return (
    <>
      {routes.length
        ? <>
            <div className="mb-4 flex">{add}</div>
            <Table label={t("nav.routes")} columns={columns} rows={routes} rowKey={({ name }) => name} />
          </>
        : <Empty title={text("empty")} action={add}><p>{text("emptyBody")}</p></Empty>}
      <DefaultPolicy document={document} edit={edit} />
      <RoutingRules document={document} edit={edit} />
      {open && <RouteDialog {...open} document={document} edit={edit} onClose={() => setOpen(null)} />}
      {removing && (
        <Confirm danger title={text("delete", { name: removing.name })} action={text("delete", { name: removing.name })} onClose={() => setRemoving(null)}
          run={async () => edit((current) => removeRoute(current, removing.name, removing.members))}>
          <p>{keeper ? text("deleteKeeps", { name: removing.name, source: source(keeper.provider) }) : text("deleteBody", { name: removing.name })}</p>
        </Confirm>
      )}
    </>
  )
}
