import { useEffect, useRef, type ReactNode } from "react"
import { Link } from "./controls"

export function Page({ title, back, note, tools, children }: {
  title: string
  back?: { to: string; label: string }
  /** What is shown, in one line. */
  note?: ReactNode
  tools?: ReactNode
  children: ReactNode
}) {
  const heading = useRef<HTMLHeadingElement>(null)
  useEffect(() => {
    document.title = `${title} – gpmux`
  }, [title])
  // A new page starts at its heading, for scrolling and for screen readers.
  useEffect(() => {
    window.scrollTo(0, 0)
    heading.current?.focus({ preventScroll: true })
  }, [])
  return (
    <div className="page">
      <header className="page-head">
        <div>
          {back && <Link to={back.to} className="link back">{back.label}</Link>}
          <h1 ref={heading} tabIndex={-1}>{title}</h1>
          {note && <p>{note}</p>}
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
