import { Trash2 } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { useCredentials } from "@/api/queries"
import type { CredentialRef, Provider } from "@/api/types"
import { editProvider, useDraft } from "@/lib/draft"
import { navigate, to } from "@/lib/router"
import { Button, CopyButton, IconButton, Link, NumberField, TextField, Toggle } from "@/ui/controls"
import { Page, Section } from "@/ui/page"
import { Empty, Loaded } from "@/ui/states"
import { useChannelIds } from "./providers"

export function ProviderPage({ id }: { id: string }) {
  const { t } = useTranslation()
  const { config, document, edit, readOnly } = useDraft()
  const provider = document?.providers.find((item) => item.id === id)
  const change = (next: Partial<Provider>) => editProvider(edit, id, (current) => ({ ...current, ...next }))
  const remove = () => {
    edit((current) => ({ ...current, providers: current.providers.filter((item) => item.id !== id) }))
    navigate("/providers")
  }
  return (
    <Page
      title={provider?.name || id}
      back={{ to: "/providers", label: t("nav.providers") }}
      note={t("provider.note")}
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
              <Models provider={provider} change={change} />
              <Credentials provider={provider} change={change} taken={document.providers.flatMap((item) => item.credentials.map((c) => c.id))} />
              <ProfileHelp provider={provider} />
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
  const channels = useChannelIds()
  return (
    <Section title={t("provider.basics")}>
      <div className="form-grid">
        <Toggle label={t("provider.enabled")} hint={t("provider.enabledHint")} checked={provider.enabled} onChange={(enabled) => change({ enabled })} />
        <TextField label={t("provider.name")} value={provider.name} onChange={(name) => change({ name })} />
        <TextField code label={t("providers.channel")} value={provider.channel} suggestions={channels} onChange={(channel) => change({ channel })} />
        <TextField code label={t("providers.profile")} hint={t("providers.profileHint")} value={provider.profile ?? ""}
          onChange={(profile) => change({ profile: profile || null })} />
        <TextField code label={t("providers.pool")} hint={t("provider.poolHint")} value={provider.pool} onChange={(pool) => change({ pool })} />
        <NumberField label={t("providers.weight")} hint={t("provider.weightHint")} value={provider.weight} onChange={(weight) => change({ weight })} />
      </div>
    </Section>
  )
}

/**
 * Rows keep their place while a name is typed. Only complete, distinct names
 * reach the draft, because the document stores them as a map.
 */
function Models({ provider, change }: PartProps) {
  const { t } = useTranslation()
  const [rows, setRows] = useState(() => Object.entries(provider.models))
  const [bulk, setBulk] = useState<string | null>(null)
  const apply = (next: [string, string][]) => {
    setRows(next)
    const models: Record<string, string> = {}
    for (const [name, native] of next) if (name.trim() && !(name.trim() in models)) models[name.trim()] = native.trim() || name.trim()
    change({ models })
  }
  const set = (index: number, row: [string, string]) => apply(rows.map((item, i) => (i === index ? row : item)))
  const paste = () => {
    const added = (bulk ?? "").split("\n").map((line) => line.trim()).filter(Boolean).map((line): [string, string] => {
      const [name = "", native = ""] = line.split(/\s*[=\t]\s*/, 2)
      return [name, native || name]
    })
    const names = new Set(added.map(([name]) => name))
    apply([...rows.filter(([name]) => !names.has(name)), ...added])
    setBulk(null)
  }
  const duplicate = (name: string, index: number) => name !== "" && rows.findIndex(([other]) => other.trim() === name.trim()) !== index
  return (
    <Section title={t("providers.models")} note={t("provider.modelsNote")} tools={<>
      <Button variant="quiet" onClick={() => setBulk(bulk === null ? "" : null)}>{t("provider.paste")}</Button>
      <Button onClick={() => setRows([...rows, ["", ""]])}>{t("provider.addModel")}</Button>
    </>}>
      {bulk !== null && (
        <div className="field">
          <label htmlFor="bulk">{t("provider.pasteLabel")}</label>
          <textarea id="bulk" className="code" rows={5} spellCheck={false} value={bulk} placeholder={"public-name = upstream-name"}
            onChange={(event) => setBulk(event.target.value)} />
          <div className="actions"><Button onClick={paste} disabled={!bulk.trim()}>{t("provider.pasteApply")}</Button></div>
        </div>
      )}
      {rows.length === 0 && <p className="hint">{t("provider.noModels")}</p>}
      <ul className="pairs">
        {rows.map(([name, native], i) => (
          <li key={i}>
            <TextField code label={t("routes.model")} value={name} onChange={(value) => set(i, [value, native])}
              error={duplicate(name, i) ? t("provider.duplicateModel") : undefined} />
            <TextField code label={t("routes.native")} value={native} placeholder={name} onChange={(value) => set(i, [name, value])} />
            <IconButton icon={Trash2} label={t("provider.removeModel", { name })} onClick={() => apply(rows.filter((_, j) => j !== i))} />
          </li>
        ))}
      </ul>
    </Section>
  )
}

function Credentials({ provider, change, taken }: PartProps & { taken: string[] }) {
  const { t } = useTranslation()
  const stored = useCredentials()
  const [id, setId] = useState("")
  const versions = new Map(stored.data?.map((item) => [item.id, item.version]))
  const set = (index: number, next: Partial<CredentialRef>) =>
    change({ credentials: provider.credentials.map((item, i) => (i === index ? { ...item, ...next } : item)) })
  const add = () => {
    change({ credentials: [...provider.credentials, { id: id.trim(), weight: null, slots: null }] })
    setId("")
  }
  const used = taken.includes(id.trim())
  return (
    <Section title={t("nav.credentials")} note={t("provider.credentialsNote")}>
      {provider.credentials.length === 0 && <p className="hint">{t("provider.noCredentials")}</p>}
      <ul className="pairs three">
        {provider.credentials.map((item, i) => (
          <li key={item.id}>
            <div className="field">
              <span className="label">ID</span>
              <p><Link to={to("credentials", item.id)}>{item.id}</Link>
                {stored.data && !versions.get(item.id) && <span className="hint"> {t("credentials.notStored")}</span>}</p>
            </div>
            <NumberField label={t("providers.weight")} value={item.weight} onChange={(weight) => set(i, { weight })} />
            <NumberField label={t("provider.slots")} value={item.slots} onChange={(slots) => set(i, { slots })} />
            <IconButton icon={Trash2} label={t("provider.detach", { id: item.id })}
              onClick={() => change({ credentials: provider.credentials.filter((_, j) => j !== i) })} />
          </li>
        ))}
      </ul>
      <form className="inline-form" onSubmit={(event) => {
        event.preventDefault()
        if (id.trim() && !used) add()
      }}>
        <TextField code label={t("provider.attach")} value={id} onChange={setId}
          suggestions={stored.data?.map((item) => item.id).filter((item) => !taken.includes(item))}
          error={used ? t("provider.attached") : undefined} />
        <Button type="submit" disabled={!id.trim() || used}>{t("provider.attachAction")}</Button>
      </form>
    </Section>
  )
}

/** Connection settings stay in the host's file, so show what belongs there. */
function ProfileHelp({ provider }: { provider: Provider }) {
  const { t } = useTranslation()
  const quote = (text: string) => JSON.stringify(text)
  const lines = [
    `[profiles.${/^[\w-]+$/.test(provider.profile ?? "") ? provider.profile : quote(provider.profile ?? provider.id)}]`,
    `channel = ${quote(provider.channel)}`,
    `credential_ids = [${provider.credentials.map((item) => quote(item.id)).join(", ")}]`,
  ].join("\n")
  return (
    <Section title={t("provider.profileTitle")} note={t("provider.profileNote")} tools={<CopyButton value={lines} label={t("copy.action")} />}>
      <pre className="snippet">{lines}</pre>
    </Section>
  )
}
