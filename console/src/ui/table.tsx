import { useState, type MouseEvent, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { Pager, usePaging } from "./pager"

export interface Column<T> {
  id: string
  label: string
  cell: (row: T) => ReactNode
  /** Numbers align right with equal digit widths. */
  numeric?: boolean
  /** Values to sort by. Without it the column keeps the order of the data. */
  sort?: (row: T) => string | number | null
  /** Heads the row when a narrow table stacks its cells. */
  primary?: boolean
  /** Sits beside the heading of a stacked row, without a label. */
  aside?: boolean
}

function compare(a: string | number | null, b: string | number | null): number {
  if (a === b) return 0
  if (a === null) return 1
  if (b === null) return -1
  return typeof a === "number" && typeof b === "number" ? a - b : String(a).localeCompare(String(b))
}

/** A click beside the controls of a row follows the link or button that heads it. */
function open(event: MouseEvent<HTMLTableRowElement>) {
  const row = event.currentTarget
  const target = event.target as Element
  // Dialogs opened from a row bubble through it as well.
  if (!row.contains(target) || target.closest("a, button, input, select, textarea, label, summary")) return
  if (window.getSelection()?.toString()) return
  const { ctrlKey, metaKey, shiftKey } = event
  row.querySelector(".primary :is(a, button)")
    ?.dispatchEvent(new window.MouseEvent("click", { bubbles: true, cancelable: true, ctrlKey, metaKey, shiftKey }))
}

/**
 * Below 720 px of its own width each row becomes a labelled list. The roles
 * are explicit because that layout would drop the implied ones.
 */
export function Table<T>({ label, columns, rows, rowKey, opens, more, busy, scope }: {
  label: string
  columns: Column<T>[]
  rows: T[]
  rowKey: (row: T) => string
  /** The whole row opens what its heading links to. */
  opens?: boolean
  /** Loads older rows from the gateway. */
  more?: () => void
  busy?: boolean
  /** What the rows were filtered by. A change leads back to the first page. */
  scope?: string
}) {
  const { t } = useTranslation()
  const [order, setOrder] = useState<{ id: string; down: boolean } | null>(null)
  const paging = usePaging(rows.length, `${scope ?? ""}\n${order?.id} ${order?.down}`)

  const by = columns.find((column) => column.id === order?.id)?.sort
  const sorted = by ? [...rows].sort((a, b) => compare(by(a), by(b)) * (order?.down ? -1 : 1)) : rows
  const visible = sorted.slice(paging.start, paging.end)
  const toggle = (column: Column<T>) =>
    setOrder((current) => ({ id: column.id, down: current?.id === column.id ? !current.down : !!column.numeric }))

  return (
    <div className="table">
      <table role="table" aria-label={label} aria-busy={busy || undefined}>
        <thead role="rowgroup" data-label={t("table.sort")}>
          <tr role="row">
            {columns.map((column) => {
              const active = order?.id === column.id
              return (
                <th
                  key={column.id}
                  role="columnheader"
                  scope="col"
                  className={column.numeric ? "numeric" : undefined}
                  aria-sort={active ? (order.down ? "descending" : "ascending") : undefined}
                >
                  {column.sort
                    ? <button type="button" onClick={() => toggle(column)}>
                        {column.label}<span aria-hidden>{active ? (order.down ? " ↓" : " ↑") : ""}</span>
                      </button>
                    : column.label}
                </th>
              )
            })}
          </tr>
        </thead>
        <tbody role="rowgroup">
          {visible.map((row) => (
              <tr key={rowKey(row)} role="row" className={opens ? "opens" : undefined} onClick={opens ? open : undefined}>
                {columns.map((column) => {
                  const Cell = column.primary ? "th" : "td"
                  return <Cell
                    key={column.id}
                    role={column.primary ? "rowheader" : "cell"}
                    scope={column.primary ? "row" : undefined}
                    data-label={column.label}
                    className={[column.numeric && "numeric", column.primary && "primary", column.aside && "aside"]
                      .filter(Boolean).join(" ") || undefined}
                  >
                    {column.cell(row)}
                  </Cell>
                })}
              </tr>
          ))}
        </tbody>
      </table>
      <Pager paging={paging} label={label} more={more} busy={busy} />
    </div>
  )
}
