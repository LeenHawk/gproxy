import { ArrowLeft } from "lucide-react"
import { useEffect, useRef, type ReactNode } from "react"
import { useInstanceName } from "@/lib/instance"
import { Link } from "./controls"

export function Page({ title, back, mark, note, tools, children }: {
  title: string
  back?: { to: string; label: string }
  mark?: ReactNode
  /** What is shown, in one line. */
  note?: ReactNode
  tools?: ReactNode
  children: ReactNode
}) {
  const heading = useRef<HTMLHeadingElement>(null)
  const instance = useInstanceName()
  useEffect(() => {
    document.title = `${title} – ${instance}`
  }, [title, instance])
  // A new page starts at its heading, for scrolling and for screen readers.
  useEffect(() => {
    window.scrollTo(0, 0)
    heading.current?.focus({ preventScroll: true })
  }, [])
  return (
    <div className="page">
      {back && <Link to={back.to} className="link back"><ArrowLeft size={16} aria-hidden />{back.label}</Link>}
      <header className="page-head">
        <div className="flex min-w-0 items-center gap-3">
          {mark}
          <div className="min-w-0">
            <h1 ref={heading} tabIndex={-1}>{title}</h1>
            {note && <p>{note}</p>}
          </div>
        </div>
        {tools && <div className="tools">{tools}</div>}
      </header>
      {children}
    </div>
  )
}

export function Section({ title, note, tools, children }: {
  title: string
  note?: ReactNode
  tools?: ReactNode
  children: ReactNode
}) {
  return (
    <section className="section">
      <header>
        <h2>{title}</h2>
        {note && <p>{note}</p>}
        {tools && <div className="tools">{tools}</div>}
      </header>
      {children}
    </section>
  )
}

/** Label and value pairs. */
export function Facts({ items }: { items: [string, ReactNode][] }) {
  return (
    <dl className="facts">
      {items.map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}
    </dl>
  )
}

export function Tabs<T extends string>({ label, value, items }: {
  label: string
  value: T
  items: { value: T; label: string; to: string }[]
}) {
  return (
    <nav className="tabs" aria-label={label}>
      {items.map((item) => (
        <Link key={item.value} to={item.to} className="" aria-current={item.value === value ? "page" : undefined}>
          {item.label}
        </Link>
      ))}
    </nav>
  )
}
