import { useState } from "react"

const short = (value: string) => (/\.\d{5}/.test(value) ? String(Number(Number(value).toPrecision(4))) : value)

/** A number of a table that is typed in place. It counts once the field is left. */
export function NumberCell({ label, value, placeholder, parse, onChange, className = "" }: {
  label: string
  value: string
  placeholder?: string
  /** Null if the text is not such a number. */
  parse: (text: string) => number | null
  /** Null without a number. */
  onChange: (value: number | null) => void
  className?: string
}) {
  const [text, setText] = useState<string | null>(null)
  const [focused, setFocused] = useState(false)
  const typed = text?.trim() ?? ""
  const wrong = typed !== "" && parse(typed) === null
  const commit = () => {
    if (text === null || wrong) return
    setText(null)
    if (typed !== value) onChange(typed === "" ? null : parse(typed))
  }
  return <input className={`cell-input ${className}`} inputMode="decimal" autoComplete="off" aria-label={label} aria-invalid={wrong || undefined}
    placeholder={placeholder} title={value.length > 7 ? value : undefined} value={text ?? (focused ? value : short(value))} onChange={(event) => setText(event.target.value)} onFocus={() => setFocused(true)} onBlur={() => {
      setFocused(false)
      commit()
    }}
    onKeyDown={(event) => {
      if (event.nativeEvent.isComposing) return
      if (event.key === "Escape") setText(null)
      if (event.key !== "Enter") return
      event.preventDefault()
      const cell = event.currentTarget.closest("td")
      const line = event.currentTarget.closest(".cell-lines > *")?.nextElementSibling
      const next = line?.querySelector("input") ?? cell?.parentElement?.nextElementSibling?.children[cell.cellIndex]?.querySelector("input")
      event.currentTarget.blur()
      next?.focus()
    }} />
}
