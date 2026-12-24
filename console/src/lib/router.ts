import { useMemo, useSyncExternalStore } from "react"

// Routes live in the fragment, so the web host and the Tauri asset protocol
// both only have to serve index.html.

export interface Route {
  /** Decoded segments, without empty ones. */
  parts: string[]
  params: URLSearchParams
}

const read = () => window.location.hash.slice(1) || "/"

function subscribe(listener: () => void) {
  window.addEventListener("hashchange", listener)
  return () => window.removeEventListener("hashchange", listener)
}

function decode(part: string): string {
  try {
    return decodeURIComponent(part)
  } catch {
    return part
  }
}

export function useRoute(): Route {
  const hash = useSyncExternalStore(subscribe, read)
  return useMemo(() => {
    const [path = "", search = ""] = hash.split("?", 2)
    return { parts: path.split("/").filter(Boolean).map(decode), params: new URLSearchParams(search) }
  }, [hash])
}

export function to(...parts: string[]): string {
  return `/${parts.map(encodeURIComponent).join("/")}`
}

export function navigate(path: string, replace = false): void {
  if (!replace) window.location.hash = path
  else {
    window.history.replaceState(null, "", `#${path}`)
    window.dispatchEvent(new HashChangeEvent("hashchange"))
  }
}

/** Filters are part of the address, so a view can be reloaded and shared. */
export function useParams(): [URLSearchParams, (changes: Record<string, string | null>) => void] {
  const { params } = useRoute()
  const update = (changes: Record<string, string | null>) => {
    const next = new URLSearchParams(params)
    for (const [name, value] of Object.entries(changes)) {
      if (value) next.set(name, value)
      else next.delete(name)
    }
    const path = read().split("?", 1)[0]
    const text = next.toString()
    navigate(text ? `${path}?${text}` : path, true)
  }
  return [params, update]
}
