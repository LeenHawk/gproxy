import { Eye, EyeOff, Plus, Trash2 } from "lucide-react"
import { useId, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { Button, Field, IconButton } from "./controls"

interface SecretFieldProps {
  label: string
  hint?: ReactNode
  error?: string
  value: string
  onChange: (value: string) => void
  required?: boolean
  placeholder?: string
  /** Several lines, such as a private key or a Cookie header. */
  long?: boolean
}

/** Hidden while typing, and kept away from password managers. */
export function SecretField({ label, hint, error, value, onChange, required, placeholder, long }: SecretFieldProps) {
  const { t } = useTranslation()
  const [shown, setShown] = useState(false)
  const common = {
    value, required, placeholder, spellCheck: false, autoCapitalize: "none", autoCorrect: "off",
    onChange: (event: { target: { value: string } }) => onChange(event.target.value),
  }
  return (
    <Field label={label} hint={hint} error={error}>
      {(field) => (
        <div className="with-action">
          {long
            ? <textarea {...common} {...field} rows={4} autoComplete="off" className={shown ? "code" : "code concealed"} />
            : <input {...common} {...field} type={shown ? "text" : "password"} autoComplete="new-password" className="code" />}
          <IconButton icon={shown ? EyeOff : Eye} label={t(shown ? "secret.conceal" : "secret.reveal")} aria-pressed={shown} onClick={() => setShown(!shown)} />
        </div>
      )}
    </Field>
  )
}

/** A label for controls that consist of several inputs. */
export function FieldSet({ label, hint, error, children }: { label: string; hint?: ReactNode; error?: string; children: ReactNode }) {
  const id = useId()
  return (
    <fieldset className="field entries" aria-describedby={[hint && `${id}-hint`, error && `${id}-error`].filter(Boolean).join(" ") || undefined}>
      <legend className="label">{label}</legend>
      {hint && <p id={`${id}-hint`} className="hint">{hint}</p>}
      {children}
      {/* Focus lands here after a rejected submit. */}
      {error && <p id={`${id}-error`} className="error" tabIndex={-1} data-invalid>{error}</p>}
    </fieldset>
  )
}

/** Rows stay while they are empty, but only filled ones are passed on. */
export function ListEntries({ label, value, onChange, max }: {
  label: string
  value: string[]
  onChange: (value: string[] | undefined) => void
  max?: number
}) {
  const { t } = useTranslation()
  const [rows, setRows] = useState(value)
  const change = (next: string[]) => {
    setRows(next)
    const filled = next.map((row) => row.trim()).filter(Boolean)
    onChange(filled.length ? filled : undefined)
  }
  return (
    <>
      {rows.map((row, index) => (
        <div key={index} className="entry">
          <input className="code" aria-label={t("entries.item", { label, number: index + 1 })} value={row} spellCheck={false} autoCapitalize="none" autoComplete="off"
            onChange={(event) => change(rows.map((item, i) => (i === index ? event.target.value : item)))} />
          <IconButton icon={Trash2} label={t("entries.remove", { item: row || index + 1 })} onClick={() => change(rows.filter((_, i) => i !== index))} />
        </div>
      ))}
      {rows.length < (max ?? Infinity) && <AddRow label={label} onClick={() => setRows([...rows, ""])} />}
    </>
  )
}

export function PairEntries({ label, value, onChange, names, secret }: {
  label: string
  value: Record<string, string>
  onChange: (value: Record<string, string> | undefined) => void
  /** Of both columns. */
  names: [string, string]
  /** Hides the second column. */
  secret?: boolean
}) {
  const { t } = useTranslation()
  const [rows, setRows] = useState(() => Object.entries(value))
  const change = (next: [string, string][]) => {
    setRows(next)
    const filled = next.map(([key, text]): [string, string] => [key.trim(), text.trim()]).filter(([key]) => key)
    onChange(filled.length ? Object.fromEntries(filled) : undefined)
  }
  const set = (index: number, row: [string, string]) => change(rows.map((item, i) => (i === index ? row : item)))
  return (
    <>
      {rows.map(([key, text], index) => (
        <div key={index} className="entry pair">
          <input className="code" aria-label={`${names[0]} ${index + 1}`} placeholder={names[0]} value={key} spellCheck={false} autoCapitalize="none" autoComplete="off"
            onChange={(event) => set(index, [event.target.value, text])} />
          <input className="code" aria-label={`${names[1]} ${index + 1}`} placeholder={names[1]} value={text} spellCheck={false} autoCapitalize="none"
            type={secret ? "password" : "text"} autoComplete={secret ? "new-password" : "off"}
            onChange={(event) => set(index, [key, event.target.value])} />
          <IconButton icon={Trash2} label={t("entries.remove", { item: key || index + 1 })} onClick={() => change(rows.filter((_, i) => i !== index))} />
        </div>
      ))}
      <AddRow label={label} onClick={() => setRows([...rows, ["", ""]])} />
    </>
  )
}

function AddRow({ label, onClick }: { label: string; onClick: () => void }) {
  const { t } = useTranslation()
  return <Button className="add" aria-label={t("entries.addTo", { label })} onClick={onClick}><Plus size={14} aria-hidden />{t("entries.add")}</Button>
}

/** Any number out of a few. Values this console does not know are kept. */
export function CheckEntries({ value, options, onChange }: {
  value: string[]
  options: { value: string; label: string }[]
  onChange: (value: string[] | undefined) => void
}) {
  const toggle = (option: string, checked: boolean) => {
    const next = checked ? [...value, option] : value.filter((item) => item !== option)
    onChange(next.length ? next : undefined)
  }
  return (
    <div className="checks">
      {options.map((option) => (
        <label key={option.value}>
          <input type="checkbox" checked={value.includes(option.value)} onChange={(event) => toggle(option.value, event.target.checked)} />
          {option.label}
        </label>
      ))}
    </div>
  )
}

/** One out of a few, each with an explanation. */
export function RadioEntries({ label, value, options, onChange }: {
  label: string
  value: string
  options: { value: string; label: string; hint?: string }[]
  onChange: (value: string) => void
}) {
  const name = useId()
  return (
    <fieldset className="field entries">
      <legend className="label">{label}</legend>
      <div className="radios">
        {options.map((option) => (
          <label key={option.value}>
            <input type="radio" name={name} checked={option.value === value} onChange={() => onChange(option.value)} />
            <span>{option.label}{option.hint && <small>{option.hint}</small>}</span>
          </label>
        ))}
      </div>
    </fieldset>
  )
}

/** Moves to the first problem once the messages are on the page. */
export function focusProblem(form: Element | null) {
  requestAnimationFrame(() => form?.querySelector<HTMLElement>("[aria-invalid], [data-invalid]")?.focus())
}
