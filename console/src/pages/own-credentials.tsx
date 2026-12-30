import { Plus, Power, Trash2 } from "lucide-react"
import { useRef, useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAction, useChannels, useOpenProviders, useOwnCredentials } from "@/api/queries"
import type { Channel, OpenProvider, OwnCredential } from "@/api/types"
import { startOwnLogin, useFlows, type Login } from "@/lib/login"
import { Actions, Button, SelectField, TextField } from "@/ui/controls"
import { Confirm, Dialog, useSubmit } from "@/ui/dialog"
import { focusProblem } from "@/ui/entries"
import { MaterialForm, NOTHING_ENTERED, readyMaterial } from "@/ui/material-form"
import { Section } from "@/ui/page"
import { ErrorText, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"
import { SignInDialog } from "./credential-sign-in"

const nameOf = ({ id, label }: OwnCredential) => label || id
const providerName = ({ id, name }: { id: string; name: string }) => name || id

/** The upstream credentials of the chosen account. Hidden from those who may not manage them. */
export function OwnCredentials({ organization }: { organization: string | null }) {
  const { t } = useTranslation()
  const credentials = useOwnCredentials(organization)
  const providers = useOpenProviders(organization)
  const channels = useChannels()
  const [action, setAction] = useState<{ kind: "add" } | { kind: "disable" | "remove"; item: OwnCredential } | null>(null)
  const enable = useAction(({ id, enabled }: { id: string; enabled: boolean }) =>
    call("PUT /account/credentials/{id}/enabled", { path: { id }, organization, body: { enabled } }), ["credentials"])
  const remove = useAction((id: string) => call("DELETE /account/credentials/{id}", { path: { id }, organization }), ["credentials", "access"])
  const close = () => setAction(null)
  if (!providers.data || (!providers.data.length && !credentials.data?.length)) return null

  const columns: Column<OwnCredential>[] = [
    { id: "name", label: t("credential.label"), primary: true, cell: nameOf, sort: nameOf },
    { id: "provider", label: t("credentials.bind"), cell: ({ provider }) => providerName(provider), sort: ({ provider }) => providerName(provider) },
    {
      id: "state", label: t("credentials.state"), cell: ({ enabled, invalid }) =>
        !enabled ? <Status tone="idle">{t("state.disabled")}</Status>
          : invalid !== null ? <Status tone="fault">{t("credentials.refused")}</Status>
            : <Status tone="clear">{t("state.enabled")}</Status>,
    },
    {
      id: "actions", label: t("table.actions"), aside: true,
      cell: (item) => <Actions label={t("provider.actionsFor", { name: nameOf(item) })} items={[
        item.enabled
          ? { icon: Power, label: t("credential.disable"), onSelect: () => setAction({ kind: "disable", item }) }
          : { icon: Power, label: t("credential.enable"), onSelect: () => enable.mutate({ id: item.id, enabled: true }) },
        { icon: Trash2, label: t("credential.remove"), danger: true, onSelect: () => setAction({ kind: "remove", item }) },
      ]} />,
    },
  ]
  return (
    <Section title={t("credentials.own")} tools={providers.data.length > 0 && channels.data &&
      <Button onClick={() => setAction({ kind: "add" })}><Plus size={16} aria-hidden data-icon="inline-start" />{t("credentials.add")}</Button>}>
      <p className="hint">{t(organization ? "credentials.ownNoteOrganization" : "credentials.ownNote")}</p>
      <ErrorText error={enable.error} />
      <Loaded result={credentials} rows={2} permission="manage_credentials">
        {(rows) => rows.length > 0 && <Table label={t("credentials.own")} columns={columns} rows={rows} rowKey={({ id }) => id} />}
      </Loaded>
      {action?.kind === "add" && channels.data && <AddDialog organization={organization} providers={providers.data} channels={channels.data} onClose={close} />}
      {action?.kind === "disable" && (
        <Confirm title={t("credential.disableTitle", { id: nameOf(action.item) })} action={t("credential.disable")} onClose={close}
          run={() => enable.mutateAsync({ id: action.item.id, enabled: false })}>
          <p>{t("credentials.ownDisable")}</p>
        </Confirm>
      )}
      {action?.kind === "remove" && (
        <Confirm danger title={t("credential.removeTitle", { name: nameOf(action.item) })} action={t("credential.remove")} onClose={close}
          run={() => remove.mutateAsync(action.item.id)}>
          <p>{t("credential.removeBody")}</p>
        </Confirm>
      )}
    </Section>
  )
}

function AddDialog({ organization, providers, channels, onClose }: {
  organization: string | null
  providers: OpenProvider[]
  channels: Channel[]
  onClose: () => void
}) {
  const { t } = useTranslation()
  const body = useRef<HTMLDivElement>(null)
  const [chosen, setChosen] = useState(providers[0]!.id)
  const [label, setLabel] = useState("")
  const [entered, setEntered] = useState(NOTHING_ENTERED)
  const [checked, setChecked] = useState(false)
  const [login, setLogin] = useState<Login | null>(null)
  const provider = providers.find(({ id }) => id === chosen) ?? providers[0]!
  const channel = provider.generic ? null : channels.find(({ id }) => id === provider.channel) ?? null
  const flows = useFlows(channel)
  const ready = readyMaterial(channel, entered, flows[0]?.value ?? "")
  const add = useAction(async () => {
    if (!ready) return null
    if ("flow" in ready) return startOwnLogin(organization, provider.id, label.trim(), ready.flow)
    const { channel: _, ...secret } = ready.secret
    await call("POST /account/credentials", { organization, body: { provider: provider.id, label, ...secret } })
    return null
  }, ["credentials", "access"])
  const done = () => {
    toast(t("credential.stored", { id: label.trim() || providerName(provider) }))
    onClose()
  }
  const started = useRef<Login | null>(null)
  const { busy, error, submit } = useSubmit(async () => {
    started.current = await add.mutateAsync()
    setLogin(started.current)
  }, () => {
    if (!started.current) done()
  })
  if (login) return <SignInDialog login={login} onClose={onClose} onDone={done} />
  const attempt = () => {
    if (ready) return submit()
    setChecked(true)
    focusProblem(body.current)
  }
  return (
    <Dialog title={t("credentials.add")} onClose={onClose} onSubmit={attempt} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t(ready && "flow" in ready ? "login.start" : "credentials.store")}</Button>
    </>}>
      <div ref={body} className="material">
        <SelectField searchable label={t("credentials.bind")} value={provider.id} options={providers.map((item) => ({ value: item.id, label: providerName(item) }))}
          onChange={(next) => {
            setChosen(next)
            setEntered(NOTHING_ENTERED)
            setChecked(false)
          }} />
        <MaterialForm key={provider.id} channel={channel} entered={entered} onChange={setEntered} checked={checked} />
        <TextField maxLength={128} label={t("credential.label")} value={label} onChange={setLabel} />
        <ErrorText error={error} />
      </div>
    </Dialog>
  )
}
