import { useTranslation } from "react-i18next"
import type { Change, Path } from "@/lib/document"

export const pathText = (path: Path) => path.join(" / ")

export function ValueText({ value }: { value: unknown }) {
  const { t } = useTranslation()
  if (value === undefined) return <span className="faint">{t("changes.absent")}</span>
  if (typeof value === "string") return <code>{value || '""'}</code>
  if (typeof value !== "object" || value === null) return <code>{JSON.stringify(value)}</code>
  return <pre>{JSON.stringify(value, null, 2)}</pre>
}

/** Before and after for every changed place of the document. */
export function ChangeList({ changes }: { changes: Change[] }) {
  const { t } = useTranslation()
  const kind = (change: Change) =>
    change.reordered ? "reordered" : change.before === undefined ? "added" : change.after === undefined ? "removed" : "changed"
  return (
    <ul className="changes">
      {changes.map((change) => (
        <li key={pathText(change.path) + String(change.reordered)} className={kind(change)}>
          <h3>{pathText(change.path)} <small>{t(`changes.${kind(change)}`)}</small></h3>
          <div>
            {change.before !== undefined && <del aria-label={t("changes.before")}><ValueText value={change.before} /></del>}
            {change.after !== undefined && <ins aria-label={t("changes.after")}><ValueText value={change.after} /></ins>}
          </div>
        </li>
      ))}
    </ul>
  )
}
