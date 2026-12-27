import { Pencil, Plus, Trash2 } from "lucide-react"
import { useRef, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import type { JsonValue } from "@/api/types"
import { advanced } from "@/lib/advanced"
import { useFormat } from "@/lib/format"
import { spoken, useLabel } from "@/lib/label"
import { useStore } from "@/lib/store"
import { Actions, Button, Field, IconButton, SelectField, TextField, type MenuItem, type Option } from "@/ui/controls"
import { Confirm, Dialog, useSubmit } from "@/ui/dialog"
import { FieldSet, focusProblem, ListEntries } from "@/ui/entries"
import { Pager, usePaging } from "@/ui/pager"
import { SearchableSelect } from "@/ui/searchable-select"
import { Status } from "@/ui/status"
import { fromNanos, METRICS, toNanos, valueKind, type ValueKind } from "./model"
import { useText } from "./text"
import { ErrorText } from "@/ui/states"

export function useMetric() {
  const { word } = useText()
  const label = useLabel()
  return (metric: string) => word(`metric_${metric}`, label(`metric.${metric}`, spoken(metric)))
}

/** Ordered selections, including IDs entered by hand. */
export function Picks({ label, hint, error, value, options, onChange, free, fromFree }: {
  label: string
  hint?: string
  error?: string
  value: string[]
  options: Option[]
  onChange: (value: string[]) => void
  /** What to type for values the list does not have. */
  free?: string
  fromFree?: (text: string) => string
}) {
  return (
    <Field label={label} hint={hint} error={error}>
      {field => <SearchableSelect {...field} multiple label={label} options={options} value={value}
        onChange={onChange} free={free} fromFree={fromFree} />}
    </Field>
  )
}

const UNITS = [86_400, 3600, 60, 1] as const
const unitOf = (seconds: number) => UNITS.find((unit) => seconds % unit === 0) ?? 1

export function useSpan() {
  const { say } = useText()
  const format = useFormat()
  return (seconds: number) => {
    const unit = unitOf(seconds)
    return say("span", { count: format.number(seconds / unit), unit: say(`unit_${unit}`) })
  }
}

export function DurationField({ label, hint, value, onChange }: { label: string; hint?: string; value: number; onChange: (seconds: number) => void }) {
  const { say } = useText()
  const [unit, setUnit] = useState<number>(() => unitOf(value))
  const [count, setCount] = useState<number | null>(value / unit)
  const change = (nextCount: number | null, nextUnit: number) => {
    setCount(nextCount)
    setUnit(nextUnit)
    if (nextCount) onChange(nextCount * nextUnit)
  }
  return (
    <Field label={label} hint={hint}>
      {(field) => <div className="policy-joined">
        <input {...field} type="number" inputMode="numeric" required min={1} max={Math.floor(4_294_967_295 / unit)} step={1} value={count ?? ""}
          onChange={(event) => change(event.target.value === "" ? null : Number(event.target.value), unit)} />
        <select aria-label={say("unit_of", { label })} value={unit} onChange={(event) => change(count, Number(event.target.value))}>
          {[...UNITS].reverse().map((option) => <option key={option} value={option}>{say(`unit_${option}`)}</option>)}
        </select>
      </div>}
    </Field>
  )
}

/** Main units of a currency on screen, exact billionths in the document. */
export function AmountField({ label, hint, currency, value, onChange, optional }: {
  label: string
  hint?: string
  currency: string
  value: number | null
  onChange: (nanos: number | null) => void
  optional?: boolean
}) {
  const { say } = useText()
  const [text, setText] = useState(value === null ? "" : fromNanos(value))
  const wrong = text.trim() !== "" && toNanos(text) === null
  return (
    <Field label={label} hint={hint} error={wrong ? say("amount_wrong") : undefined}>
      {(field) => <div className="policy-joined">
        <input {...field} inputMode="decimal" autoComplete="off" required={!optional} value={text} data-unfinished={wrong || undefined}
          onChange={(event) => {
            setText(event.target.value)
            onChange(toNanos(event.target.value))
          }} />
        <span>{currency || "–"}</span>
      </div>}
    </Field>
  )
}

export function CurrencyField({ value, known, hint, onChange }: { value: string; known: string[]; hint?: string; onChange: (value: string) => void }) {
  const { say } = useText()
  return <TextField code required label={say("currency")} hint={hint ?? say("currency_hint")} suggestions={[...new Set([...known, "USD", "EUR", "CNY"])]} value={value} onChange={onChange} />
}

export function MetricField({ label, value, onChange }: { label: string; value: string; onChange: (value: string) => void }) {
  const metric = useMetric()
  const names = METRICS.includes(value) ? METRICS : [...METRICS, value]
  return <SelectField label={label} value={value} onChange={onChange} options={names.map((name) => ({ value: name, label: metric(name) }))} />
}

const pad = (value: number) => String(value).padStart(2, "0")
function localInput(ms: number): string {
  const at = new Date(ms)
  return `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}T${pad(at.getHours())}:${pad(at.getMinutes())}`
}

export function TimeField({ label, hint, error, value, onChange }: { label: string; hint?: string; error?: string; value: number; onChange: (ms: number) => void }) {
  const [text, setText] = useState(() => localInput(value))
  return <TextField type="datetime-local" required label={label} hint={hint} error={error} value={text} onChange={(next) => {
    setText(next)
    const ms = new Date(next).getTime()
    if (!Number.isNaN(ms)) onChange(ms)
  }} />
}

const EMPTY: Record<Exclude<ValueKind, "other">, JsonValue> = { text: "", number: 0, boolean: true, null: null, list: [] }

/** A value of a JSON field without writing JSON. Nested values are shown and kept. */
export function ValueField({ label, value, onChange, kinds = ["text", "number", "boolean", "null", "list"] }: {
  label: string
  value: JsonValue
  onChange: (value: JsonValue) => void
  kinds?: Exclude<ValueKind, "other">[]
}) {
  const { say } = useText()
  const kind = valueKind(value)
  const [number, setNumber] = useState(kind === "number" ? String(value) : "0")
  const shown: ValueKind[] = kind === "other" || !kinds.includes(kind) ? [...kinds, kind] : kinds
  return (
    <div className="policy-value">
      <SelectField label={say("value_kind", { label })} value={kind} options={shown.map((item) => ({ value: item, label: say(`value_${item}`) }))}
        onChange={(next) => {
          if (next === "other" || next === kind) return
          setNumber("0")
          onChange(EMPTY[next as Exclude<ValueKind, "other">])
        }} />
      {kind === "text" && <TextField code label={label} value={value as string} onChange={onChange} />}
      {kind === "number" && <TextField type="number" step="any" required label={label} value={number} onChange={(text) => {
        setNumber(text)
        if (text && Number.isFinite(Number(text))) onChange(Number(text))
      }} />}
      {kind === "boolean" && <SelectField label={label} value={String(value)} onChange={(next) => onChange(next === "true")}
        options={[{ value: "true", label: say("true") }, { value: "false", label: say("false") }]} />}
      {kind === "list" && <FieldSet label={label}><ListEntries label={label} value={value as string[]} onChange={(next) => onChange(next ?? [])} /></FieldSet>}
      {kind === "other" && <div className="field"><span className="label">{label}</span><Outline value={value} /><p className="hint">{say("value_kept")}</p></div>}
    </div>
  )
}

function Outline({ value }: { value: JsonValue }) {
  const { say } = useText()
  if (typeof value !== "object" || value === null) return <ValueText value={value} />
  return (
    <ul className="policy-outline">
      {Object.entries(value).map(([name, item]) => (
        <li key={name}><b>{Array.isArray(value) ? say("item", { number: Number(name) + 1 }) : name}</b> <Outline value={item} /></li>
      ))}
    </ul>
  )
}

export function ValueText({ value }: { value: JsonValue }) {
  const { say } = useText()
  switch (valueKind(value)) {
    case "text": return value === "" ? <>{say("value_blank")}</> : <code>{value as string}</code>
    case "null": return <>{say("value_null")}</>
    case "boolean": return <>{say(value ? "true" : "false")}</>
    case "list": return <code>{(value as string[]).join(", ") || "–"}</code>
    case "other": return JSON.stringify(value).length > 100 ? <>{say("value_other")}</> : <code>{JSON.stringify(value)}</code>
    default: return <code>{String(value)}</code>
  }
}

/** Parts of a rule that these forms do not edit. */
export function Kept({ items }: { items: ReactNode[] }) {
  const { say } = useText()
  if (!items.length) return null
  return (
    <div className="policy-kept">
      <h3>{say("kept")}</h3>
      <ul>{items.map((item, index) => <li key={index}>{item}</li>)}</ul>
    </div>
  )
}

export function Notice({ tone = "caution", children }: { tone?: "caution" | "fault" | "idle"; children: ReactNode }) {
  return <p className="policy-notice"><Status tone={tone}>{children}</Status></p>
}

/** The dialog of every form here. `problem` keeps it open and explains why. */
export function Form({ title, action, onClose, onSave, back, problem, children }: {
  title: string
  /** What the main button says, instead of saving. */
  action?: string
  /** To the step before this one. */
  back?: () => void
  onClose: () => void
  onSave: () => void
  problem?: string
  children: ReactNode
}) {
  const { t } = useTranslation()
  const { say } = useText()
  const [tried, setTried] = useState(false)
  const body = useRef<HTMLDivElement>(null)
  const { busy, error, submit: save } = useSubmit(onSave, onClose)
  const submit = () => {
    if (problem || body.current?.querySelector("[aria-invalid]")) {
      setTried(true)
      focusProblem(body.current)
      return
    }
    save()
  }
  return (
    <Dialog wide title={title} onClose={onClose} onSubmit={submit} footer={<>
      {back && <Button className="mr-auto" onClick={back}>{say("back")}</Button>}
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{action ?? say("save")}</Button>
    </>}>
      <div ref={body} className="policy-form">
        {children}
        {tried && problem && <p className="error-text" role="alert" tabIndex={-1} data-invalid><Status tone="fault">{problem}</Status></p>}
        <ErrorText error={error} />
      </div>
    </Dialog>
  )
}

/** The ID is part of counters and records, so it is chosen once. */
export function IdField({ value, onChange, taken, isNew, pattern, hint }: {
  value: string
  onChange: (value: string) => void
  taken: boolean
  isNew: boolean
  pattern?: string
  hint?: string
}) {
  const { say } = useText()
  return <TextField code required label={say("id")} hint={isNew ? hint ?? say("id_hint") : say("id_fixed")} readOnly={!isNew} pattern={pattern} title={pattern && say("id_letters")}
    value={value} onChange={onChange} error={isNew && taken ? say("id_taken") : undefined} />
}

export interface Row {
  id: string
  title: ReactNode
  /** Stands in for the title and what follows it. */
  line?: ReactNode
  details?: ReactNode[]
  /** Problems the operator should know about. */
  notes?: ReactNode[]
  disabled?: boolean
  /** Another party maintains this rule. */
  managedBy?: string
  /** Left out if this console does not understand the rule. */
  edit?: () => void
  items: MenuItem[]
  remove?: { body: string; run: () => void; blocked?: string }
}

/** `numbered` lists are evaluated from the top. */
export function Rows({ label, rows, numbered }: { label: string; rows: Row[]; numbered?: boolean }) {
  const { t } = useTranslation()
  const { say } = useText()
  const raw = useStore(advanced)
  const [removing, setRemoving] = useState<Row | null>(null)
  const paging = usePaging(rows.length)
  const List = numbered ? "ol" : "ul"
  return (
    <>
      <List className="policy-rows" aria-label={label}>
        {rows.slice(paging.start, paging.end).map((row, index) => (
          <li key={row.id} data-disabled={row.disabled || undefined}>
            {numbered && <span className="policy-place" aria-hidden>{paging.start + index + 1}</span>}
            {row.line ?? <div className="policy-row">
              <h3>{row.title}{row.disabled && <em className="edited">{say("disabled")}</em>}</h3>
              {row.details?.map((detail, i) => <p key={i}>{detail}</p>)}
              {row.managedBy && <p>{say("managed", { organization: row.managedBy })}</p>}
              {row.notes?.map((note, i) => <Notice key={i}>{note}</Notice>)}
              {raw && row.title !== row.id && <small className="code">{row.id}</small>}
            </div>}
            <div className="policy-actions">
              {row.edit && <IconButton icon={Pencil} label={say("edit_item", { id: row.id })} onClick={row.edit} />}
              {(row.items.length > 0 || row.remove) && <Actions label={say("more_item", { id: row.id })}
                items={[...row.items, ...(row.remove ? [{ icon: Trash2, label: say("delete"), danger: true, onSelect: () => setRemoving(row) }] : [])]} />}
            </div>
          </li>
        ))}
      </List>
      <Pager paging={paging} label={label} />
      {removing?.remove && (removing.remove.blocked
        ? <Dialog title={say("delete_title", { id: removing.id })} onClose={() => setRemoving(null)}
            footer={<Button onClick={() => setRemoving(null)}>{t("action.close")}</Button>}><p>{removing.remove.blocked}</p></Dialog>
        : <Confirm danger title={say("delete_title", { id: removing.id })} action={say("delete")} onClose={() => setRemoving(null)}
            run={() => Promise.resolve(removing.remove?.run())}>
            <p>{removing.remove.body}</p>
          </Confirm>)}
    </>
  )
}

export function AddButton({ children, disabled, onClick }: { children: ReactNode; disabled?: boolean; onClick: () => void }) {
  return <Button disabled={disabled} onClick={onClick}><Plus size={14} aria-hidden />{children}</Button>
}
