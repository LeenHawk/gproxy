import { Trash2 } from "lucide-react"
import { useRef, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { useChannels, useCredentials, useUpstreams } from "@/api/queries"
import type { Channel, CredentialRef, ProfileView, Provider } from "@/api/types"
import { advanced } from "@/lib/advanced"
import { editProvider, useDraft } from "@/lib/draft"
import { spoken, useLabel } from "@/lib/label"
import {
  applyEdits, connectionEdits, freeCredentialId, isEdited, isGeneric, keptSecrets, NO_EDITS, saveProfile, setConnectionEdits, useProfiles,
} from "@/lib/profiles"
import { navigate, to } from "@/lib/router"
import { issues } from "@/lib/settings"
import { useStore } from "@/lib/store"
import { AdvancedToggle } from "@/ui/advanced"
import { ConnectionForm } from "@/ui/connection-form"
import { Button, IconButton, Link, NumberField, TextField, Toggle } from "@/ui/controls"
import { Confirm, useSubmit } from "@/ui/dialog"
import { focusProblem } from "@/ui/entries"
import { ModelsEditor } from "@/ui/models-editor"
import { Facts, Page, Section } from "@/ui/page"
import { Empty, ErrorState, ErrorText, Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"
import { toast } from "@/ui/toast"
import { CredentialDialog, type Stored } from "./credential-dialog"
import { CredentialState } from "./credentials"

export function ProviderPage({ id }: { id: string }) {
  const { t } = useTranslation()
  const { config, document, edit, readOnly } = useDraft()
  const provider = document?.providers.find((item) => item.id === id)
  const change = (next: Partial<Provider>) => editProvider(edit, id, (current) => ({ ...current, ...next }))
  const remove = () => {
    edit((current) => ({ ...current, providers: current.providers.filter((item) => item.id !== id) }))
    setConnectionEdits(id, NO_EDITS)
    navigate("/providers")
  }
  return (
    <Page
      title={provider?.name || id}
      back={{ to: "/providers", label: t("nav.providers") }}
      note={t("provider.note")}
      tools={provider && <>
        <AdvancedToggle />
        <Link className="button outline" to={`/requests?side=upstream&provider=${encodeURIComponent(id)}`}>{t("nav.requests")}</Link>
        <Button variant="danger" disabled={readOnly} onClick={remove}>{t("provider.remove")}</Button>
      </>}
    >
      {!document ? <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
        : !provider ? <Empty title={t("provider.missing")}><Link to="/providers">{t("nav.providers")}</Link></Empty>
          : (
            <fieldset className="plain" disabled={readOnly}>
              <Basics provider={provider} change={change} />
              <Connection provider={provider} change={change} />
              <Credentials provider={provider} change={change} />
              <ModelsEditor key={provider.id} provider={provider} models={provider.models} onChange={(models) => change({ models })} />
            </fieldset>
          )}
    </Page>
  )
}

interface PartProps {
  provider: Provider
  change: (next: Partial<Provider>) => void
}

function Basics({ provider, change }: PartProps) {
  const { t } = useTranslation()
  const raw = useStore(advanced)
  const channels = useChannels()
  const profiles = useProfiles()
  return (
    <Section title={t("provider.basics")}>
      <div className="form-grid">
        <Toggle label={t("provider.enabled")} hint={t("provider.enabledHint")} checked={provider.enabled} onChange={(enabled) => change({ enabled })} />
        <TextField label={t("provider.name")} value={provider.name} onChange={(name) => change({ name })} />
        <TextField code label={t("providers.pool")} hint={t("provider.poolHint")} value={provider.pool} onChange={(pool) => change({ pool })} />
        <NumberField label={t("providers.weight")} hint={t("provider.weightHint")} value={provider.weight} onChange={(weight) => change({ weight })} />
        {raw && <>
          <TextField code label={t("providers.channel")} value={provider.channel} suggestions={channels.data?.map((item) => item.id)} onChange={(channel) => change({ channel })} />
          <TextField code label={t("providers.profile")} hint={t("providers.profileHint")} value={provider.profile ?? ""} suggestions={profiles.data?.map((item) => item.name)}
            onChange={(profile) => change({ profile: profile || null })} />
        </>}
      </div>
    </Section>
  )
}

function Connection({ provider, change }: PartProps) {
  const { t } = useTranslation()
  const profiles = useProfiles()
  const channels = useChannels()
  const failed = profiles.error ?? channels.error
  const view = profiles.data?.find((item) => item.name === provider.profile) ?? null
  const channel = channels.data?.find((item) => item.id === provider.channel)
  if (!profiles.data || !channels.data) {
    return <Section title={t("connection.title")}>{failed ? <ErrorState error={failed} permission="manage_credentials" /> : <Loading />}</Section>
  }
  if (view && !view.managed) return <HostConnection provider={provider} change={change} view={view} channel={isGeneric(view) ? undefined : channel} />
  if (!channel) return <Section title={t("connection.title")}><p>{t("connection.unknownVendor")}</p></Section>
  return <EditConnection key={view?.name} provider={provider} change={change} view={view} channel={channel} />
}

function EditConnection({ provider, change, view, channel }: PartProps & { view: ProfileView | null; channel: Channel }) {
  const { t } = useTranslation()
  const edits = useStore(connectionEdits)[provider.id] ?? NO_EDITS
  const [checked, setChecked] = useState(false)
  const [dropped, setDropped] = useState(0)
  const form = useRef<HTMLFormElement>(null)
  const { busy, error, submit } = useSubmit(async () => {
    const attached = provider.credentials.map((item) => item.id)
    const ids = attached.length ? attached : view?.credential_ids ?? [`${provider.id}-1`]
    const saved = await saveProfile(channel, view, edits, ids)
    setConnectionEdits(provider.id, NO_EDITS)
    change({
      profile: saved.name,
      ...(attached.length || view ? {} : { credentials: ids.map((id) => ({ id, weight: null, slots: null })) }),
    })
    toast(t("connection.saved"))
  }, () => {})
  const pending = isEdited(edits)
  const attempt = () => {
    if (!Object.keys(issues(channel, applyEdits(view, edits), keptSecrets(view, edits))).length) return submit()
    setChecked(true)
    focusProblem(form.current)
  }
  return (
    <Section title={t("connection.title")} note={<>{t("connection.to")} <Link to={to("channels", channel.id)}>{channel.displayName}</Link></>}>
      {!view && <p>{t("connection.missing")}</p>}
      <form ref={form} noValidate onSubmit={(event) => {
        event.preventDefault()
        attempt()
      }}>
        <ConnectionForm key={dropped} channel={channel} view={view} edits={edits} checked={checked} onEdits={(next) => setConnectionEdits(provider.id, next)} />
        <div className="actions save">
          <Button type="submit" variant="primary" busy={busy} disabled={view !== null && !pending}>{t("connection.save")}</Button>
          {pending && <>
            <Button onClick={() => {
              setConnectionEdits(provider.id, NO_EDITS)
              setChecked(false)
              setDropped(dropped + 1)
            }}>{t("connection.discard")}</Button>
            <Status tone="caution">{t("connection.unsaved")}</Status>
          </>}
        </div>
        <ErrorText error={error} />
      </form>
    </Section>
  )
}

/** Only its file can change this one, but a copy can take its place. */
function HostConnection({ provider, change, view, channel }: PartProps & { view: ProfileView; channel?: Channel }) {
  const { t } = useTranslation()
  const text = useLabel()
  const credentials = useCredentials()
  const profiles = useProfiles()
  const [copying, setCopying] = useState(false)
  const shown = (value: unknown) => (typeof value === "boolean" ? t(value ? "state.yes" : "state.no")
    : Array.isArray(value) ? value.join(", ")
      : typeof value === "object" && value !== null ? Object.keys(value).join(", ") : String(value))
  const label = (name: string) => text(`setting.${name}`, spoken(name))
  const copy = async () => {
    if (!channel) return
    const taken = [...(credentials.data?.map((item) => item.id) ?? []), ...(profiles.data?.flatMap((item) => item.credential_ids) ?? [])]
    const id = freeCredentialId(provider.id, taken)
    const { base_url, websocket, services, openai_api } = applyEdits(view, NO_EDITS)
    const saved = await saveProfile(channel, null, { base_url, websocket, services, openai_api, values: { ...view.settings, ...view.advanced } }, [id])
    change({ profile: saved.name, credentials: [{ id, weight: null, slots: null }] })
    toast(t("connection.copied"))
  }
  return (
    <Section title={t("connection.title")} note={t("connection.hostNote")}
      tools={channel && <Button onClick={() => setCopying(true)}>{t("connection.copy")}</Button>}>
      <Facts items={[
        [t("providers.channel"), channel?.displayName ?? provider.channel],
        ...(view.base_url ? [[t("setting.base_url"), <code key="a">{view.base_url}</code>] as [string, ReactNode]] : []),
        ...Object.entries({ ...view.settings, ...view.advanced }).map(([name, value]): [string, string] => [label(name), shown(value)]),
        ...view.redacted.map((name): [string, string] => [label(name), t("secret.stored")]),
      ]} />
      {!channel && <p className="hint">{t("connection.generic")}</p>}
      {copying && <Confirm title={t("connection.copyTitle")} action={t("connection.copy")} run={copy} onClose={() => setCopying(false)}>
        <p>{t("connection.copyBody")}</p>
        {view.redacted.length > 0 && <p>{t("connection.copySecrets", { list: view.redacted.map(label).join(", ") })}</p>}
      </Confirm>}
    </Section>
  )
}

function Credentials({ provider, change }: PartProps) {
  const { t } = useTranslation()
  const { document } = useDraft()
  const stored = useCredentials()
  const upstreams = useUpstreams()
  const profiles = useProfiles()
  const [dialog, setDialog] = useState<{ stored?: Stored } | null>(null)
  const view = profiles.data?.find((item) => item.name === provider.profile)
  const taken = new Set(document?.providers.flatMap((item) => item.credentials.map((credential) => credential.id)))
  const free = view?.credential_ids.filter((id) => !taken.has(id)) ?? []
  const states = new Map(upstreams.data?.map((item) => [item.credential_id, item]))
  const set = (index: number, next: Partial<CredentialRef>) =>
    change({ credentials: provider.credentials.map((item, i) => (i === index ? { ...item, ...next } : item)) })
  return (
    <Section title={t("nav.credentials")} note={t("provider.credentialsNote")}
      tools={view && (view.managed || free.length > 0) && <Button onClick={() => setDialog({})}>{t("credentials.add")}</Button>}>
      {provider.credentials.length === 0 && <p className="hint">{t("provider.noCredentials")}</p>}
      <ul className="pairs three">
        {provider.credentials.map((item, i) => {
          const known = stored.data?.find((credential) => credential.id === item.id) ?? { id: item.id, version: null, enabled: true, providers: [] }
          return (
            <li key={item.id}>
              <div className="field">
                <span className="label">{t("credentials.id")}</span>
                <p>
                  <Link to={to("credentials", item.id)}>{item.id}</Link>
                  {stored.data && <CredentialState item={known} upstream={states.get(item.id)} now={upstreams.dataUpdatedAt} />}
                  {stored.data && known.version === null && <Button onClick={() => setDialog({ stored: known })}>{t("credential.add")}</Button>}
                </p>
              </div>
              <NumberField label={t("providers.weight")} value={item.weight} onChange={(weight) => set(i, { weight })} />
              <NumberField label={t("provider.slots")} value={item.slots} onChange={(slots) => set(i, { slots })} />
              <IconButton icon={Trash2} label={t("provider.detach", { id: item.id })}
                onClick={() => change({ credentials: provider.credentials.filter((_, j) => j !== i) })} />
            </li>
          )
        })}
      </ul>
      {free.length > 0 && <div className="actions available">
        <span className="hint">{t("provider.available")}</span>
        {free.map((id) => <Button key={id} aria-label={t("provider.attach", { id })}
          onClick={() => change({ credentials: [...provider.credentials, { id, weight: null, slots: null }] })}>{id}</Button>)}
      </div>}
      {dialog && <CredentialDialog provider={provider} stored={dialog.stored} onClose={() => setDialog(null)} />}
    </Section>
  )
}
