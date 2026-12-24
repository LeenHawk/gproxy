import { useRef, useState } from "react"
import { useTranslation } from "react-i18next"
import { useChannels, useCredentials } from "@/api/queries"
import type { Channel, ConfigDocument, ProfileView, Provider } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { startLogin, useFlows, type Login } from "@/lib/login"
import { methodsOf } from "@/lib/material"
import { applyEdits, freeCredentialId, freeProviderId, saveProfile, storeCredential, useProfiles } from "@/lib/profiles"
import { navigate, to } from "@/lib/router"
import { issues } from "@/lib/settings"
import { newSetup, setup, type Setup } from "@/lib/setup"
import { useStore } from "@/lib/store"
import { AdvancedToggle } from "@/ui/advanced"
import { ConnectionForm } from "@/ui/connection-form"
import { Button, Link, TextField } from "@/ui/controls"
import { useSubmit } from "@/ui/dialog"
import { focusProblem } from "@/ui/entries"
import { MaterialForm, readyMaterial, useKindName } from "@/ui/material-form"
import { ModelsEditor } from "@/ui/models-editor"
import { Page, Section } from "@/ui/page"
import { Empty, ErrorText, Loaded } from "@/ui/states"
import { toast } from "@/ui/toast"
import { SignInDialog } from "./credential-sign-in"

/** The address of the setup, with or without a chosen vendor. */
export const setupPath = (channel = "") => `/providers?new=${encodeURIComponent(channel)}`

export function VendorPicker({ document, edit }: { document: ConfigDocument; edit: Edit }) {
  const { t } = useTranslation()
  const channels = useChannels()
  const profiles = useProfiles()
  const [search, setSearch] = useState("")
  const words = search.toLowerCase().trim()
  const used = new Set(document.providers.map((provider) => provider.profile))
  /** Connections of the host's file that no provider uses yet. */
  const ready = profiles.data?.filter((view) => !view.managed && !used.has(view.name)) ?? []
  const take = (view: ProfileView) => {
    const id = freeProviderId(view.name, document.providers.map((provider) => provider.id))
    edit((current) => ({ ...current, providers: [...current.providers, {
      id, name: id, enabled: true, channel: view.channel ?? "openai", pool: "default", weight: null, models: {}, profile: view.name,
      credentials: view.credential_ids.map((credential) => ({ id: credential, weight: null, slots: null })),
    }] }))
    navigate(to("providers", id))
  }
  return (
    <Page title={t("setup.title")} back={{ to: "/providers", label: t("nav.providers") }} note={t("setup.pickNote")}>
      <Loaded result={channels} permission="manage_credentials" rows={12}>
        {(items) => {
          const found = items.filter((item) => `${item.id} ${item.displayName}`.toLowerCase().includes(words))
            .sort((a, b) => Number(b.id === "custom") - Number(a.id === "custom") || a.displayName.localeCompare(b.displayName))
          return (
            <>
              <div className="filter-bar"><TextField type="search" label={t("channels.search")} value={search} onChange={setSearch} /></div>
              {found.length ? <ul className="vendors">
                {found.map((channel) => (
                  <li key={channel.id}>
                    <Link to={setupPath(channel.id)}>{channel.id === "custom" ? t("setup.custom") : channel.displayName}</Link>
                    <small>{channel.id === "custom" ? t("setup.customHint") : <Methods channel={channel} />}</small>
                  </li>
                ))}
              </ul> : <Empty title={t("channels.none")}><p>{t("setup.customHint")} <Link to={setupPath("custom")}>{t("setup.custom")}</Link></p></Empty>}
            </>
          )
        }}
      </Loaded>
      {ready.length > 0 && (
        <Section title={t("setup.host")} note={t("setup.hostNote")}>
          <ul className="vendors">
            {ready.map((view) => (
              <li key={view.name}>
                <button type="button" className="link" onClick={() => take(view)}>{view.name}</button>
                <small>{view.channel ?? "openai"}{view.base_url && `, ${view.base_url}`}</small>
              </li>
            ))}
          </ul>
        </Section>
      )}
    </Page>
  )
}

/** The ways in, so nobody starts with a vendor they have no account for. */
function Methods({ channel }: { channel: Channel }) {
  const kindName = useKindName()
  return methodsOf(channel).map(({ id }) => kindName(channel, id)).join(", ")
}

export function SetupPage({ id, document, edit }: { id: string; document: ConfigDocument; edit: Edit }) {
  const { t } = useTranslation()
  const channels = useChannels()
  const credentials = useCredentials()
  const profiles = useProfiles()
  const channel = channels.data?.find((item) => item.id === id)
  const taken = [...(credentials.data?.map((item) => item.id) ?? []), ...(profiles.data?.flatMap((item) => item.credential_ids) ?? [])]
  return (
    <Page title={id === "custom" ? t("setup.custom") : channel ? t("setup.titleFor", { name: channel.displayName }) : t("setup.title")} back={{ to: setupPath(), label: t("setup.vendors") }} note={t("setup.note")}>
      <Loaded result={channels} permission="manage_credentials" rows={8}>
        {() => channel
          ? <Loaded result={profiles} permission="manage_credentials" rows={8}>
              {() => <Form key={channel.id} channel={channel} document={document} edit={edit} taken={taken} />}
            </Loaded>
          : <Empty title={t("channels.none")}><Link to={setupPath()}>{t("setup.vendors")}</Link></Empty>}
      </Loaded>
    </Page>
  )
}

function Form({ channel, document, edit, taken }: { channel: Channel; document: ConfigDocument; edit: Edit; taken: string[] }) {
  const { t } = useTranslation()
  const [invalidModels, setInvalidModels] = useState(false)
  const stored = useStore(setup)
  const others = document.providers.filter((provider) => provider.id !== stored?.added).map((provider) => provider.id)
  const state = stored?.channel === channel.id ? stored : newSetup(channel.id, channel.id === "custom" ? "" : channel.displayName)
  const change = (next: Partial<Setup>) => {
    const current = setup.get()
    setup.set({ ...(current?.channel === channel.id ? current : state), ...next })
  }
  const form = useRef<HTMLFormElement>(null)
  const [checked, setChecked] = useState(false)
  const [login, setLogin] = useState<Login | null>(null)
  const flows = useFlows(channel)
  const id = (state.id ?? freeProviderId(channel.id, others)).trim()
  const idIssue = !id ? t("issue.required") : others.includes(id) ? t("providers.taken") : undefined
  const ready = readyMaterial(channel, state.entered, flows[0]?.value ?? "")
  const flow = ready && "flow" in ready ? ready.flow : null

  const finish = () => {
    setup.set(null)
    navigate(to("providers", id))
  }
  const signingIn = useRef(false)
  const { busy, error, submit } = useSubmit(async () => {
    if (!ready) return
    const known = setup.get()?.saved
    const credential = known?.credential_ids[0] ?? freeCredentialId(id, taken)
    const profile = await saveProfile(channel, null, state.edits, [credential], known ?? null)
    change({ saved: profile })
    if ("secret" in ready) await storeCredential(credential, null, ready.secret)
    const provider: Provider = {
      id, name: state.name.trim() || id, enabled: true, channel: channel.id, pool: "default", weight: null,
      credentials: [{ id: credential, weight: null, slots: null }], models: state.models, profile: profile.name,
    }
    const replaced = setup.get()?.added
    edit((current) => ({ ...current, providers: [...current.providers.filter((item) => item.id !== replaced && item.id !== id), provider] }))
    change({ added: id })
    signingIn.current = "flow" in ready
    if ("flow" in ready) setLogin(await startLogin({ profile: profile.name, credential }, ready.flow, null))
  }, () => {
    if (signingIn.current) return
    toast(t("setup.done"))
    finish()
  })
  const attempt = () => {
    if (ready && !invalidModels && !idIssue && !Object.keys(issues(channel, applyEdits(null, state.edits), [])).length) return submit()
    setChecked(true)
    focusProblem(form.current)
  }
  return (
    <>
    <form ref={form} noValidate className="setup" onSubmit={(event) => {
      event.preventDefault()
      attempt()
    }}>
      <Section title={t("setup.connection")} note={t("setup.connectionNote")} tools={<AdvancedToggle />}>
        <ConnectionForm brief channel={channel} view={null} edits={state.edits} onEdits={(edits) => change({ edits })} checked={checked} />
      </Section>
      <Section title={t("setup.account")} note={t("setup.accountNote")}>
        <MaterialForm channel={channel} entered={state.entered} onChange={(entered) => change({ entered })} checked={checked} />
      </Section>
      <ModelsEditor onInvalid={setInvalidModels} models={state.models} onChange={(models) => change({ models })} />
      <Section title={t("setup.naming")}>
        <div className="form-grid">
          <TextField label={t("provider.name")} placeholder={id} value={state.name} onChange={(name) => change({ name })} />
          <TextField code label={t("providers.id")} hint={t("providers.idHint")} value={state.id ?? id} onChange={(next) => change({ id: next })}
            error={checked || others.includes(id) ? idIssue : undefined} />
        </div>
      </Section>
      <div className="submit">
        <div className="actions">
          <Button type="submit" variant="primary" busy={busy}>{t(flow === null ? "setup.add" : "setup.addAndSignIn")}</Button>
          <Link className="button quiet" to="/providers" onClick={() => setup.set(null)}>{t("action.cancel")}</Link>
        </div>
        <p className="hint">{t("setup.publishHint")}</p>
        <ErrorText error={error} />
      </div>
    </form>
    {login && flow !== null && <SignInDialog login={login} flow={flow} version={null} onClose={finish} onDone={() => {
      toast(t("setup.done"))
      finish()
    }} />}
    </>
  )
}
