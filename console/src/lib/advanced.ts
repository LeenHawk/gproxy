import { createStore } from "./store"

/** Shows raw JSON and internal names. Off unless someone asks for it. */
export const advanced = createStore(false, "gyrcora.advanced", localStorage)
