import { useState, type KeyboardEvent, type PointerEvent } from "react"
import { useTranslation } from "react-i18next"
import { useFormat } from "@/lib/format"
import { linear, niceTicks, timeStep, timeTicks, useWidth } from "./scale"

const HEIGHT = 240
const TOP = 12
const BASE = HEIGHT - 24
const LEFT = 58

export interface Series {
  key: string
  label: string
  /** Index of a series colour. 0 is the rest. */
  color: number
}

export interface Bucket {
  at: number
  /** By series key. */
  values: Map<string, number>
}

/** Stacked columns over time. `width` is the length of a bucket. */
export function Columns({ label, series, buckets, from, until, size, format: write, highlight }: {
  label: string
  series: Series[]
  buckets: Bucket[]
  from: number
  until: number
  size: number
  format: (value: number) => string
  highlight?: string | null
}) {
  const { t } = useTranslation()
  const format = useFormat()
  const [ref, width] = useWidth<HTMLDivElement>()
  const [active, setActive] = useState<number | null>(null)

  const total = (bucket: Bucket) => [...bucket.values.values()].reduce((sum, value) => sum + value, 0)
  const values = niceTicks(Math.max(1, ...buckets.map(total)), 4)
  const x = linear(from, until, LEFT, width)
  const y = linear(0, values.at(-1) ?? 1, BASE, TOP)
  const { step, ticks } = timeTicks(from, until, Math.max(2, Math.floor(width / 110)))
  const current = active === null ? undefined : buckets[active]

  const point = (event: PointerEvent) => {
    const at = linear(LEFT, width, from, until)(event.clientX - event.currentTarget.getBoundingClientRect().left)
    const index = buckets.findIndex((bucket) => at >= bucket.at && at < bucket.at + size)
    setActive(index < 0 ? null : index)
  }
  const key = (event: KeyboardEvent) => {
    const last = buckets.length - 1
    const next = { ArrowRight: Math.min(last, (active ?? -1) + 1), ArrowLeft: Math.max(0, (active ?? last + 1) - 1) }[event.key]
    if (next === undefined) return
    event.preventDefault()
    setActive(next)
  }

  return (
    <div className="plot" ref={ref}>
      <svg
        width={width} height={HEIGHT} role="application" tabIndex={buckets.length ? 0 : -1}
        aria-label={label} aria-roledescription={t("plot.role")} aria-describedby="columns-reading"
        onPointerMove={point} onPointerDown={point} onPointerLeave={() => setActive(null)}
        onKeyDown={key} onBlur={() => setActive(null)}
      >
        {width > 0 && <>
          {values.map((value) => (
            <g key={value} className="grid">
              <line x1={LEFT} x2={width} y1={y(value)} y2={y(value)} />
              <text x={0} y={y(value) + 4}>{write(value)}</text>
            </g>
          ))}
          {ticks.map((tick) => (
            <text key={tick} className="tick" x={x(tick)} y={HEIGHT - 5}>{format.tick(tick, step)}</text>
          ))}
          {buckets.map((bucket, i) => {
            const left = Math.max(LEFT, x(bucket.at)) + 0.5
            const wide = Math.max(1, Math.min(width, x(bucket.at + size)) - left - 1.5)
            let sum = 0
            return (
              <g key={bucket.at} className={i === active ? "column chosen" : "column"}>
                {i === active && <rect className="band" x={left - 1} width={wide + 2} y={TOP} height={BASE - TOP} />}
                {series.map(({ key, color }) => {
                  const value = bucket.values.get(key) ?? 0
                  if (!value) return null
                  const bottom = y(sum)
                  sum += value
                  return (
                    <rect
                      key={key} x={left} width={wide} y={y(sum)} height={bottom - y(sum)}
                      className={highlight && highlight !== key ? "faded" : undefined}
                      style={{ fill: `var(--series-${color})` }}
                    />
                  )
                })}
              </g>
            )
          })}
        </>}
      </svg>
      <p id="columns-reading" className={current ? "reading" : "visually-hidden"} aria-live="polite">
        {current
          ? <>
              <strong>{format.minute(current.at)}</strong> {write(total(current))}
              {series.length > 1 && series.map(({ key, label, color }) => {
                const value = current.values.get(key)
                return value ? <span key={key}><Swatch color={color} />{label} {write(value)}</span> : null
              })}
            </>
          : t("plot.hintColumns")}
      </p>
    </div>
  )
}

export function Swatch({ color }: { color: number }) {
  return <i className="swatch" style={{ background: `var(--series-${color})` }} aria-hidden />
}

/** Bucket length for a span, and the local start of the bucket holding a time. */
export function bucketing(from: number, until: number) {
  const size = Math.max(60_000, timeStep(until - from, 48))
  const offset = -new Date(from).getTimezoneOffset() * 60_000
  return { size, offset, start: (at: number) => Math.floor((at + offset) / size) * size - offset }
}
