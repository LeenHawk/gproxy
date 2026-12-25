import { useTranslation } from "react-i18next"
import { Swatch } from "@/charts/columns"
import { useFormat } from "@/lib/format"
import {
  CALLS, KINDS, LIFETIMES, OUTPUT_DETAILS, otherMetrics, PROMPT_MEDIA, TOKENS, UNTIMED, type Tally,
} from "@/lib/usage"
import "./usage.css"

/** Colour of each kind wherever tokens are split by kind. */
export const KIND_COLOR: Record<string, number> = Object.fromEntries(KINDS.map((kind, i) => [kind, i + 1]))

interface Line {
  metric: string
  depth: number
  /** The metric that contains this one. */
  of?: string
}

export function useMetricLabel() {
  const { t } = useTranslation()
  return (metric: string) => t(`metric.${metric}` as "metric.calls", { defaultValue: metric })
}

/** Quantities as a hierarchy: indented lines are part of the line above and not added again. */
export function Ledger({ tally, selected, onSelect }: {
  tally: Tally
  selected?: string
  /** Makes each line choose what the chart shows. */
  onSelect?: (metric: string) => void
}) {
  const { t } = useTranslation()
  const format = useFormat()
  const label = useMetricLabel()
  const value = (metric: string) => tally.sums.get(metric)?.value
  const has = (metric: string) => tally.sums.has(metric)

  const details: Record<string, string[]> = {
    cache_write_tokens: [...LIFETIMES.filter((name) => onSelect || has(name)), ...(value(UNTIMED) ? [UNTIMED] : [])],
    output_tokens: OUTPUT_DETAILS.filter((name) => name === "reasoning_tokens" || has(name)),
  }
  const groups: { title?: string; lines: Line[] }[] = [
    {
      lines: [
        ...(tally.calls > 1 ? [{ metric: CALLS, depth: 0 }] : []),
        { metric: TOKENS, depth: 0 },
        ...KINDS.flatMap((kind) => [
          { metric: kind, depth: 1, of: TOKENS },
          ...(details[kind] ?? []).map((metric) => ({ metric, depth: 2, of: kind })),
        ]),
      ],
    },
    { title: t("usage.media"), lines: PROMPT_MEDIA.filter(has).map((metric) => ({ metric, depth: 1 })) },
    { title: t("usage.other"), lines: otherMetrics(tally).map((metric) => ({ metric, depth: 1 })) },
  ]
  /** Calls without this metric in their report. */
  const missing = (metric: string) => tally.measured - (tally.sums.get(metric)?.calls ?? 0)
  const gaps = tally.measured > 1 && groups.some(({ lines }) => lines.some(({ metric }) => missing(metric) > 0))
  const width = gaps ? 4 : 3

  return (
    <table className="ledger">
      <caption className="visually-hidden">{t("usage.ledger")}</caption>
      <thead>
        <tr>
          <th scope="col">{t("usage.metric")}</th>
          <th scope="col">{t("usage.amount")}</th>
          <th scope="col">{t("usage.share")}</th>
          {gaps && <th scope="col">{t("completeness.missing")}</th>}
        </tr>
      </thead>
      {groups.map(({ title, lines }) => lines.length > 0 && (
        <tbody key={title ?? ""}>
          {title && <tr className="ledger-title"><th scope="rowgroup" colSpan={width}>{title}</th></tr>}
          {lines.map(({ metric, depth, of }) => {
            const sum = tally.sums.get(metric)
            const whole = of && value(of)
            const name = <>{selected === TOKENS && metric in KIND_COLOR && <Swatch color={KIND_COLOR[metric]!} />}{label(metric)}</>
            return (
              <tr key={metric} className={`depth-${depth}${metric === selected ? " chosen" : ""}`}>
                <th scope="row">
                  {onSelect
                    ? <button type="button" className="link" aria-pressed={metric === selected} disabled={!sum} onClick={() => onSelect(metric)}>{name}</button>
                    : name}
                </th>
                <td>{format.number(sum?.value)}</td>
                <td>{sum && whole ? format.percent(sum.value / whole) : ""}</td>
                {gaps && <td>{missing(metric) > 0 && format.number(missing(metric))}</td>}
              </tr>
            )
          })}
          {!title && (
            <tr className="depth-0">
              <th scope="row">{t("usage.hitRate")}</th>
              <td>{format.percent(tally.hitRate)}</td>
              <td />
              {gaps && <td />}
            </tr>
          )}
        </tbody>
      ))}
    </table>
  )
}
