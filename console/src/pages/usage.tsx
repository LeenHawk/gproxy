import { useMemo, useState } from "react"
import { useTranslation } from "react-i18next"
import { useUsage } from "@/api/queries"
import { useNames } from "@/lib/credentials"
import { useLive } from "@/lib/live"
import { useParams } from "@/lib/router"
import { repeatedReports, tally, TOKENS } from "@/lib/usage"
import { useWindow } from "@/lib/window"
import { Button, SelectField } from "@/ui/controls"
import { Coverage } from "@/ui/coverage"
import { Page, Section } from "@/ui/page"
import { Empty, Loaded } from "@/ui/states"
import { Breakdown, groupBy, GROUPS, type Group, type GroupRow } from "./usage/breakdown"
import { Calls } from "./usage/calls"
import { Ledger } from "./usage/ledger"
import { LiveControl } from "./usage/live-control"
import { Trend } from "./usage/trend"

const NAMES = Object.keys(GROUPS) as Group[]

export function UsagePage() {
  const { t } = useTranslation()
  const names = useNames()
  const base = useWindow()
  const [params, update] = useParams()
  const chosen = params.get("group")
  const group: Group = chosen && Object.hasOwn(GROUPS, chosen) ? (chosen as Group) : "model"
  const metric = params.get("metric") ?? TOKENS
  const filter = {
    from_ms: base.from, until_ms: base.range ? undefined : base.until,
    ...Object.fromEntries(NAMES.map((name) => [name, params.get(name)])),
  }
  const result = useUsage(filter)
  const live = useLive(base, filter, [result])
  const { from, until } = live.window

  const loaded = useMemo(
    () => (result.data?.pages.flat() ?? []).filter((record) => record.ended_at_ms >= from && record.ended_at_ms <= until),
    [result.data, from, until])
  const records = loaded
  const repeats = useMemo(() => repeatedReports(records), [records])
  const all = useMemo(() => tally(records, repeats), [records, repeats])
  const rows = useMemo(() => groupBy(records, repeats, group, metric), [records, repeats, group, metric])
  const [pointed, setPointed] = useState<GroupRow | null>(null)

  const name = (value: Group) => (value === "tier" ? t("usage.tier") : t(`filter.${value}`))
  const active = NAMES.filter((value) => params.get(value))
  // The oldest page may already reach past the start of a period that moved on.
  const oldest = result.data?.pages.at(-1)?.at(-1)?.ended_at_ms
  const older = result.hasNextPage && oldest !== undefined && oldest >= from
  const more = older ? () => void result.fetchNextPage() : undefined
  const start = older ? Math.max(from, oldest - (until - oldest) * 0.02) : from

  return (
    <Page title={t("nav.usage")} tools={<LiveControl live={live} busy={result.isFetching} />}>
      <div className="filter-bar">
        <SelectField label={t("usage.group")} value={group}
          options={NAMES.map((value) => ({ value, label: name(value) }))} onChange={(value) => update({ group: value })} />
        {active.map((value) => (
          <Button key={value} onClick={() => update({ [value]: null })}>
            {name(value)}: {names.of(value, params.get(value)!)} <span aria-hidden>×</span>
            <span className="visually-hidden">{t("usage.removeFilter")}</span>
          </Button>
        ))}
      </div>
      <Loaded result={result} permission="view_usage" rows={10}>
        {() => <div className={result.isPlaceholderData ? "stale" : undefined} aria-busy={result.isPlaceholderData}>
          {records.length > 0
            ? <>
                <div className="usage-main">
                  <Ledger tally={all} selected={metric} onSelect={(value) => update({ metric: value })} />
                  <div>
                    <Trend records={records} repeats={repeats} rows={rows} all={all} group={group} metric={metric}
                      from={start} until={until} pointed={pointed} />
                    <Coverage count={loaded.length} oldest={loaded.at(-1)?.ended_at_ms} busy={result.isFetchingNextPage} more={more} />
                  </div>
                </div>
                <Breakdown rows={rows} all={all} group={group} groupLabel={name(group)} metric={metric} colored={metric !== TOKENS}
                  onFilter={(value) => update({ [group]: value })} onPoint={setPointed} />
                <Section title={t("usage.records")}>
                  <Calls records={records} more={more} busy={result.isFetchingNextPage} />
                </Section>
              </>
            : <>
                <Empty title={t("usage.empty")}><p>{t("usage.emptyBody")}</p></Empty>
                {more && <Coverage count={loaded.length} oldest={oldest} busy={result.isFetchingNextPage} more={more} />}
              </>}
        </div>}
      </Loaded>
    </Page>
  )
}
