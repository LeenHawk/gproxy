import { ApiError, call, session } from "@/api/client"
import { configQuery, configRounded, queryClient, useConfig } from "@/api/queries"
import type { ConfigDocument, Provider, Versioned } from "@/api/types"
import { equal, merge } from "./document"
import { invalidRows, pendingRows } from "./model-rows"
import { createStore, useStore } from "./store"

// Every form edits one draft of the whole configuration. A dialog saves it with
// its own button, anything else with the bar below the page. Until then it lives
// in this tab and survives a reload or an expired session.

interface Draft {
  owner: string
  base: Versioned<ConfigDocument>
  value: ConfigDocument
}

export const draft = createStore<Draft | null>(null, "gyrcora.draft", sessionStorage)
const owner = () => session.get()?.user_id ?? "admin"
export function discard(): void {
  draft.set(null)
  invalidRows.set({})
}
session.subscribe(() => {
  if (session.get() && draft.get() && draft.get()?.owner !== owner()) discard()
})
draft.subscribe(() => {
  const providers = draft.get()?.value.providers
  for (const id of providers ? Object.keys(invalidRows.get()) : []) {
    if (!providers?.some((provider) => provider.id === id)) pendingRows(id)
  }
})

/** Move the draft onto the stored document. An updated gateway can read the same revision differently. */
export function rebase(stored: Versioned<ConfigDocument>): void {
  const current = draft.get()
  if (!current || stored.revision < current.base.revision || (stored.revision === current.base.revision && equal(current.base.value, stored.value))) return
  const value = merge(current.base.value, current.value, stored.value) as ConfigDocument
  draft.set(equal(value, stored.value) ? null : { owner: owner(), base: stored, value })
}

const AFFECTED = ["access", "users", "config", "credentials", "upstreams", "providers"]

async function store(): Promise<void> {
  for (let attempt = 0; ; attempt++) {
    const current = draft.get()
    if (!current) return
    try {
      const revision = await call("PUT /config", { body: { expected_revision: current.base.revision, value: current.value } })
      const stored = { revision, value: current.value }
      queryClient.setQueryData(configQuery.queryKey, stored)
      // What was typed while saving stays a draft.
      rebase(stored)
      for (const key of AFFECTED) void queryClient.invalidateQueries({ queryKey: [key] })
      return
    } catch (reason) {
      if (attempt === 2 || !(reason instanceof ApiError && reason.kind === "conflict")) throw reason
      // Someone else saved. Reading their version merges the draft into it.
      await queryClient.fetchQuery({ ...configQuery, staleTime: 0 })
    }
  }
}

let last: Promise<void> = Promise.resolve()
export const saveDraft = (): Promise<void> => (last = last.catch(() => {}).then(store))

/** A draft that dialogs save. */
interface Saved {
  get: () => unknown
  restore: (value: unknown) => void
  save: () => Promise<void>
}

export const drafts: Saved[] = [{
  get: draft.get,
  restore: (value) => {
    draft.set(value as Draft | null)
    const stored = queryClient.getQueryData<Versioned<ConfigDocument>>(configQuery.queryKey)
    if (stored) rebase(stored)
  },
  save: saveDraft,
}]

/** Run something and save what it edited. If that fails, the edit is undone. */
export async function saving(run: () => unknown): Promise<void> {
  const before = drafts.map((item) => item.get())
  try {
    await run()
  } finally {
    for (const [index, item] of drafts.entries()) {
      if (item.get() === null || item.get() === before[index]) continue
      try {
        await item.save()
      } catch (reason) {
        item.restore(before[index])
        // eslint-disable-next-line no-unsafe-finally
        throw reason
      }
    }
  }
}

export type Edit = (change: (document: ConfigDocument) => ConfigDocument) => void

export function useDraft() {
  const config = useConfig()
  const current = useStore(draft)
  const stored = config.data
  // A draft is only up to date once the stored document has arrived.
  const document = stored && (current?.value ?? stored.value)

  const edit: Edit = (change) => {
    const base = draft.get()?.base ?? queryClient.getQueryData<Versioned<ConfigDocument>>(configQuery.queryKey) ?? stored
    if (!base) return
    const value = change(draft.get()?.value ?? base.value)
    draft.set(equal(value, base.value) ? null : { owner: owner(), base, value })
  }
  return { config, document, edit, readOnly: useStore(configRounded) }
}

export function editProvider(edit: Edit, id: string, change: (provider: Provider) => Provider): void {
  edit((document) => ({
    ...document,
    providers: document.providers.map((provider) => (provider.id === id ? change(provider) : provider)),
  }))
}
