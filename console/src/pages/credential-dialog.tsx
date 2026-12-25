import { useRef, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { useChannels, useCredentials } from "@/api/queries"
import type { Channel, ProfileView, Provider } from "@/api/types"
import { editProvider, useDraft } from "@/lib/draft"
import { startLogin, useFlows, type Login } from "@/lib/login"
import {
  applyEdits, connectionEdits, freeCredentialId, NO_EDITS, ownedCredentials, saveProfile, setConnectionEdits, storeCredential, useProfiles,
} from "@/lib/profiles"
import { issues } from "@/lib/settings"
import { Button, SelectField, TextField } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { focusProblem } from "@/ui/entries"
import { MaterialForm, NOTHING_ENTERED, readyMaterial } from "@/ui/material-form"
import { ErrorState, ErrorText, Loading } from "@/ui/states"
import { toast } from "@/ui/toast"
import { SignInDialog } from "./credential-sign-in"

export interface Stored {
  id: string
  /** Null if the configuration names a credential without a secret. */
  version: number | null
}

/** Adds a credential to a provider, or gives an existing one another secret. */
export function CredentialDialog({ provider, picker, stored, onClose }: { provider?: Provider; picker?: ReactNode; stored?: Stored; onClose: () => void }) {
  const { t } = useTranslation()
  const profiles = useProfiles()
  const channels = useChannels()
  const credentials = useCredentials()
  const title = !stored ? t("credentials.add") : t(stored.version === null ? "credential.addTitle" : "credential.replaceTitle", { id: stored.id })
  const failed = profiles.error ?? channels.error ?? credentials.error
  if (!profiles.data || !channels.data || !credentials.data) {
    return <Dialog title={title} onClose={onClose}>{failed ? <ErrorState error={failed} permission="manage_credentials" /> : <Loading />}</Dialog>
  }
  const view = profiles.data.find((item) => item.name === provider?.profile) ?? null
  const taken = [...credentials.data.map((item) => item.id), ...profiles.data.flatMap((item) => item.credential_ids)]
  return <Form {...{ title, provider, picker, view, stored, taken, onClose }} channels={channels.data} />
}

function Form({ title, provider, picker, view, stored, channels, taken: known, onClose }: {
  title: string
  provider?: Provider
  picker?: ReactNode
  view: ProfileView | null
  stored?: Stored
  channels: Channel[]
  taken: string[]
  onClose: () => void
}) {
  const { t } = useTranslation()
  const { document, edit } = useDraft()
  const body = useRef<HTMLDivElement>(null)
  const attached = provider?.credentials.map((item) => item.id) ?? []
  const taken = [...known, ...(document?.providers ?? []).flatMap((item) => item.credentials.map((credential) => credential.id))]
  const [id, setId] = useState(() => stored?.id ?? freeCredentialId(provider?.id ?? "", taken))
  const [type, setType] = useState("")
  const [entered, setEntered] = useState(NOTHING_ENTERED)
  const [checked, setChecked] = useState(false)
  const [login, setLogin] = useState<Login | null>(null)
  /** Assigned by an attempt whose sign-in did not start. */
  const [assigned, setAssigned] = useState("")
  /** Survives a failed step, so the next attempt continues there. */
  const saved = useRef<ProfileView | null>(null)
  const channel = channels.find((item) => item.id === (provider?.channel ?? type)) ?? null
  const flows = useFlows(channel)
  /** Signing in runs with the settings of a provider. */
  const signIn = provider !== undefined
  // A provider without stored settings takes those of its form along.
  const edits = provider && !view ? connectionEdits.get()[provider.id] ?? NO_EDITS : NO_EDITS
  const generic = view ? view.generic : !!edits.token_url?.trim()
  const ready = channel && readyMaterial(generic ? null : channel, entered, flows[0]?.value ?? "", signIn)
  const name = id.trim()
  const idIssue = stored || (name && name === assigned) ? undefined : !name ? t("issue.required") : taken.includes(name) ? t("credentials.taken") : undefined
  const blocked = provider && !channel ? t("connection.unknownType", { id: provider.channel })
    : provider && channel && !view && Object.keys(issues(channel, applyEdits(null, edits), [])).length ? t("credentials.settingsFirst") : null

  const done = () => {
    toast(t(stored && stored.version !== null ? "credential.replaced" : "credential.stored", { id: name }))
    onClose()
  }
  /** The sign-in continues in a dialog of its own. */
  const signingIn = useRef(false)
  const { busy, error, submit } = useSubmit(async () => {
    if (!ready || !channel) return
    let profile = view
    if (provider && !view?.credential_ids.includes(name)) {
      if (!saved.current?.credential_ids.includes(name)) {
        saved.current = await saveProfile(provider.id, channel, view, edits, ownedCredentials(view, [...attached, name]), saved.current ?? view)
      }
      profile = saved.current
    }
    if ("secret" in ready) await storeCredential(name, stored?.version ?? null, ready.secret)
    if (provider && profile && (profile !== view || !attached.includes(name))) {
      editProvider(edit, provider.id, (current) => ({
        ...current, profile: profile.name,
        credentials: current.credentials.some((item) => item.id === name) ? current.credentials : [...current.credentials, { id: name, weight: null, slots: null }],
      }))
      if (!view) setConnectionEdits(provider.id, NO_EDITS)
      setAssigned(name)
    }
    signingIn.current = "flow" in ready
    if ("flow" in ready && profile) setLogin(await startLogin({ profile: profile.name, credential: name }, ready.flow, stored?.version ?? null))
  }, () => {
    if (!signingIn.current) done()
  })

  if (login) return <SignInDialog login={login} flow={ready && "flow" in ready ? ready.flow : ""} version={stored?.version ?? null} onDone={done} onClose={onClose} />
  if (blocked) {
    return (
      <Dialog title={title} onClose={onClose} footer={<Button variant="primary" onClick={onClose}>{t("action.close")}</Button>}>
        {picker}
        <p>{blocked}</p>
      </Dialog>
    )
  }
  const attempt = () => {
    if (ready && !idIssue) return submit()
    setChecked(true)
    focusProblem(body.current)
  }
  return (
    <Dialog title={title} onClose={onClose} onSubmit={attempt} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy} disabled={!channel}>{t(ready && "flow" in ready ? "login.start" : "credentials.store")}</Button>
    </>}>
      {picker && <fieldset disabled={busy}>{picker}</fieldset>}
      <div ref={body} className="material">
        {stored && stored.version !== null && <p>{t("credential.replaceBody")}</p>}
        {!provider && <SelectField searchable label={t("material.vendor")} value={type} onChange={(next) => {
          setType(next)
          setEntered(NOTHING_ENTERED)
        }} options={[{ value: "", label: "–" }, ...channels.map((item) => ({ value: item.id, label: item.displayName }))]} />}
        {channel && <MaterialForm key={channel.id} channel={generic ? null : channel} entered={entered} onChange={setEntered} checked={checked} signIn={signIn} />}
        {!stored && <TextField code label={t("credentials.id")} value={id} onChange={setId} error={checked ? idIssue : undefined} />}
        <ErrorText error={error} />
      </div>
    </Dialog>
  )
}
