import { useMemo, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import type { Channel, ProfileView } from "@/api/types"
import { advanced } from "@/lib/advanced"
import { applyEdits, editConnection, editValue, keptSecrets, type Edits } from "@/lib/profiles"
import {
  ADDRESSES, FOLDED, GROUPS, isEssential, issues, placeholderOf, settingsOf, type Group, type Setting,
} from "@/lib/settings"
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
  /** Start with what a new connection needs and fold the rest. */
  brief?: boolean
}

/** All settings of one vendor. The caller remounts it to drop edits. */
export function ConnectionForm({ channel, view, edits, onEdits, checked, brief }: Props) {
  const { t } = useTranslation()
  const raw = useStore(advanced)
  const [replaced, setReplaced] = useState(0)
  const connection = applyEdits(view, edits)
  const { values } = connection
  const listsFallback = values.fallback_mode === "models" || values.fallback_models !== undefined
  const settings = useMemo(() => settingsOf(channel).filter((setting) => setting.name !== "fallback_models" || listsFallback), [channel, listsFallback])
  const masked = keptSecrets(view, edits)
  const found = checked ? issues(channel, connection, masked) : {}
  const address = channel.configKeys.find((key) => key.name === "base_url")
  const essential = (name: string) => !brief || isEssential(channel, name)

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
  const addressField = (
    <TextField code type="url" label={t("setting.base_url")} hint={t(address?.required ? "settingHint.base_urlRequired" : "settingHint.base_url")}
      required={address?.required} value={connection.base_url} placeholder={placeholderOf(address?.placeholder ?? null, values, settings)}
      suggestions={ADDRESSES[channel.id]} error={found.base_url && t(`issue.${found.base_url}`)}
      onChange={(base_url) => onEdits(editConnection(view, edits, { base_url }))} />
  )
  /** Settings of the gateway itself for this kind of channel. */
  const hosted = <>
    {channel.id === "openai" && <SelectField label={t("connect.openai_api")} hint={t("connect.openai_apiHint")} value={connection.openai_api}
      options={(["both", "chat", "responses"] as const).map((value) => ({ value, label: t(`connect.openai_api_${value}`) }))}
      onChange={(value) => onEdits(editConnection(view, edits, { openai_api: value as typeof connection.openai_api }))} />}
    {channel.capabilities.websocket && <Toggle label={t("connect.websocket")} hint={t("connect.websocketHint")} checked={connection.websocket}
      onChange={(websocket) => onEdits(editConnection(view, edits, { websocket }))} />}
    {channel.capabilities.services && <SelectField label={t("connect.services")} hint={t(connection.services === "full" ? "connect.servicesFull" : "connect.servicesHint")}
      value={connection.services} options={(["off", "read", "full"] as const).map((value) => ({ value, label: t(`connect.services_${value}`) }))}
      onChange={(value) => onEdits(editConnection(view, edits, { services: value as typeof connection.services }))} />}
  </>
  const hasHosted = channel.id === "openai" || channel.capabilities.websocket || channel.capabilities.services

  const group = (name: Group) => {
    const items = settings.filter((setting) => setting.group === name && !(brief && essential(setting.name)))
    const withAddress = name === "connection" && !(brief && essential("base_url"))
    const withHosted = name === "requests" && hasHosted
    if (!items.length && !withAddress && !withHosted) return null
    const small = items.filter((setting) => !isWide(setting) && setting.shape !== "switch")
    const switches = items.filter((setting) => setting.shape === "switch")
    const body = (
      <div className="form-grid settings">
        {withAddress && addressField}
        {small.map(field)}
        {withHosted && hosted}
        {switches.map(field)}
        {items.filter(isWide).map(field)}
      </div>
    )
    const set = items.filter((setting) => masked.includes(setting.name) || values[setting.name] !== undefined).length
    if (!FOLDED.includes(name)) return <div key={name} className="settings-group">{name !== "connection" && <h3>{t(`group.${name}`)}</h3>}{body}</div>
    return (
      <Fold key={name} title={t(`group.${name}`)} note={set ? t("connect.set", { count: set }) : t(`groupHint.${name as "quota"}`)}
        forced={items.some((setting) => found[setting.name])}>{body}</Fold>
    )
  }

  const groups = GROUPS.map(group)
  const everything = (
    <JsonField label={t("connect.raw")} hint={t("connect.rawHint")} value={Object.fromEntries(Object.entries(values).filter(([name]) => !masked.includes(name)))}
      onApply={(next) => {
        const removed = Object.keys(values).filter((name) => !(name in next) && !masked.includes(name)).map((name) => [name, undefined] as const)
        onEdits([...Object.entries(next), ...removed].reduce((all, [name, value]) => editValue(view, all, name, value), edits))
        setReplaced(replaced + 1)
      }} />
  )
  const first = settings.filter((setting) => brief && essential(setting.name))
  return (
    <div className="connection" key={replaced}>
      {brief && (first.length > 0 || essential("base_url")) && (
        <div className="form-grid settings">
          {essential("base_url") && addressField}
          {first.filter((setting) => !isWide(setting)).map(field)}
          {first.filter(isWide).map(field)}
        </div>
      )}
      {brief
        ? <Fold title={t("connect.more")} note={t("connect.moreHint")} forced={Object.keys(found).some((name) => !essential(name))}>{groups}{raw && everything}</Fold>
        : <>{groups}{raw && everything}</>}
    </div>
  )
}

function Fold({ title, note, forced, children }: { title: string; note: string; forced: boolean; children: ReactNode }) {
  const [open, setOpen] = useState(false)
  return (
    <details className="fold" open={open || forced} onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary><span>{title}</span> <small>{note}</small></summary>
      {children}
    </details>
  )
}
