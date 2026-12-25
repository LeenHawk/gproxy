import { useMemo } from "react"
import { useTranslation } from "react-i18next"
import { useAccount, useBilling, usePending } from "@/api/queries"
import type { Amounts, BillingStats, Dimension, LedgerSide, LedgerUnit, PendingState } from "@/api/types"
import { bucketing, Columns, type Bucket } from "@/charts/columns"
import { useNames } from "@/lib/credentials"
import { useFormat } from "@/lib/format"
import { organization } from "@/lib/preferences"
import { to, useParams } from "@/lib/router"
import { useStore } from "@/lib/store"
import { useWindow } from "@/lib/window"
import { AccountSelect } from "@/ui/account-select"
import { Link, Segments, SelectField } from "@/ui/controls"
import { Page, Section } from "@/ui/page"
import { Empty, Loaded } from "@/ui/states"
import { Table, type Column } from "@/ui/table"
import { WindowControl } from "@/ui/window-control"

const DIMENSIONS = ["model", "provider", "user", "key", "operation", "price_rule", "outcome"] as const
type Group = (typeof DIMENSIONS)[number]
const STATES: PendingState[] = ["unknown", "sent", "open"]

const totalOf = (amounts: Amounts) => amounts.confirmed + amounts.contract + amounts.estimated + amounts.adjusted

export function BillingPage() {
  const { t } = useTranslation()
  const window = useWindow("7d")
  const [params, update] = useParams()
  const account = useStore(organization)
  const role = useAccount().data?.organizations.find((item) => item.organization.id === account)?.role
  const members = role !== undefined && role !== "member"
  const chosen = params.get("group") as Group | null
  const group = chosen && DIMENSIONS.includes(chosen) ? chosen : "model"
  const { size, offset, start } = bucketing(window.from, window.until)
  const body = { from_ms: window.from, until_ms: window.until, all_members: members }
  const split = useBilling(account, { ...body, by: group })
  const time: Dimension = { time: { width_ms: size, offset_ms: offset } }
  const trend = useBilling(account, { ...body, by: time })

  return (
    <Page title={t("nav.billing")} note={t(members ? "billing.noteMembers" : "billing.note")}
      tools={<WindowControl window={window} busy={split.isFetching} />}>
      <div className="filter-bar">
        <AccountSelect />
        <SelectField label={t("usage.group")} value={group}
          options={DIMENSIONS.map((value) => ({ value, label: t(`dimension.${value}`) }))}
          onChange={(value) => update({ group: value })} />
      </div>
      <Loaded result={trend} permission="view_billing" rows={8}>
        {(stats) => stats.length
          ? <Trend stats={stats} from={window.from} until={window.until} size={size} start={start} />
          : <Empty title={t("billing.empty")}><p>{t("billing.emptyBody")}</p></Empty>}
      </Loaded>
      {split.data && split.data.length > 0 && <Split stats={split.data} group={group} />}
      <Pending />
    </Page>
  )
}

/** One chart per currency, since amounts are never added across them. */
function Trend({ stats, from, until, size, start }: {
  stats: BillingStats[]
  from: number
  until: number
  size: number
  start: (at: number) => number
}) {
  const { t } = useTranslation()
  const format = useFormat()
  const charts = useMemo(() => {
    const currencies = [...new Set(stats.flatMap((row) => Object.keys(row.amounts)))]
    const buckets = (value: (row: BillingStats) => number) => {
      const found = new Map<number, Bucket>()
      for (let at = start(from); at < until; at += size) found.set(at, { at, values: new Map() })
      for (const row of stats) found.get(Number(row.key))?.values.set("", value(row))
      return [...found.values()]
    }
    return currencies.length
      ? currencies.map((currency) => ({ currency, buckets: buckets((row) => (row.amounts[currency] ? totalOf(row.amounts[currency]) : 0)) }))
      : [{ currency: null, buckets: buckets((row) => row.units) }]
  }, [stats, from, until, size, start])
  return charts.map(({ currency, buckets }) => {
    const sum = buckets.reduce((total, bucket) => total + (bucket.values.get("") ?? 0), 0)
    const write = currency ? (value: number) => format.money(value, currency) : format.number
    return (
      <Section key={currency} title={currency ? t("billing.charged", { currency }) : t("billing.units")} note={write(sum)}>
        <Columns label={currency ?? t("billing.units")} series={[{ key: "", label: "", color: 1 }]}
          buckets={buckets} from={from} until={until} size={size} format={write} />
      </Section>
    )
  })
}

function Split({ stats, group }: { stats: BillingStats[]; group: Group }) {
  const { t } = useTranslation()
  const format = useFormat()
  const names = useNames()
  const currencies = [...new Set(stats.flatMap((row) => Object.keys(row.amounts)))]
  const count = (name: "units" | "succeeded" | "failed" | "unknown" | "unpriced"): Column<BillingStats> => ({
    id: name, label: t(`billing.${name}`), numeric: true, cell: (row) => format.number(row[name]), sort: (row) => row[name],
  })
  const columns: Column<BillingStats>[] = [
    { id: "key", label: t(`dimension.${group}`), primary: true, cell: (row) => row.key === null ? t("usage.none") : group === "provider" ? names.provider(row.key) : row.key, sort: (row) => row.key },
    ...currencies.map((currency): Column<BillingStats> => ({
      id: currency, label: currency, numeric: true, aside: currency === currencies[0],
      cell: (row) => (row.amounts[currency] ? format.money(totalOf(row.amounts[currency]), currency) : "–"),
      sort: (row) => (row.amounts[currency] ? totalOf(row.amounts[currency]) : null),
    })),
    count("units"), count("succeeded"), count("failed"), count("unknown"), count("unpriced"),
  ]
  return <Table label={t("usage.breakdown")} columns={columns} rows={stats} rowKey={(row) => row.key ?? ""} />
}

function Pending() {
  const { t } = useTranslation()
  const format = useFormat()
  const names = useNames()
  const [params, update] = useParams()
  const side: LedgerSide = params.get("side") === "cost" ? "cost" : "sale"
  const state = STATES.find((value) => value === params.get("state")) ?? "unknown"
  const result = usePending({ side, state })
  const units = result.data?.pages.flat() ?? []
  const columns: Column<LedgerUnit>[] = [
    {
      id: "model", label: t("filter.model"), primary: true, sort: (unit) => unit.model,
      cell: (unit) => <Link to={to("requests", unit.id)}>{unit.model ?? unit.operation}</Link>,
    },
    { id: "opened", label: t("billing.opened"), numeric: true, aside: true, cell: (unit) => format.minute(unit.opened_at_ms), sort: (unit) => unit.opened_at_ms },
    { id: "user", label: t("filter.user_id"), cell: (unit) => unit.identity?.user_id ?? "–", sort: (unit) => unit.identity?.user_id ?? null },
    { id: "provider", label: t("filter.provider"), cell: (unit) => unit.provider ? names.provider(unit.provider) : "–", sort: (unit) => unit.provider },
    { id: "rule", label: t("dimension.price_rule"), cell: (unit) => unit.quote?.rule_id ?? "–" },
    { id: "note", label: t("billing.reason"), cell: (unit) => unit.note ?? "–" },
  ]
  return (
    <Section title={t("billing.pending")} note={t(`billing.state_${state}`)}
      tools={<>
        <SelectField label={t("billing.state")} value={state} onChange={(value) => update({ state: value })}
          options={STATES.map((value) => ({ value, label: t(`pendingState.${value}`) }))} />
        <Segments<LedgerSide> label={t("billing.side")} value={side} onChange={(value) => update({ side: value })}
          options={[{ value: "sale", label: t("billing.sale") }, { value: "cost", label: t("billing.cost") }]} />
      </>}>
      <Loaded result={result} permission={side === "sale" ? "view_billing" : "view_costs"}>
        {() => units.length
          ? <Table label={t("billing.pending")} columns={columns} rows={units} rowKey={(unit) => unit.id} busy={result.isFetchingNextPage}
              more={result.hasNextPage ? () => void result.fetchNextPage() : undefined} />
          : <Empty title={t("billing.pendingEmpty")} />}
      </Loaded>
    </Section>
  )
}
