import { useMemo, useRef, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { useChannels, useCredentials } from "@/api/queries"
import type { Channel, CredentialRef, ProfileView, Provider } from "@/api/types"
import { formatsOf, readImport, type ImportFormat } from "@/lib/credential-import"
import { editProvider, useDraft } from "@/lib/draft"
import {
  applyEdits, connectionEdits, freeCredentialId, NO_EDITS, ownedCredentials, saveProfile, setConnectionEdits, storeCredential, useProfiles,
} from "@/lib/profiles"
import { issues } from "@/lib/settings"
import { Button, SelectField } from "@/ui/controls"
import { Dialog, useSubmit } from "@/ui/dialog"
import { SecretField } from "@/ui/entries"
import { ErrorState, ErrorText, Loading } from "@/ui/states"
import { Status } from "@/ui/status"
import { toast } from "@/ui/toast"

/** Adds many credentials to a provider at once. */
export function CredentialImport({ provider, picker, onClose }: { provider: Provider; picker?: ReactNode; onClose: () => void }) {
  const { t } = useTranslation()
  const profiles = useProfiles()
  const channels = useChannels()
  const credentials = useCredentials()
  const title = t("credentialImport.title")
  const failed = profiles.error ?? channels.error ?? credentials.error
  if (!profiles.data || !channels.data || !credentials.data) {
    return <Dialog title={title} onClose={onClose}>{failed ? <ErrorState error={failed} permission="manage_credentials" /> : <Loading />}</Dialog>
  }
  const channel = channels.data.find((item) => item.id === provider.channel)
  const view = profiles.data.find((item) => item.name === provider.profile) ?? null
  const edits = view ? NO_EDITS : connectionEdits.get()[provider.id] ?? NO_EDITS
  const blocked = !channel ? t("connection.unknownType", { id: provider.channel })
    : !view && Object.keys(issues(channel, applyEdits(null, edits), [])).length ? t("credentials.settingsFirst") : null
  if (!channel || blocked) {
    return (
      <Dialog title={title} onClose={onClose} footer={<Button variant="primary" onClick={onClose}>{t("action.close")}</Button>}>
        {picker}
        <p>{blocked}</p>
      </Dialog>
    )
  }
  const taken = [...credentials.data.map((item) => item.id), ...profiles.data.flatMap((item) => item.credential_ids)]
  return <Form {...{ title, provider, picker, channel, view, taken, onClose }} />
}

function Form({ title, provider, picker, channel, view, taken, onClose }: {
  title: string
  provider: Provider
  picker?: ReactNode
  channel: Channel
  view: ProfileView | null
  taken: string[]
  onClose: () => void
}) {
  const { t } = useTranslation()
  const { document, edit } = useDraft()
  // A provider without stored settings takes those of its form along.
  const edits = view ? NO_EDITS : connectionEdits.get()[provider.id] ?? NO_EDITS
  const target = (view ? view.generic : !!edits.token_url?.trim()) ? null : channel
  const formats = formatsOf(target)
  const [format, setFormat] = useState<ImportFormat>(formats[0]!)
  const [input, setInput] = useState("")
  const [refused, setRefused] = useState<{ source: number; reason: string }[]>([])
  const parsed = useMemo(() => readImport(input, format, target), [input, format, target])
  /** These survive a failed attempt, so the next one sends only what is missing. */
  const saved = useRef<ProfileView | null>(null)
  const ids = useRef(new Map<string, string>())
  const stored = useRef(new Set<string>())
  const attached = provider.credentials.map((item) => item.id)
  const change = (next: string) => {
    setInput(next)
    setRefused([])
  }

  const { busy, error, submit } = useSubmit(async () => {
    const used = [...taken, ...ids.current.values(), ...(document?.providers ?? []).flatMap((item) => item.credentials.map(({ id }) => id))]
    for (const { key } of parsed.items) {
      if (ids.current.has(key)) continue
      const id = freeCredentialId(provider.id, used)
      ids.current.set(key, id)
      used.push(id)
    }
    const all = [...ids.current.values()]
    if (!all.every((id) => (saved.current ?? view)?.credential_ids.includes(id))) {
      saved.current = await saveProfile(provider.id, channel, view, edits, ownedCredentials(saved.current ?? view, [...attached, ...all]), saved.current ?? view)
    }
    const failures: typeof refused = []
    for (const { key, secret, source } of parsed.items) {
      if (stored.current.has(key)) continue
      try {
        await storeCredential(ids.current.get(key)!, null, secret)
        stored.current.add(key)
      } catch (reason) {
        failures.push({ source, reason: reason instanceof Error ? reason.message : String(reason) })
      }
    }
    const added = parsed.items.filter(({ key }) => stored.current.has(key)).map(({ key, label }): CredentialRef =>
      ({ id: ids.current.get(key)!, ...(label ? { label } : {}), weight: null, slots: null }))
    const profile = saved.current ?? view
    if (added.length && profile) {
      editProvider(edit, provider.id, (current) => ({
        ...current, profile: profile.name,
        credentials: [...current.credentials, ...added.filter(({ id }) => !current.credentials.some((item) => item.id === id))],
      }))
      if (!view) setConnectionEdits(provider.id, NO_EDITS)
    }
    setRefused(failures)
    if (failures.length) throw new Error(t("credentialImport.partly", { stored: added.length, total: parsed.items.length }))
  }, () => {
    toast(t("credentialImport.done", { count: parsed.items.length }))
    onClose()
  })
  const ready = parsed.items.length > 0 && !parsed.errors.length
  const wrong = [
    ...parsed.errors.map(({ source, issue }) => ({ source, reason: t(`credentialImport.${issue}`) })),
    ...refused,
  ]
  return (
    <Dialog title={title} onClose={onClose} onSubmit={() => { if (ready && !busy) submit() }} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy} disabled={!ready}>{t("credentialImport.submit", { count: parsed.items.length })}</Button>
    </>}>
      <fieldset disabled={busy} className="material">
        {picker}
        {formats.length > 1 && <SelectField label={t("credentialImport.format")} value={format} options={formats.map((value) => ({ value, label: t(`credentialImport.format_${value}`) }))}
          onChange={(next) => {
            setFormat(next as ImportFormat)
            setRefused([])
          }} />}
        <SecretField long required label={t("credentialImport.input")} hint={t(`credentialImport.hint_${format}`)} value={input} onChange={change} />
      </fieldset>
      {input.trim() && <p role="status">{t("credentialImport.summary", { count: parsed.items.length, duplicates: parsed.duplicates, errors: parsed.errors.length })}</p>}
      {wrong.length > 0 && <ul className="max-h-40 overflow-auto">
        {wrong.map(({ source, reason }) => <li key={source}><Status tone="fault">{t("credentialImport.entry", { number: source, text: reason })}</Status></li>)}
      </ul>}
      {parsed.items.length > 0 && <details className="fold"><summary><span>{t("credentialImport.preview")}</span></summary>
        <ol className="max-h-48 overflow-auto">
          {parsed.items.map(({ key, label, source }) => <li key={key} className="break-all">{t("credentialImport.entry", { number: source, text: label ?? t("credentialImport.unnamed") })}</li>)}
        </ol></details>}
      <ErrorText error={error} />
    </Dialog>
  )
}
