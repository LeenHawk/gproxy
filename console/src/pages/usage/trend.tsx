import { useMemo } from "react"
import type { UsageRecord } from "@/api/types"
import { useTranslation } from "react-i18next"
import { useNames } from "@/lib/credentials"
import { bucketing, Columns, Swatch, type Bucket, type Series } from "@/charts/columns"
import { useFormat } from "@/lib/format"
import { CALLS, KINDS, quantity, TOKENS, type Tally } from "@/lib/usage"
import { amount, GROUPS, type Group, type GroupRow } from "./breakdown"
import { KIND_COLOR, useMetricLabel } from "./ledger"

const REST = "\0rest"

/** All tokens are stacked by kind, any single metric by group. */
export function Trend({ records, repeats, rows, all, group, metric, from, until, pointed }: {
  records: UsageRecord[]
  repeats: ReadonlySet<string>
  rows: GroupRow[]
  all: Tally
  group: Group
  metric: string
  from: number
  until: number
  pointed: GroupRow | null
}) {
  const { t } = useTranslation()
  const names = useNames()
  const format = useFormat()
  const label = useMetricLabel()
  const byKind = metric === TOKENS

  const { buckets, size } = useMemo(() => {
    const { size, start } = bucketing(from, until)
    const colored = new Set(rows.filter((row) => row.color).map((row) => row.key))
    const buckets = new Map<number, Bucket>()
    for (let at = start(from); at < until; at += size) buckets.set(at, { at, values: new Map() })
    for (const record of records) {
      if (repeats.has(record.id) && metric !== CALLS) continue
      const values = buckets.get(start(record.ended_at_ms))?.values
      const put = (key: string, name: string) => values?.set(key, (values.get(key) ?? 0) + (quantity(record.usage, name) ?? 0))
      const key = GROUPS[group](record) ?? ""
      if (byKind) KINDS.forEach((kind) => put(kind, kind))
      else put(colored.has(key) ? key : REST, metric)
    }
    return { buckets: [...buckets.values()], size }
  }, [records, repeats, rows, group, metric, byKind, from, until])

  const rest = rows.filter((row) => !row.color)
  const series: (Series & { value: number | undefined })[] = byKind
    ? KINDS.map((kind) => ({ key: kind, label: label(kind), color: KIND_COLOR[kind]!, value: amount(all, kind) }))
    : [
        ...rows.filter((row) => row.color).map((row) => ({ key: row.key, label: names.of(group, row.key) || t("usage.none"), color: row.color, value: amount(row, metric) })),
        ...(rest.length ? [{ key: REST, label: t("usage.rest"), color: 0, value: rest.reduce((sum, row) => sum + (amount(row, metric) ?? 0), 0) }] : []),
      ]

  return (
    <figure className="usage-trend">
      <figcaption>{label(metric)}</figcaption>
      <Columns label={label(metric)} series={series} buckets={buckets} from={from} until={until} size={size}
        format={format.compact} highlight={pointed && !byKind ? (pointed.color ? pointed.key : REST) : null} />
      <ul className="plot-key">
        {series.map(({ key, label, color, value }) => <li key={key}><Swatch color={color} />{label} <b>{format.compact(value)}</b></li>)}
      </ul>
    </figure>
  )
}
