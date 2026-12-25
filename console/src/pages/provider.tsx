import { Trash2 } from "lucide-react"
import { useRef, useState } from "react"
import { useTranslation } from "react-i18next"
import { useChannels, useCredentials, useUpstreams } from "@/api/queries"
import type { Channel, CredentialRef, ProfileView, Provider } from "@/api/types"
import { advanced } from "@/lib/advanced"
import { editProvider, useDraft } from "@/lib/draft"
import {
  applyEdits, connectionEdits, isEdited, keptSecrets, NO_EDITS, ownedCredentials, saveProfile, setConnectionEdits, useProfiles,
} from "@/lib/profiles"
import { navigate, to } from "@/lib/router"
import { issues } from "@/lib/settings"
import { useStore } from "@/lib/store"
import "@/lib/unsaved"
import { AdvancedToggle } from "@/ui/advanced"
import { ConnectionForm } from "@/ui/connection-form"
import { Button, IconButton, Link, NumberField, TextField, Toggle } from "@/ui/controls"
import { useSubmit } from "@/ui/dialog"
import { focusProblem } from "@/ui/entries"
import { ModelsEditor } from "@/ui/models-editor"
import { Page, Section } from "@/ui/page"
import "@/ui/provider-forms.css"
import { Empty, ErrorState, ErrorText, Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"
import { toast } from "@/ui/toast"
import { CredentialDialog, type Stored } from "./credential-dialog"
import { CredentialState } from "./credentials"

export function ProviderPage({ id }: { id: string }) {
  const { t } = useTranslation()
  const { config, document, edit, readOnly } = useDraft()
  const channels = useChannels()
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
      note={provider && (channels.data?.find((item) => item.id === provider.channel)?.displayName ?? provider.channel)}
      tools={provider && <>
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
  return (
    <Section title={t("provider.basics")}>
      <div className="form-grid">
        <TextField label={t("provider.name")} value={provider.name} onChange={(name) => change({ name })} />
        {raw && <TextField code readOnly label={t("providers.id")} value={provider.id} onChange={() => {}} />}
        <TextField code label={t("providers.pool")} value={provider.pool} onChange={(pool) => change({ pool })} />
        <NumberField label={t("providers.weight")} value={provider.weight} onChange={(weight) => change({ weight })} />
        <Toggle label={t("provider.enabled")} checked={provider.enabled} onChange={(enabled) => change({ enabled })} />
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
  if (!channel) return <Section title={t("connection.title")}><p>{t("connection.unknownType", { id: provider.channel })}</p></Section>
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
    const owned = ownedCredentials(view, attached)
    const ids = owned.length ? owned : [`${provider.id}-1`]
    const saved = await saveProfile(provider.id, channel, view, edits, ids)
    // What was typed while saving stays an edit of the new snapshot.
    if ((connectionEdits.get()[provider.id] ?? NO_EDITS) === edits) setConnectionEdits(provider.id, NO_EDITS)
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
    <Section title={t("connection.title")} tools={<AdvancedToggle />}>
      {!view && <p>{t("connection.missing")}</p>}
      <form ref={form} noValidate onSubmit={(event) => {
        event.preventDefault()
        attempt()
      }}>
        <ConnectionForm key={dropped} channel={channel} view={view} edits={edits} checked={checked} onEdits={(next) => setConnectionEdits(provider.id, next)} />
        {(!view || pending) && <div className="actions save">
          <Button type="submit" variant="primary" busy={busy}>{t("connection.save")}</Button>
          {pending && <>
            <Button onClick={() => {
              setConnectionEdits(provider.id, NO_EDITS)
              setChecked(false)
              setDropped(dropped + 1)
            }}>{t("connection.discard")}</Button>
            <Status tone="caution">{t("connection.unsaved")}</Status>
          </>}
        </div>}
        <ErrorText error={error} />
      </form>
    </Section>
  )
}

function Credentials({ provider, change }: PartProps) {
  const { t } = useTranslation()
  const { document } = useDraft()
  const stored = useCredentials()
  const upstreams = useUpstreams()
  const profiles = useProfiles()
  const raw = useStore(advanced)
  const [dialog, setDialog] = useState<{ stored?: Stored } | null>(null)
  const view = profiles.data?.find((item) => item.name === provider.profile)
  const taken = new Set(document?.providers.flatMap((item) => item.credentials.map((credential) => credential.id)))
  // Unassigned ones can come back, unless they were deleted.
  const free = view?.credential_ids.filter((id) => !taken.has(id) && stored.data?.some((item) => item.id === id && item.version !== null)) ?? []
  const states = new Map(upstreams.data?.map((item) => [item.credential_id, item]))
  const { credentials } = provider
  /** How several credentials share the requests. A single one takes all. */
  const shared = raw || credentials.length > 1 || credentials.some((item) => item.weight !== null || item.slots !== null)
  const set = (index: number, next: Partial<CredentialRef>) =>
    change({ credentials: credentials.map((item, i) => (i === index ? { ...item, ...next } : item)) })
  return (
    <Section title={t("nav.credentials")} tools={<Button onClick={() => setDialog({})}>{t("credentials.add")}</Button>}>
      {credentials.length === 0 && <p>{t("provider.noCredentials")}</p>}
      <ul className={shared ? "attached shared" : "attached"}>
        {credentials.map((item, i) => {
          const known = stored.data?.find((credential) => credential.id === item.id) ?? { id: item.id, version: null, enabled: true, providers: [] }
          return (
            <li key={item.id}>
              <p>
                <Link to={to("credentials", item.id)}>{item.id}</Link>
                {stored.data && <CredentialState item={known} upstream={states.get(item.id)} now={upstreams.dataUpdatedAt} />}
                {stored.data && known.version === null && <Button onClick={() => setDialog({ stored: known })}>{t("credential.add")}</Button>}
              </p>
              {shared && <>
                <NumberField label={t("providers.weight")} value={item.weight} onChange={(weight) => set(i, { weight })} />
                <NumberField label={t("provider.slots")} value={item.slots} onChange={(slots) => set(i, { slots })} />
              </>}
              <IconButton icon={Trash2} label={t("provider.detach", { id: item.id })}
                onClick={() => change({ credentials: credentials.filter((_, j) => j !== i) })} />
            </li>
          )
        })}
      </ul>
      {free.length > 0 && <div className="actions available">
        {free.map((id) => <Button key={id} onClick={() => change({ credentials: [...credentials, { id, weight: null, slots: null }] })}>{t("provider.attach", { id })}</Button>)}
      </div>}
      {dialog && <CredentialDialog provider={provider} stored={dialog.stored} onClose={() => setDialog(null)} />}
    </Section>
  )
}
