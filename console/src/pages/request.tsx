import { useState } from "react"
import { useTranslation } from "react-i18next"
import { useLinkedLogs, useLog, useLogBody, useUsage } from "@/api/queries"
import type { BodyInfo, Decoded, Direction, LogBody, LogDetail } from "@/api/types"
import { Waterfall } from "@/charts/waterfall"
import { durationOf, firstOutput, http } from "@/lib/exchange"
import { useFormat } from "@/lib/format"
import { to } from "@/lib/router"
import { CopyButton, Link, Segments, SelectField } from "@/ui/controls"
import { JsonTree, LongText } from "@/ui/json"
import { OutcomeText } from "@/ui/outcome"
import { Facts, Page, Section } from "@/ui/page"
import { Empty, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"

export function RequestPage({ id }: { id: string }) {
  const { t } = useTranslation()
  const format = useFormat()
  const result = useLog(id)
  const record = result.data?.record
  return (
    <Page
      title={record ? record.model ?? record.operation ?? t("requests.unnamed") : t("request.title")}
      back={{ to: record?.side === "upstream" ? "/requests?side=upstream" : "/requests", label: t("nav.requests") }}
      note={record && <><OutcomeText record={record} />, {format.dateTime(record.started_at_ms)}</>}
      tools={<CopyButton value={id} label={t("request.copyId")} />}
    >
      <Loaded result={result} permission="view_logs" rows={8}>{(detail) => <Detail detail={detail} updated={result.dataUpdatedAt} />}</Loaded>
    </Page>
  )
}

function Detail({ detail, updated }: { detail: LogDetail; updated: number }) {
  const { t } = useTranslation()
  const format = useFormat()
  const { record } = detail
  const linked = useLinkedLogs(detail.links)
  const others = linked.flatMap((result) => (result.data ? [result.data] : []))
  const exchanges = [detail, ...others].sort((a, b) =>
    a.record.side.localeCompare(b.record.side) || a.record.started_at_ms - b.record.started_at_ms)
  const [chosen, setChosen] = useState(record.id)
  const shown = exchanges.find((item) => item.record.id === chosen) ?? detail
  let attempts = 0
  const labels = new Map(exchanges.map((item) => [item.record.id, item.record.side === "downstream"
    ? t("side.client")
    : t("request.attempt", { number: ++attempts, provider: item.record.provider ?? "–" })]))

  return (
    <>
      {record.error && (
        <div className="callout">
          <Status tone="fault">{t(`errorKind.${record.error.kind}` as "errorKind.internal", { defaultValue: record.error.kind })}</Status>
          <p>
            {record.error.message}
            {record.error.stage && ` (${t(`stage.${record.error.stage}` as "stage.channel", { defaultValue: record.error.stage })})`}
          </p>
        </div>
      )}
      <Section title={t("request.timeline")} note={t("request.timelineNote")}>
        <Waterfall now={updated} rows={exchanges.map((item) => ({ label: labels.get(item.record.id)!, record: item.record }))} />
        {linked.some((result) => result.error) && <p className="hint">{t("request.linksMissing")}</p>}
      </Section>
      {exchanges.length > 1 && (
        <SelectField label={t("request.exchange")} value={shown.record.id}
          options={exchanges.map((item) => ({ value: item.record.id, label: labels.get(item.record.id)! }))}
          onChange={setChosen} />
      )}
      <div className="split even">
        <Section title={t("request.facts")}>
          <Facts items={[
            [t("filter.operation"), <code key="o">{shown.record.operation ?? "–"}</code>],
            [t("filter.model"), shown.record.model ?? "–"],
            ...(shown.record.side === "upstream" ? [
              [t("filter.provider"), shown.record.provider ? <Link key="p" to={to("providers", shown.record.provider)}>{shown.record.provider}</Link> : "–"],
              [t("filter.credential_id"), shown.record.credential_id ? <Link key="c" to={to("credentials", shown.record.credential_id)}>{shown.record.credential_id}</Link> : "–"],
            ] as [string, React.ReactNode][] : []),
            [t("filter.user_id"), shown.record.identity.user_id ?? "–"],
            [t("filter.key_id"), <code key="k">{shown.record.identity.key_id ?? "–"}</code>],
            [t("requests.duration"), format.duration(durationOf(shown.record))],
            [t("requests.firstOutput"), format.duration(firstOutput(shown.record))],
            [t("request.sent"), format.bytes(shown.record.traffic.request_bytes)],
            [t("request.received"), format.bytes(shown.record.traffic.response_bytes)],
          ]} />
        </Section>
        <Section title={t("nav.usage")} note={t("request.usageNote")}>
          <MeteredUsage calls={exchanges.filter((item) => item.record.side === "upstream")} />
        </Section>
      </div>
      <Bodies key={shown.record.id} detail={shown} />
      <Headers detail={shown} />
      <Trace detail={shown} />
    </>
  )
}

/** Usage has no filter by request, so look among the calls that ended with it. */
function MeteredUsage({ calls }: { calls: LogDetail[] }) {
  const { t } = useTranslation()
  const format = useFormat()
  const ids = new Set(calls.map((call) => call.record.id))
  const ends = calls.flatMap((call) => call.record.ended_at_ms ?? [])
  const result = useUsage({ from_ms: Math.min(...ends) - 5000, until_ms: Math.max(...ends) + 5000 }, ends.length > 0)
  if (!ends.length) return <p className="hint">{t("request.noUsage")}</p>
  return (
    <Loaded result={result} permission="view_usage" rows={3}>
      {(data) => {
        const records = data.pages.flat().filter((record) => ids.has(record.upstream_id))
        const totals = new Map<string, number>()
        for (const record of records) {
          for (const [metric, value] of Object.entries(record.usage.quantities)) {
            if (value !== undefined) totals.set(metric, (totals.get(metric) ?? 0) + value)
          }
        }
        if (!totals.size) return <p className="hint">{t("request.noUsage")}</p>
        return <>
          <Facts items={[...totals].map(([metric, value]) => [
            t(`metric.${metric}` as "metric.input_tokens", { defaultValue: metric }), format.number(value),
          ])} />
          {records.some((record) => record.usage.completeness !== "complete") && <p className="hint">{t("request.partialUsage")}</p>}
        </>
      }}
    </Loaded>
  )
}

function Bodies({ detail }: { detail: LogDetail }) {
  const { t } = useTranslation()
  const format = useFormat()
  const [direction, setDirection] = useState<Direction>("request")
  const turns = detail.bodies.filter((body) => body.direction === direction)
  const [turn, setTurn] = useState(0)
  const info = turns.find((body) => body.turn === turn) ?? turns[0]
  const readable = info?.state === "complete" || info?.state === "partial"
  const body = useLogBody(detail.record.id, direction, info?.turn ?? 0, readable)
  return (
    <Section
      title={t("body.title")}
      note={info && `${t(`bodyState.${info.state}`)}, ${format.bytes(info.size)}`}
      tools={<>
        {turns.length > 1 && <SelectField label={t("body.turn")} value={String(info?.turn ?? 0)}
          options={turns.map((item) => ({ value: String(item.turn), label: String(item.turn + 1) }))}
          onChange={(value) => setTurn(Number(value))} />}
        <Segments<Direction> label={t("body.direction")} value={direction} onChange={setDirection}
          options={[{ value: "request", label: t("body.request") }, { value: "response", label: t("body.response") }]} />
      </>}
    >
      {!info ? <Empty title={t("body.none")}><p>{t("body.noneBody")} <Link to="/configuration/settings">{t("body.settings")}</Link></p></Empty>
        : !readable ? <BodyGone state={info.state} />
          : <Loaded result={body} permission="view_log_bodies">{(data) => <BodyView body={data} started={detail.record.started_at_ms} />}</Loaded>}
    </Section>
  )
}

function BodyGone({ state }: { state: BodyInfo["state"] }) {
  const { t } = useTranslation()
  return <Empty title={t(`bodyState.${state}`)}><p>{t(state === "pruned" ? "body.pruned" : "body.withheld")}</p></Empty>
}

function BodyView({ body, started }: { body: LogBody; started: number }) {
  const { t } = useTranslation()
  const format = useFormat()
  const { content } = body
  return (
    <div className="body">
      <CopyButton value={JSON.stringify("single" in content && typeof content.single === "object" && "json" in content.single
        ? content.single.json : content, null, 2)} label={t("body.copy")} />
      {"single" in content && <Value data={content.single} />}
      {"events" in content && <ol className="events">
        {content.events.map((event) => (
          <li key={event.sequence}>
            <span>+{format.duration(event.at_ms - started)}</span>
            <div>{event.name && <code>{event.name}</code>}<Value data={event.data} depth={3} /></div>
          </li>
        ))}
      </ol>}
      {"multipart" in content && content.multipart.map((part, i) => (
        <div key={i}><h3>{part.name}{part.file_name && ` (${part.file_name})`}</h3><Value data={part.data} /></div>
      ))}
    </div>
  )
}

function Value({ data, depth }: { data: Decoded; depth?: number }) {
  const { t } = useTranslation()
  const format = useFormat()
  if (data === "media") return <p className="hint">{t("body.media")}</p>
  if ("json" in data) return <JsonTree value={data.json} depth={depth} />
  if ("text" in data) return <pre><LongText text={data.text} /></pre>
  if ("close" in data) return <p>{t("body.closed", { code: data.close.code })} {data.close.reason}</p>
  return <p className="hint">{t("body.withheldSize", { size: format.bytes(data.withheld.size) })}</p>
}

function Headers({ detail }: { detail: LogDetail }) {
  const { t } = useTranslation()
  const exchange = http(detail.record)
  if (!exchange?.method) return null
  const list = (title: string, headers: [string, string][]) => (
    <details>
      <summary>{title} ({headers.length})</summary>
      <dl className="headers">{headers.map(([name, value], i) => <div key={i}><dt>{name}</dt><dd>{value}</dd></div>)}</dl>
    </details>
  )
  return (
    <Section title={t("request.http")}>
      <p className="wire"><code>{exchange.method} {exchange.url}</code></p>
      {list(t("request.requestHeaders"), exchange.request_headers)}
      {list(t("request.responseHeaders"), exchange.response_headers)}
    </Section>
  )
}

function Trace({ detail: { record } }: { detail: LogDetail }) {
  const { t } = useTranslation()
  const format = useFormat()
  if (!record.trace?.events.length) return null
  return (
    <Section title={t("request.trace")} note={record.trace.omitted > 0 && t("request.omitted", { count: record.trace.omitted })}>
      <ol className="events">
        {record.trace.events.map(({ at_ms, stage, action }, i) => (
          <li key={i}>
            <span>+{format.duration(at_ms - record.started_at_ms)}</span>
            <div>
              {t(`stage.${stage}` as "stage.channel", { defaultValue: stage })}{": "}
              {t(`traceAction.${action.action}` as "traceAction.selected", { defaultValue: action.action })}{" "}
              <code>{"rule" in action ? action.rule : "step" in action ? action.step : "reason" in action ? action.reason : null}</code>
            </div>
          </li>
        ))}
      </ol>
    </Section>
  )
}
