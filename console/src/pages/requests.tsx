import { SlidersHorizontal } from "lucide-react"
import { useEffect, useMemo, useState } from "react"
import { useTranslation } from "react-i18next"
import { useLogs } from "@/api/queries"
import { OUTCOMES, type LogRecord, type LogSide } from "@/api/types"
import { RequestPlot, RequestPlotKey } from "@/charts/request-plot"
import { durationOf, firstOutput } from "@/lib/exchange"
import { useFormat } from "@/lib/format"
import { navigate, to, useParams } from "@/lib/router"
import { useWindow } from "@/lib/window"
import { Button, Link, Segments, SelectField, TextField } from "@/ui/controls"
import { Coverage } from "@/ui/coverage"
import { OutcomeText } from "@/ui/outcome"
import { Page } from "@/ui/page"
import { Empty, Loaded } from "@/ui/states"
import { Table, type Column } from "@/ui/table"
import { WindowControl } from "@/ui/window-control"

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

export function RequestsPage() {
  const { t } = useTranslation()
  const window = useWindow()
  const [params, update] = useParams()
  const side: LogSide = params.get("side") === "upstream" ? "upstream" : "downstream"
  // The gateway chooses the provider later, so client requests carry none.
  const names = FILTERS.filter((name) => side === "upstream" || (name !== "provider" && name !== "credential_id"))
  const filter = {
    side, outcome: OUTCOMES.find((value) => value === params.get("outcome")), from_ms: window.from, until_ms: window.until,
    ...Object.fromEntries(names.map((name) => [name, params.get(name)])),
  }
  const result = useLogs(filter)
  const records = useMemo(() => result.data?.pages.flat().map((entry) => entry.record) ?? [], [result.data])
  const more = result.hasNextPage ? () => void result.fetchNextPage() : undefined

  return (
    <Page title={t("nav.requests")} tools={<WindowControl window={window} busy={result.isFetching} />}>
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
              <Coverage count={records.length} oldest={records.at(-1)?.started_at_ms} busy={result.isFetching} more={more} />
              <RequestTable records={records} side={side} more={more} busy={result.isFetchingNextPage} />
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

export function RequestTable({ records, side, more, busy }: {
  records: LogRecord[]
  side: LogSide
  more?: () => void
  busy?: boolean
}) {
  const { t } = useTranslation()
  const format = useFormat()
  const upstream: Column<LogRecord>[] = [
    { id: "provider", label: t("filter.provider"), cell: (r) => r.provider ?? "–", sort: (r) => r.provider },
    { id: "credential", label: t("filter.credential_id"), cell: (r) => r.credential_id ?? "–", sort: (r) => r.credential_id },
  ]
  const columns: Column<LogRecord>[] = [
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
    {
      id: "size", label: t("requests.size"), numeric: true, sort: (r) => r.traffic.response_bytes,
      cell: (r) => format.bytes(r.traffic.response_bytes),
    },
  ]
  return <Table label={t("nav.requests")} columns={columns} rows={records} rowKey={(record) => record.id} more={more} busy={busy} />
}
