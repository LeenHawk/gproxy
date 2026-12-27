import { useEffect } from "react"
import type { InstanceSettings } from "@/api/types"
import { useInstance } from "./instance"
import { createStore } from "./store"

export type Font = NonNullable<InstanceSettings["font"]>
type Remote = { name: string; families: string[]; styles: Style[] }
type Style = { package: string; version: string; file: string }

/** The next one is asked if one fails or does not answer. The first can be reached from China. */
const SOURCES = [
  (style: Style) => `https://registry.npmmirror.com/${style.package}/${style.version}/files/${style.file}`,
  (style: Style) => `https://cdn.jsdelivr.net/npm/${style.package}@${style.version}/${style.file}`,
]
const PATIENCE_MS = 5000

const variable = (id: string, file = "index.css"): Style => ({ package: `@fontsource-variable/${id}`, version: "6.0.0", file })
const wenkai = (weight: string): Style => ({ package: "lxgw-wenkai-webfont", version: "1.7.0", file: `lxgwwenkai-${weight}.css` })

/** The content security policies of the gateway and of the desktop app allow only these packages. */
export const REMOTE: Record<Font, Remote> = {
  noto_sans: { name: "Noto Sans", families: ["Noto Sans Variable", "Noto Sans SC Variable"], styles: [variable("noto-sans", "standard.css"), variable("noto-sans-sc")] },
  inter: { name: "Inter", families: ["Inter Variable"], styles: [variable("inter")] },
  ibm_plex_sans: { name: "IBM Plex Sans", families: ["IBM Plex Sans Variable"], styles: [variable("ibm-plex-sans")] },
  source_sans: { name: "Source Sans 3", families: ["Source Sans 3 Variable"], styles: [variable("source-sans-3")] },
  roboto: { name: "Roboto", families: ["Roboto Variable"], styles: [variable("roboto")] },
  lxgw_wenkai: { name: "霞鹜文楷 LXGW WenKai", families: ["LXGW WenKai"], styles: [wenkai("regular"), wenkai("bold")] },
  noto_serif: { name: "思源宋体 Noto Serif SC", families: ["Noto Serif SC Variable"], styles: [variable("noto-serif-sc")] },
}

const requested = new Set<Style>()

function load(style: Style, source = 0) {
  const address = SOURCES[source]
  if (!address) return
  const link = Object.assign(document.createElement("link"), { rel: "stylesheet", href: address(style) })
  let moved = false
  const next = () => {
    if (moved) return
    moved = true
    load(style, source + 1)
  }
  const timer = setTimeout(next, PATIENCE_MS)
  link.onload = () => clearTimeout(timer)
  link.onerror = () => {
    clearTimeout(timer)
    next()
  }
  document.head.append(link)
}

/** The last known choice, so that a reload does not start with another font. */
const known = createStore<Font | null>(null, "gyrcora.font", localStorage)

export function showFont(font: Font | null) {
  const remote = font && REMOTE[font]
  const { style } = document.documentElement
  if (!remote) {
    style.removeProperty("--sans")
    return
  }
  for (const item of remote.styles) {
    if (requested.has(item)) continue
    requested.add(item)
    load(item)
  }
  style.setProperty("--sans", `${remote.families.map((family) => `"${family}"`).join(", ")}, system-ui, var(--han), sans-serif`)
}

showFont(known.get())

/** Follow the published setting. */
export function useInstanceFont() {
  const { data } = useInstance()
  useEffect(() => {
    if (!data) return
    known.set(data.font)
    showFont(data.font)
  }, [data])
}

/** Show a font that is not published yet while its setting is open. */
export function useFontPreview(font: Font | null) {
  useEffect(() => {
    showFont(font)
    return () => showFont(known.get())
  }, [font])
}
