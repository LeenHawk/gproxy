import { advanced } from "@/lib/advanced"
import { spoken, useLabel } from "@/lib/label"
import { draft } from "@/lib/draft"
import { useStore } from "@/lib/store"
import { useMemo } from "react"
import { useTranslation } from "react-i18next"
import { diff, type Change, type Path } from "@/lib/document"
import { useProfiles } from "@/lib/profiles"
import { operationName } from "@/routing/model"
import type { ConfigDocument, Constraint, OperationRoute, ProfileView } from "@/api/types"
import { explain, limitText, type Explained } from "@/policies/changes"

function connection(profile: ProfileView) {
  return {
    base_url: profile.base_url, token_url: profile.token_url,
    services: profile.services, websocket: profile.websocket,
    operation_endpoints: Object.fromEntries(Object.entries(profile.endpoints ?? {}).map(([key, url]) => [operationName(key), url])),
    ...profile.settings, ...profile.advanced,
    ...Object.fromEntries(profile.redacted.map(key => [key, "••••"])),
  }
}

const INSTANCE: Record<string, string> = { name: "name", footer_text: "footerText", footer_url: "footerUrl", public_url: "publicUrl", font: "font" }
const MCP: Record<string, string> = { credentials: "credential" }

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
      <dt>{Array.isArray(value) ? Number(key) + 1 : key === "id" ? "ID" : label(`network.${key}`, label(`providers.${key}`, label(`settings.${key}`, spoken(key))))}</dt>
      <dd><ValueText value={child} /></dd>
    </div>)}
  </dl>
}

/** Leaves out selections that select everything. */
function chosen(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(chosen)
  if (!value || typeof value !== "object") return value
  const entries = Object.entries(value).map(([key, child]) => [key, chosen(child)] as const)
    .filter(([key, child]) => !(key === "id" || (key === "disabled" && child === false) || (key === "scope" && child === "any") || child === undefined
      || (typeof child === "object" && child !== null && !Object.keys(child).length)))
  return Object.fromEntries(entries)
}

/** How many changes of the draft the list shows. */
export function useChangeCount(): number {
  const current = useStore(draft)
  const raw = useStore(advanced)
  return useMemo(() => {
    if (!current) return 0
    const { base: { value: before }, value: after } = current
    const changes = diff(before, after)
    if (raw) return changes.length
    const { prices, limits, rest } = explain(before, after, changes)
    return prices.length + limits.length + rest.length
  }, [current, raw])
}

/** Before and after for every changed place of the document. */
export function ChangeList({ changes, documents }: { changes: Change[]; documents?: { before: ConfigDocument; after: ConfigDocument } }) {
  const { t } = useTranslation()
  const raw = useStore(advanced)
  const label = useLabel()
  const profiles = useProfiles(!raw && changes.some(change => change.path[0] === "providers"))
  const { prices, limits, rest } = useMemo((): Explained =>
    (raw || !documents ? { prices: [], limits: [], rest: changes } : explain(documents.before, documents.after, changes)), [raw, documents, changes])
  const limit = (value?: Constraint) => {
    if (!value) return undefined
    const { kind, amount, period, seconds } = limitText(value)
    return `${t(`access.${kind}`)}: ${amount}${period ? `, ${t(`access.each_${period}`)}` : seconds ? ` / ${seconds} s` : ""}`
  }
  const limited = limits.map((id): Change =>
    ({ path: [t("nav.permissions"), id], before: limit(documents?.before.accounting.constraints[id]), after: limit(documents?.after.accounting.constraints[id]) }))
  const priced = prices.map(({ provider, model, columns, before, after }): Change => {
    const side = (name: "before" | "after", tariff: typeof before) => tariff === "free" ? t("priceCatalog.free") : tariff === null ? t("priceCatalog.unpriced")
      : columns.length ? columns.map((item) => `${label(`metric.${item.column === "cache_write" ? "cache_write_tokens" : item.column}`, spoken(item.column))} ${item.context === null ? "" : `(≥ ${item.context}) `}${item[name] ?? "–"}`).join(" · ")
        : t("billing.otherPrices")
    return { path: [t("billing.prices"), provider, model], before: side("before", before), after: side("after", after) }
  })
  const visible = raw ? changes : [...priced, ...limited, ...rest.flatMap((change): Change[] => {
    if (change.path[0] === "network") {
      const [, section, ...rest] = change.path
      return [{ ...change, path: [t("configuration.network"), label(`network.${section}`, spoken(String(section))), ...(section === "profiles" && rest[0] === "channel" ? [t("network.default_client"), ...rest.slice(1)] : rest)] }]
    }
    if (change.path[0] === "accounting" && change.path[1] === "rules" && (change.path[2] === "permissions" || change.path[2] === "limits" || change.path[2] === "management")) {
      return [{ ...change, path: [t("nav.permissions"), ...change.path.slice(3)], before: chosen(change.before), after: chosen(change.after) }]
    }
    if (change.path[0] === "instance") {
      return [{ ...change, path: [t("instance.title"), ...change.path.slice(1).map(key => label(`instance.${INSTANCE[key]}`, spoken(String(key))))] }]
    }
    if (change.path[0] === "mcp_servers") {
      const name = (key: string) => label(`mcp.${MCP[key] ?? key}`, key === "enabled" ? t("provider.enabled") : key === "network" ? t("provider.network") : spoken(key))
      const renamed = (value: unknown): unknown => {
        if (Array.isArray(value)) return value.map(renamed)
        if (!value || typeof value !== "object") return value
        return Object.fromEntries(Object.entries(value).map(([key, child]) =>
          [name(key), key === "tools" || key === "network" ? child : renamed(child)]))
      }
      const [, server, field, ...rest] = change.path
      const path = [t("nav.mcp"), server!, ...(field === undefined ? [] : [name(String(field))]), ...rest]
      const inside = field === undefined || field === "credentials"
      return [{ ...change, path, ...(inside && { before: renamed(change.before), after: renamed(change.after) }) }]
    }
    if (change.path[0] !== "providers") return [change]
    const path = [t("nav.providers"), ...change.path.slice(1)]
    if (path[2] === "network" || path[2] === "timeouts") {
      path[2] = t("provider.network")
      return [{ ...change, path }]
    }
    if (path[2] === "operation_routes") {
      const head = [path[0], path[1], label("provider.operation_routes", "Operation routes")]
      const text = (route?: OperationRoute) => route === undefined ? undefined
        : typeof route === "object" ? `→ ${operationName(route.convert)}` : label(`provider.route_${route}`, spoken(route))
      const [, , , key, target] = change.path
      const side = (value: unknown) => (key === undefined ? value ?? {}
        : { [key]: target === undefined ? value : { convert: value } }) as Record<string, OperationRoute | undefined>
      const [before, after] = [side(change.before), side(change.after)]
      return [...new Set([...Object.keys(before), ...Object.keys(after)])]
        .map(name => ({ path: [...head, operationName(name)], before: text(before[name]), after: text(after[name]) }))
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
  })]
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
