import { useMemo, useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { ApiError } from "@/api/client"
import { useConfig, useConfigStatus, useLogs, usePending, useUpstreams, useUsage } from "@/api/queries"
import type { Upstream } from "@/api/types"
import { Meter } from "@/charts/meter"
import { RequestPlot, RequestPlotKey } from "@/charts/request-plot"
import { RouteTableView, TrackMap } from "@/charts/track-map"
import { useFormat } from "@/lib/format"
import { buildRoutes } from "@/lib/routes"
import { navigate, to } from "@/lib/router"
import { health, isOutdated, problems, resetsAt, usedShare } from "@/lib/upstream"
import { useWindow } from "@/lib/window"
import { Button, Link } from "@/ui/controls"
import { Coverage } from "@/ui/coverage"
import { Page, Section } from "@/ui/page"
import { ProblemText } from "@/ui/problem"
import { Empty, ErrorState, Loaded, Loading } from "@/ui/states"
import { Mark, Status, type Tone } from "@/ui/status"
import { WindowControl } from "@/ui/window-control"

export function OverviewPage() {
  const { t } = useTranslation()
  const window = useWindow()
  const [asTable, setAsTable] = useState(false)
  const filter = { from_ms: window.from, until_ms: window.until }
  const config = useConfig()
  const usage = useUsage(filter)
  const requests = useLogs({ side: "downstream", ...filter })
  const upstreams = useUpstreams()

  const records = useMemo(() => usage.data?.pages.flat() ?? [], [usage.data])
  const logs = useMemo(() => requests.data?.pages.flat().map((entry) => entry.record) ?? [], [requests.data])
  const table = useMemo(() => buildRoutes(config.data?.value.providers ?? [], records, logs), [config.data, records, logs])
  const tones = useMemo(
    () => new Map(upstreams.data?.map((item) => [item.credential_id, health(item, upstreams.dataUpdatedAt)])),
    [upstreams.data, upstreams.dataUpdatedAt],
  )
  const busy = usage.isFetching || requests.isFetching

  return (
    <Page title={t("nav.overview")} tools={<WindowControl window={window} busy={busy} />}>
      <Attention />
      <Section
        title={t("routes.title")}
        note={table.links.length > 0 && !asTable && t("routes.note")}
        tools={table.links.length > 0 && <Button variant="quiet" aria-pressed={asTable} onClick={() => setAsTable(!asTable)}>
          {t(asTable ? "routes.asMap" : "routes.asTable")}
        </Button>}
      >
        {config.isPending || usage.isPending ? <Loading rows={6} />
          : !table.providers.length
            ? config.error ? <ErrorState error={config.error} permission="view_configuration" retry={() => void config.refetch()} />
              : <FirstSteps />
            : asTable ? <RouteTableView table={table} /> : <TrackMap table={table} tones={tones} />}
        {usage.error ? <ErrorState error={usage.error} permission="view_usage" retry={() => void usage.refetch()} />
          : table.providers.length > 0 && <Coverage
            count={records.length} oldest={records.at(-1)?.ended_at_ms} busy={usage.isFetching}
            more={usage.hasNextPage ? () => void usage.fetchNextPage() : undefined}
          />}
        {table.unattributed > 0 && <p className="coverage">{t("routes.unattributed", { count: table.unattributed })}</p>}
      </Section>
      <div className="split">
        <Section title={t("nav.requests")} note={t("plot.note")} tools={<Link to="/requests">{t("overview.allRequests")}</Link>}>
          <Loaded result={requests} permission="view_logs" rows={6}>
            {() => logs.length
              ? <>
                  <RequestPlot records={logs} from={window.from} until={window.until}
                    onOpen={(record) => navigate(to("requests", record.id))}
                    onRange={(from, until) => navigate(`/requests?from=${from}&until=${until}`)} />
                  <RequestPlotKey records={logs} />
                  <Coverage count={logs.length} oldest={logs.at(-1)?.started_at_ms} busy={requests.isFetching}
                    more={requests.hasNextPage ? () => void requests.fetchNextPage() : undefined} />
                </>
              : <Empty title={t("requests.empty")}><p>{t("requests.emptyBody")}</p></Empty>}
          </Loaded>
        </Section>
        <Section title={t("allowance.title")} note={t("allowance.note")}>
          <Loaded result={upstreams} permission="manage_credentials">
            {(items) => <Allowances items={items} now={upstreams.dataUpdatedAt} />}
          </Loaded>
        </Section>
      </div>
    </Page>
  )
}

function FirstSteps() {
  const { t } = useTranslation()
  return (
    <Empty title={t("firstSteps.title")}>
      <ol>
        <li>{t("firstSteps.profile")} <Link to="/providers?new=">{t("firstSteps.channels")}</Link></li>
        <li>{t("firstSteps.credential")} <Link to="/credentials">{t("nav.credentials")}</Link></li>
        <li>{t("firstSteps.provider")} <Link to="/providers">{t("nav.providers")}</Link></li>
      </ol>
    </Empty>
  )
}

interface Issue {
  key: string
  tone: Tone
  subject: string
  text: ReactNode
  to: string
}

function Attention() {
  const { t } = useTranslation()
  const format = useFormat()
  const status = useConfigStatus()
  const upstreams = useUpstreams()
  const sales = usePending({ side: "sale", state: "unknown" })
  const costs = usePending({ side: "cost", state: "unknown" })

  const issues: Issue[] = []
  if (status.data?.rejected_revision) {
    issues.push({
      key: "rejected", tone: "fault", subject: t("nav.configuration"), to: "/configuration/history",
      text: t("attention.rejected", { revision: status.data.rejected_revision, active: status.data.active_revision }),
    })
  }
  for (const item of upstreams.data ?? []) {
    if (!item.enabled) continue
    problems(item, upstreams.dataUpdatedAt).forEach((problem, i) => issues.push({
      key: `${item.credential_id} ${i}`, tone: problem.kind === "invalid" ? "fault" : "caution",
      subject: item.credential_id, text: <ProblemText problem={problem} />, to: to("credentials", item.credential_id),
    }))
  }
  for (const [side, result] of [["sale", sales], ["cost", costs]] as const) {
    const count = result.data?.pages.flat().length ?? 0
    if (!count) continue
    issues.push({
      key: side, tone: "caution", subject: t("nav.billing"), to: `/billing?side=${side}`,
      text: t(`attention.${side}`, { count, value: format.number(count) + (result.hasNextPage ? "+" : "") }),
    })
  }
  const checks = [status, upstreams, sales, costs]
  const loading = checks.some((check) => check.isPending)
  // A check without permission is not a passed check.
  const skipped = checks.filter((check) => check.error).length
  const network = checks.find((check) => check.error instanceof ApiError && check.error.kind === "network")?.error
  if (!loading && !issues.length && !skipped) {
    return <p className="checks-clear"><Status tone="clear">{t("attention.none")}</Status></p>
  }
  return (
    <Section title={t("attention.title")}>
      {network ? <ErrorState error={network} retry={() => checks.forEach((check) => void check.refetch())} />
        : loading && !issues.length ? <Loading rows={1} />
          : <>
              {issues.length > 0 && <ul className="attention">
                {issues.map((issue) => (
                  <li key={issue.key}>
                    <Mark tone={issue.tone} />
                    <Link to={issue.to}>{issue.subject}</Link>
                    <span>{issue.text}</span>
                  </li>
                ))}
              </ul>}
              {skipped > 0 && <p className="hint">{t("attention.skipped", { count: skipped })}</p>}
            </>}
    </Section>
  )
}

function Allowances({ items, now }: { items: Upstream[]; now: number }) {
  const { t } = useTranslation()
  const format = useFormat()
  const rows = items.flatMap((item) => item.limits
    .filter(({ reading }) => reading.kind === "allowance" && !isOutdated(reading, now))
    .map(({ reading }) => ({ id: item.credential_id, reading, share: usedShare(reading) })))
    .filter((row) => row.share !== null)
    .sort((a, b) => b.share! - a.share!)
  if (!rows.length) return <Empty title={t("allowance.empty")}><p>{t("allowance.emptyBody")}</p></Empty>
  return (
    <ul className="allowances">
      {rows.map(({ id, reading, share }) => {
        const reset = resetsAt(reading)
        return (
          <li key={`${id} ${reading.dimension}`}>
            <Link to={to("credentials", id)}>{id}</Link>
            <span>{format.percent(share)}</span>
            <Meter share={share!} label={`${id} ${reading.dimension}`} />
            <small>{reading.dimension}</small>
            <small>{reset && t("allowance.resets", { time: format.relative(reset) })}</small>
          </li>
        )
      })}
    </ul>
  )
}
