import { createStore } from "./store"

export type Theme = "system" | "light" | "dark"
export const THEMES: Theme[] = ["system", "light", "dark"]
export const theme = createStore<Theme>("system", "gyrcora.theme", localStorage)

const systemDark = window.matchMedia("(prefers-color-scheme: dark)")

function applyTheme() {
  const value = theme.get()
  document.documentElement.dataset.theme = value === "system" ? (systemDark.matches ? "dark" : "light") : value
}

export const ROWS_PER_PAGE = [20, 50, 100]
export const rowsPerPage = createStore(50, "gyrcora.rows", localStorage)

theme.subscribe(applyTheme)
systemDark.addEventListener("change", applyTheme)
applyTheme()

/** The account the key and billing pages act for. Null is the personal one. */
export const organization = createStore<string | null>(null, "gyrcora.organization", sessionStorage)
