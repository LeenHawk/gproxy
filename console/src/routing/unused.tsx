import { X } from "lucide-react"
import { useState } from "react"
import type { OperationRouteRow, ProfileView, Provider } from "@/api/types"
import { IconButton } from "@/ui/controls"
import { Panel } from "@/ui/provider-parts"
import { ErrorText } from "@/ui/states"
import { dialectName, operationName, parseKey } from "./model"
import { useSay } from "./text"

/** Settings of operations that the gateway does not know, for example from another version. */
export function Unused({ provider, view, rows, readOnly, onRoute, onEndpoint }: {
  provider: Provider
  view?: ProfileView
  rows: OperationRouteRow[]
  readOnly: boolean
  onRoute: (key: string) => void
  onEndpoint?: (key: string) => Promise<void>
}) {
  const say = useSay()
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  const known = new Set(rows.map((row) => row.key))
  const unknown = <T,>(all: Record<string, T> | undefined) => Object.entries(all ?? {}).filter(([key]) => !known.has(key))
  const routes = unknown(provider.operation_routes)
  const endpoints = unknown(view?.endpoints)
  if (!routes.length && !endpoints.length) return null
  const removeEndpoint = async (key: string) => {
    setBusy(true)
    setError(null)
    try {
      await onEndpoint?.(key)
    } catch (reason) {
      setError(reason)
    }
    setBusy(false)
  }
  const item = (id: string, key: string, text: string, remove: () => void) => (
    <li key={id} className="flex items-center gap-3 border-b border-border py-2">
      <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
        <div>{operationName(key)}</div>
        <small className="text-muted-foreground">{text}</small>
      </div>
      <IconButton icon={X} label={say("remove_named", { name: operationName(key) })} disabled={readOnly || busy} onClick={remove} />
    </li>
  )
  return (
    <Panel title={say("unused")}>
      <p className="hint mb-2">{say("unused_hint")}</p>
      <ul className="border-t border-border">
        {routes.map(([key, route]) => item(`route:${key}`, key, typeof route === "object"
          ? say("convert_to", { value: dialectName(parseKey(route.convert).dialect) }) : say(route === "local" ? "counted" : route), () => onRoute(key)))}
        {endpoints.map(([key, url]) => item(`endpoint:${key}`, key, url, () => void removeEndpoint(key)))}
      </ul>
      <ErrorText error={error} />
    </Panel>
  )
}
