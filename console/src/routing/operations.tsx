import { ArrowRight, Pencil, RotateCcw } from "lucide-react"
import { useState } from "react"
import type { Channel, OperationRoute, OperationRouteRow, ProfileView, Provider } from "@/api/types"
import { equal } from "@/lib/document"
import { Button, IconButton, SelectField } from "@/ui/controls"
import { Panel, SearchBox } from "@/ui/provider-parts"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { useDescribe } from "./describe"
import { dialectName } from "./model"
import { RouteDialog } from "./route-dialog"
import { useOperation, useSay } from "./text"

type Shown = "available" | "changed" | "all"

interface Props {
  provider: Provider
  /** Missing without the permission to read it. */
  connection?: { view: ProfileView; channel: Channel }
  models: string[]
  rows: OperationRouteRow[]
  /** The gateway is still compiling the last change. */
  settling: boolean
  readOnly: boolean
  product: string
  onProduct: (product: string) => void
  update: (changes: Record<string, OperationRoute | undefined>, profile?: string) => void
  onReset: () => void
}

export function Operations({ provider, connection, rows, settling, readOnly, models, product, onProduct, update, onReset }: Props) {
  const say = useSay()
  const operation = useOperation()
  const describe = useDescribe()
  const [search, setSearch] = useState("")
  const [shown, setShown] = useState<Shown>("available")
  const [editing, setEditing] = useState<string | null>(null)
  const routes = provider.operation_routes ?? {}
  const endpoints = connection?.view.endpoints ?? {}
  const words = search.toLowerCase().trim().split(/\s+/)
  const canEdit = (row: OperationRouteRow) => row.default_local || row.native || row.targets.length > 0 || row.key in routes || row.key in endpoints
  const visible = rows.filter((row) => {
    if (shown === "changed" && !(row.key in routes) && !(row.key in endpoints)) return false
    if (shown === "available" && row.effective === "disabled" && !canEdit(row)) return false
    const text = `${operation(row.operation)} ${row.key} ${dialectName(row.dialect)} ${describe(row.effective, row)}`.toLowerCase()
    return words.every((word) => text.includes(word))
  })

  const columns: Column<OperationRouteRow>[] = [
    { id: "operation", label: say("operation"), primary: true, sort: (row) => operation(row.operation), cell: (row) => operation(row.operation) },
    { id: "dialect", label: say("format"), sort: (row) => dialectName(row.dialect), cell: (row) => dialectName(row.dialect) },
    { id: "transport", label: say("transport"), cell: (row) => row.transport === "websocket" ? "WebSocket" : row.stream ? say("http_stream") : "HTTP" },
    { id: "route", label: say("route"), cell: (row) => {
      const own = routes[row.key]
      const target = typeof row.effective === "object" ? row.effective.convert : row.key
      const endpoint = !row.local && row.effective !== "disabled" && endpoints[target]
      return (
        <div className="grid min-w-0 justify-items-start gap-0.5 text-start">
          {row.effective === "native" || row.effective === "local" ? <span>{describe(row.effective, row)}</span>
            : row.effective === "disabled" ? <Status tone="idle">{describe(row.effective, row)}</Status>
              : <span className="flex items-baseline gap-1.5"><ArrowRight size={14} aria-hidden className="shrink-0 self-center text-muted-foreground" />
                  <span className="sr-only">{say("converted_to")}</span>{describe(row.effective, row)}</span>}
          {endpoint && <code className="text-xs text-muted-foreground [overflow-wrap:anywhere]">{endpoint}</code>}
          {own !== undefined && !equal(own, row.default_route) && <small className="text-muted-foreground">{say("changed_from", { value: describe(row.default_route, row) })}</small>}
          {own !== undefined && !settling && !equal(own, row.effective) && <Status tone="caution">{say("not_applied", { value: describe(own, row) })}</Status>}
        </div>
      )
    } },
    { id: "actions", label: "", aside: true, cell: (row) => {
      const name = `${operation(row.operation)}, ${dialectName(row.dialect)}`
      return (
        <span className="flex justify-end">
          {row.key in routes && <IconButton icon={RotateCcw} label={say("reset_named", { name })} disabled={readOnly} onClick={() => update({ [row.key]: undefined })} />}
          {canEdit(row) && <IconButton icon={Pencil} label={say("edit_named", { name })} disabled={readOnly} onClick={() => setEditing(row.key)} />}
        </span>
      )
    } },
  ]
  const edited = editing === null ? undefined : rows.find((row) => row.key === editing)
  return (
    <Panel title={say("operations")} count={visible.length} tools={
      Object.keys(routes).length > 0 && <Button variant="quiet" disabled={readOnly} onClick={onReset}>{say("reset_all")}</Button>
    }>
      <div className="mb-3 grid grid-cols-2 items-end gap-3 lg:grid-cols-[minmax(0,1fr)_200px_240px]">
        <SearchBox className="col-span-2 lg:col-span-1" label={say("search")} value={search} onChange={setSearch} />
        <SelectField label={say("show")} value={shown} onChange={(value) => setShown(value as Shown)}
          options={(["available", "changed", "all"] as const).map((value) => ({ value, label: say(`show_${value}`) }))} />
        <SelectField label={say("model")} value={product} onChange={onProduct}
          options={[{ value: "", label: say("model_any") }, ...models.map((name) => ({ value: name, label: name }))]} />
      </div>
      {visible.length
        ? <Table label={say("operations")} columns={columns} rows={visible} rowKey={(row) => row.key} scope={`${shown} ${product} ${search}`} busy={settling} />
        : <p className="border-y border-border py-6 text-muted-foreground">{say("none")}</p>}
      {edited && <RouteDialog row={edited} rows={rows} provider={provider} connection={connection} update={update} onClose={() => setEditing(null)} />}
    </Panel>
  )
}
