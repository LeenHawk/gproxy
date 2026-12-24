import { useRef, useState } from "react"
import { useTranslation } from "react-i18next"
import { useChannels, useCredentials } from "@/api/queries"
import type { Channel, ProfileView, Provider } from "@/api/types"
import { editProvider, useDraft } from "@/lib/draft"
import { startLogin, useFlows, type Login } from "@/lib/login"
import { freeCredentialId, isGeneric, NO_EDITS, saveProfile, storeCredential, useProfiles } from "@/lib/profiles"
import { Button, Link, SelectField, TextField } from "@/ui/controls"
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
export function CredentialDialog({ provider, stored, onClose }: { provider?: Provider; stored?: Stored; onClose: () => void }) {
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
  return <Form {...{ title, provider, view, stored, taken, onClose }} channels={channels.data} />
}

function Form({ title, provider, view, stored, channels, taken: known, onClose }: {
  title: string
  provider?: Provider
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
  /** A profile of the host's file fixes the names of its credentials. */
  const listed = view && !view.managed ? view.credential_ids.filter((id) => !attached.includes(id)) : null
  const taken = [...known, ...(document?.providers ?? []).flatMap((item) => item.credentials.map((credential) => credential.id))]
  const [id, setId] = useState(() => stored?.id ?? listed?.[0] ?? freeCredentialId(provider?.id ?? "", taken))
  const [vendor, setVendor] = useState("")
  const [entered, setEntered] = useState(NOTHING_ENTERED)
  const [checked, setChecked] = useState(false)
  const [login, setLogin] = useState<Login | null>(null)
  /** Survives a failed step, so the next attempt continues there. */
  const saved = useRef<ProfileView | null>(null)
  const channelId = !provider ? vendor : !view ? provider.channel : isGeneric(view) ? null : view.channel
  const channel = channels.find((item) => item.id === channelId) ?? null
  const flows = useFlows(channel)
  const ready = readyMaterial(channel, entered, flows[0]?.value ?? "", view !== null)
  const name = id.trim()
  const idIssue = stored || listed ? undefined : !name ? t("issue.required") : taken.includes(name) ? t("credentials.taken") : undefined

  const done = () => {
    toast(t(stored && stored.version !== null ? "credential.replaced" : "credential.stored", { id: name }))
    onClose()
  }
  /** The sign-in continues in a dialog of its own. */
  const signingIn = useRef(false)
  const { busy, error, submit } = useSubmit(async () => {
    if (!ready) return
    let profile = view?.name ?? ""
    if (!stored && provider) {
      if (view?.managed && channel) {
        if (!saved.current?.credential_ids.includes(name)) {
          saved.current = await saveProfile(channel, view, NO_EDITS, [...attached, name], saved.current ?? view)
        }
        profile = saved.current.name
      }
      if ("secret" in ready) await storeCredential(name, null, ready.secret)
      editProvider(edit, provider.id, (current) => ({
        ...current, profile,
        credentials: [...current.credentials.filter((item) => item.id !== name), { id: name, weight: null, slots: null }],
      }))
    } else if ("secret" in ready) await storeCredential(name, stored?.version ?? null, ready.secret)
    signingIn.current = "flow" in ready
    if ("flow" in ready) setLogin(await startLogin({ profile, credential: name }, ready.flow, stored?.version ?? null))
  }, () => {
    if (!signingIn.current) done()
  })

  if (login) return <SignInDialog login={login} flow={ready && "flow" in ready ? ready.flow : ""} version={stored?.version ?? null} onDone={done} onClose={onClose} />
  if (provider && (!view || listed?.length === 0) && !stored) {
    return (
      <Dialog title={title} onClose={onClose} footer={<Button variant="primary" onClick={onClose}>{t("action.close")}</Button>}>
        <p>{t(view ? "credentials.hostFull" : "credentials.connectFirst")}</p>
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
      <Button type="submit" variant="primary" busy={busy}>{t(ready && "flow" in ready ? "login.start" : "credentials.store")}</Button>
    </>}>
      <div ref={body} className="material">
        {stored && stored.version !== null && <p>{t("credential.replaceBody")}</p>}
        {!provider && <SelectField label={t("material.vendor")} hint={<>{t("material.vendorHint")} <Link to="/providers">{t("nav.providers")}</Link></>} value={vendor} onChange={(next) => {
          setVendor(next)
          setEntered(NOTHING_ENTERED)
        }} options={[{ value: "", label: t("material.plain") }, ...channels.map((item) => ({ value: item.id, label: item.displayName }))]} />}
        <MaterialForm key={channelId} channel={channel} entered={entered} onChange={setEntered} checked={checked} signIn={view !== null} />
        {!stored && (listed
          ? listed.length > 1 && <SelectField label={t("credentials.id")} value={id} onChange={setId} options={listed.map((value) => ({ value, label: value }))} />
          : <TextField code label={t("credentials.id")} hint={t("credentials.idHint")} value={id} onChange={setId} error={checked ? idIssue : undefined} />)}
        {!stored && <p className="hint">{t("credentials.publishHint")}</p>}
        <ErrorText error={error} />
      </div>
    </Dialog>
  )
}
