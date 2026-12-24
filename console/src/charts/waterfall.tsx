import { useTranslation } from "react-i18next"
import type { LogRecord } from "@/api/types"
import { useFormat } from "@/lib/format"
import { linear, niceTicks } from "./scale"

const PHASES = ["prepare", "wait", "first", "output", "finish"] as const
type Phase = (typeof PHASES)[number]

/** Consecutive phases between the times that are known. */
function phases({ started_at_ms, ended_at_ms, timing }: LogRecord, now: number) {
  const last = timing.sent_at_ms === null ? "prepare" : timing.headers_at_ms === null ? "wait" : "finish"
  const marks: [Phase, number | null][] = [
    ["prepare", timing.sent_at_ms],
    ["wait", timing.headers_at_ms],
    ["first", timing.first_output_at_ms],
    ["output", timing.last_output_at_ms],
    [last, ended_at_ms ?? now],
  ]
  let from = started_at_ms
  return marks.flatMap(([phase, until]) => {
    if (until === null || until < from) return []
    const part = { phase, from, until }
    from = until
    return [part]
  })
}

/** Exchanges of one request on a shared time axis. */
export function Waterfall({ rows, now }: { rows: { label: string; record: LogRecord }[]; now: number }) {
  const { t } = useTranslation()
  const format = useFormat()
  const start = Math.min(...rows.map(({ record }) => record.started_at_ms))
  const end = Math.max(...rows.map(({ record }) => record.ended_at_ms ?? now))
  const ticks = niceTicks(Math.max(1, end - start), 4)
  const x = linear(0, ticks.at(-1) ?? 1, 0, 100)
  return (
    <figure className="waterfall">
      <div className="waterfall-axis" aria-hidden>
        <span />
        <div>{ticks.map((tick) => <i key={tick} style={{ left: `${x(tick)}%` }}>{format.duration(tick)}</i>)}</div>
      </div>
      {rows.map(({ label, record }) => {
        const parts = phases(record, now)
        return (
          <div key={record.id} className="waterfall-row">
            <span>{label}</span>
            <div role="img" aria-label={parts.map((part) => `${t(`phase.${part.phase}`)} ${format.duration(part.until - part.from)}`).join(", ")}>
              {parts.map((part) => (
                <i key={part.phase} className={`phase ${part.phase}`} title={`${t(`phase.${part.phase}`)} ${format.duration(part.until - part.from)}`}
                  style={{ left: `${x(part.from - start)}%`, width: `${x(part.until - part.from)}%` }} />
              ))}
            </div>
          </div>
        )
      })}
      <figcaption>
        {PHASES.map((phase) => <span key={phase}><i className={`phase ${phase}`} aria-hidden />{t(`phase.${phase}`)}</span>)}
      </figcaption>
    </figure>
  )
}
