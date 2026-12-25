import { useQueryClient } from "@tanstack/react-query"
import { useMemo } from "react"
import { session } from "@/api/client"
import { useConfig } from "@/api/queries"
import type { ConfigDocument, Provider, Versioned } from "@/api/types"
import { assign, diff, equal, hasRoundedNumber, merge, type Conflict, type Path } from "./document"
import { createStore, useStore } from "./store"

// Every form edits one draft of the whole configuration. It lives in this tab
// and survives a reload or an expired session until it is published.

interface Draft {
  owner: string
  base: Versioned<ConfigDocument>
  value: ConfigDocument
  conflicts: Conflict[]
}

export const draft = createStore<Draft | null>(null, "gpmux.draft", sessionStorage)
const owner = () => session.get()?.user_id ?? "admin"
session.subscribe(() => {
  if (session.get() && draft.get() && draft.get()?.owner !== owner()) draft.set(null)
})

/** Move the draft onto a newer published revision. */
export function rebase(published: Versioned<ConfigDocument>): void {
  const current = draft.get()
  if (!current || published.revision <= current.base.revision) return
  const { value, conflicts } = merge(current.base.value, current.value, published.value)
  const next = value as ConfigDocument
  draft.set(equal(next, published.value) ? null : { owner: owner(), base: published, value: next, conflicts })
}

export function resolveConflict(path: Path, theirs: boolean): void {
  const current = draft.get()
  const conflict = current?.conflicts.find((item) => item.path === path)
  if (!current || !conflict) return
  const value = theirs ? (assign(current.value, path, conflict.theirs) as ConfigDocument) : current.value
  const conflicts = current.conflicts.filter((item) => item !== conflict)
  draft.set(equal(value, current.base.value) ? null : { ...current, value, conflicts })
}

export type Edit = (change: (document: ConfigDocument) => ConfigDocument) => void

export function useDraft() {
  const config = useConfig()
  const client = useQueryClient()
  const current = useStore(draft)
  const published = config.data
  const document = current?.value ?? published?.value

  const edit: Edit = (change) => {
    const base = draft.get()?.base ?? published
    if (!base) return
    const value = change(draft.get()?.value ?? base.value)
    draft.set(equal(value, base.value) ? null : { owner: owner(), base, value, conflicts: draft.get()?.conflicts ?? [] })
  }
  const changes = useMemo(() => (current ? diff(current.base.value, current.value) : []), [current])
  return {
    config,
    document,
    base: current?.base ?? published,
    edit,
    changes,
    conflicts: current?.conflicts ?? [],
    discard: () => {
      draft.set(null)
      void client.invalidateQueries({ queryKey: ["config"] })
    },
    readOnly: useMemo(() => hasRoundedNumber(published?.value), [published]),
  }
}

export function editProvider(edit: Edit, id: string, change: (provider: Provider) => Provider): void {
  edit((document) => ({
    ...document,
    providers: document.providers.map((provider) => (provider.id === id ? change(provider) : provider)),
  }))
}
