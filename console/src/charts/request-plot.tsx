import { useRef, useState, type KeyboardEvent, type PointerEvent } from "react"
import { useTranslation } from "react-i18next"
import type { LogRecord } from "@/api/types"
import { useFormat } from "@/lib/format"
import { linear, timeTicks, useWidth } from "./scale"

const HEIGHT = 220
const TOP = 10
const BASE = HEIGHT - 24
const LEFT = 58

const touch = window.matchMedia("(pointer: coarse)").matches

interface Point {
  record: LogRecord
  x: number
  y: number
}

/** Requests by start time and duration, on a logarithmic scale. */
export function RequestPlot({ records, from, until, onOpen, onRange }: {
  records: LogRecord[]
  from: number
  until: number
  onOpen: (record: LogRecord) => void
  /** Offered by dragging across the plot. */
  onRange?: (from: number, until: number) => void
}) {
  const { t } = useTranslation()
  const format = useFormat()
  const [ref, width] = useWidth<HTMLDivElement>()
  const [active, setActive] = useState<number | null>(null)
  const [drag, setDrag] = useState<[number, number] | null>(null)
  const moved = useRef(false)

  const now = until
  const duration = (record: LogRecord) => Math.max(1, (record.ended_at_ms ?? now) - record.started_at_ms)
  // Empty time after the last request matters, empty time before the first does not.
  const oldest = records.reduce((min, record) => Math.min(min, record.started_at_ms), until)
  const start = Math.max(from, oldest - (until - oldest) * 0.03 - 1000)
  const x = linear(start, until, LEFT + 8, width - 8)
  const at = linear(LEFT + 8, width - 8, start, until)
  const longest = records.reduce((max, record) => Math.max(max, duration(record)), 1000)
  const decades = Math.ceil(Math.log10(longest))
  const y = linear(0, decades, BASE - 4, TOP + 4)
  const points: Point[] = records
    .map((record) => ({ record, x: x(record.started_at_ms), y: y(Math.log10(duration(record))) }))
    .sort((a, b) => a.x - b.x)
  const { step, ticks } = timeTicks(start, until, Math.max(2, Math.floor(width / 110)))
  const current = active === null ? undefined : points[active]

  const place = (event: PointerEvent) => {
    const box = event.currentTarget.getBoundingClientRect()
    return [event.clientX - box.left, event.clientY - box.top] as const
  }
  const nearest = (px: number, py: number) => {
    let best = null
    let distance = 24 ** 2
    points.forEach((point, i) => {
      const d = (point.x - px) ** 2 + (point.y - py) ** 2
      if (d < distance) [best, distance] = [i, d]
    })
    return best
  }
  const move = (event: PointerEvent) => {
    const [px, py] = place(event)
    if (drag) {
      if (Math.abs(px - drag[0]) > 6) moved.current = true
      setDrag([drag[0], px])
    } else setActive(nearest(px, py))
  }
  const up = (event: PointerEvent) => {
    const [px, py] = place(event)
    if (drag && moved.current && onRange) {
      const [a, b] = [Math.min(drag[0], px), Math.max(drag[0], px)]
      onRange(Math.floor(at(Math.max(a, LEFT + 8))), Math.ceil(at(Math.min(b, width - 8))))
    } else {
      const hit = nearest(px, py)
      if (hit !== null) onOpen(points[hit]!.record)
    }
    setDrag(null)
  }
  const key = (event: KeyboardEvent) => {
    const last = points.length - 1
    const target = {
      ArrowRight: Math.min(last, (active ?? -1) + 1),
      ArrowLeft: Math.max(0, (active ?? last + 1) - 1),
      Home: 0,
      End: last,
    }[event.key]
    if (target !== undefined) {
      event.preventDefault()
      setActive(target)
    } else if (event.key === "Enter" && current) onOpen(current.record)
  }
  const describe = ({ record }: Point) => [
    record.model ?? record.operation ?? t("requests.unnamed"),
    t(`outcome.${record.outcome}`),
    format.duration(duration(record)),
    format.seconds(record.started_at_ms),
  ].join(", ")

  return (
    <div className="plot" ref={ref}>
      <svg
        width={width}
        height={HEIGHT}
        role="application"
        tabIndex={points.length ? 0 : -1}
        aria-label={t("plot.label")}
        aria-roledescription={t("plot.role")}
        aria-describedby="plot-reading"
        onKeyDown={key}
        onBlur={() => setActive(null)}
        onPointerDown={(event) => {
          if (event.button !== 0) return
          const [px] = place(event)
          moved.current = false
          // Touch keeps panning the page. A tap still opens a point.
          if (event.pointerType === "mouse") event.currentTarget.setPointerCapture(event.pointerId)
          setDrag([px, px])
        }}
        onPointerMove={move}
        onPointerUp={up}
        onPointerCancel={() => setDrag(null)}
        onPointerLeave={() => !drag && setActive(null)}
      >
        {width > 0 && <>
          {Array.from({ length: decades + 1 }, (_, i) => (
            <g key={i} className="grid">
              <line x1={LEFT} x2={width} y1={y(i)} y2={y(i)} />
              {i % (decades > 4 ? 2 : 1) === 0 && <text x={0} y={y(i) + 4}>{format.duration(10 ** i)}</text>}
            </g>
          ))}
          {ticks.map((tick) => (
            <text key={tick} className="tick" x={x(tick)} y={HEIGHT - 5}>{format.tick(tick, step)}</text>
          ))}
          {drag && moved.current && onRange && (
            <rect className="brush" x={Math.min(...drag)} y={TOP} width={Math.abs(drag[1] - drag[0])} height={BASE - TOP} />
          )}
          {points.map((point) => <Dot key={point.record.id} {...point} />)}
          {current && <circle className="chosen" cx={current.x} cy={current.y} r="8" />}
          {current && <g pointerEvents="none"><Dot {...current} /></g>}
        </>}
      </svg>
      <p id="plot-reading" className={current ? "reading" : "visually-hidden"} aria-live="polite">
        {current ? describe(current) : t(touch ? "plot.hintTouch" : onRange ? "plot.hintRange" : "plot.hint")}
      </p>
    </div>
  )
}

function Dot({ record, x, y }: Point) {
  switch (record.outcome) {
    case "failed": return <path className="dot failed" d={`M${x - 4} ${y - 4}l8 8m0-8l-8 8`} />
    case "cancelled": return <path className="dot cancelled" d={`M${x - 5} ${y}h10`} />
    case "in_progress": return <circle className="dot running" cx={x} cy={y} r="4" />
    case "succeeded": return <circle className="dot" cx={x} cy={y} r="3.5" />
  }
}

/** What the marks mean, and how many of the shown requests have each. */
export function RequestPlotKey({ records }: { records: LogRecord[] }) {
  const { t } = useTranslation()
  const format = useFormat()
  const count = (outcome: LogRecord["outcome"]) => records.filter((record) => record.outcome === outcome).length
  const outcomes = ["succeeded", "failed", "cancelled", "in_progress"] as const
  return (
    <ul className="plot-key">
      {outcomes.map((outcome) => (
        <li key={outcome}>
          <svg className="plot-mark" width="12" height="12" aria-hidden>
            <Dot x={6} y={6} record={{ outcome } as LogRecord} />
          </svg>
          {t(`outcome.${outcome}`)} <b>{format.number(count(outcome))}</b>
        </li>
      ))}
    </ul>
  )
}
