import { useTranslation } from "react-i18next"
import { Tabs } from "./page"
import { Search } from "lucide-react"
import { useId, type KeyboardEvent, type ReactNode } from "react"
import { Input } from "@/components/ui/input"
import { cn } from "@/lib/utils"

/** A titled region with its actions beside the heading. */
export function Panel({ title, count, tools, className, children }: {
  title: string
  count?: number
  tools?: ReactNode
  className?: string
  children: ReactNode
}) {
  const id = useId()
  return (
    <section aria-labelledby={id} className={cn("min-w-0", className)}>
      <header className="mb-2 flex min-h-(--control) flex-wrap items-center justify-between gap-x-4 gap-y-1">
        <h2 id={id}>
          {title}
          {count !== undefined && <> <span className="ml-1 font-normal text-muted-foreground tabular-nums">{count}</span></>}
        </h2>
        {tools && <div className="flex flex-wrap items-center gap-1">{tools}</div>}
      </header>
      {children}
    </section>
  )
}

/** The title stands beside its fields where there is room for both. */
export function FormSection({ title, tools, className, children }: { title: string; tools?: ReactNode; className?: string; children: ReactNode }) {
  const id = useId()
  return (
    <section aria-labelledby={id} className={cn("@container border-t border-border py-6", className)}>
      <div className="grid grid-cols-[minmax(0,1fr)] gap-x-8 gap-y-4 @2xl:grid-cols-[160px_minmax(0,1fr)]">
        <header className="flex flex-wrap items-center justify-between gap-2 @2xl:flex-col @2xl:items-start @2xl:justify-start">
          <h2 id={id}>{title}</h2>
          {tools}
        </header>
        <div className="min-w-0">{children}</div>
      </div>
    </section>
  )
}

/** Its label is spoken and doubles as the placeholder. */
export function SearchBox({ label, value, onChange, onEnter, className }: {
  label: string
  value: string
  onChange: (value: string) => void
  onEnter?: () => void
  className?: string
}) {
  return (
    <div className={cn("relative min-w-0", className)}>
      <Search size={16} aria-hidden className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-muted-foreground" />
      <Input type="search" className="pl-8" aria-label={label} placeholder={label} value={value} spellCheck={false} autoCapitalize="none" autoComplete="off"
        onKeyDown={event => {
          if (event.key !== "Enter" || event.nativeEvent.isComposing) return
          event.preventDefault()
          onEnter?.()
        }} onChange={(event) => onChange(event.target.value)} />
    </div>
  )
}

/** Enter must not submit the form around a list. */
export function keepForm(event: KeyboardEvent) {
  if (event.key === "Enter") event.preventDefault()
}

export function ProviderNavigation({ selected }: { selected: "providers" | "credentials" }) {
  const { t } = useTranslation()
  return <Tabs label={t("nav.providers")} value={selected} items={[
    { value: "providers", label: t("providers.allProviders"), to: "/providers" },
    { value: "credentials", label: t("providers.allCredentials"), to: "/credentials" },
  ]} />
}
