import { ChevronLeft, ChevronRight } from "lucide-react"
import { useRef, useState, type KeyboardEvent } from "react"
import { useTranslation } from "react-i18next"
import { useFormat } from "@/lib/format"
import { rowsPerPage, ROWS_PER_PAGE } from "@/lib/preferences"
import { useStore } from "@/lib/store"
import { IconButton } from "./controls"

export interface Paging {
  page: number
  pages: number
  size: number
  /** Range of the current page, for `slice`. */
  start: number
  end: number
  total: number
  /** Beyond the last page means the last one, also once more rows arrive. */
  go: (page: number) => void
}

/** Splits a list into pages. A new `scope`, such as another search, starts over at the first. */
export function usePaging(total: number, scope = ""): Paging {
  const size = useStore(rowsPerPage)
  const [wanted, setWanted] = useState(1)
  const [seen, setSeen] = useState({ scope, size })
  if (seen.scope !== scope || seen.size !== size) {
    setSeen({ scope, size })
    setWanted(1)
  }
  const pages = Math.max(1, Math.ceil(total / size))
  const page = Math.min(wanted, pages)
  const start = (page - 1) * size
  const go = (next: number) => setWanted(Math.max(1, next))
  return { page, pages, size, start, end: Math.min(start + size, total), total, go }
}

/** The first, the last and the pages around the current one. Null stands for a gap. */
function numbers(page: number, pages: number): (number | null)[] {
  const from = Math.max(2, Math.min(page - 1, pages - 4))
  const to = Math.min(pages - 1, Math.max(page + 1, 5))
  const middle = Array.from({ length: Math.max(0, to - from + 1) }, (_, i) => from + i)
  return [
    1,
    ...(from === 3 ? [2] : from > 3 ? [null] : []),
    ...middle,
    ...(to === pages - 2 ? [pages - 1] : to < pages - 2 ? [null] : []),
    ...(pages > 1 ? [pages] : []),
  ]
}

export function Pager({ paging, label, more, busy }: {
  paging: Paging
  label: string
  /** Loads older rows from the gateway. */
  more?: () => void
  busy?: boolean
}) {
  const { t } = useTranslation()
  const format = useFormat()
  const { page, pages, size, start, end, total } = paging
  const nav = useRef<HTMLElement>(null)
  /** The new page is read from its top. */
  const go = (target: number) => {
    paging.go(target)
    const list = nav.current?.previousElementSibling
    const edge = nav.current?.closest("dialog, [role=dialog]")?.getBoundingClientRect().top ?? 0
    list?.scrollTo({ top: 0 })
    if (list && list.getBoundingClientRect().top < edge) list.scrollIntoView({ block: "start" })
  }
  if (total <= ROWS_PER_PAGE[0] && !more) return null
  const last = page === pages
  const next = () => {
    if (last) more?.()
    go(page + 1)
  }
  const jump = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key !== "Enter") return
    // The list may be part of a form.
    event.preventDefault()
    const target = Number(event.currentTarget.value)
    if (!Number.isInteger(target) || target < 1) return
    go(Math.min(target, pages))
    event.currentTarget.value = ""
  }
  return (
    <nav ref={nav} className="pager" aria-label={t("pager.label", { name: label })}>
      <span role="status">
        {t(more ? "pager.loaded" : "pager.range", { from: format.number(start + 1), to: format.number(end), total: format.number(total) })}
      </span>
      <select aria-label={t("pager.size")} value={size} onChange={(event) => rowsPerPage.set(Number(event.target.value))}>
        {ROWS_PER_PAGE.map((rows) => <option key={rows} value={rows}>{t("pager.rows", { count: rows })}</option>)}
      </select>
      {(pages > 1 || more) && (
        <div>
          <IconButton icon={ChevronLeft} label={t("pager.previous")} disabled={page === 1} onClick={() => go(page - 1)} />
          {numbers(page, pages).map((item, index) => item === null
            ? <span key={`gap ${index}`} aria-hidden>…</span>
            : <button key={item} type="button" aria-label={t("pager.page", { page: item })} aria-current={item === page ? "page" : undefined} onClick={() => go(item)}>{item}</button>)}
          {more && <span aria-hidden>…</span>}
          <IconButton icon={ChevronRight} label={t(last && more ? "pager.older" : "pager.next")} disabled={last && (!more || busy)} aria-busy={(last && busy) || undefined} onClick={next} />
        </div>
      )}
      {pages > 7 && (
        <label>{t("pager.jump")}<input type="text" inputMode="numeric" autoComplete="off" onKeyDown={jump} /></label>
      )}
    </nav>
  )
}
