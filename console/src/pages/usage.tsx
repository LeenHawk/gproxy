import { useMemo, useState } from "react"
import { useTranslation } from "react-i18next"
import { useUsage } from "@/api/queries"
import type { UsageRecord } from "@/api/types"
import { bucketing, Columns, Swatch, type Bucket, type Series } from "@/charts/columns"
import { useFormat } from "@/lib/format"
import { to, useParams } from "@/lib/router"
import { useWindow } from "@/lib/window"
import { Link, SelectField } from "@/ui/controls"
import { Coverage } from "@/ui/coverage"
import { Page, Section } from "@/ui/page"
import { Empty, Loaded } from "@/ui/states"
import { Table, type Column } from "@/ui/table"
import { WindowControl } from "@/ui/window-control"

const GROUPS = {
  model: (record: UsageRecord) => record.model,
  provider: (record: UsageRecord) => record.provider,
  credential_id: (record: UsageRecord) => record.credential_id,
  user_id: (record: UsageRecord) => record.identity.user_id,
  key_id: (record: UsageRecord) => record.identity.key_id,
  operation: (record: UsageRecord) => record.operation,
}
type Group = keyof typeof GROUPS
const TOP = 5
const REST = "\0rest"

/** Main quantities first. Details such as reasoning are part of their total. */
const MAIN = ["calls", "input_tokens", "output_tokens", "cache_read_tokens", "cache_write_tokens"]

const quantity = (record: UsageRecord, metric: string) =>
  metric === "calls" ? 1 : record.usage.quantities[metric]

interface Row {
  key: string
  calls: number
  /** Absent if no call of the group reported it. */
  sums: Map<string, number>
  color: number
}

export function UsagePage() {
  const { t } = useTranslation()
  const window = useWindow()
  const [params, update] = useParams()
  const chosen = params.get("group")
  const group: Group = chosen && chosen in GROUPS ? (chosen as Group) : "model"
  const filters = Object.fromEntries((Object.keys(GROUPS) as Group[]).map((name) => [name, params.get(name)]))
  const result = useUsage({ from_ms: window.from, until_ms: window.until, ...filters })
  const records = useMemo(() => result.data?.pages.flat() ?? [], [result.data])
  const metrics = useMemo(
    () => [...new Set([...MAIN, ...records.flatMap((record) => Object.keys(record.usage.quantities))])], [records])
  const metric = params.get("metric") ?? "calls"
  const metricLabel = (name: string) => t(`metric.${name}` as "metric.calls", { defaultValue: name })
  const active = (Object.keys(GROUPS) as Group[]).filter((name) => params.get(name))

  return (
    <Page title={t("nav.usage")} note={t("usage.note")} tools={<WindowControl window={window} busy={result.isFetching} />}>
      <div className="filter-bar">
        <SelectField label={t("usage.metric")} value={metric}
          options={(metrics.includes(metric) ? metrics : [metric, ...metrics]).map((value) => ({ value, label: metricLabel(value) }))}
          onChange={(value) => update({ metric: value })} />
        <SelectField label={t("usage.group")} value={group}
          options={(Object.keys(GROUPS) as Group[]).map((value) => ({ value, label: t(`filter.${value}`) }))}
          onChange={(value) => update({ group: value })} />
        {active.map((name) => (
          <button key={name} type="button" className="button outline" onClick={() => update({ [name]: null })}>
            {t(`filter.${name}`)}: {params.get(name)} <span aria-hidden>×</span>
            <span className="visually-hidden">{t("filter.clear")}</span>
          </button>
        ))}
      </div>
      <Loaded result={result} permission="view_usage" rows={10}>
        {() => records.length
          ? <>
              <Breakdown records={records} metric={metric} metricLabel={metricLabel(metric)} group={group}
                from={window.from} until={window.until} onFilter={(value) => update({ [group]: value })} />
              <Coverage count={records.length} oldest={records.at(-1)?.ended_at_ms} busy={result.isFetching}
                more={result.hasNextPage ? () => void result.fetchNextPage() : undefined} />
              <Section title={t("usage.records")}>
                <Records records={records} />
              </Section>
            </>
          : <Empty title={t("usage.empty")}><p>{t("usage.emptyBody")}</p></Empty>}
      </Loaded>
    </Page>
  )
}

function Breakdown({ records, metric, metricLabel, group, from, until, onFilter }: {
  records: UsageRecord[]
  metric: string
  metricLabel: string
  group: Group
  from: number
  until: number
  onFilter: (value: string) => void
}) {
  const { t } = useTranslation()
  const format = useFormat()
  const [pointed, setPointed] = useState<string | null>(null)

  const { rows, series, buckets, start, size, silent } = useMemo(() => {
    const oldest = records.reduce((min, record) => Math.min(min, record.ended_at_ms), until)
    const start = Math.max(from, oldest - (until - oldest) * 0.02)
    const { size, start: bucketOf } = bucketing(start, until)
    const groups = new Map<string, Row>()
    let silent = 0
    for (const record of records) {
      const key = GROUPS[group](record) ?? ""
      const row = groups.get(key) ?? { key, calls: 0, sums: new Map<string, number>(), color: 0 }
      groups.set(key, row)
      row.calls += 1
      for (const name of ["calls", ...Object.keys(record.usage.quantities)]) {
        row.sums.set(name, (row.sums.get(name) ?? 0) + quantity(record, name)!)
      }
      if (quantity(record, metric) === undefined) silent += 1
    }
    const rows = [...groups.values()].sort((a, b) => (b.sums.get(metric) ?? 0) - (a.sums.get(metric) ?? 0))
    rows.slice(0, TOP).forEach((row, i) => (row.color = i + 1))
    const series: Series[] = rows.slice(0, TOP).map((row) => ({ key: row.key, label: row.key || t("usage.none"), color: row.color }))
    if (rows.length > TOP) series.push({ key: REST, label: t("usage.rest"), color: 0 })

    const buckets = new Map<number, Bucket>()
    for (let at = bucketOf(start); at < until; at += size) buckets.set(at, { at, values: new Map() })
    for (const record of records) {
      const values = buckets.get(bucketOf(record.ended_at_ms))?.values
      const name = GROUPS[group](record) ?? ""
      const key = groups.get(name)!.color ? name : REST
      values?.set(key, (values.get(key) ?? 0) + (quantity(record, metric) ?? 0))
    }
    return { rows, series, buckets: [...buckets.values()], start, size, silent }
  }, [records, metric, group, from, until, t])

  const total = rows.reduce((sum, row) => sum + (row.sums.get(metric) ?? 0), 0)
  const sum = (name: string): Column<Row> => ({
    id: name, label: t(`metric.${name}` as "metric.calls", { defaultValue: name }), numeric: true,
    cell: (row) => <span title={format.number(row.sums.get(name))}>{format.compact(row.sums.get(name))}</span>,
    sort: (row) => row.sums.get(name) ?? null,
  })
  const columns: Column<Row>[] = [
    {
      id: "group", label: t(`filter.${group}`), primary: true, sort: (row) => row.key,
      cell: (row) => (
        <button type="button" className="link" onClick={() => onFilter(row.key)} disabled={!row.key}
          onMouseEnter={() => setPointed(row.color ? row.key : REST)} onMouseLeave={() => setPointed(null)}
          onFocus={() => setPointed(row.color ? row.key : REST)} onBlur={() => setPointed(null)}>
          <Swatch color={row.color} />{row.key || t("usage.none")}
        </button>
      ),
    },
    {
      id: "share", label: t("usage.share"), aside: true, numeric: true, sort: (row) => row.sums.get(metric) ?? null,
      cell: (row) => <span className="share">
        <i style={{ width: `${total ? ((row.sums.get(metric) ?? 0) / total) * 100 : 0}%` }} />
        {total ? format.percent((row.sums.get(metric) ?? 0) / total) : "–"}
      </span>,
    },
    ...[...new Set([metric, ...MAIN])].map(sum),
  ]
  return (
    <>
      <Columns label={metricLabel} series={series} buckets={buckets} from={start} until={until} size={size}
        format={format.compact} highlight={pointed} />
      {silent > 0 && <p className="coverage">{t("usage.silent", { count: silent, metric: metricLabel })}</p>}
      <Table label={t("usage.breakdown")} columns={columns} rows={rows} rowKey={(row) => row.key} />
    </>
  )
}

function Records({ records }: { records: UsageRecord[] }) {
  const { t } = useTranslation()
  const format = useFormat()
  const tokens = (name: string): Column<UsageRecord> => ({
    id: name, label: t(`metric.${name}` as "metric.calls", { defaultValue: name }), numeric: true,
    cell: (record) => format.number(record.usage.quantities[name]), sort: (record) => record.usage.quantities[name] ?? null,
  })
  const columns: Column<UsageRecord>[] = [
    {
      id: "model", label: t("filter.model"), primary: true, sort: (record) => record.model,
      cell: (record) => <Link to={to("requests", record.downstream_ids[0] ?? record.upstream_id)}>{record.model ?? record.operation}</Link>,
    },
    { id: "ended", label: t("usage.ended"), aside: true, numeric: true, sort: (record) => record.ended_at_ms, cell: (record) => format.minute(record.ended_at_ms) },
    { id: "provider", label: t("filter.provider"), cell: (record) => record.provider, sort: (record) => record.provider },
    { id: "user", label: t("filter.user_id"), cell: (record) => record.identity.user_id ?? "–", sort: (record) => record.identity.user_id },
    tokens("input_tokens"), tokens("cache_read_tokens"), tokens("output_tokens"),
    { id: "complete", label: t("usage.completeness"), cell: (record) => t(`completeness.${record.usage.completeness}`) },
  ]
  return <Table label={t("usage.records")} columns={columns} rows={records} rowKey={(record) => record.id} />
}
