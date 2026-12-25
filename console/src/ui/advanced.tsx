import { useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { advanced } from "@/lib/advanced"
import { equal } from "@/lib/document"
import { useStore } from "@/lib/store"
import { Field, Toggle } from "./controls"

export function AdvancedToggle() {
  const { t } = useTranslation()
  return <Toggle label={t("advanced.mode")} checked={useStore(advanced)} onChange={advanced.set} />
}

type Read = { value: unknown } | { reason: string }

function read(text: string, object?: boolean): Read {
  try {
    const value: unknown = JSON.parse(text)
    if (object && (typeof value !== "object" || value === null || Array.isArray(value))) return { reason: "{ … }" }
    return { value }
  } catch (reason) {
    return { reason: (reason as Error).message }
  }
}

/** Every keystroke is passed on, either as a value or as text that cannot be read yet. */
export function JsonField({ label, hint, error, value, unparsed, object, optional, onChange, onUnparsed }: {
  label: string
  hint?: ReactNode
  error?: string
  value: unknown
  unparsed?: string
  /** Accepts nothing but an object. */
  object?: boolean
  /** An empty field means that there is no value. */
  optional?: boolean
  onChange: (value: unknown) => void
  onUnparsed: (text: string) => void
}) {
  const { t } = useTranslation()
  /** Keeps the layout of what was typed for as long as it says the same. */
  const [typed, setTyped] = useState<{ text: string; value: unknown }>()
  const text = unparsed ?? (typed && equal(typed.value, value) ? typed.text : value === undefined ? "" : JSON.stringify(value, null, 2))
  const change = (next: string) => {
    const result: Read = optional && !next.trim() ? { value: undefined } : read(next, object)
    if ("reason" in result) return onUnparsed(next)
    setTyped({ text: next, value: result.value })
    onChange(result.value)
  }
  const problem = unparsed?.trim() ? read(unparsed, object) : undefined
  return (
    <Field label={label} hint={hint} error={problem && "reason" in problem ? t("document.syntax", { reason: problem.reason }) : error}>
      {(field) => <textarea {...field} className="code" rows={Math.min(18, Math.max(3, text.split("\n").length + 1))}
        spellCheck={false} autoCapitalize="none" autoComplete="off" value={text} onChange={(event) => change(event.target.value)} />}
    </Field>
  )
}
