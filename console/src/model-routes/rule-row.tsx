import { ArrowRight, Pencil } from "lucide-react"
import { useState, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { FallbackValues, type Order, type Scheduling, type SchedulingRule } from "@/api/types"
import { Input } from "@/components/ui/input"
import { Actions, Menu, NumberField, Segments, TextField, type MenuItem } from "@/ui/controls"
import { OptionList } from "@/ui/searchable-select"
import { Status } from "@/ui/status"
import { CapacityChoices, Chip, FailureChoices, SessionChoices } from "./chip"
import { formatTerms, MEASURE_NAMES, measureOf, measureOrder, parseTerms, REQUEST_SUBJECTS, type Level, type Subject, type Term } from "./expression"
import { orderText, type Names } from "./names"

type Place = "when" | Level
type Override = "on_failure" | "on_capacity" | "prefer_session" | "attempts"

/** The chip being edited. Its values are kept here while they are incomplete. */
type Open =
  | { kind: "term"; place: Place; at: number; terms: Term[] }
  | { kind: "raw"; place: Place; source: string }
  | { kind: "order"; level: Level }
  | { kind: Override }

const WEIGHT = (level: Level) => JSON.stringify(measureOrder(level, "weight"))

export function RuleRow({ names, rule, number, isNew, unreachable, defaults, menu, onChange }: {
  names: Names
  rule: SchedulingRule
  number: number
  isNew: boolean
  unreachable: boolean
  defaults: Scheduling
  menu: MenuItem[]
  onChange: (rule: SchedulingRule) => void
}) {
  const { t } = useTranslation()
  const { text, name, options } = names
  const [open, setOpen] = useState<Open | null>(null)
  const [renaming, setRenaming] = useState(false)

  const read = (place: Place) => (place === "when" ? rule.when : rule[`${place}s`].filter)
  const write = (place: Place, expression: string | undefined) => {
    if (expression === read(place)) return
    if (place === "when") {
      const { when: _, ...rest } = rule
      onChange(expression ? { ...rest, when: expression } : rest)
    } else {
      const { filter: _, ...rest } = rule[`${place}s`]
      onChange({ ...rule, [`${place}s`]: expression ? { ...rest, filter: expression } : rest })
    }
  }
  const setOrder = (level: Level, order: Order[]) => {
    const { order: _, ...rest } = rule[`${level}s`]
    onChange({ ...rule, [`${level}s`]: order.length ? { ...rest, order } : rest })
  }
  const without = (key: Override) => {
    const next = { ...rule }
    delete next[key]
    onChange(next)
  }
  const add = (place: Place, subject: Subject, not = false) => {
    const terms = [...(parseTerms(read(place)) ?? []), { subject, not, values: [] }]
    if (subject === "streaming") write(place, formatTerms(terms))
    setOpen({ kind: "term", place, at: terms.length - 1, terms })
  }

  const filter = (place: Place): ReactNode[] => {
    const editing = open && (open.kind === "term" || open.kind === "raw") && open.place === place ? open : null
    const source = read(place)
    const terms = editing?.kind === "raw" ? null : editing?.terms ?? parseTerms(source)
    if (!terms) {
      const raw = editing?.kind === "raw" ? editing.source : source ?? ""
      const close = () => {
        write(place, raw.trim() || undefined)
        setOpen(null)
      }
      return [
        <Chip key={place} label={place === "when" ? undefined : text(`only_${place}`)} value={<code>{raw || text("expression")}</code>}
          removeLabel={text("chip_remove", { name: text("expression") })} onRemove={() => { write(place, undefined); setOpen(null) }}
          open={!!editing} onOpenChange={(on) => (on ? setOpen({ kind: "raw", place, source: raw }) : close())}>
          <form className="p-3" onSubmit={(event) => { event.preventDefault(); close() }}>
            <TextField code autoFocus label={text("expression")} value={raw} onChange={(next) => setOpen({ kind: "raw", place, source: next })} />
          </form>
        </Chip>,
      ]
    }
    return terms.map((term, at) => {
      const { subject, not, values } = term
      const target = subject === "provider" || subject === "credential"
      const streaming = subject === "streaming"
      const label = target ? text(`${not ? "avoid" : "only"}_${subject}`) : not ? text("is_not", { subject: text(`subject_${subject}`) }) : text(`subject_${subject}`)
      const shown = values.slice(0, 2).map((value) => name(subject, value)).join(text("list_separator"))
      const update = (next: Partial<Term>) => {
        const changed = terms.map((item, i) => (i === at ? { ...item, ...next } : item))
        setOpen({ kind: "term", place, at, terms: changed })
        write(place, formatTerms(changed))
      }
      return (
        <Chip key={`${place}${at}`} label={streaming ? undefined : label}
          value={streaming ? text(not ? "not_streaming" : "streaming") : shown ? `${shown}${values.length > 2 ? ` +${values.length - 2}` : ""}` : "…"}
          removeLabel={text("chip_remove", { name: label })} onRemove={() => { write(place, formatTerms(terms.filter((_, i) => i !== at))); setOpen(null) }}
          open={editing?.kind === "term" && editing.at === at} onOpenChange={(on) => setOpen(on ? { kind: "term", place, at, terms } : null)}>
          <div className="shrink-0 p-2 [&_label]:flex-1">
            <Segments label={label} value={not ? "not" : "is"} onChange={(next) => update({ not: next === "not" })}
              options={streaming ? [{ value: "is", label: text("streaming") }, { value: "not", label: text("not_streaming") }]
                : [{ value: "is", label: text(target ? "only" : "yes") }, { value: "not", label: text(target ? "avoid" : "no") }]} />
          </div>
          {!streaming && <OptionList multiple label={text(`subject_${subject}`)} value={values} options={options(subject, values)} close={() => setOpen(null)}
            free={subject === "organization" || subject === "user" || subject === "model" ? text("type_id") : undefined} fromFree={(id) => `i:${id}`}
            onChange={(next) => update({ values: next })} />}
        </Chip>
      )
    })
  }

  const prefer = (level: Level) => {
    const { order = [] } = rule[`${level}s`]
    const isOpen = open?.kind === "order" && open.level === level
    if (!order.length && !isOpen) return null
    const label = text(`order_${level}`)
    const weight = WEIGHT(level)
    return (
      <Chip key={`order_${level}`} label={label} value={orderText(text, level, order) || "…"} removeLabel={text("chip_remove", { name: label })}
        onRemove={() => { setOrder(level, []); setOpen(null) }} open={isOpen} onOpenChange={(on) => setOpen(on ? { kind: "order", level } : null)}>
        <OptionList multiple label={label} value={order.map((item) => JSON.stringify(item))} close={() => setOpen(null)}
          free={text("formula")} fromFree={(formula) => JSON.stringify({ desc: formula })}
          options={[...MEASURE_NAMES.map((measure) => ({ value: JSON.stringify(measureOrder(level, measure)), label: text(`measure_${measure}`) })),
            ...order.filter((item) => !measureOf(level, item)).map((item) => ({ value: JSON.stringify(item), label: orderText(text, level, [item]) }))]}
          onChange={(next) => setOrder(level, (next.at(-1) === weight ? [weight] : next.filter((item) => item !== weight)).map((item) => JSON.parse(item) as Order))} />
      </Chip>
    )
  }

  const { on_failure: failure, on_capacity: capacity, prefer_session: session, attempts } = rule
  const override = (key: Override, label: string, value: string, children: ReactNode) => (
    <Chip key={key} label={label} value={value} removeLabel={text("chip_remove", { name: label })} onRemove={() => { without(key); setOpen(null) }}
      open={open?.kind === key} onOpenChange={(on) => setOpen(on ? { kind: key } : null)}>{children}</Chip>
  )
  const conditions = filter("when")
  const actions = [
    ...filter("provider"), prefer("provider"), ...filter("credential"), prefer("credential"),
    failure && override("on_failure", text("failure"), t(`scheduling.failure_${failure}`), <FailureChoices value={failure} onChange={(next) => onChange({ ...rule, on_failure: next })} />),
    capacity && override("on_capacity", text("capacity"), typeof capacity === "object" ? text("waits", { seconds: capacity.WaitMillis / 1000 }) : t("scheduling.capacity_stop"),
      <CapacityChoices value={capacity} onChange={(next) => onChange({ ...rule, on_capacity: next })} />),
    session !== undefined && override("prefer_session", text("session"), text(session ? "session_on" : "session_off"),
      <SessionChoices text={text} value={session} onChange={(next) => onChange({ ...rule, prefer_session: next })} />),
    attempts !== undefined && override("attempts", text("attempts"), text("times", { count: attempts }),
      <div className="p-3"><NumberField label={text("attempts")} hint={text("attempts_hint")} min={1} value={attempts} onChange={(next) => next && onChange({ ...rule, attempts: next })} /></div>),
  ].filter(Boolean)

  const start = (key: Override, value: Partial<SchedulingRule>) => {
    onChange({ ...rule, ...value })
    setOpen({ kind: key })
  }
  const plain = (place: Place) => parseTerms(read(place)) !== null
  const actionItems: (MenuItem | false)[] = [
    plain("provider") && { label: text("only_provider"), onSelect: () => add("provider", "provider") },
    plain("provider") && { label: text("avoid_provider"), onSelect: () => add("provider", "provider", true) },
    !rule.providers.order?.length && { label: text("order_provider"), onSelect: () => setOpen({ kind: "order", level: "provider" }) },
    !rule.credentials.order?.length && { label: text("order_credential"), onSelect: () => setOpen({ kind: "order", level: "credential" }) },
    plain("credential") && { label: text("only_credential"), apart: true, onSelect: () => add("credential", "credential") },
    plain("credential") && { label: text("avoid_credential"), onSelect: () => add("credential", "credential", true) },
    !failure && { label: text("failure"), apart: true, onSelect: () => start("on_failure", { on_failure: FallbackValues.find((item) => item !== defaults.on_failure)! }) },
    !capacity && { label: text("capacity"), apart: !!failure, onSelect: () => start("on_capacity", { on_capacity: defaults.on_capacity === "Stop" ? { WaitMillis: 5000 } : "Stop" }) },
    session === undefined && { label: text("session"), apart: !!failure && !!capacity, onSelect: () => start("prefer_session", { prefer_session: !defaults.prefer_session }) },
    attempts === undefined && { label: text("attempts"), apart: !!failure && !!capacity && session !== undefined, onSelect: () => start("attempts", { attempts: 1 }) },
  ]
  const [draftName, setDraftName] = useState("")
  const rename = () => {
    setRenaming(false)
    if (draftName.trim() !== rule.name) onChange({ ...rule, name: draftName.trim() })
  }

  return (
    <li className="grid grid-cols-[1.5rem_minmax(0,1fr)_auto] items-start gap-x-2 border-b border-border py-2">
      <span className="pt-2 text-muted-foreground tabular-nums">{number}</span>
      <div className="grid min-w-0 gap-2 py-1">
        {renaming
          ? <Input autoFocus className="max-w-xs" aria-label={text("rule_name")} value={draftName} onChange={(event) => setDraftName(event.target.value)} onBlur={rename}
              onKeyDown={(event) => {
                if (event.nativeEvent.isComposing) return
                if (event.key === "Enter") rename()
                if (event.key === "Escape") setRenaming(false)
              }} />
          : (rule.name || rule.disabled || unreachable) && <div className="flex flex-wrap items-center gap-x-3">
              {rule.name && <h3>{rule.name}</h3>}
              {rule.disabled && <Status tone="idle">{text("disabled")}</Status>}
              {unreachable && <Status tone="caution">{text("unreachable")}</Status>}
            </div>}
        <div className={`flex min-w-0 flex-col items-start gap-2 md:flex-row md:flex-wrap md:items-center ${rule.disabled ? "opacity-60" : ""}`}>
          <div className="flex max-w-full min-w-0 flex-wrap items-center gap-2 md:contents">
            {conditions.length ? conditions : !isNew && <span className="chip"><span className="px-2.5 py-1 text-muted-foreground">{text("all_requests")}</span></span>}
            <Menu label={text("condition_add")} adds={text("condition")} defaultOpen={isNew} items={[
              ...(plain("when") ? REQUEST_SUBJECTS.map((subject) => ({ label: text(`subject_${subject}`), onSelect: () => add("when", subject) })) : []),
              { label: text("use_expression"), apart: plain("when"), onSelect: () => setOpen({ kind: "raw", place: "when", source: rule.when ?? "" }) },
            ]} />
          </div>
          <ArrowRight size={16} aria-hidden className="shrink-0 text-muted-foreground max-md:hidden" />
          <div className="flex max-w-full min-w-0 flex-wrap items-center gap-2 md:contents">
            {actions}
            <Menu label={text("action_add")} adds={text("action")} items={actionItems.filter((item) => !!item)} />
          </div>
        </div>
      </div>
      <Actions label={text("rule_more")} items={isNew ? menu : [{ icon: Pencil, label: text("rename"), onSelect: () => { setDraftName(rule.name); setRenaming(true) } }, ...menu]} />
    </li>
  )
}
