import { advanced } from "@/lib/advanced"
import { spoken, useLabel } from "@/lib/label"
import { useStore } from "@/lib/store"
import { useTranslation } from "react-i18next"
import { diff, type Change, type Path } from "@/lib/document"
import { useProfiles } from "@/lib/profiles"
import type { ProfileView } from "@/api/types"

function connection(profile: ProfileView) {
  return {
    base_url: profile.base_url, openai_api: profile.openai_api, token_url: profile.token_url,
    services: profile.services, websocket: profile.websocket,
    ...profile.settings, ...profile.advanced,
    ...Object.fromEntries(profile.redacted.map(key => [key, "••••"])),
  }
}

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
      <dt>{Array.isArray(value) ? Number(key) + 1 : label(`network.${key}`, label(`providers.${key}`, label(`settings.${key}`, spoken(key))))}</dt>
      <dd><ValueText value={child} /></dd>
    </div>)}
  </dl>
}

/** Before and after for every changed place of the document. */
export function ChangeList({ changes }: { changes: Change[] }) {
  const { t } = useTranslation()
  const raw = useStore(advanced)
  const label = useLabel()
  const profiles = useProfiles(!raw && changes.some(change => change.path[0] === "providers"))
  const visible = raw ? changes : changes.flatMap((change): Change[] => {
    if (change.path[0] === "network") {
      const [, section, ...rest] = change.path
      return [{ ...change, path: [t("configuration.network"), label(`network.${section}`, spoken(String(section))), ...rest] }]
    }
    if (change.path[0] !== "providers") return [change]
    const path = [t("nav.providers"), ...change.path.slice(1)]
    if (path[2] === "network" || path[2] === "timeouts") {
      path[2] = t("provider.network")
      return [{ ...change, path }]
    }
    const snapshot = (name: unknown) => profiles.data?.find(profile => profile.name === name)
    if (path[2] === "profile") {
      const before = snapshot(change.before)
      const after = snapshot(change.after)
      const heading = [path[0], path[1], t("connection.title")]
      const fields = diff(before && connection(before), after && connection(after))
      if (!fields.length) return [{ path: heading, after: "••••", before: "••••" }]
      return fields.map(field => ({
        ...field, path: [...heading, ...field.path.map(key => label(`setting.${key}`, label(`connect.${key}`, spoken(String(key)))))],
      }))
    }
    const expand = (value: unknown) => {
      if (change.path.length !== 2 || !value || typeof value !== "object" || !("profile" in value)) return value
      const { profile, ...rest } = value
      const stored = snapshot(profile)
      return stored ? { ...rest, [t("connection.title")]: connection(stored) } : rest
    }
    return [{ ...change, path, before: expand(change.before), after: expand(change.after) }]
  })
  const kind = (change: Change) =>
    change.reordered ? "reordered" : change.before === undefined ? "added" : change.after === undefined ? "removed" : "changed"
  return (
    <ul className="changes">
      {visible.map((change) => (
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
