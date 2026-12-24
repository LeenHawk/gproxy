import { advanced } from "@/lib/advanced"
import { spoken, useLabel } from "@/lib/label"
import { useStore } from "@/lib/store"
import { useTranslation } from "react-i18next"
import type { Change, Path } from "@/lib/document"

export const pathText = (path: Path) => path.join(" / ")

export function ValueText({ value }: { value: unknown }) {
  const { t } = useTranslation()
  const raw = useStore(advanced)
  const label = useLabel()
  if (value === undefined || value === null) return <span className="faint">{t("changes.absent")}</span>
  if (typeof value === "boolean") return <span>{value ? t("state.yes") : t("state.no")}</span>
  if (typeof value !== "object") return <code>{String(value) || "–"}</code>
  if (raw) return <pre>{JSON.stringify(value, null, 2)}</pre>
  const entries = Object.entries(value)
  if (!entries.length) return <span className="faint">–</span>
  return <dl className="change-fields">
    {entries.map(([key, child]) => <div key={key}>
      <dt>{Array.isArray(value) ? Number(key) + 1 : label(`providers.${key}`, label(`settings.${key}`, spoken(key)))}</dt>
      <dd><ValueText value={child} /></dd>
    </div>)}
  </dl>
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
