import { useState } from "react"
import { useTranslation } from "react-i18next"
import { session } from "@/api/client"
import { hosted } from "@/api/transport"
import type { UsageRecord } from "@/api/types"
import { useNames } from "@/lib/credentials"
import { useFormat } from "@/lib/format"
import { to } from "@/lib/router"
import { quantity, tally, usedLifetimes } from "@/lib/usage"
import { CopyButton, Link } from "@/ui/controls"
import { Dialog } from "@/ui/dialog"
import { Facts } from "@/ui/page"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { Ledger, useMetricLabel } from "./ledger"

const NONE: ReadonlySet<string> = new Set()

/** Metered calls, one row each. A row opens everything known about its usage. */
export function Calls({ records, more, busy }: { records: UsageRecord[]; more?: () => void; busy?: boolean }) {
  const { t } = useTranslation()
  const format = useFormat()
  const names = useNames()
  const label = useMetricLabel()
  const [open, setOpen] = useState<UsageRecord | null>(null)

  const tokens = (metric: string): Column<UsageRecord> => ({
    id: metric, label: label(metric), numeric: true,
    cell: ({ usage }) => format.number(quantity(usage, metric)),
    // Calls without a report go last when the largest come first.
    sort: ({ usage }) => quantity(usage, metric) ?? -1,
  })
  const columns: Column<UsageRecord>[] = [
    {
      id: "model", label: t("filter.model"), primary: true, sort: (record) => record.model,
      cell: (record) => <button type="button" className="link" aria-haspopup="dialog" onClick={() => setOpen(record)}>{record.model ?? record.operation}</button>,
    },
    {
      id: "ended", label: t("usage.ended"), aside: true, sort: (record) => record.ended_at_ms,
      cell: (record) => <time dateTime={new Date(record.ended_at_ms).toISOString()} title={format.dateTime(record.ended_at_ms)}>{format.minute(record.ended_at_ms)}</time>,
    },
    { id: "provider", label: t("filter.provider"), cell: (record) => names.provider(record.provider), sort: (record) => record.provider },
    { id: "credential", label: t("filter.credential_id"), cell: (record) => names.credential(record.credential_id), sort: (record) => record.credential_id },
    { id: "tier", label: t("usage.tier"), cell: ({ usage }) => usage.actual_service_tier ?? "–", sort: ({ usage }) => usage.actual_service_tier },
    ...["input_tokens", "cache_read_tokens", "cache_write_tokens", ...usedLifetimes(tally(records, NONE)), "output_tokens", "reasoning_tokens"].map(tokens),
    ...(records.some(({ usage }) => usage.completeness !== "complete") ? [{
      id: "report", label: t("usage.completeness"), sort: (record: UsageRecord) => record.usage.completeness,
      cell: (record: UsageRecord) => <Completeness usage={record.usage} />,
    }] : []),
  ]
  return (
    <div className="usage-table">
      <Table opens label={t("usage.records")} columns={columns} rows={records} rowKey={(record) => record.id} more={more} busy={busy} />
      {open && <CallDialog record={open} onClose={() => setOpen(null)} />}
    </div>
  )
}

function Completeness({ usage }: Pick<UsageRecord, "usage">) {
  const { t } = useTranslation()
  const text = t(`completeness.${usage.completeness}`)
  return usage.completeness === "partial" ? <Status tone="caution">{text}</Status> : <span>{text}</span>
}

function CallDialog({ record, onClose }: { record: UsageRecord; onClose: () => void }) {
  const { t } = useTranslation()
  const format = useFormat()
  const names = useNames()
  const { usage, identity, timing } = record
  const { request } = usage
  const logs = [...(record.downstream_id ? [[t("side.client"), record.downstream_id] as const] : []), [t("side.upstream"), record.upstream_id] as const]
  /** What was asked for and what the vendor used, or one value if they agree. */
  const pair = (asked: string | null, used: string | null) =>
    asked && used && asked !== used ? t("usage.changed", { asked, used }) : used ?? (asked ? t("usage.askedOnly", { asked }) : null)
  const operator = hosted || session.get()?.administrator
  const facts: [string, React.ReactNode][] = [
    [t("usage.ended"), format.dateTime(record.ended_at_ms)],
    [t("requests.duration"), format.duration(record.ended_at_ms - record.started_at_ms)],
    [t("requests.firstOutput"), timing.first_output_at_ms && format.duration(timing.first_output_at_ms - record.started_at_ms)],
    [t("filter.operation"), <code key="operation">{record.operation}</code>],
    [t("filter.model"), usage.response_model && usage.response_model !== record.model
      ? t("usage.changed", { asked: record.model ?? "–", used: usage.response_model }) : record.model],
    [t("usage.tier"), pair(request.service_tier, usage.actual_service_tier)],
    [t("usage.size"), pair(request.size, usage.actual_size)],
    [t("usage.quality"), pair(request.quality, usage.actual_quality)],
    [t("filter.provider"), operator ? <Link key="provider" to={to("providers", record.provider)}>{names.provider(record.provider)}</Link> : record.provider],
    [t("filter.credential_id"), operator ? <Link key="credential" to={to("credentials", record.credential_id)}>{names.credential(record.credential_id)}</Link> : record.credential_id],
    [t("filter.user_id"), identity.user_id],
    [t("filter.key_id"), identity.key_id && <code>{identity.key_id}</code>],
    [t("usage.completeness"), <Completeness key="completeness" usage={usage} />],
    [t("nav.requests"), !operator ? null : <span key="logs" className="list">{logs.map(([side, id]) => <Link key={id} to={to("requests", id)}>{side}</Link>)}</span>],
  ]
  return (
    <Dialog wide title={record.model ?? record.operation} onClose={onClose}
      footer={<CopyButton value={JSON.stringify(record, null, 2)} label={t("usage.copy")} />}>
      <Ledger tally={tally([record], NONE)} />
      <Facts items={facts.filter(([, value]) => value !== null && value !== "")} />
      {operator && Object.keys(usage.reported ?? {}).length > 0 && <section className="section">
        <h3>{t("usage.reported")}</h3>
        <Facts items={Object.entries(usage.reported).map(([name, value]) => [name, value])} />
      </section>}
      {(record.exchanges?.length ?? 0) > 1 && <VendorCalls record={record} />}
    </Dialog>
  )
}

/** The vendor calls behind one metered call. Their sum is already in its usage. */
function VendorCalls({ record }: { record: UsageRecord }) {
  const { t } = useTranslation()
  const format = useFormat()
  const label = useMetricLabel()
  const rows = (record.exchanges ?? []).map((exchange, i) => ({ ...exchange, number: i + 1 }))
  type Row = (typeof rows)[number]
  const columns: Column<Row>[] = [
    { id: "number", label: t("usage.vendorCall"), primary: true, cell: (row) => `${row.number}. ${row.method}` },
    { id: "status", label: t("filter.status"), aside: true, cell: (row) => row.status ?? "–" },
    { id: "duration", label: t("requests.duration"), numeric: true, cell: (row) => format.duration(row.ended_at_ms && row.ended_at_ms - row.started_at_ms) },
    ...["input_tokens", "cache_read_tokens", "cache_write_tokens", "output_tokens"].map((metric): Column<Row> => ({
      id: metric, label: label(metric), numeric: true, cell: (row) => format.number(quantity(row, metric)),
    })),
  ]
  return <Table label={t("usage.vendorCalls")} columns={columns} rows={rows} rowKey={(row) => String(row.number)} />
}
