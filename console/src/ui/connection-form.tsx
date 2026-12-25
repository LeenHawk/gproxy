import { ChevronRight } from "lucide-react"
import { useMemo, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import type { Channel, ProfileView } from "@/api/types"
import { advanced } from "@/lib/advanced"
import { equal } from "@/lib/document"
import { ALL_SETTINGS, applyEdits, editConnection, editUnparsed, editValue, keepValue, keptSecrets, type Edits } from "@/lib/profiles"
import { ADDRESSES, FOLDED, issues, placeholderOf, rankOf, settingsOf, type Group, type Setting, type Values } from "@/lib/settings"
import { useStore } from "@/lib/store"
import { declaresSocket } from "@/lib/upstream"
import { JsonField } from "./advanced"
import { SelectField, TextField, Toggle } from "./controls"
import { FormSection } from "./provider-parts"
import { isWide, SettingField } from "./setting-field"

interface Props {
  channel: Channel
  view: ProfileView | null
  edits: Edits
  onEdits: (edits: Edits) => void
  /** Show what is wrong, from the first attempt to save on. */
  checked: boolean
  /** Folds everything but the connection itself, for a provider that is being added. */
  compact?: boolean
  /** Follows the connection. */
  children?: ReactNode
  /** Folded above the other settings. */
  network?: ReactNode
}

/** All settings of one type of channel. The caller remounts it to drop edits. */
export function ConnectionForm({ channel, view, edits, onEdits, checked, compact, children, network }: Props) {
  const { t } = useTranslation()
  const raw = useStore(advanced)
  /** Counts changes from the JSON of all settings, as controls with rows of their own have to start over. */
  const [replaced, setReplaced] = useState<Record<string, number>>({})
  const connection = applyEdits(view, edits)
  const { values, unparsed } = connection
  /** Fields would change under a text that replaces them once it can be read. */
  const locked = ALL_SETTINGS in unparsed
  const listsFallback = values.fallback_mode === "models" || values.fallback_models !== undefined
  const settings = useMemo(() => settingsOf(channel).filter((setting) => setting.name !== "fallback_models" || listsFallback)
    .sort((a, b) => rankOf(channel, a.name) - rankOf(channel, b.name)), [channel, listsFallback])
  /** The routing page of a provider declares what its upstream accepts. A new provider has no such page yet. */
  const shown = compact ? settings : settings.filter((setting) => setting.name !== "dialects")
  const masked = keptSecrets(view, edits)
  const found = checked ? issues(channel, connection, masked) : {}
  const address = channel.configKeys.find((key) => key.name === "base_url")
  /** Declaring the socket format is what turns sockets on, so there is no separate switch. */
  const declared = settings.some((setting) => setting.name === "dialects")
  const edit = (all: Edits, name: string, value: unknown) => {
    const next = editValue(view, all, name, value)
    return name === "dialects" ? editConnection(view, next, { websocket: declaresSocket(value) }) : next
  }

  const field = (setting: Setting, texts?: { label: string; hint: string }) => {
    const { name } = setting
    const hidden = view?.redacted.includes(name)
    const json = setting.shape === "json"
    const blank = setting.shape === "headers" ? {} : ""
    const stored = !hidden ? undefined : masked.includes(name) ? "keep" : name in values ? "replace" : "remove"
    return (
      <fieldset key={`${name}-${replaced[name] ?? 0}`} disabled={locked}>
        <SettingField {...texts} setting={setting} value={values[name]} issue={found[name]} stored={stored} unparsed={unparsed[name]}
          onStored={(next) => {
            const kept = keepValue(edits, name)
            if (next === "keep") return onEdits(kept)
            const changed = { ...kept, values: { ...kept.values, [name]: next === "replace" ? blank : undefined } }
            onEdits(next === "replace" && json ? editUnparsed(changed, name, "") : changed)
          }}
          onUnparsed={(text) => onEdits(editUnparsed(edits, name, text))}
          placeholder={placeholderOf(setting.placeholder, values, settings)}
          onChange={(value) => onEdits(editUnparsed(edit(edits, name, hidden ? value ?? blank : value), name))} />
      </fieldset>
    )
  }
  /** Leaving out a masked setting keeps it. Only its own control removes it. */
  const replaceAll = (next: Values) => {
    const changed = [...new Set([...Object.keys(values), ...Object.keys(next)])].filter((name) => !equal(values[name], next[name]))
    onEdits(changed.reduce((all, name) => (!(name in next) && view?.redacted.includes(name) ? keepValue(all, name)
      : editUnparsed(edit(all, name, next[name]), name)), editUnparsed(edits, ALL_SETTINGS)))
    setReplaced({ ...replaced, ...Object.fromEntries(changed.map((name) => [name, (replaced[name] ?? 0) + 1])) })
  }
  /** Stored for this channel, though it has no such setting. */
  const undeclared = (view?.redacted ?? []).filter((name) => !channel.configKeys.some((key) => key.name === name))
  const addressField = address && (
    <AddressField key="base_url" known={ADDRESSES[channel.id]} required={address.required} value={connection.base_url}
      placeholder={placeholderOf(address.placeholder, values, settings)} error={found.base_url && t(`issue.${found.base_url}`)}
      onChange={(base_url) => onEdits(editConnection(view, edits, { base_url }))} />
  )
  /** Settings of the gateway itself for this type of channel. */
  const hosted = channel.capabilities.services && (
    <SelectField label={t("connect.services")} hint={connection.services === "full" ? t("connect.servicesFull") : undefined}
      value={connection.services} options={(["off", "read", "full"] as const).map((value) => ({ value, label: t(`connect.services_${value}`) }))}
      onChange={(value) => onEdits(editConnection(view, edits, { services: value as typeof connection.services }))} />
  )
  const websocket = compact && !declared && channel.capabilities.websocket && <Toggle label={t("connect.websocket")} checked={connection.websocket}
    onChange={(websocket) => onEdits(editConnection(view, edits, { websocket }))} />
  const hasHosted = websocket || hosted

  const membersOf = (name: Group) => shown.filter((setting) => setting.group === name)
  /** Fields in columns, then switches, then what needs the whole width. */
  const body = (name: Group) => {
    const items = membersOf(name)
    const small = items.filter((setting) => !isWide(setting) && setting.shape !== "switch")
    const switches = items.filter((setting) => setting.shape === "switch")
    const beforeAddress = small.filter((setting) => rankOf(channel, setting.name) < rankOf(channel, "base_url"))
    const requests = name === "requests"
    return (
      <div className="provider-settings">
        <div>
          {name === "connection" ? <>
            {beforeAddress.map((setting) => field(setting))}
            {addressField}
            {channel.id === "openai" && (connection.generic || connection.token_url || (raw && !view)) && (
              <TextField code type="url" label={t("provider.tokenUrl")} value={connection.token_url}
                error={found.token_url && t(`issue.${found.token_url}`)}
                onChange={token_url => onEdits(editConnection(view, edits, { token_url }))} />
            )}
            {small.filter((setting) => !beforeAddress.includes(setting)).map((setting) => field(setting))}
          </> : small.map((setting) => field(setting))}
          {requests && hosted}
        </div>
        <div>
          {requests && websocket}
          {switches.map((setting) => field(setting))}
        </div>
        <div>{items.filter(isWide).map((setting) => field(setting))}</div>
      </div>
    )
  }
  const open = (name: "connection" | "requests") => {
    const empty = !membersOf(name).length && !(name === "requests" ? hasHosted : addressField)
    return !empty && <FormSection title={t(`group.${name}`)}>{body(name)}</FormSection>
  }
  const foldable: Group[] = compact ? ["requests", ...FOLDED] : FOLDED
  const folds = foldable.filter((name) => membersOf(name).length > 0 || (name === "requests" && hasHosted))

  return (
    <>
      {open("connection")}
      {!compact && open("requests")}
      {children}
      {(network || folds.length > 0 || undeclared.length > 0 || raw || locked) && (
        <FormSection title={t("connect.more")}>
          {network && <Fold title={t("configuration.network")} note="" forced={false}>{network}</Fold>}
          {folds.map((name) => {
            const items = membersOf(name)
            const set = items.filter((setting) => masked.includes(setting.name) || values[setting.name] !== undefined).length
            return (
              <Fold key={name} title={t(`group.${name}`)} note={set ? t("connect.set", { count: set }) : ""}
                forced={items.some((setting) => found[setting.name])}>{body(name)}</Fold>
            )
          })}
          {undeclared.length > 0 && <div className="grid gap-4 pt-4 first:pt-0">
            {undeclared.map((name) => field({ name, shape: "json", group: "connection", required: false, description: "", placeholder: null },
              { label: name, hint: t("connect.undeclared") }))}
          </div>}
          {(raw || locked) && <div className="pt-4 first:pt-0">
            <JsonField object label={t("connect.raw")} hint={t(locked ? "connect.rawLocked" : "connect.rawHint")} error={found[ALL_SETTINGS] && t("issue.json")}
              value={values} unparsed={unparsed[ALL_SETTINGS]} onChange={(next) => replaceAll(next as Values)}
              onUnparsed={(text) => onEdits(editUnparsed(edits, ALL_SETTINGS, text))} />
          </div>}
        </FormSection>
      )}
    </>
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

/** The body stays mounted while it is folded, so half-typed rows are kept. */
function Fold({ title, note, forced, children }: { title: string; note: string; forced: boolean; children: ReactNode }) {
  const [open, setOpen] = useState(false)
  return (
    <details className="group border-b border-border first:-mt-2 last:border-b-0" open={open || forced} onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary className="flex min-h-(--row) cursor-pointer list-none items-center gap-2 rounded-md py-2 hover:text-foreground [&::-webkit-details-marker]:hidden">
        <ChevronRight size={16} aria-hidden className="shrink-0 text-muted-foreground transition-transform group-open:rotate-90" />
        <span className="min-w-0 font-medium [overflow-wrap:anywhere]">{title}</span>
        {note && <small className="ml-auto text-muted-foreground">{note}</small>}
      </summary>
      <div className="pt-2 pb-6 pl-6">{children}</div>
    </details>
  )
}
