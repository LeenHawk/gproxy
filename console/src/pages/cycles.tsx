import { useInfiniteQuery } from "@tanstack/react-query"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import type { AllowanceCycle } from "@/api/types"
import { useCredentialNames } from "@/lib/credentials"
import { useFormat } from "@/lib/format"
import { Button } from "@/ui/controls"
import { Section } from "@/ui/page"
import { Loaded } from "@/ui/states"
import { Table, type Column } from "@/ui/table"

const PAGE = 50
/** A smaller share is too coarse to infer the whole allowance from. */
const TELLING = 100_000

/** What was spent in each period of an allowance. Periods of different limits overlap. */
export function Cycles({ credential }: { credential?: string }) {
  const { t } = useTranslation()
  const format = useFormat()
  const names = useCredentialNames()
  const result = useInfiniteQuery({
    queryKey: ["cycles", credential ?? null],
    queryFn: ({ pageParam, signal }) =>
      call("GET /operator/cycles", { query: { credential_id: credential, limit: PAGE, ...pageParam }, signal }),
    initialPageParam: null as { before_ms: number; before_id: string } | null,
    getNextPageParam: (page) => {
      const last = page.at(-1)
      return page.length === PAGE && last ? { before_ms: last.starts_at_ms, before_id: last.id } : null
    },
  })
  const cost = ({ cost }: AllowanceCycle) => Object.entries(cost).map(([currency, nanos]) => format.money(nanos ?? 0, currency)).join(", ")
  const columns: Column<AllowanceCycle>[] = [
    ...(credential ? [] : [{
      id: "credential", label: t("filter.credential_id"),
      cell: ({ credential_id: id }: AllowanceCycle) => names.has(id) ? names.get(id) : <span className="faint">{t("cycles.deleted", { id })}</span>,
    }]),
    { id: "dimension", label: t("limit.name"), primary: true, cell: ({ dimension }) => <code>{dimension}</code> },
    {
      id: "period", label: t("cycles.period"),
      cell: ({ starts_at_ms: starts, ends_at_ms: ends, closed_at_ms: closed, estimated }) => <>
        {estimated && "≈ "}{format.minute(starts)} – {closed === null ? t("cycles.present", { time: format.minute(ends) }) : format.minute(closed)}
      </>,
    },
    { id: "opened", label: t("cycles.opened"), cell: ({ opened_by: by }) => t(`cycles.by_${by}`, { defaultValue: by }) },
    { id: "used", label: t("limit.used"), numeric: true, cell: ({ used }) => format.percent(used === null ? null : used / 1e6) },
    { id: "cost", label: t("cycles.cost"), numeric: true, cell: (item) => cost(item) || "–" },
    {
      id: "whole", label: t("cycles.whole"), numeric: true,
      cell: ({ used, cost }) => used !== null && used >= TELLING && cost.USD ? `≈ ${format.money(cost.USD * 1e6 / used, "USD")}` : "–",
    },
  ]
  return (
    <Section title={t("cycles.title")} note={t("cycles.note")}>
      <Loaded result={result} permission="view_billing" rows={3}>
        {({ pages }) => {
          const rows = pages.flat()
          return rows.length ? <>
            <Table label={t("cycles.title")} columns={columns} rows={rows} rowKey={({ id }) => id} />
            {result.hasNextPage && <Button className="mt-3" busy={result.isFetchingNextPage} onClick={() => void result.fetchNextPage()}>{t("table.more")}</Button>}
          </> : <p className="hint">{t("cycles.none")}</p>
        }}
      </Loaded>
    </Section>
  )
}
