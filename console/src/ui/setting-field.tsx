import { useTranslation } from "react-i18next"
import { spoken, useLabel } from "@/lib/label"
import type { Issue, Setting } from "@/lib/settings"
import { JsonField } from "./advanced"
import { Button, NumberField, SelectField, TextField, Toggle, Field } from "./controls"
import { SearchableSelect } from "./searchable-select"
import { FieldSet, ListEntries, PairEntries, SecretField } from "./entries"
import { ModelRouting, RoutingEntries, type Routing } from "./routing"

/** Shapes that need the whole width. */
export const isWide = ({ shape }: Setting) => ["long", "list", "pairs", "headers", "routing", "modelRouting", "json"].includes(shape)

/** The control for one channel setting. Undefined means that the vendor's default applies. */
export function SettingField({ setting, value, onChange, unparsed, onUnparsed, issue, stored, onStored, placeholder, ...texts }: {
  setting: Setting
  /** Replaces the name of the setting. */
  label?: string
  hint?: string
  value: unknown
  onChange: (value: unknown) => void
  /** Typed JSON that cannot be read yet. */
  unparsed?: string
  /** Needed for settings of the shape `json`. */
  onUnparsed?: (text: string) => void
  issue?: Issue
  /** A value exists that the gateway does not show, and what happens to it. */
  stored?: "keep" | "replace" | "remove"
  onStored: (next: "keep" | "replace" | "remove") => void
  placeholder?: string
}) {
  const { t } = useTranslation()
  const text = useLabel()
  const { name, shape, required, initial, options = [] } = setting
  const known = text(`setting.${name}`, "")
  const label = texts.label ?? (known || spoken(name))
  const hint = texts.hint ?? (text(`settingHint.${name}`, "") || (known ? undefined : <span lang="en">{setting.description}</span>))
  const error = issue && t(`issue.${issue}`)
  const option = (item: string) => text(`option.${name}_${item}`, item)

  if (stored === "keep" || stored === "remove") {
    return (
      <FieldSet label={label} hint={hint}>
        <div className="stored">
          <span>{t(stored === "keep" ? "secret.stored" : "secret.removed")}</span>
          <Button onClick={() => onStored("replace")}>{t("secret.replace")}</Button>
          <Button variant="quiet" onClick={() => onStored(stored === "keep" ? "remove" : "keep")}>{t(stored === "keep" ? "secret.remove" : "secret.keep")}</Button>
        </div>
      </FieldSet>
    )
  }
  const keep = stored === "replace" && <Button variant="quiet" className="add" onClick={() => onStored("keep")}>{t("secret.keep")}</Button>
  const optional = (next: string) => onChange(next === "" ? undefined : next)
  const common = { label, hint, error }
  switch (shape) {
    case "switch": {
      const usual = initial === true
      return <Toggle label={label} hint={typeof hint === "string" ? hint : setting.description} checked={value === undefined ? usual : value === true}
        onChange={(checked) => onChange(checked === usual ? undefined : checked)} />
    }
    case "choice": {
      const usual = typeof initial === "string" ? t("connect.defaultIs", { value: option(initial) }) : t("connect.default")
      const current = typeof value === "string" ? value : ""
      const all = current && !options.includes(current) ? [...options, current] : options
      return <SelectField label={label} hint={hint} value={current} onChange={optional}
        options={[{ value: "", label: usual }, ...all.map((item) => ({ value: item, label: option(item) }))]} />
    }
    case "integer":
      return <NumberField {...common} value={typeof value === "number" ? value : null} placeholder={placeholder} onChange={(next) => onChange(next ?? undefined)} />
    case "secret":
      return <div className="stack"><SecretField {...common} value={String(value ?? "")} onChange={optional} />{keep}</div>
    case "long":
      return <Field {...common}>{(field) => <textarea {...field} rows={3} value={String(value ?? "")} onChange={(event) => optional(event.target.value)} />}</Field>
    case "choices":
      return <Field {...common}>{field => <SearchableSelect {...field} multiple label={label}
        value={(value as string[] | undefined) ?? []} onChange={next => onChange(next.length ? next : undefined)}
        options={options.map(item => ({ value: item, label: option(item) }))} />}</Field>
    case "list":
      return <FieldSet {...common}><ListEntries label={label} value={(value as string[] | undefined) ?? []} max={setting.max} onChange={onChange} /></FieldSet>
    case "pairs": case "headers":
      return (
        <FieldSet {...common}>
          <PairEntries label={label} value={(value as Record<string, string> | undefined) ?? {}} onChange={onChange} secret={shape === "headers"}
            names={shape === "headers" ? [t("entries.header"), t("entries.value")] : [text(`pairKey.${name}`, t("entries.name")), text(`pairValue.${name}`, t("entries.value"))]} />
          {keep}
        </FieldSet>
      )
    case "routing":
      return <FieldSet {...common}><RoutingEntries value={(value as Routing | undefined) ?? {}} onChange={onChange} /></FieldSet>
    case "modelRouting":
      return <FieldSet {...common}><ModelRouting value={(value as Record<string, Routing> | undefined) ?? {}} onChange={onChange} /></FieldSet>
    case "json":
      return (
        <div className="stack">
          <JsonField {...common} optional={!stored} value={value} unparsed={unparsed} onChange={onChange} onUnparsed={(next) => onUnparsed?.(next)} />
          {keep}
        </div>
      )
    default:
      return <TextField {...common} code type={shape === "url" ? "url" : "text"} required={required} placeholder={placeholder}
        value={String(value ?? "")} onChange={optional} />
  }
}
