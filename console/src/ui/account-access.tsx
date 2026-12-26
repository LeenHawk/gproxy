import type { UseQueryResult } from "@tanstack/react-query"
import { useTranslation } from "react-i18next"
import type { AccountAccess, Budget, BudgetWindow } from "@/api/types"
import { Meter } from "@/charts/meter"
import { useFormat } from "@/lib/format"
import { useMetricLabel } from "@/pages/usage/ledger"
import { Section } from "./page"
import { Loaded } from "./states"

function useWindowText() {
  const { t } = useTranslation()
  const format = useFormat()
  const every = (ms: number) => t("budget.every", { span: format.duration(ms) })
  return (window: BudgetWindow): string => {
    if ("rolling" in window) return t("budget.last", { span: format.duration(window.rolling.seconds * 1000) })
    if ("first_use" in window) return every(window.first_use.seconds * 1000)
    const { calendar } = window
    if (typeof calendar === "string") return t("budget.total")
    if ("fixed" in calendar) return every(calendar.fixed.duration_ms)
    const period = "day" in calendar ? "day" : "week" in calendar ? "week" : "month"
    return t(`budget.${period}`)
  }
}

export function Budgets({ result, note }: { result: UseQueryResult<AccountAccess>; note?: string }) {
  const { t } = useTranslation()
  const format = useFormat()
  const metric = useMetricLabel()
  const window = useWindowText()
  const amounts = ({ measure, used, maximum }: Budget) => ("money" in measure
    ? `${format.money(used, measure.money)} / ${format.money(maximum, measure.money)}`
    : `${format.number(used)} / ${format.number(maximum)} ${metric(measure.quantity)}`)
  return (
    <Section title={t("budget.title")} note={note}>
      <Loaded result={result} rows={2} permission="view_billing">
        {({ budgets }) => budgets.length ? (
          <ul className="allowances">
            {budgets.map((budget) => {
              const share = budget.maximum > 0 ? budget.used / budget.maximum : 1
              const name = `${t(`budget.scope_${budget.scope}`)} · ${window(budget.window)}`
              return (
                <li key={budget.rule_id}>
                  <span>{name}{budget.enforcement === "notify" && ` · ${t("budget.notify")}`}</span>
                  <span>{format.percent(share)}</span>
                  <Meter share={share} label={name} />
                  <small>{amounts(budget)}</small>
                  <small>{budget.resets_at_ms && t("allowance.resets", { time: format.relative(budget.resets_at_ms) })}</small>
                </li>
              )
            })}
          </ul>
        ) : <p className="hint">{t("budget.empty")}</p>}
      </Loaded>
    </Section>
  )
}

/** More than this would push everything below off the screen. */
const SHOWN = 20

export function CallableModels({ result }: { result: UseQueryResult<AccountAccess> }) {
  const { t } = useTranslation()
  return (
    <Section title={t("budget.models")}>
      <Loaded result={result} rows={2} permission="view_configuration">
        {({ models }) => {
          if (!models.length) return <p className="hint">{t("budget.modelsEmpty")}</p>
          const list = <ul className="flex flex-wrap gap-x-4 gap-y-1">{models.map((model) => <li key={model}><code>{model}</code></li>)}</ul>
          return models.length <= SHOWN ? list
            : <details className="fold"><summary>{t("models.count", { count: models.length })}</summary>{list}</details>
        }}
      </Loaded>
    </Section>
  )
}
