import { lazy, Suspense, useRef, useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useChannels, useCredentials } from "@/api/queries"
import type { Channel, ConfigDocument, CredentialView, Provider } from "@/api/types"
import { Button as ButtonShape } from "@/components/ui/button"
import { advanced } from "@/lib/advanced"
import { equal } from "@/lib/document"
import type { Edit } from "@/lib/draft"
import { startLogin, useFlows, type Login } from "@/lib/login"
import {
  applyEdits, freeCredentialId, freeProviderId, refreshCredentials, saveProfile, storeCredential, useProfiles, type Edits,
} from "@/lib/profiles"
import { navigate, to } from "@/lib/router"
import { CATEGORIES, categoryOf, issues } from "@/lib/settings"
import { newSetup, setup, type Setup } from "@/lib/setup"
import { useStore } from "@/lib/store"
import { AdvancedToggle } from "@/ui/advanced"
import { ChannelIcon } from "@/ui/channel-icon"
import { ConnectionForm } from "@/ui/connection-form"
import { Button, Link, TextField, Toggle } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { focusProblem } from "@/ui/entries"
import { MaterialForm, readyMaterial } from "@/ui/material-form"
import { ModelsEditor } from "@/ui/models-editor"
import { Page } from "@/ui/page"
import "@/ui/provider-forms.css"
import { FormSection, SearchBox } from "@/ui/provider-parts"
import { Empty, ErrorText, Loaded } from "@/ui/states"
import { toast } from "@/ui/toast"
import { SignInDialog } from "./credential-sign-in"

/** The address of the setup, with or without a chosen type of channel. */
export const setupPath = (channel = "") => `/providers?new=${encodeURIComponent(channel)}`

const SetupNetwork = lazy(() => import("@/network").then(({ SetupNetwork }) => ({ default: SetupNetwork })))

export function ChannelPicker({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const channels = useChannels()
  const [search, setSearch] = useState("")
  const words = search.toLowerCase().trim()
  const nameOf = (channel: Channel) => (channel.id === "custom" ? t("setup.custom") : channel.displayName)
  const found = (channels.data ?? []).filter(item => `${item.id} ${item.displayName} ${nameOf(item)}`.toLowerCase().includes(words))
    .sort((a, b) => nameOf(a).localeCompare(nameOf(b)))
  const groups = CATEGORIES.map(category => ({
    category, items: found.filter(channel => categoryOf(channel) === category),
  }))
  const choose = (channel: string) => {
    onClose()
    navigate(setupPath(channel))
  }
  return (
    <Dialog wide title={t("setup.title")} onClose={onClose}>
      <div className="channel-tools">
        <SearchBox className="flex-1" label={t("channels.search")} value={search} onChange={setSearch}
          onEnter={() => {
            const first = found.find(item => item.id === words) ?? groups.find(group => group.items.length)?.items[0]
            if (words && first) choose(first.id)
          }} />
        {!words && found.some(c => c.id === "custom") && (
          <Button onClick={() => choose("custom")} title={t("setup.custom")}>
            <ChannelIcon id="custom" size={16} />{t("setup.category_custom")}
          </Button>
        )}
      </div>
      <Loaded result={channels} permission="manage_credentials" rows={8}>
        {() => <>
          {groups.map(({ category, items }) => {
            if ((!words && category === "custom") || !items.length) return null
            return (
              <section key={category} className="channel-category">
                <h3>{t(`setup.category_${category}`)}</h3>
                <ul className="channel-list">
                  {items.map(channel => (
                    <li key={channel.id}>
                      <button type="button" onClick={() => choose(channel.id)} title={nameOf(channel)}>
                        <ChannelIcon id={channel.id} size={20} />
                        <span>{words ? nameOf(channel) : nameOf(channel).replace(/ \([^()]+\)$/, "")}</span>
                      </button>
                    </li>
                  ))}
                </ul>
              </section>
            )
          })}
          {!found.length && <Empty title={t("channels.none")}><Button onClick={() => choose("custom")}>{t("setup.custom")}</Button></Empty>}
        </>}
      </Loaded>
    </Dialog>
  )
}

export function SetupPage({ id, document, edit }: { id: string; document: ConfigDocument; edit: Edit }) {
  const { t } = useTranslation()
  const channels = useChannels()
  const credentials = useCredentials()
  const profiles = useProfiles()
  const channel = channels.data?.find((item) => item.id === id)
  const custom = id === "custom"
  const title = custom ? t("setup.titleCustom") : channel ? t("setup.titleFor", { name: channel.displayName }) : t("setup.title")
  return (
    <Page title={title} back={{ to: "/providers", label: t("nav.providers") }}
      note={channel && <span className="flex items-center gap-2"><ChannelIcon id={channel.id} size={20} />{custom ? t("setup.custom") : t(`setup.category_${categoryOf(channel)}`)}</span>}>
      <Loaded result={channels} permission="manage_credentials" rows={8}>
        {() => !channel
          ? <Empty title={t("channels.none")}><Link to={setupPath()}>{t("setup.types")}</Link></Empty>
          : <Loaded result={profiles} permission="manage_credentials" rows={8}>
              {(views) => <Loaded result={credentials} permission="manage_credentials" rows={8}>
                {(stored) => <Form key={channel.id} channel={channel} document={document} edit={edit} stored={stored}
                  taken={[...stored.map((item) => item.id), ...views.flatMap((item) => item.credential_ids)]} />}
              </Loaded>}
            </Loaded>}
      </Loaded>
    </Page>
  )
}

/** What the gateway already has of this form, so that a repeated step sends only changes. */
interface Sent {
  edits?: Edits
  secret?: string
  version: number
}

function Form({ channel, document, edit, stored, taken }: {
  channel: Channel
  document: ConfigDocument
  edit: Edit
  stored: CredentialView[]
  taken: string[]
}) {
  const { t } = useTranslation()
  const raw = useStore(advanced)
  const [invalidModels, setInvalidModels] = useState(false)
  const kept = useStore(setup)
  const others = document.providers.filter((provider) => provider.id !== kept?.added).map((provider) => provider.id)
  const state = kept?.channel === channel.id ? kept : newSetup(channel.id, channel.id === "custom" ? "" : channel.displayName)
  const change = (next: Partial<Setup>) => {
    const current = setup.get()
    setup.set({ ...(current?.channel === channel.id ? current : state), ...next })
  }
  const form = useRef<HTMLFormElement>(null)
  const sent = useRef<Sent>({ version: 0 })
  const [checked, setChecked] = useState(false)
  const [signedIn, setSignedIn] = useState<string | null>(null)
  /** `adding` if the provider is complete once the sign-in is. */
  const [login, setLogin] = useState<{ login: Login; flow: string; version: number | null; adding: boolean } | null>(null)
  const flows = useFlows(channel)
  const id = state.saved?.provider_id ?? (state.id ?? freeProviderId(channel.id, others)).trim()
  const idIssue = !id ? t("issue.required") : others.includes(id) ? t("providers.taken") : undefined
  const material = state.saved?.generic || state.edits.token_url?.trim() ? null : channel
  const ready = readyMaterial(material, state.entered, flows[0]?.value ?? "")
  const flow = ready && "flow" in ready ? ready.flow : null
  const credentialId = state.saved?.credential_ids[0]
  const listed = stored.find((item) => item.id === credentialId)?.version ?? 0
  const networkChanged = !equal(state.saved?.setup_network ?? {}, state.network ?? {})
  const connected = state.saved !== null && listed > 0 && !networkChanged
  const version = () => Math.max(sent.current.version, listed) || null

  /** Stores the settings and the secret. Nothing uses them before the provider is published. */
  const prepare = async () => {
    if (!ready) throw new Error(t("issue.required"))
    const known = state.saved
    const credential = known?.credential_ids[0] ?? freeCredentialId(id, taken)
    let profile = known
    if (!profile || sent.current.edits !== state.edits || networkChanged) {
      profile = await saveProfile(id, channel, null, state.edits, [credential], known, state.network)
      sent.current.edits = state.edits
      change({ saved: profile })
    }
    if ("secret" in ready) {
      const secret = JSON.stringify(ready.secret)
      if (secret !== sent.current.secret) {
        const result = await storeCredential(credential, version(), ready.secret)
        sent.current = { ...sent.current, secret, version: result.version }
      }
    }
    return { profile: profile.name, credential }
  }
  const signIn = async (target: { profile: string; credential: string }, chosen: string, adding: boolean) => {
    const at = version()
    setLogin({ login: await startLogin(target, chosen, at), flow: chosen, version: at, adding })
  }

  const finish = () => {
    setup.set(null)
    navigate(to("providers", id), true)
  }
  const [connecting, setConnecting] = useState(false)
  const [connectError, setConnectError] = useState<unknown>(null)
  /** Tells the model list whether the sign-in it waits for went through. */
  const signInEnded = useRef<((done: boolean) => void) | null>(null)
  /** The form stays, unlike after `useSubmit`. */
  const connect = async () => {
    if (!isReady(false)) return false
    setConnecting(true)
    setConnectError(null)
    let done = true
    try {
      const target = await prepare()
      if (flow !== null) {
        await signIn(target, flow, false)
        done = await new Promise<boolean>((resolve) => { signInEnded.current = resolve })
      }
    } catch (reason) {
      setConnectError(reason)
      done = false
    }
    setConnecting(false)
    return done
  }
  const signingIn = useRef(false)
  const add = useSubmit(async () => {
    const target = await prepare()
    const provider: Provider = {
      id, name: state.name.trim() || id, enabled: true, channel: channel.id, pool: "default", weight: null,
      ...(state.network && Object.keys(state.network).length ? { network: state.network } : {}),
      credentials: [{ id: target.credential, weight: null, slots: null }], models: state.models, profile: target.profile,
      ...(state.sync ? { sync_models: true } : {}),
    }
    const replaced = setup.get()?.added
    edit((current) => ({ ...current, providers: [...current.providers.filter((item) => item.id !== replaced && item.id !== id), provider] }))
    change({ added: id })
    signingIn.current = flow !== null && signedIn !== flow
    if (flow !== null && signingIn.current) await signIn(target, flow, true)
  }, () => {
    if (signingIn.current) return
    toast(t("setup.done"))
    finish()
  })
  /** The gateway gets nothing from a form with mistakes. */
  const isReady = (complete: boolean) => {
    const fine = ready && !Object.keys(issues(channel, applyEdits(null, state.edits), [])).length
    if (fine && !idIssue && (!complete || !invalidModels)) return true
    setChecked(true)
    focusProblem(form.current)
    return false
  }
  const cancel = () => {
    const at = version()
    setup.set(null)
    // The secret was only stored for this provider, and no other one can take it over.
    if (credentialId && at && !state.added) {
      call("DELETE /operator/credentials/{id}", { path: { id: credentialId } })
        .then(refreshCredentials, (error: Error) => toast(error.message, "fault"))
    }
  }
  const busy = connecting || add.busy
  /** Lets the model list ask the vendor before the provider exists. */
  const preview: Provider | undefined = connected && !login && state.saved && credentialId ? {
    id, name: state.name, enabled: true, channel: channel.id, pool: "default", weight: null, models: state.models,
    credentials: [{ id: credentialId, weight: null, slots: null }], profile: state.saved.name,
  } : undefined

  return (
    <>
      <form ref={form} noValidate className="max-w-4xl" onSubmit={(event) => {
        event.preventDefault()
        if (isReady(true)) add.submit()
      }}>
        <FormSection title={t("provider.basics")} tools={<AdvancedToggle />} className="border-t-0 pt-0">
          <div className="provider-settings">
            <div>
              <TextField label={t("provider.name")} placeholder={id} value={state.name} onChange={(name) => change({ name })} />
              {(raw || state.id !== null) && <TextField code label={t("providers.id")} readOnly={!!state.saved} value={state.id ?? id} onChange={(next) => change({ id: next })}
                error={checked || others.includes(id) ? idIssue : undefined} />}
            </div>
          </div>
        </FormSection>
        <ConnectionForm compact channel={channel} view={null} edits={state.edits} onEdits={(edits) => change({ edits })} checked={checked}
          network={<fieldset disabled={busy}>
            <Suspense fallback={null}>
              <SetupNetwork value={state.network} onChange={network => change({ network })} />
            </Suspense>
          </fieldset>}>
          <FormSection title={t("setup.account")}>
            <MaterialForm key={material?.id} channel={material} entered={state.entered} onChange={(entered) => change({ entered })} checked={checked} />
          </FormSection>
          <ModelsEditor section provider={preview} onInvalid={setInvalidModels} models={state.models} onChange={(models) => change({ models })}
            footer={<Toggle label={t("provider.syncModels")} hint={t("provider.syncModelsHint")} checked={state.sync} onChange={(sync) => change({ sync })} />}
            connect={{ label: t(flow === null ? "setup.storeForModels" : "setup.signInForModels"), busy, error: connectError, run: connect }} />
        </ConnectionForm>
        <div className="connection-save @container">
          <div className="min-w-0 flex-1 @2xl:pl-48">
            <div className="flex flex-wrap items-center gap-2">
              <Button type="submit" variant="primary" busy={busy}>{t(flow === null || signedIn === flow ? "setup.add" : "setup.addAndSignIn")}</Button>
              <ButtonShape asChild variant="ghost"><Link to="/providers" onClick={cancel}>{t("action.cancel")}</Link></ButtonShape>
            </div>
            <ErrorText error={add.error} />
          </div>
        </div>
      </form>
      {login && <SignInDialog login={login.login} flow={login.flow} version={login.version}
        onClose={login.adding ? finish : () => {
          setLogin(null)
          signInEnded.current?.(false)
        }}
        onDone={() => {
          if (login.adding) {
            toast(t("setup.done"))
            return finish()
          }
          setSignedIn(login.flow)
          setLogin(null)
          signInEnded.current?.(true)
        }} />}
    </>
  )
}
