import { useMemo, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import type { Channel, ProfileView } from "@/api/types"
import { advanced } from "@/lib/advanced"
import { applyEdits, editConnection, editValue, keptSecrets, type Edits } from "@/lib/profiles"
import { ADDRESSES, FOLDED, GROUPS, issues, placeholderOf, rankOf, settingsOf, type Group, type Setting } from "@/lib/settings"
import { useStore } from "@/lib/store"
import { JsonField } from "./advanced"
import { SelectField, TextField, Toggle } from "./controls"
import { isWide, SettingField } from "./setting-field"

interface Props {
  channel: Channel
  view: ProfileView | null
  edits: Edits
  onEdits: (edits: Edits) => void
  /** Show what is wrong, from the first attempt to save on. */
  checked: boolean
}

/** All settings of one type of channel. The caller remounts it to drop edits. */
export function ConnectionForm({ channel, view, edits, onEdits, checked }: Props) {
  const { t } = useTranslation()
  const raw = useStore(advanced)
  const [replaced, setReplaced] = useState(0)
  const connection = applyEdits(view, edits)
  const { values } = connection
  const listsFallback = values.fallback_mode === "models" || values.fallback_models !== undefined
  const settings = useMemo(() => settingsOf(channel).filter((setting) => setting.name !== "fallback_models" || listsFallback)
    .sort((a, b) => rankOf(channel, a.name) - rankOf(channel, b.name)), [channel, listsFallback])
  const masked = keptSecrets(view, edits)
  const found = checked ? issues(channel, connection, masked) : {}
  const address = channel.configKeys.find((key) => key.name === "base_url")

  const field = (setting: Setting) => {
    const { name } = setting
    const hidden = view?.redacted.includes(name)
    const blank = setting.shape === "headers" ? {} : ""
    const stored = !hidden ? undefined : masked.includes(name) ? "keep" : name in values ? "replace" : "remove"
    return (
      <div key={name} className={isWide(setting) ? "wide" : undefined}>
        <SettingField setting={setting} value={values[name]} issue={found[name]} stored={stored}
          onStored={(next) => {
            const { [name]: _, ...others } = edits.values
            onEdits({ ...edits, values: next === "keep" ? others : { ...others, [name]: next === "replace" ? blank : undefined } })
          }}
          placeholder={placeholderOf(setting.placeholder, values, settings)}
          onChange={(value) => onEdits(editValue(view, edits, name, hidden ? value ?? blank : value))} />
      </div>
    )
  }
  const addressField = address && (
    <AddressField key="base_url" known={ADDRESSES[channel.id]} required={address.required} value={connection.base_url}
      placeholder={placeholderOf(address.placeholder, values, settings)} error={found.base_url && t(`issue.${found.base_url}`)}
      onChange={(base_url) => onEdits(editConnection(view, edits, { base_url }))} />
  )
  /** Settings of the gateway itself for this type of channel. */
  const hosted = <>
    {channel.id === "openai" && <SelectField label={t("connect.openai_api")} value={connection.openai_api}
      options={(["both", "chat", "responses"] as const).map((value) => ({ value, label: t(`connect.openai_api_${value}`) }))}
      onChange={(value) => onEdits(editConnection(view, edits, { openai_api: value as typeof connection.openai_api }))} />}
    {channel.capabilities.services && <SelectField label={t("connect.services")} hint={connection.services === "full" ? t("connect.servicesFull") : undefined}
      value={connection.services} options={(["off", "read", "full"] as const).map((value) => ({ value, label: t(`connect.services_${value}`) }))}
      onChange={(value) => onEdits(editConnection(view, edits, { services: value as typeof connection.services }))} />}
    {channel.capabilities.websocket && <Toggle label={t("connect.websocket")} checked={connection.websocket}
      onChange={(websocket) => onEdits(editConnection(view, edits, { websocket }))} />}
  </>
  const hasHosted = channel.id === "openai" || channel.capabilities.websocket || channel.capabilities.services

  const group = (name: Group) => {
    const items = settings.filter((setting) => setting.group === name)
    const withHosted = name === "requests" && hasHosted
    if (!items.length && !withHosted && !(name === "connection" && addressField)) return null
    const small = items.filter((setting) => !isWide(setting) && setting.shape !== "switch")
    const beforeAddress = small.filter((setting) => rankOf(channel, setting.name) < rankOf(channel, "base_url"))
    const body = (
      <div className="form-grid settings">
        {name === "connection" ? <>
          {beforeAddress.map(field)}
          {addressField}
          {small.filter((setting) => !beforeAddress.includes(setting)).map(field)}
        </> : small.map(field)}
        {withHosted && hosted}
        {items.filter((setting) => setting.shape === "switch").map(field)}
        {items.filter(isWide).map(field)}
      </div>
    )
    if (!FOLDED.includes(name)) return <div key={name} className="settings-group">{name !== "connection" && <h3>{t(`group.${name}`)}</h3>}{body}</div>
    const set = items.filter((setting) => masked.includes(setting.name) || values[setting.name] !== undefined).length
    return (
      <Fold key={name} title={t(`group.${name}`)} note={set ? t("connect.set", { count: set }) : ""}
        forced={items.some((setting) => found[setting.name])}>{body}</Fold>
    )
  }

  return (
    <div className="connection" key={replaced}>
      {GROUPS.map(group)}
      {raw && <JsonField label={t("connect.raw")} hint={t("connect.rawHint")} value={Object.fromEntries(Object.entries(values).filter(([name]) => !masked.includes(name)))}
        onApply={(next) => {
          const removed = Object.keys(values).filter((name) => !(name in next) && !masked.includes(name)).map((name) => [name, undefined] as const)
          onEdits([...Object.entries(next), ...removed].reduce((all, [name, value]) => editValue(view, all, name, value), edits))
          setReplaced(replaced + 1)
        }} />}
    </div>
  )
}

const OTHER = "other"

/** Vendors with several regions get a choice. An empty value means the vendor's own address. */
function AddressField({ known, value, onChange, ...props }: {
  known?: string[]
  value: string
  onChange: (value: string) => void
  required: boolean
  placeholder?: string
  error?: string
}) {
  const { t } = useTranslation()
  const [other, setOther] = useState(false)
  const typed = !known || other || (value !== "" && !known.includes(value))
  return (
    <>
      {known && <SelectField label={t("setting.base_url")} value={typed ? OTHER : value || known[0]!}
        options={[...known.map((url) => ({ value: url, label: new URL(url).host })), { value: OTHER, label: t("connect.otherAddress") }]}
        onChange={(next) => {
          setOther(next === OTHER)
          if (next !== OTHER) onChange(next === known[0] ? "" : next)
        }} />}
      {typed && <TextField code type="url" label={t(known ? "connect.otherAddress" : "setting.base_url")} hint={props.required ? t("settingHint.base_urlRequired") : undefined}
        value={value} onChange={onChange} {...props} />}
    </>
  )
}

function Fold({ title, note, forced, children }: { title: string; note: string; forced: boolean; children: ReactNode }) {
  const [open, setOpen] = useState(false)
  return (
    <details className="fold" open={open || forced} onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary><span>{title}</span> {note && <small>{note}</small>}</summary>
      {children}
    </details>
  )
}
