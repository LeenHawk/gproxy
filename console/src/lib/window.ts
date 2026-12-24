import { useState } from "react"
import { useParams } from "./router"

const HOUR = 3_600_000
export const RANGES = { "1h": HOUR, "24h": 24 * HOUR, "7d": 168 * HOUR, "30d": 720 * HOUR } as const
export type Range = keyof typeof RANGES

/** The period of a view: a preset up to now, or two fixed ends chosen in a chart. */
export function useWindow(fallback: Range = "24h") {
  const [params, update] = useParams()
  const [now, setNow] = useState(Date.now)
  const [from, until] = [Number(params.get("from")), Number(params.get("until"))]
  const custom = from > 0 && until > from
  const name = params.get("range")
  const range = name && name in RANGES ? (name as Range) : fallback
  return {
    range: custom ? null : range,
    from: custom ? from : now - RANGES[range],
    until: custom ? until : now,
    setRange: (next: Range) => {
      setNow(Date.now())
      update({ range: next, from: null, until: null })
    },
    setCustom: (start: number, end: number) => update({ from: String(start), until: String(end) }),
    refresh: () => setNow(Date.now()),
  }
}

export type Window = ReturnType<typeof useWindow>
