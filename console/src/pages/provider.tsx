import { Activity } from "lucide-react"
import { lazy, Suspense, useRef, useState } from "react"
import { useTranslation } from "react-i18next"
import { useChannels } from "@/api/queries"
import type { Channel, ProfileView, Provider } from "@/api/types"
import { Button as ButtonShape } from "@/components/ui/button"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { advanced } from "@/lib/advanced"
import { editProvider, useDraft } from "@/lib/draft"
import {
  applyEdits, connectionEdits, isEdited, keptSecrets, NO_EDITS, ownedCredentials, saveProfile, setConnectionEdits, useProfiles,
} from "@/lib/profiles"
import { navigate, useParams } from "@/lib/router"
import { issues } from "@/lib/settings"
import { useStore } from "@/lib/store"
import "@/lib/unsaved"
import { AdvancedToggle } from "@/ui/advanced"
import { ChannelIcon } from "@/ui/channel-icon"
import { ConnectionForm } from "@/ui/connection-form"
import { Button, Link, Menu, NumberField, TextField, Toggle } from "@/ui/controls"
import { Confirm, useSubmit } from "@/ui/dialog"
import { focusProblem } from "@/ui/entries"
import { ModelsEditor } from "@/ui/models-editor"
import { Page } from "@/ui/page"
import "@/ui/provider-forms.css"
import { FormSection } from "@/ui/provider-parts"
import { Empty, ErrorState, ErrorText, Loaded, Loading } from "@/ui/states"
import { Mark, Status } from "@/ui/status"
import { toast } from "@/ui/toast"
import { ProviderCredentials } from "./provider-credentials"

const Network = lazy(() => import("@/network").then(({ ProviderNetwork }) => ({ default: ProviderNetwork })))
const Limits = lazy(() => import("@/policies").then(({ ProviderLimits }) => ({ default: ProviderLimits })))

export function ProviderPage({ id }: { id: string }) {
  const { t } = useTranslation()
  const { config, document, edit, readOnly } = useDraft()
  const channels = useChannels()
  const profiles = useProfiles()
  const [removing, setRemoving] = useState(false)
  const provider = document?.providers.find((item) => item.id === id)
  const address = profiles.data?.find((item) => item.name === provider?.profile)?.base_url
  const name = provider?.name || id
  const change = (next: Partial<Provider>) => editProvider(edit, id, (current) => ({ ...current, ...next }))
  const remove = async () => {
    edit((current) => ({ ...current, providers: current.providers.filter((item) => item.id !== id) }))
    setConnectionEdits(id, NO_EDITS)
    navigate("/providers")
  }
  return (
    <Page
      title={name}
      mark={provider && <ChannelIcon id={provider.channel} size={38} />}
      back={{ to: "/providers", label: t("nav.providers") }}
      note={provider && (
        <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <span>{channels.data?.find((item) => item.id === provider.channel)?.displayName ?? provider.channel}</span>
          {address && <code className="min-w-0 border-l border-border pl-2 [overflow-wrap:anywhere]">{address.replace(/^https:\/\//, "")}</code>}
        </span>
      )}
      tools={provider && <>
        <Toggle label={t("provider.enabled")} checked={provider.enabled} disabled={readOnly} onChange={(enabled) => change({ enabled })} />
        <ButtonShape asChild variant="outline">
          <Link to={`/requests?side=upstream&provider=${encodeURIComponent(id)}`}><Activity aria-hidden data-icon="inline-start" />{t("provider.logs")}</Link>
        </ButtonShape>
        <Menu label={t("provider.actions")} items={[{ label: t("provider.remove"), danger: true, disabled: readOnly, onSelect: () => setRemoving(true) }]} />
      </>}
    >
      {!document ? <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
        : !provider ? <Empty title={t("provider.missing")}><Link to="/providers">{t("nav.providers")}</Link></Empty>
          : <Body provider={provider} change={change} readOnly={readOnly} />}
      {removing && (
        <Confirm danger title={t("provider.removeTitle", { name })} action={t("provider.remove")} run={remove} onClose={() => setRemoving(false)}>
          <p>{t("provider.removeBody")}</p>
        </Confirm>
      )}
    </Page>
  )
}

interface PartProps {
  provider: Provider
  change: (next: Partial<Provider>) => void
}

/** Both views stay mounted, so switching keeps whatever is half typed. */
function Body({ provider, change, readOnly }: PartProps & { readOnly: boolean }) {
  const { t } = useTranslation()
  const [params, setParams] = useParams()
  const unsaved = isEdited(useStore(connectionEdits)[provider.id] ?? NO_EDITS)
  // The review sends people back here to save their settings first.
  const [initial] = useState(unsaved ? "settings" : "routes")
  const chosen = params.get("view") ?? initial
  const view = chosen === "settings" || chosen === "network" || chosen === "limits" ? chosen : "routes"
  return (
    <Tabs value={view} onValueChange={(next) => setParams({ view: next })} className="gap-0">
      <TabsList variant="line" className="h-auto! w-full justify-start gap-4 overflow-x-auto border-b border-border p-0 sm:gap-5">
        <TabsTrigger value="routes" className="h-(--row) flex-none px-0 after:bottom-0!">{t("provider.routes")}</TabsTrigger>
        <TabsTrigger value="settings" className="h-(--row) flex-none px-0 after:bottom-0!">
          {t("provider.settings")}
          {unsaved && <><Mark tone="caution" /><span className="sr-only">{t("connection.unsaved")}</span></>}
        </TabsTrigger>
        <TabsTrigger value="network" className="h-(--row) flex-none px-0 after:bottom-0!">{t("provider.network")}</TabsTrigger>
        <TabsTrigger value="limits" className="h-(--row) flex-none px-0 after:bottom-0!">{t("provider.limits")}</TabsTrigger>
      </TabsList>
      <TabsContent value="network" className="max-w-5xl pt-6">
        <Suspense fallback={<Loading />}><Network provider={provider} change={change} /></Suspense>
      </TabsContent>
      <TabsContent value="limits" className="max-w-5xl pt-6">
        <Suspense fallback={<Loading />}><Limits provider={provider} /></Suspense>
      </TabsContent>
      <TabsContent forceMount value="routes" className="@container pt-5 data-[state=inactive]:hidden">
        <fieldset disabled={readOnly} className="grid grid-cols-[minmax(0,1fr)] gap-y-10 @4xl:grid-cols-[minmax(0,1fr)_minmax(300px,360px)]">
          <div className="min-w-0 @4xl:pr-8">
            <ModelsEditor key={provider.id} provider={provider} models={provider.models} onChange={(models) => change({ models })} />
          </div>
          <div className="min-w-0 border-border @4xl:border-l @4xl:pl-8">
            <ProviderCredentials provider={provider} change={change} />
          </div>
        </fieldset>
      </TabsContent>
      <TabsContent forceMount value="settings" className="max-w-5xl pt-6 data-[state=inactive]:hidden">
        <fieldset disabled={readOnly}>
          <General provider={provider} change={change} />
          <Connection provider={provider} change={change} />
        </fieldset>
      </TabsContent>
    </Tabs>
  )
}

function General({ provider, change }: PartProps) {
  const { t } = useTranslation()
  const raw = useStore(advanced)
  return (
    <FormSection title={t("provider.basics")} tools={<AdvancedToggle />} className="border-t-0 pt-0">
      <div className="provider-basics">
        <div>
          <TextField label={t("provider.name")} value={provider.name} onChange={(name) => change({ name })} />
          {raw && <TextField code readOnly label={t("providers.id")} value={provider.id} onChange={() => {}} />}
          <TextField code label={t("providers.pool")} value={provider.pool} onChange={(pool) => change({ pool })} />
          <NumberField label={t("providers.weight")} value={provider.weight} onChange={(weight) => change({ weight })} />
        </div>
      </div>
    </FormSection>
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
    return <FormSection title={t("connection.title")}>{failed ? <ErrorState error={failed} permission="manage_credentials" /> : <Loading />}</FormSection>
  }
  if (!channel) return <FormSection title={t("connection.title")}><p>{t("connection.unknownType", { id: provider.channel })}</p></FormSection>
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
    <form ref={form} noValidate onSubmit={(event) => {
      event.preventDefault()
      attempt()
    }}>
      {!view && <p className="pb-4"><Status tone="caution">{t("connection.missing")}</Status></p>}
      <ConnectionForm key={dropped} channel={channel} view={view} edits={edits} checked={checked} onEdits={(next) => setConnectionEdits(provider.id, next)} />
      {(!view || pending) && <div className="connection-save">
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
  )
}
