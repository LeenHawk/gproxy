import { useLayoutEffect, useRef, useState } from "react"

export function useWidth<T extends HTMLElement>() {
  const ref = useRef<T>(null)
  const [width, setWidth] = useState(0)
  useLayoutEffect(() => {
    const element = ref.current
    if (!element) return
    const observer = new ResizeObserver(([entry]) => setWidth(Math.floor(entry?.contentRect.width ?? 0)))
    observer.observe(element)
    return () => observer.disconnect()
  }, [])
  return [ref, width] as const
}

export const linear = (from: number, to: number, start: number, end: number) => (value: number) =>
  start + ((value - from) / (to - from || 1)) * (end - start)

const MIN = 60_000
const HOUR = 60 * MIN
const DAY = 24 * HOUR
const STEPS = [1000, 5000, 15_000, 30_000, MIN, 5 * MIN, 15 * MIN, 30 * MIN, HOUR, 3 * HOUR, 6 * HOUR, 12 * HOUR, DAY, 2 * DAY, 7 * DAY, 30 * DAY]

/** The smallest round step that gives at most `count` intervals. */
export const timeStep = (span: number, count: number) =>
  STEPS.find((step) => span / step <= count) ?? Math.ceil(span / count / DAY) * DAY

/** Ticks on round local times. */
export function timeTicks(from: number, to: number, count: number) {
  const step = timeStep(to - from, count)
  const offset = new Date(from).getTimezoneOffset() * MIN
  const ticks = []
  for (let at = Math.ceil((from - offset) / step) * step + offset; at <= to; at += step) ticks.push(at)
  return { step, ticks }
}

/** Round values from zero up to at least `max`. */
export function niceTicks(max: number, count: number): number[] {
  const raw = max / count
  const power = 10 ** Math.floor(Math.log10(raw || 1))
  const step = Math.max(1, [1, 2, 5, 10].map((n) => n * power).find((n) => n >= raw) ?? raw)
  return Array.from({ length: Math.ceil(max / step) + 1 }, (_, i) => i * step)
}
