import { useState } from "react"
import { useTranslation } from "react-i18next"
import type { Channel, ProfileView, Provider } from "@/api/types"
import { useLabel } from "@/lib/label"
import { connectionEdits, editConnection, editValue, isEdited, NO_EDITS, savePatch } from "@/lib/profiles"
import { to } from "@/lib/router"
import { settingsOf, type Setting } from "@/lib/settings"
import { useStore } from "@/lib/store"
import { declaresSocket } from "@/lib/upstream"
import { Button, Link, Toggle } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { SettingField } from "@/ui/setting-field"
import { ErrorText } from "@/ui/states"
import { Status } from "@/ui/status"
import { useSay } from "./text"

interface Props {
  provider: Provider
  view: ProfileView
  channel: Channel
  readOnly: boolean
  change: (patch: Partial<Provider>) => void
}

/** What the operator declares about the upstream. The native routes follow from it. */
export function Upstream(props: Props) {
  const { provider, view, channel, readOnly } = props
  const say = useSay()
  const label = useLabel()
  const [editing, setEditing] = useState(false)
  const unsaved = isEdited(useStore(connectionEdits)[provider.id] ?? NO_EDITS)
  const formats = settingsOf(channel).find((setting) => setting.name === "dialects")
  const { websocket } = channel.capabilities
  const declared = view.settings.dialects as string[] | undefined
  if (!formats && !websocket && !unsaved) return null
  return (
    <div className="min-w-0">
      {(formats || websocket) && <div className="flex flex-wrap items-center gap-x-4 gap-y-2 border-b border-border pb-3">
        {formats && <span className="min-w-0 [overflow-wrap:anywhere]">
          <span className="mr-2 text-muted-foreground">{say("formats")}</span>
          {declared?.length ? declared.map(name => label(`option.dialects_${name}`, name)).join(", ") : say("formats_all")}
        </span>}
        {websocket && <span>WebSocket <span className="text-muted-foreground">{say(view.websocket && (!formats || declaresSocket(declared)) ? "on" : "off")}</span></span>}
        <Button className="ml-auto" disabled={readOnly} onClick={() => setEditing(true)}>{say("edit")}</Button>
      </div>}
      {unsaved && <p className="mt-3"><Status tone="caution">
        {say("unsaved")} <Link to={`${to("providers", provider.id)}?view=settings`}>{say("unsaved_open")}</Link>
      </Status></p>}
      {editing && <UpstreamDialog {...props} formats={formats} onClose={() => setEditing(false)} />}
    </div>
  )
}

function UpstreamDialog({ provider, view, channel, change, formats, onClose }: Props & { formats?: Setting; onClose: () => void }) {
  const { t } = useTranslation()
  const say = useSay()
  const [websocket, setWebsocket] = useState(view.websocket)
  const [dialects, setDialects] = useState<unknown>(view.settings.dialects)
  const { busy, error, submit } = useSubmit(async () => {
    // Where formats are declared, they include the socket.
    const switched = editConnection(view, NO_EDITS, { websocket: formats ? declaresSocket(dialects) : websocket })
    const patch = formats ? editValue(view, switched, formats.name, dialects) : switched
    if (isEdited(patch)) change({ profile: await savePatch(provider, channel, view, patch) })
  }, onClose)
  return (
    <Dialog title={say("upstream")} onClose={onClose} onSubmit={() => { if (!busy) submit() }} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t("action.save")}</Button>
    </>}>
      {formats && <SettingField setting={formats} value={dialects} onStored={() => {}} onChange={setDialects} />}
      {!formats && channel.capabilities.websocket && <Toggle label={t("connect.websocket")} checked={websocket} onChange={setWebsocket} />}
      <ErrorText error={error} />
    </Dialog>
  )
}
