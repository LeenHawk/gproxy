import { SlidersHorizontal, Trash2 } from "lucide-react"
import { useEffect, useMemo, useState } from "react"
import { useTranslation } from "react-i18next"
import { useLogs, useUsage } from "@/api/queries"
import { OUTCOMES, type LogRecord, type LogSide, type UsageRecord } from "@/api/types"
import { RequestPlot, RequestPlotKey } from "@/charts/request-plot"
import { useNames } from "@/lib/credentials"
import { durationOf, firstOutput } from "@/lib/exchange"
import { useFormat } from "@/lib/format"
import { useLive } from "@/lib/live"
import { navigate, to, useParams } from "@/lib/router"
import { KINDS, repeatedReports, tally } from "@/lib/usage"
import { useWindow } from "@/lib/window"
import { Button, Link, Segments, SelectField, TextField } from "@/ui/controls"
import { Coverage } from "@/ui/coverage"
import { OutcomeText } from "@/ui/outcome"
import { Page } from "@/ui/page"
import { Empty, Loaded } from "@/ui/states"
import { Table, type Column } from "@/ui/table"
import { RequestCleanup } from "./request-cleanup"
import { amount } from "./usage/breakdown"
import { useMetricLabel } from "./usage/ledger"
import { LiveControl } from "./usage/live-control"

const FILTERS = ["model", "provider", "credential_id", "user_id", "key_id", "operation", "status"] as const
type FilterName = (typeof FILTERS)[number]

const valueOf: Record<Exclude<FilterName, "status">, (record: LogRecord) => string | null> = {
  model: (record) => record.model,
  provider: (record) => record.provider,
  credential_id: (record) => record.credential_id,
  user_id: (record) => record.identity.user_id,
  key_id: (record) => record.identity.key_id,
  operation: (record) => record.operation,
}

/** A request may still end some time after the period in which it started. */
const LATE = 3_600_000

export function RequestsPage() {
  const { t } = useTranslation()
  const base = useWindow()
  const [params, update] = useParams()
  const side: LogSide = params.get("side") === "upstream" ? "upstream" : "downstream"
  // The gateway chooses the provider later, so client requests carry none. Only calls of MCP tools do.
  const names = FILTERS.filter((name) => side === "upstream" || params.get(name) || (name !== "provider" && name !== "credential_id"))
  const filter = {
    side, outcome: OUTCOMES.find((value) => value === params.get("outcome")),
    from_ms: base.from, until_ms: base.range ? undefined : base.until,
    ...Object.fromEntries(names.map((name) => [name, params.get(name)])),
  }
  const result = useLogs(filter)
  const usage = useUsage({
    from_ms: base.from, until_ms: base.range ? undefined : base.until + LATE, user_id: params.get("user_id"), key_id: params.get("key_id"),
    ...(side === "upstream" ? { provider: params.get("provider"), credential_id: params.get("credential_id") } : {}),
  })
  const live = useLive(base, filter, [result, usage])
  const { window } = live
  const { from, until } = window
  const records = useMemo(
    () => (result.data?.pages.flat() ?? []).map((entry) => entry.record)
      .filter((record) => record.started_at_ms >= from && record.started_at_ms <= until),
    [result.data, from, until])
  const metered = useMemo(() => usage.data && meter(usage.data.pages.flat(), side, usage.hasNextPage), [usage.data, usage.hasNextPage, side])
  const [selected, setSelected] = useState<Set<string> | null>(null)
  const status = params.get("status")
  const settled = !result.isPlaceholderData && !result.error && (!status || /^[1-5]\d\d$/.test(status))
  const oldest = result.data?.pages.at(-1)?.at(-1)?.record.started_at_ms
  const more = result.hasNextPage && oldest !== undefined && oldest >= from
    ? () => {
        void result.fetchNextPage()
        if (usage.hasNextPage) void usage.fetchNextPage()
      }
    : undefined

  return (
    <Page title={t("nav.requests")} tools={<>
      {!selected && records.length > 0 && (
        <Button onClick={() => setSelected(new Set())}><Trash2 size={14} aria-hidden />{t("requestCleanup.start")}</Button>
      )}
      <LiveControl live={live} busy={result.isFetching} />
    </>}>
      <div className="filter-bar">
        <Segments<LogSide>
          label={t("requests.side")} value={side}
          options={[{ value: "downstream", label: t("side.downstream") }, { value: "upstream", label: t("side.upstream") }]}
          onChange={(value) => update({ side: value === "upstream" ? value : null, provider: null, credential_id: null, model: null })}
        />
        <Filters names={names} records={records} />
      </div>
      <Loaded result={result} permission="view_logs" rows={10}>
        {() => records.length
          ? <>
              <RequestPlot records={records} from={window.from} until={window.until}
                onOpen={(record) => navigate(to("requests", record.id))} onRange={window.setCustom} />
              <RequestPlotKey records={records} />
              <Coverage count={records.length} oldest={records.at(-1)?.started_at_ms} busy={result.isFetchingNextPage} more={more} />
              {selected && (
                <RequestCleanup records={records} selected={selected} onSelect={setSelected}
                  filter={settled ? { ...filter, status: status ? Number(status) : null, from_ms: from, until_ms: until + 1 } : undefined} />
              )}
              <RequestTable records={records} side={side} metered={metered} more={more} busy={result.isFetchingNextPage} scope={params.toString()}
                selected={selected ?? undefined} onSelect={setSelected} />
            </>
          : <Empty title={t("requests.empty")}><p>{t("requests.emptyFilter")}</p></Empty>}
      </Loaded>
    </Page>
  )
}

function Filters({ names, records }: { names: FilterName[]; records: LogRecord[] }) {
  const { t } = useTranslation()
  const [params, update] = useParams()
  const active = names.filter((name) => params.get(name)).length
  const [open, setOpen] = useState(active > 0)
  return (
    <>
      <SelectField
        label={t("requests.outcome")} value={params.get("outcome") ?? ""}
        options={[{ value: "", label: t("filter.any") }, ...OUTCOMES.map((value) => ({ value, label: t(`outcome.${value}`) }))]}
        onChange={(outcome) => update({ outcome })}
      />
      <Button aria-expanded={open} onClick={() => setOpen(!open)}>
        <SlidersHorizontal size={14} aria-hidden />{active ? t("filter.active", { count: active }) : t("filter.more")}
      </Button>
      {(active > 0 || params.get("outcome")) && (
        <Button variant="quiet" onClick={() => update({ outcome: null, ...Object.fromEntries(FILTERS.map((name) => [name, null])) })}>
          {t("filter.clear")}
        </Button>
      )}
      {open && (
        <div className="filters">
          {names.map((name) => (
            <FilterInput key={name} name={name}
              suggestions={name === "status" ? [] : [...new Set(records.map(valueOf[name]))].filter((v) => v !== null).sort()} />
          ))}
        </div>
      )}
    </>
  )
}

/** The gateway matches whole values, so wait until typing pauses. */
function FilterInput({ name, suggestions }: { name: FilterName; suggestions: string[] }) {
  const { t } = useTranslation()
  const [params, update] = useParams()
  const value = params.get(name) ?? ""
  const [text, setText] = useState(value)
  const [seen, setSeen] = useState(value)
  if (seen !== value) {
    setSeen(value)
    setText(value)
  }
  useEffect(() => {
    if (text === value) return
    const timer = setTimeout(() => update({ [name]: text.trim() }), 500)
    return () => clearTimeout(timer)
  })
  return (
    <TextField
      code label={t(`filter.${name}`)} value={text} suggestions={suggestions} onChange={setText}
      {...(name === "status" ? { inputMode: "numeric" as const, pattern: "[1-5][0-9][0-9]", maxLength: 3 } : {})}
    />
  )
}

interface Metered {
  /** By the ID of a request on the shown side. Retries of one client request add up. */
  calls: Map<string, UsageRecord[]>
  /** Usage that ended before this is not loaded. */
  since: number
}

function meter(records: UsageRecord[], side: LogSide, older: boolean): Metered {
  const calls: Metered["calls"] = new Map()
  for (const record of records) {
    for (const id of side === "upstream" ? [record.upstream_id] : record.downstream_id ? [record.downstream_id] : []) {
      const list = calls.get(id)
      if (list) list.push(record)
      else calls.set(id, [record])
    }
  }
  return { calls, since: older ? records.at(-1)?.ended_at_ms ?? 0 : 0 }
}

export function RequestTable({ records, side, metered, more, busy, scope, selected, onSelect }: {
  records: LogRecord[]
  side: LogSide
  /** Absent without permission to see usage. */
  metered?: Metered
  more?: () => void
  busy?: boolean
  scope?: string
  /** Shows a box to select each record. */
  selected?: Set<string>
  onSelect?: (ids: Set<string>) => void
}) {
  const { t } = useTranslation()
  const format = useFormat()
  const label = useMetricLabel()
  const names = useNames()
  const used = (record: LogRecord, metric: string) => {
    const calls = metered?.calls.get(record.id)
    return calls && amount(tally(calls, repeatedReports(calls)), metric)
  }
  const tokens = (metric: string): Column<LogRecord> => ({
    id: metric, label: label(metric), numeric: true, sort: (r) => used(r, metric) ?? -1,
    // Empty: nothing was metered. A dash: the vendor did not report this part.
    cell: (r) => metered?.calls.has(r.id) ? format.number(used(r, metric))
      : metered && r.ended_at_ms !== null && r.ended_at_ms < metered.since
        ? <span><span aria-hidden>…</span><span className="visually-hidden">{t("usage.notLoaded")}</span></span> : null,
  })
  const upstream: Column<LogRecord>[] = [
    { id: "provider", label: t("filter.provider"), cell: (r) => r.provider ? names.provider(r.provider) : "–", sort: (r) => r.provider },
    { id: "credential", label: t("filter.credential_id"), cell: (r) => r.credential_id ? names.credential(r.credential_id) : "–", sort: (r) => r.credential_id },
  ]
  const select = (id: string) => {
    const next = new Set(selected)
    if (!next.delete(id)) next.add(id)
    onSelect?.(next)
  }
  const columns: Column<LogRecord>[] = [
    ...(selected ? [{
      id: "select", label: t("requestCleanup.select"),
      cell: (r: LogRecord) => (
        <input type="checkbox" checked={selected.has(r.id)} onChange={() => select(r.id)}
          aria-label={t("requestCleanup.selectRow", { name: r.model ?? r.operation ?? t("requests.unnamed"), time: format.seconds(r.started_at_ms) })} />
      ),
    }] : []),
    {
      id: "model", label: t("filter.model"), primary: true, sort: (r) => r.model,
      cell: (r) => <Link to={to("requests", r.id)}>{r.model ?? r.operation ?? t("requests.unnamed")}</Link>,
    },
    { id: "outcome", label: t("requests.outcome"), aside: true, cell: (r) => <OutcomeText record={r} />, sort: (r) => r.outcome },
    ...(side === "upstream" ? upstream : [
      { id: "user", label: t("filter.user_id"), cell: (r: LogRecord) => r.identity.user_id ?? "–", sort: (r: LogRecord) => r.identity.user_id },
    ]),
    { id: "operation", label: t("filter.operation"), cell: (r) => <code>{r.operation ?? "–"}</code>, sort: (r) => r.operation },
    {
      id: "started", label: t("requests.started"), numeric: true, sort: (r) => r.started_at_ms,
      cell: (r) => <time dateTime={new Date(r.started_at_ms).toISOString()} title={format.dateTime(r.started_at_ms)}>{format.seconds(r.started_at_ms)}</time>,
    },
    { id: "first", label: t("requests.firstOutput"), numeric: true, cell: (r) => format.duration(firstOutput(r)), sort: firstOutput },
    { id: "duration", label: t("requests.duration"), numeric: true, cell: (r) => format.duration(durationOf(r)), sort: durationOf },
    ...(metered ? KINDS.map(tokens) : []),
    {
      id: "size", label: t("requests.size"), numeric: true, sort: (r) => r.traffic.response_bytes,
      cell: (r) => format.bytes(r.traffic.response_bytes),
    },
  ]
  return (
    <div className="usage-table">
      <Table opens label={t("nav.requests")} columns={columns} rows={records} rowKey={(record) => record.id} more={more} busy={busy} scope={scope} />
    </div>
  )
}
