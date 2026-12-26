import { createStore } from "./store"

export type Theme = "system" | "light" | "dark"
export const THEMES: Theme[] = ["system", "light", "dark"]
export const theme = createStore<Theme>("system", "gpmux.theme", localStorage)

const systemDark = window.matchMedia("(prefers-color-scheme: dark)")

function applyTheme() {
  const value = theme.get()
  document.documentElement.dataset.theme = value === "system" ? (systemDark.matches ? "dark" : "light") : value
}

export type Font = "noto" | "system"
export const FONTS: Font[] = ["noto", "system"]
export const font = createStore<Font>("noto", "gpmux.font", localStorage)

function applyFont() {
  document.documentElement.dataset.font = font.get()
}

export const ROWS_PER_PAGE = [20, 50, 100]
export const rowsPerPage = createStore(50, "gpmux.rows", localStorage)

font.subscribe(applyFont)
applyFont()

theme.subscribe(applyTheme)
systemDark.addEventListener("change", applyTheme)
applyTheme()

/** The account the key and billing pages act for. Null is the personal one. */
export const organization = createStore<string | null>(null, "gpmux.organization", sessionStorage)
