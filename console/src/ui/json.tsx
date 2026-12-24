import { useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { Button } from "./controls"

const LONG_TEXT = 2000
const MANY = 100

/** A JSON value as a tree. Closed branches are not rendered. */
export function JsonTree({ value, name, depth = 0 }: { value: unknown; name?: string; depth?: number }) {
  const label: ReactNode = name === undefined ? null : <span className="json-key">{name}: </span>
  if (typeof value !== "object" || value === null) return <div className="json-leaf">{label}<Scalar value={value} /></div>
  const entries = Object.entries(value)
  const size = Array.isArray(value) ? `[${entries.length}]` : `{${entries.length}}`
  if (!entries.length) return <div className="json-leaf">{label}{size}</div>
  return <Branch label={<>{label}<span className="json-size">{size}</span></>} entries={entries} depth={depth} />
}

function Branch({ label, entries, depth }: { label: ReactNode; entries: [string, unknown][]; depth: number }) {
  const { t } = useTranslation()
  const [open, setOpen] = useState(depth < 3)
  const [shown, setShown] = useState(MANY)
  return (
    <details className="json" open={open} onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>{label}</summary>
      {open && entries.slice(0, shown).map(([key, item]) => <JsonTree key={key} name={key} value={item} depth={depth + 1} />)}
      {open && shown < entries.length && (
        <Button variant="quiet" onClick={() => setShown(shown + MANY)}>{t("table.more")}</Button>
      )}
    </details>
  )
}

function Scalar({ value }: { value: unknown }) {
  if (typeof value === "string") return <LongText text={value} />
  return <span className="json-scalar">{String(value)}</span>
}

export function LongText({ text }: { text: string }) {
  const { t } = useTranslation()
  const [all, setAll] = useState(text.length <= LONG_TEXT)
  return (
    <span className="json-text">
      {all ? text : text.slice(0, LONG_TEXT)}
      {!all && <Button variant="quiet" onClick={() => setAll(true)}>{t("body.showAll", { count: text.length - LONG_TEXT })}</Button>}
    </span>
  )
}
