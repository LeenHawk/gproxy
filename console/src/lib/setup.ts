import { session } from "@/api/client"
import type { NetworkBinding, ProfileView } from "@/api/types"
import { NOTHING_ENTERED, type Entered } from "@/ui/material-form"
import { NO_EDITS, type Edits } from "./profiles"
import { createStore } from "./store"

/** A new provider before it is complete. Holds secrets, so it stays in memory. */
export interface Setup {
  channel: string
  network?: NetworkBinding
  name: string
  id: string | null
  edits: Edits
  entered: Entered
  models: Record<string, string>
  sync: boolean
  /** Survives a failed step, so the next attempt continues there. */
  saved: ProfileView | null
  added: string | null
}

export const newSetup = (channel: string, name: string): Setup =>
  ({ channel, name, id: null, edits: NO_EDITS, entered: NOTHING_ENTERED, models: {}, sync: false, saved: null, added: null })

export const setup = createStore<Setup | null>(null)
session.subscribe(() => {
  if (!session.get()) setup.set(null)
})
