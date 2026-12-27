import { Activity, Trash2 } from "lucide-react"
import { lazy, Suspense, useRef, useState } from "react"
import { useTranslation } from "react-i18next"
import { useChannels } from "@/api/queries"
import type { Channel, CredentialStrategy, ModelRoute, ProfileView, Provider } from "@/api/types"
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
import { followModels } from "@/policies/variants"
import { AdvancedToggle } from "@/ui/advanced"
import { ChannelIcon } from "@/ui/channel-icon"
import { forget } from "@/lib/credentials"
import { ConnectionForm } from "@/ui/connection-form"
import { Actions, Button, Link, NumberField, SelectField, TextField, Toggle } from "@/ui/controls"
import { Confirm, useSubmit } from "@/ui/dialog"
import { focusProblem } from "@/ui/entries"
import { ModelsEditor } from "@/ui/models-editor"
import { Page } from "@/ui/page"
import "@/ui/provider-forms.css"
import { FormSection } from "@/ui/provider-parts"
import { Empty, ErrorState, ErrorText, Loaded, Loading } from "@/ui/states"
import { Mark, Status } from "@/ui/status"
import { toast } from "@/ui/toast"
import { ModelActions, ModelNote } from "./model-actions"
import { ProviderCredentials } from "./provider-credentials"

const Routing = lazy(() => import("@/routing").then(({ ProviderRouting }) => ({ default: ProviderRouting })))
const Rules = lazy(() => import("@/policies").then(({ ProviderRulesTab }) => ({ default: ProviderRulesTab })))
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
    edit(current => {
      const { [id]: _, ...provider_rule_sets } = current.provider_rule_sets
      return forget({ ...current, provider_rule_sets, providers: current.providers.filter(item => item.id !== id) },
        provider?.credentials.map((item) => item.id) ?? [], [id])
    })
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
        <Actions label={t("provider.actions")} items={[{ icon: Trash2, label: t("provider.remove"), danger: true, disabled: readOnly, onSelect: () => setRemoving(true) }]} />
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

const NO_ROUTES: Record<string, ModelRoute> = {}
const views = ["routes", "routing", "rules", "settings", "network", "limits"] as const

/** Keep the mapping and connection editors mounted across tab switches. */
function Body({ provider, change, readOnly }: PartProps & { readOnly: boolean }) {
  const { t } = useTranslation()
  const { document, edit } = useDraft()
  const [params, setParams] = useParams()
  const unsaved = isEdited(useStore(connectionEdits)[provider.id] ?? NO_EDITS)
  const [initial] = useState(unsaved ? "settings" : "routes")
  const chosen = params.get("view") ?? initial
  const view = views.find(item => item === chosen) ?? "routes"
  const mapModels = (models: Record<string, string>, routes: Record<string, ModelRoute>) =>
{
    edit((current) => {
      const before = current.providers.find(({ id }) => id === provider.id)
      return before ? followModels(current, before, models) : current
    })
    editProvider(edit, provider.id, ({ model_routes: _, ...current }) =>
      ({ ...current, models, ...(Object.keys(routes).length ? { model_routes: routes } : {}) }))
  }
  return (
    <Tabs value={view} onValueChange={(next) => setParams({ view: next })} className="gap-0">
      <TabsList variant="line" className="h-auto! w-full flex-wrap justify-start gap-x-4 gap-y-0 border-b border-border p-0 max-sm:grid max-sm:grid-cols-3 max-sm:gap-x-1 sm:gap-x-5">
        {views.map(item => (
          <TabsTrigger key={item} value={item} className="h-(--row) min-w-0 flex-none px-0 after:bottom-0! max-sm:h-auto max-sm:min-h-(--row) max-sm:py-1 max-sm:text-center max-sm:whitespace-normal">
            {t(`provider.${item}`)}
            {item === "settings" && unsaved && <><Mark tone="caution" /><span className="sr-only">{t("connection.unsaved")}</span></>}
          </TabsTrigger>
        ))}
      </TabsList>
      <TabsContent value="routing" className="min-w-0 pt-5">
        <Suspense fallback={<Loading />}><Routing provider={provider} change={change} /></Suspense>
      </TabsContent>
      <TabsContent value="rules" className="min-w-0 pt-5">
        <Suspense fallback={<Loading />}><Rules provider={provider} /></Suspense>
      </TabsContent>
      <TabsContent value="network" className="max-w-5xl pt-6">
        <Suspense fallback={<Loading />}><Network provider={provider} change={change} /></Suspense>
      </TabsContent>
      <TabsContent value="limits" className="max-w-5xl pt-6">
        <Suspense fallback={<Loading />}><Limits provider={provider} /></Suspense>
      </TabsContent>
      <TabsContent forceMount value="routes" className="@container pt-5 data-[state=inactive]:hidden">
        <fieldset disabled={readOnly} className="grid grid-cols-[minmax(0,1fr)] gap-y-10 @4xl:grid-cols-[minmax(0,1fr)_minmax(300px,360px)]">
          <div className="min-w-0 @4xl:pr-8">
            <ModelsEditor key={provider.id} provider={provider} models={provider.models} routes={provider.model_routes ?? NO_ROUTES} onChange={mapModels}
              extras={document && {
                actions: (row) => <ModelActions key={row.name} document={document} edit={edit} provider={provider} {...row} />,
                note: (name, native, editing) => <ModelNote document={document} provider={provider} name={name} native={native} renaming={editing} />,
              }} />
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

const STRATEGIES: CredentialStrategy[] = ["round_robin", "earliest_reset", "sticky", "round_robin_affinity"]

function General({ provider, change }: PartProps) {
  const { t } = useTranslation()
  const { edit } = useDraft()
  const raw = useStore(advanced)
  const strategy = provider.credential_strategy
  // The default of both is an absent field, which a patch cannot express.
  const setStrategy = (value: string) => editProvider(edit, provider.id, ({ credential_strategy: _, ...rest }) =>
    value ? { ...rest, credential_strategy: value as CredentialStrategy } : rest)
  const setThinking = (forward: boolean) => editProvider(edit, provider.id, ({ forward_thinking: _, ...rest }) =>
    forward ? rest : { ...rest, forward_thinking: false })
  const setSync = (sync: boolean) => editProvider(edit, provider.id, ({ sync_models: _, ...rest }) =>
    sync ? { ...rest, sync_models: true } : rest)
  return (
    <FormSection title={t("provider.basics")} tools={<AdvancedToggle />} className="border-t-0 pt-0">
      <div className="provider-basics">
        <div>
          <TextField label={t("provider.name")} value={provider.name} onChange={(name) => change({ name })} />
          {raw && <TextField code readOnly label={t("providers.id")} value={provider.id} onChange={() => {}} />}
          <NumberField label={t("providers.weight")} value={provider.weight} onChange={(weight) => change({ weight })} />
          {(provider.credentials.length > 1 || strategy) && (
            <SelectField label={t("provider.credentialStrategy")} value={strategy ?? ""} onChange={setStrategy}
              options={[
                { value: "", label: t("provider.strategy_weight") },
                ...STRATEGIES.map((value) => ({ value, label: t(`provider.strategy_${value}`) })),
              ]} />
          )}
          <Toggle label={t("provider.forwardThinking")}
            checked={provider.forward_thinking ?? true} onChange={setThinking} />
          {provider.profile && <Toggle label={t("provider.syncModels")}
            checked={provider.sync_models ?? false} onChange={setSync} />}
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
  return <EditConnection provider={provider} change={change} view={view} channel={channel} />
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
    change({
      profile: saved.name,
      ...(attached.length || view ? {} : { credentials: ids.map((id) => ({ id, weight: null, slots: null })) }),
    })
  }, () => {
    // What was typed while saving stays an edit of the new snapshot.
    if ((connectionEdits.get()[provider.id] ?? NO_EDITS) === edits) setConnectionEdits(provider.id, NO_EDITS)
    setChecked(false)
    setDropped(dropped + 1)
    toast(t("connection.saved"))
  })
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
        <Button type="submit" variant="primary" busy={busy}>{t("action.save")}</Button>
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
