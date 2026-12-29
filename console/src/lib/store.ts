import { useSyncExternalStore } from "react"

export interface Store<T> {
  get: () => T
  set: (value: T) => void
  subscribe: (listener: () => void) => () => void
}

function parse<T>(raw: string | null, fallback: T): T {
  try {
    return raw === null ? fallback : (JSON.parse(raw) as T)
  } catch {
    return fallback
  }
}

/** One value, kept in web storage when a key is given. */
export function createStore<T>(initial: T, key?: string, storage?: Storage): Store<T> {
  let value = key && storage ? parse(storage.getItem(key), initial) : initial
  const listeners = new Set<() => void>()
  if (key && storage === localStorage) {
    // Another tab changed it.
    addEventListener("storage", (event) => {
      if (event.storageArea !== storage || (event.key !== null && event.key !== key)) return
      value = parse(storage.getItem(key), initial)
      listeners.forEach((listener) => listener())
    })
  }
  return {
    get: () => value,
    set(next) {
      value = next
      if (key && storage) {
        try {
          if (next === null) storage.removeItem(key)
          else storage.setItem(key, JSON.stringify(next))
        } catch {
          // A full or blocked storage only loses persistence across reloads.
        }
      }
      listeners.forEach((listener) => listener())
    },
    subscribe(listener) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
  }
}

export function useStore<T>(store: Store<T>): T {
  return useSyncExternalStore(store.subscribe, store.get)
}
