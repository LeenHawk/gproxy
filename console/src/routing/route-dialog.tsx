import { useState } from "react"
import { useTranslation } from "react-i18next"
import type { Channel, OperationRoute, OperationRouteRow, ProfileView, Provider } from "@/api/types"
import { equal } from "@/lib/document"
import { NO_EDITS, savePatch } from "@/lib/profiles"
import { isEndpoint } from "@/lib/settings"
import { Button, SelectField, TextField, Toggle } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { ErrorText } from "@/ui/states"
import { useDescribe } from "./describe"
import { destination, dialectName, twinKey, twinRoute } from "./model"
import { useOperation, useSay } from "./text"

const CONVERT = "convert:"
const valueOf = (route: OperationRoute | undefined) => (typeof route === "object" ? CONVERT + route.convert : route ?? "")
const routeOf = (value: string): OperationRoute | undefined =>
  value.startsWith(CONVERT) ? { convert: value.slice(CONVERT.length) } : (value || undefined) as OperationRoute | undefined

/** The route waits in the draft. The address is stored with the connection at once, like its other settings. */
export function RouteDialog({ row, rows, provider, connection, update, onClose }: {
  row: OperationRouteRow
  rows: OperationRouteRow[]
  provider: Provider
  connection?: { view: ProfileView; channel: Channel }
  update: (changes: Record<string, OperationRoute | undefined>, profile?: string) => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const say = useSay()
  const describe = useDescribe()
  const operation = useOperation()
  const routes = provider.operation_routes ?? {}
  const twin = rows.find((item) => item.key === twinKey(row.key))
  const [value, setValue] = useState(valueOf(routes[row.key]))
  const saved = connection?.view.endpoints ?? {}
  const addressFor = (key?: string) => key ? saved[key] ?? "" : ""
  const [both, setBoth] = useState(() => {
    if (!twin) return false
    const same = twinRoute(routes[row.key], twin)
    return same !== null && equal(same.route, routes[twin.key])
      && addressFor(destination(row, routes[row.key])) === addressFor(destination(twin, routes[twin.key]))
  })
  const [addresses, setAddresses] = useState<Record<string, string>>({})
  const [checked, setChecked] = useState(false)
  const route = routeOf(value)
  const other = twin && twinRoute(route, twin)
  const key = destination(row, route)
  const target = rows.find(item => item.key === key && item.native)
  const pairedKey = both && other && twin ? destination(twin, other.route) : undefined
  const address = key ? addresses[key] ?? addressFor(key) : ""
  const url = address.trim()
  const socket = target?.transport === "websocket"
  const wrong = !!target && url !== "" && !isEndpoint(url, socket)

  const options = [
    { value: "", label: say("default_is", { value: describe(row.default_route, row) }) },
    ...(row.native ? [{ value: "native", label: describe("native", row) }] : []),
    ...row.targets.map((convert) => ({ value: CONVERT + convert, label: say("convert_to", { value: describe({ convert }, row) }) })),
    ...(row.operation === "count_tokens" && !row.default_local ? [{ value: "local", label: describe("local", row) }] : []),
    { value: "disabled", label: say("disabled") },
  ]
  if (route !== undefined && !options.some((option) => option.value === value)) {
    options.push({ value, label: say("unavailable", { value: describe(route, row) }) })
  }
  const { busy, error, submit } = useSubmit(async () => {
    let profile: string | undefined
    if (connection && target && url !== addressFor(target.key)) {
      const endpoints = { [target.key]: url || undefined }
      if (pairedKey === twinKey(target.key)) endpoints[pairedKey] = url || undefined
      profile = await savePatch(provider, connection.channel, connection.view, { ...NO_EDITS, endpoints })
    }
    update({ [row.key]: route, ...(both && twin && other ? { [twin.key]: other.route } : {}) }, profile)
  }, onClose)
  return (
    <Dialog title={operation(row.operation)} onClose={onClose}
      onSubmit={() => {
        setChecked(true)
        if (!wrong && !busy) submit()
      }}
      footer={<>
        <Button onClick={onClose}>{t("action.cancel")}</Button>
        <Button type="submit" variant="primary" busy={busy}>{t("action.save")}</Button>
      </>}>
      <p className="text-muted-foreground">
        {[dialectName(row.dialect), row.transport === "websocket" ? "WebSocket" : row.stream ? say("http_stream") : "HTTP"].join(" · ")}
      </p>
      <SelectField label={say("provider_route")} value={value} options={options} onChange={setValue}
        hint={row.native && route !== undefined && route !== "native" ? say("withheld_hint") : undefined} />
      {other && <Toggle label={say(row.stream ? "both_plain" : "both_stream")} checked={both} onChange={setBoth} />}
      {connection && target && (
        <TextField code label={`${say("address")} · ${dialectName(target.dialect)} · ${operation(target.operation)}`} hint={say("address_hint")} placeholder={say("channel_default")}
          value={address} onChange={next => setAddresses({ ...addresses, [target.key]: next })} error={checked && wrong ? say(socket ? "address_socket" : "address_http") : undefined} />
      )}
      <ErrorText error={error} />
    </Dialog>
  )
}
