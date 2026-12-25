import { useEffect, useState } from "react"
import { useParams } from "./router"
import { RANGES, type Window } from "./window"

const PERIOD = 30_000
/** More loaded pages are read again less often. */
const PAGES = 4

interface Pages {
  data: { pages: unknown[] } | undefined
  isFetching: boolean
  isPlaceholderData: boolean
  refetch: () => Promise<{ isError: boolean }>
}

/**
 * Moves a preset period forward. A refresh reads the loaded pages again and
 * replaces them together, so totals never drop to a single page in between.
 * The queries must leave the end of a preset period open.
 */
export function useLive(window: Window, filter: object, results: Pages[]) {
  const [params, update] = useParams()
  const key = JSON.stringify(filter)
  // Times belong to one filter, because another one may have older data.
  const [state, setState] = useState({ key, read: 0, tried: 0 })
  const { read, tried } = state.key === key ? state : { read: 0, tried: 0 }
  const preset = window.range
  const on = preset !== null && params.get("live") !== "off"
  const until = preset ? Math.max(window.until, read) : window.until

  const loaded = results.filter((result) => result.data && !result.isPlaceholderData)
  const busy = results.some((result) => result.isFetching)
  const pages = Math.max(0, ...loaded.map((result) => result.data?.pages.length ?? 0))

  const refresh = async () => {
    const started = Date.now()
    setState({ key, read, tried: started })
    const done = await Promise.all(loaded.map((result) => result.refetch()))
    // A later filter keeps its own times.
    if (done.every((result) => !result.isError)) {
      setState((current) => (current.key === key ? { key, read: started, tried: started } : current))
    }
  }

  useEffect(() => {
    if (!on || busy || !loaded.length) return
    const due = Math.max(until, tried) + PERIOD * Math.max(1, pages / PAGES)
    const run = () => {
      if (!document.hidden && Date.now() >= due) void refresh()
    }
    // Timers may fire slightly early.
    const timer = setTimeout(run, Math.max(0, due - Date.now()) + 50)
    document.addEventListener("visibilitychange", run)
    return () => {
      clearTimeout(timer)
      document.removeEventListener("visibilitychange", run)
    }
  })

  return {
    on,
    toggle: preset ? (next: boolean) => update({ live: next ? null : "off" }) : undefined,
    window: {
      ...window,
      from: preset ? until - RANGES[preset] : window.from,
      until,
      refresh: () => void (loaded.length ? refresh() : window.refresh()),
    } satisfies Window,
  }
}

export type Live = ReturnType<typeof useLive>
