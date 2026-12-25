import { useMemo, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { useNames } from "@/lib/credentials"
import { useFormat } from "@/lib/format"
import type { RouteLink, RouteTable } from "@/lib/routes"
import { to } from "@/lib/router"
import { Button, Link } from "@/ui/controls"
import { Mark, type Tone } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { useWidth } from "./scale"

const ROW = 36
const HEAD = 26
/** Tracks of all calls together, in pixels. */
const FULL = 16
const MODELS_SHOWN = 14
const NARROW = 660

type Stop = { kind: "model" | "provider" | "credential"; id: string }

interface Track {
  key: string
  model?: string
  provider: string
  credential?: string
  y1: number
  y2: number
  width: number
  used: boolean
  broken: boolean
}

const thickness = (calls: number, total: number) => (calls ? Math.max(2, (calls / total) * FULL) : 1.25)

/** Straight ends joined by a 45 degree section, as on a track diagram. */
function path({ y1, y2 }: Track, width: number): string {
  const run = Math.min(Math.abs(y2 - y1), width * 0.7)
  const bend = (width - run) / 2
  return `M0 ${y1}H${bend}L${bend + run} ${y2}H${width}`
}

/** Tracks leaving one stop lie side by side, centred on it. */
function ports<T>(items: T[], stop: (item: T) => string, size: (item: T) => number, at: (stop: string) => number) {
  const totals = new Map<string, number>()
  for (const item of items) totals.set(stop(item), (totals.get(stop(item)) ?? 0) + size(item))
  const offset = new Map([...totals].map(([key, total]) => [key, at(key) - total / 2]))
  return new Map(items.map((item) => {
    const start = offset.get(stop(item))!
    offset.set(stop(item), start + size(item))
    return [item, start + size(item) / 2]
  }))
}

export function TrackMap({ table, tones }: { table: RouteTable; tones: Map<string, Tone> }) {
  const names = useNames()
  const { t } = useTranslation()
  const format = useFormat()
  const [ref, width] = useWidth<HTMLDivElement>()
  const [hover, setHover] = useState<Stop | null>(null)
  const [pinned, setPinned] = useState<Stop | null>(null)
  const [all, setAll] = useState(false)
  const lit = hover ?? pinned

  const { models, hidden } = useMemo(() => {
    const busiest = [...table.models].sort((a, b) => b.calls - a.calls).slice(0, MODELS_SHOWN)
    const names = new Set((all ? table.models : busiest).map((model) => model.name))
    return { models: table.models.filter((model) => names.has(model.name)), hidden: table.models.length - names.size }
  }, [table, all])

  const layout = useMemo(() => {
    const rows = Math.max(models.length, table.providers.length, table.credentials.length)
    const spread = (count: number) => (index: number) => HEAD + ((index + 0.5) * rows * ROW) / count
    const modelY = new Map(models.map((model, i) => [model.name, spread(models.length)(i)]))
    const providerY = new Map(table.providers.map((provider, i) => [provider.id, spread(table.providers.length)(i)]))
    const credentialY = table.credentials.map((_, i) => spread(table.credentials.length)(i))

    const rank = new Map(models.map((model, i) => [model.name, i]))
    const place = new Map(table.providers.map((provider, i) => [provider.id, i]))
    const off = new Set(table.providers.filter((provider) => !provider.enabled).map((provider) => provider.id))
    const size = ({ calls }: { calls: number }) => thickness(calls, table.calls)
    const links = table.links.filter((link) => modelY.has(link.model))
    const leaving = ports([...links].sort((a, b) => place.get(a.provider)! - place.get(b.provider)!),
      (link) => link.model, size, (id) => modelY.get(id)!)
    const arriving = ports([...links].sort((a, b) => rank.get(a.model)! - rank.get(b.model)!),
      (link) => link.provider, size, (id) => providerY.get(id)!)
    const serving = ports(table.credentials, (item) => item.provider, size, (id) => providerY.get(id)!)

    const left: Track[] = links.map((link) => ({
      key: `${link.model}\n${link.provider}`, model: link.model, provider: link.provider,
      y1: leaving.get(link)!, y2: arriving.get(link)!, width: size(link), used: link.calls > 0, broken: off.has(link.provider),
    }))
    const right: Track[] = table.credentials.map((item, i) => ({
      key: `${item.provider}\n${item.id}`, provider: item.provider, credential: item.id,
      y1: serving.get(item)!, y2: credentialY[i]!, width: size(item), used: item.calls > 0, broken: off.has(item.provider),
    }))
    return { height: HEAD + rows * ROW, modelY, providerY, credentialY, left, right }
  }, [table, models])

  // The providers on the route of the lit stop, and the models leading there.
  const reach = useMemo(() => {
    if (!lit) return null
    const providers = new Set(
      lit.kind === "provider" ? [lit.id]
        : lit.kind === "model" ? table.links.filter((link) => link.model === lit.id).map((link) => link.provider)
          : table.credentials.filter((item) => item.id === lit.id).map((item) => item.provider),
    )
    const names = new Set(
      lit.kind === "model" ? [lit.id]
        : table.links.filter((link) => providers.has(link.provider)).map((link) => link.model),
    )
    return { providers, names }
  }, [lit, table])
  const onRoute = (track: Track) =>
    !!lit && !!reach && reach.providers.has(track.provider)
    && (track.model === undefined || reach.names.has(track.model))
    && (track.credential === undefined || lit.kind !== "credential" || lit.id === track.credential)

  const stop = (kind: Stop["kind"], id: string, y: number, content: ReactNode, count: number) => {
    const same = (other: Stop | null) => other?.kind === kind && other.id === id
    const reached = !!reach && (kind === "model" ? reach.names.has(id)
      : kind === "provider" ? reach.providers.has(id)
        : lit?.kind === "credential" ? lit.id === id : reach.providers.has(table.credentials.find((c) => c.id === id)!.provider))
    return (
      <button
        key={`${id} ${y}`}
        type="button"
        className={`stop ${kind}${same(lit) ? " set" : ""}${lit && !reached ? " faded" : ""}`}
        style={{ top: y - ROW / 2 }}
        aria-pressed={same(pinned)}
        aria-description={calls(count)}
        onMouseEnter={() => setHover({ kind, id })}
        onMouseLeave={() => setHover(null)}
        onFocus={() => setHover({ kind, id })}
        onBlur={() => setHover(null)}
        onClick={() => setPinned(same(pinned) ? null : { kind, id })}
      >
        {content}
      </button>
    )
  }
  const calls = (count: number) => t("routes.calls", { count, value: format.number(count) })

  return (
    <div ref={ref} className="track-map">
      {width > 0 && width < NARROW && <TrackList table={table} tones={tones} />}
      {width >= NARROW && <>
        <div className="tracks" style={{ height: layout.height }}>
          <div className="stops">
            <h3>{t("routes.model")}</h3>
            {models.map(({ name, calls: count }) => stop("model", name, layout.modelY.get(name)!,
              <><span>{name}</span><b>{format.compact(count)}</b></>, count))}
          </div>
          <Lines tracks={layout.left} height={layout.height} lit={onRoute} dim={!!lit} />
          <div className="stops">
            <h3>{t("routes.provider")}</h3>
            {table.providers.map((provider) => stop("provider", provider.id, layout.providerY.get(provider.id)!,
              <><span>{provider.name}</span><small>{provider.gone ? t("routes.gone") : provider.enabled ? provider.channel : t("state.disabled")}</small></>,
              provider.calls))}
          </div>
          <Lines tracks={layout.right} height={layout.height} lit={onRoute} dim={!!lit} />
          <div className="stops">
            <h3>{t("routes.credential")}</h3>
            {table.credentials.map((item, i) => stop("credential", item.id, layout.credentialY[i]!,
              <><Mark tone={tones.get(item.id) ?? "idle"} /><span>{names.credential(item.id)}</span><b>{format.compact(item.calls)}</b></>,
              item.calls))}
          </div>
        </div>
        {(hidden > 0 || all) && (
          <Button variant="quiet" onClick={() => setAll(!all)}>
            {all ? t("routes.fewer") : t("routes.moreModels", { count: hidden })}
          </Button>
        )}
        <Reading stop={lit} pinned={!!pinned} table={table} />
      </>}
    </div>
  )
}

function Lines({ tracks, height, lit, dim }: { tracks: Track[]; height: number; lit: (track: Track) => boolean; dim: boolean }) {
  const [ref, width] = useWidth<HTMLDivElement>()
  // Lit tracks are drawn last, on top of the crossings.
  const order = [...tracks].sort((a, b) => Number(lit(a)) - Number(lit(b)) || Number(a.used) - Number(b.used))
  return (
    <div ref={ref} className="lines" aria-hidden>
      <svg width={width} height={height}>
        {width > 0 && order.map((track) => {
          const d = path(track, width)
          const on = lit(track)
          const kind = `track${track.used ? "" : " unused"}${track.broken ? " broken" : ""}${dim && !on ? " faded" : ""}`
          return on
            ? <g key={track.key}>
                <path className="casing" d={d} strokeWidth={Math.max(3, track.width) + 3} />
                <path className="track lit" d={d} strokeWidth={Math.max(3, track.width)} />
              </g>
            : <path key={track.key} className={kind} d={d} strokeWidth={track.width} />
        })}
      </svg>
    </div>
  )
}

/** The lit route in words, with ways to go on from there. */
function Reading({ stop, pinned, table }: { stop: Stop | null; pinned: boolean; table: RouteTable }) {
  const { t } = useTranslation()
  const names = useNames()
  const format = useFormat()
  if (!stop) return null
  const links = table.links
    .filter((link) => (stop.kind === "model" ? link.model === stop.id : link.provider === stop.id))
    .sort((a, b) => b.calls - a.calls)
  const more = links.length - 6
  return (
    <div className="reading" aria-live="polite">
      <strong>{stop.kind === "provider" ? names.provider(stop.id) : stop.kind === "credential" ? names.credential(stop.id) : stop.id}</strong>
      {stop.kind === "credential"
        ? table.credentials.filter((item) => item.id === stop.id)
          .map((item) => <span key={item.provider}>{names.provider(item.provider)} {format.number(item.calls)}</span>)
        : links.slice(0, 6).map((link) => (
          <span key={link.model + link.provider}>
            {stop.kind === "model" ? names.provider(link.provider) : link.model} <code>{link.native.join(", ")}</code> {format.number(link.calls)}
          </span>
        ))}
      {more > 0 && stop.kind !== "credential" && <span>{t("routes.more", { count: more })}</span>}
      {pinned && stop.kind === "model" && <Link to={`/requests?model=${encodeURIComponent(stop.id)}`}>{t("routes.openRequests")}</Link>}
      {pinned && stop.kind === "provider" && <Link to={to("providers", stop.id)}>{t("routes.openProvider")}</Link>}
      {pinned && stop.kind === "credential" && <Link to={to("credentials", stop.id)}>{t("routes.openCredential")}</Link>}
    </div>
  )
}

/** One vertical line per provider, for narrow screens. */
function TrackList({ table, tones }: { table: RouteTable; tones: Map<string, Tone> }) {
  const names = useNames()
  const { t } = useTranslation()
  const format = useFormat()
  return (
    <ul className="track-list">
      {table.providers.map((provider) => (
        <li key={provider.id} className={provider.enabled ? undefined : "broken"}>
          <h3>
            <Link to={to("providers", provider.id)}>{provider.name}</Link>
            <small>{provider.gone ? t("routes.gone") : provider.enabled ? provider.channel : t("state.disabled")}</small>
          </h3>
          <ul>
            {table.links.filter((link) => link.provider === provider.id).sort((a, b) => b.calls - a.calls).map((link) => (
              <li key={link.model}>
                <Link to={`/requests?model=${encodeURIComponent(link.model)}`}>{link.model}</Link>
                <b>{format.compact(link.calls)}</b>
                <i style={{ width: `${(link.calls / (table.calls || 1)) * 100}%` }} />
              </li>
            ))}
          </ul>
          <p>
            {table.credentials.filter((item) => item.provider === provider.id).map((item) => (
              <Link key={item.id} to={to("credentials", item.id)}><Mark tone={tones.get(item.id) ?? "idle"} />{names.credential(item.id)}</Link>
            ))}
          </p>
        </li>
      ))}
    </ul>
  )
}

export function RouteTableView({ table }: { table: RouteTable }) {
  const { t } = useTranslation()
  const format = useFormat()
  const columns: Column<RouteLink>[] = [
    { id: "model", label: t("routes.model"), primary: true, sort: (link) => link.model, cell: (link) => link.model },
    { id: "provider", label: t("routes.provider"), sort: (link) => link.provider, cell: (link) => link.provider },
    { id: "native", label: t("routes.native"), cell: (link) => <code>{link.native.join(", ")}</code> },
    { id: "calls", label: t("metric.calls"), numeric: true, sort: (link) => link.calls, cell: (link) => format.number(link.calls) },
  ]
  const rows = [...table.links].sort((a, b) => b.calls - a.calls)
  return <Table label={t("routes.title")} columns={columns} rows={rows} rowKey={(link) => `${link.model}\n${link.provider}`} />
}
