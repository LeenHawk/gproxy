import type { ModelRoute } from "@/api/types"
import { createStore } from "./store"
import { draft } from "./draft"

/** The settings stay with their row while its names are edited. */
export type ModelRow = [name: string, native: string, route?: ModelRoute | null]

/** A map cannot represent duplicate rows. Keep them until the operator
 * resolves the conflict instead of publishing the first row silently. */
export const invalidRows = createStore<Record<string, ModelRow[]>>({}, "gpmux.invalidModels", sessionStorage)

export function pendingRows(id: string, rows?: ModelRow[]) {
  const { [id]: _, ...others } = invalidRows.get()
  invalidRows.set(rows ? { ...others, [id]: rows } : others)
}

draft.subscribe(() => {
  const value = draft.get()
  if (!value) invalidRows.set({})
  else for (const id of Object.keys(invalidRows.get())) {
    if (!value.value.providers.some((provider) => provider.id === id)) pendingRows(id)
  }
})
