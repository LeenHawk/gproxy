import { useTranslation } from "react-i18next"
import { useKeys, useOwnRequests } from "@/api/queries"
import { OUTCOMES, type OwnRequest } from "@/api/types"
import { useFormat } from "@/lib/format"
import { organization } from "@/lib/preferences"
import { useParams } from "@/lib/router"
import { useStore } from "@/lib/store"
import { useWindow } from "@/lib/window"
import { AccountSelect } from "@/ui/account-select"
import { SelectField } from "@/ui/controls"
import { Coverage } from "@/ui/coverage"
import { OUTCOME_TONES } from "@/ui/outcome"
import { Page } from "@/ui/page"
import { Empty, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { WindowControl } from "@/ui/window-control"

const since = (request: OwnRequest, end: number | null) => end === null ? null : end - request.started_at_ms

/** What a user called as the chosen account, without how it was served. */
export function OwnRequestsPage() {
  const { t } = useTranslation()
  const format = useFormat()
  const selected = useStore(organization)
  const window = useWindow()
  const [params, update] = useParams()
  const keys = useKeys(selected, false)
  const result = useOwnRequests(selected, {
    outcome: OUTCOMES.find((value) => value === params.get("outcome")),
    from_ms: window.from, until_ms: window.until,
  })
  const names = new Map(keys.data?.pages.flatMap((page) => page.items).map((key) => [key.id, key.name]))
  const more = result.hasNextPage ? () => void result.fetchNextPage() : undefined
  const columns: Column<OwnRequest>[] = [
    { id: "model", label: t("filter.model"), primary: true, sort: (r) => r.model, cell: (r) => r.model ?? r.operation ?? t("requests.unnamed") },
    {
      id: "outcome", label: t("requests.outcome"), aside: true, sort: (r) => r.outcome,
      cell: (r) => <Status tone={OUTCOME_TONES[r.outcome]}>{[t(`outcome.${r.outcome}`), r.status].filter(Boolean).join(" ")}</Status>,
    },
    { id: "operation", label: t("filter.operation"), sort: (r) => r.operation, cell: (r) => <code>{r.operation ?? "–"}</code> },
    { id: "key", label: t("ownRequests.key"), sort: (r) => r.key_id, cell: (r) => r.key_id ? names.get(r.key_id) || <code>{r.key_id}</code> : "–" },
    {
      id: "started", label: t("requests.started"), numeric: true, sort: (r) => r.started_at_ms,
      cell: (r) => <time dateTime={new Date(r.started_at_ms).toISOString()} title={format.dateTime(r.started_at_ms)}>{format.seconds(r.started_at_ms)}</time>,
    },
    { id: "first", label: t("requests.firstOutput"), numeric: true, sort: (r) => since(r, r.first_output_at_ms), cell: (r) => format.duration(since(r, r.first_output_at_ms)) },
    { id: "duration", label: t("requests.duration"), numeric: true, sort: (r) => since(r, r.ended_at_ms), cell: (r) => format.duration(since(r, r.ended_at_ms)) },
    { id: "id", label: t("ownRequests.id"), cell: (r) => <code>{r.id}</code> },
  ]
  return (
    <Page title={t("nav.requests")} tools={<WindowControl window={window} busy={result.isFetching} />}>
      <div className="filter-bar">
        <AccountSelect />
        <SelectField
          label={t("requests.outcome")} value={params.get("outcome") ?? ""}
          options={[{ value: "", label: t("filter.any") }, ...OUTCOMES.map((value) => ({ value, label: t(`outcome.${value}`) }))]}
          onChange={(outcome) => update({ outcome })}
        />
      </div>
      <Loaded result={result} permission="view_usage" rows={10}>
        {({ pages }) => {
          const rows = pages.flat()
          return rows.length
            ? <>
                <Coverage count={rows.length} oldest={rows.at(-1)?.started_at_ms} busy={result.isFetchingNextPage} more={more} />
                <Table label={t("nav.requests")} columns={columns} rows={rows} rowKey={(r) => r.id} scope={`${selected} ${params}`} more={more} busy={result.isFetchingNextPage} />
              </>
            : <Empty title={t("requests.empty")}><p>{t("requests.emptyFilter")}</p></Empty>
        }}
      </Loaded>
    </Page>
  )
}
