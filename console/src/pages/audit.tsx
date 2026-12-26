import { useInfiniteQuery } from "@tanstack/react-query"
import { RefreshCw } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useUsers } from "@/api/queries"
import type { AuditEvent } from "@/api/types"
import { useFormat } from "@/lib/format"
import { useParams } from "@/lib/router"
import { IconButton, SelectField, TextField } from "@/ui/controls"
import { Page } from "@/ui/page"
import { Empty, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { OPERATIONS } from "./audit-operations"

const PAGE = 500

const known = (operation: string): operation is keyof typeof OPERATIONS => operation in OPERATIONS

export function AuditPage() {
  const { t } = useTranslation()
  const format = useFormat()
  const users = useUsers()
  const [params, update] = useParams()
  const [object, setObject] = useState(params.get("object") ?? "")
  const filter = {
    user_id: params.get("user_id"), operation: params.get("operation"), object: params.get("object"),
    succeeded: params.get("result") ? params.get("result") === "succeeded" : null,
  }
  const result = useInfiniteQuery({
    queryKey: ["audit", filter],
    queryFn: ({ pageParam, signal }) => call("GET /operator/audit", { query: { ...filter, before: pageParam, limit: PAGE }, signal }),
    initialPageParam: null as number | null,
    getNextPageParam: (page) => (page.length === PAGE ? page.at(-1)?.id : null),
    placeholderData: (previous) => previous,
  })
  const nameOf = (id: string | null) => users.data?.find((user) => user.id === id)?.username ?? id
  const label = (operation: string) => known(operation) ? t(`audit.${OPERATIONS[operation]}`) : operation
  const columns: Column<AuditEvent>[] = [
    {
      id: "action", label: t("audit.action"), primary: true,
      cell: ({ operation }) => <span title={operation}>{known(operation) ? label(operation) : <code>{operation}</code>}</span>,
    },
    {
      id: "result", label: t("requests.outcome"), aside: true,
      cell: ({ status }) => status < 400 ? t("outcome.succeeded") : <Status tone="fault">{t("outcome.failed")} {status}</Status>,
    },
    { id: "object", label: t("audit.object"), cell: (event) => event.object ? <code>{event.object}</code> : "–" },
    { id: "detail", label: t("audit.detail"), cell: (event) => event.detail ?? "–" },
    {
      id: "user", label: t("filter.user_id"),
      cell: (event) => (
        <span className="whitespace-nowrap">
          {nameOf(event.user_id) ?? t("audit.nobody")}
          {event.key_id && <small className="block text-muted-foreground">{t("audit.key")} <code>{event.key_id}</code></small>}
          {event.organization_id && <small className="block text-muted-foreground">{t("audit.organization")} {event.organization_id}</small>}
        </span>
      ),
    },
    { id: "address", label: t("audit.address"), cell: (event) => event.client_ip ? <code className="whitespace-nowrap">{event.client_ip}</code> : "–" },
    {
      id: "time", label: t("audit.time"), numeric: true,
      cell: (event) => <time dateTime={new Date(event.at_ms).toISOString()} title={format.dateTime(event.at_ms)}>{format.seconds(event.at_ms)}</time>,
    },
  ]
  return (
    <Page title={t("nav.audit")} note={t("audit.note")} tools={
      <IconButton icon={RefreshCw} label={t("action.refresh")} disabled={result.isFetching} onClick={() => void result.refetch()} />
    }>
      <form className="filter-bar" onSubmit={(event) => {
        event.preventDefault()
        update({ object: object.trim() || null })
      }}>
        <SelectField searchable label={t("filter.user_id")} value={params.get("user_id") ?? ""} onChange={(user_id) => update({ user_id })}
          options={[{ value: "", label: t("filter.any") }, ...(users.data ?? []).map((user) => ({ value: user.id, label: user.username }))]} />
        <SelectField searchable label={t("audit.action")} value={params.get("operation") ?? ""} onChange={(operation) => update({ operation })}
          options={[{ value: "", label: t("filter.any") }, ...Object.keys(OPERATIONS).map((value) => ({ value, label: label(value) }))]} />
        <SelectField label={t("requests.outcome")} value={params.get("result") ?? ""} onChange={(value) => update({ result: value })}
          options={[
            { value: "", label: t("filter.any") }, { value: "succeeded", label: t("outcome.succeeded") }, { value: "failed", label: t("outcome.failed") },
          ]} />
        <TextField code label={t("audit.object")} value={object} onChange={setObject}
          onBlur={() => update({ object: object.trim() || null })} />
      </form>
      <Loaded result={result} permission="view_logs" rows={10}>
        {({ pages }) => {
          const rows = pages.flat()
          return rows.length
            ? <Table label={t("nav.audit")} columns={columns} rows={rows} rowKey={(event) => String(event.id)} scope={params.toString()} busy={result.isFetchingNextPage}
                more={result.hasNextPage ? () => void result.fetchNextPage() : undefined} />
            : <Empty title={t("audit.empty")} />
        }}
      </Loaded>
    </Page>
  )
}
