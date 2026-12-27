import type { ModelRoute } from "@/api/types"
import { createStore } from "./store"

/** The settings stay with their row while its names are edited. */
export type ModelRow = [name: string, native: string, route?: ModelRoute | null]

/** A map cannot represent duplicate rows. Keep them until the operator
 * resolves the conflict instead of saving the first row silently. */
export const invalidRows = createStore<Record<string, ModelRow[]>>({}, "gyrcora.invalidModels", sessionStorage)

export function pendingRows(id: string, rows?: ModelRow[]) {
  const { [id]: _, ...others } = invalidRows.get()
  invalidRows.set(rows ? { ...others, [id]: rows } : others)
}
