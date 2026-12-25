import { useTranslation } from "react-i18next"
import type { UsageRecord } from "@/api/types"
import { Swatch } from "@/charts/columns"
import { useNames } from "@/lib/credentials"
import { useFormat } from "@/lib/format"
import { CALLS, tally, TOKENS, usedLifetimes, type Tally } from "@/lib/usage"
import { Table, type Column } from "@/ui/table"
import { useMetricLabel } from "./ledger"

export const GROUPS = {
  model: (record: UsageRecord) => record.model,
  provider: (record: UsageRecord) => record.provider,
  credential_id: (record: UsageRecord) => record.credential_id,
  tier: (record: UsageRecord) => record.usage.actual_service_tier,
  user_id: (record: UsageRecord) => record.identity.user_id,
  key_id: (record: UsageRecord) => record.identity.key_id,
  operation: (record: UsageRecord) => record.operation,
}
export type Group = keyof typeof GROUPS

export interface GroupRow extends Tally {
  /** Empty if the calls do not name one. */
  key: string
  /** Index of a series colour. 0 is the rest. */
  color: number
}

const TOP = 5

export const amount = (row: Tally, metric: string) => row.sums.get(metric)?.value

/** Largest first by the chosen metric. Only the first few have a colour of their own. */
export function groupBy(records: UsageRecord[], repeats: ReadonlySet<string>, group: Group, metric: string): GroupRow[] {
  const members = new Map<string, UsageRecord[]>()
  for (const record of records) {
    const key = GROUPS[group](record) ?? ""
    const list = members.get(key)
    if (list) list.push(record)
    else members.set(key, [record])
  }
  return [...members]
    .map(([key, list]) => ({ key, color: 0, ...tally(list, repeats) }))
    .sort((a, b) => (amount(b, metric) ?? -1) - (amount(a, metric) ?? -1))
    .map((row, i) => ({ ...row, color: i < TOP ? i + 1 : 0 }))
}

export function Breakdown({ rows, all, group, groupLabel, metric, colored, onFilter, onPoint }: {
  rows: GroupRow[]
  all: Tally
  group: Group
  groupLabel: string
  metric: string
  /** The chart uses the colours of the groups. */
  colored: boolean
  onFilter: (value: string) => void
  onPoint: (row: GroupRow | null) => void
}) {
  const { t } = useTranslation()
  const format = useFormat()
  const label = useMetricLabel()
  const names = useNames()
  const total = amount(all, metric)

  const sum = (name: string): Column<GroupRow> => ({
    id: name, label: label(name), numeric: true,
    cell: (row) => <span title={format.number(amount(row, name))}>{format.compact(amount(row, name))}</span>,
    sort: (row) => amount(row, name) ?? -1,
  })
  const shown = [...new Set([
    metric, CALLS, TOKENS, "input_tokens", "cache_read_tokens", "cache_write_tokens", ...usedLifetimes(all), "output_tokens", "reasoning_tokens",
  ])]
  const columns: Column<GroupRow>[] = [
    {
      id: group, label: groupLabel, primary: true, sort: (row) => row.key,
      cell: (row) => (
        <button type="button" className="link" onClick={() => onFilter(row.key)} disabled={!row.key}
          onMouseEnter={() => onPoint(row)} onMouseLeave={() => onPoint(null)} onFocus={() => onPoint(row)} onBlur={() => onPoint(null)}>
          {colored && <Swatch color={row.color} />}{names.of(group, row.key) || t("usage.none")}
        </button>
      ),
    },
    {
      id: "share", label: t("usage.share"), aside: true, numeric: true, sort: (row) => amount(row, metric) ?? -1,
      cell: (row) => {
        const value = amount(row, metric)
        const share = total && value !== undefined ? value / total : null
        return <span className="share"><i style={{ width: `${(share ?? 0) * 100}%` }} />{format.percent(share)}</span>
      },
    },
    ...shown.map(sum),
    { id: "hitRate", label: t("usage.hitRate"), numeric: true, cell: (row) => format.percent(row.hitRate), sort: (row) => row.hitRate ?? -1 },
    ...(all.incomplete ? [{
      id: "incomplete", label: t("usage.incomplete"), numeric: true,
      cell: (row: GroupRow) => format.number(row.incomplete), sort: (row: GroupRow) => row.incomplete,
    }] : []),
  ]
  return <div className="usage-table"><Table label={t("usage.breakdown")} columns={columns} rows={rows} rowKey={(row) => row.key} /></div>
}
