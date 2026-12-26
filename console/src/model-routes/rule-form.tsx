import { Plus, Trash2 } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { FallbackValues, type ConfigDocument, type Fallback, type Order, type SchedulingRule } from "@/api/types"
import { OPERATIONS } from "@/policies/model"
import { Picks } from "@/policies/fields"
import { Button, IconButton, NumberField, SelectField, TextField, type Option } from "@/ui/controls"
import { Dialog } from "@/ui/dialog"
import { Status } from "@/ui/status"
import { formatTerms, MEASURE_NAMES, measureOf, measureOrder, nameable, parseTerms, REQUEST_SUBJECTS, type Level, type Subject, type Term } from "./expression"
import { Sentence, useNames } from "./sentence"

type Names = ReturnType<typeof useNames>

function useOptions({ text, lists, name, operation }: Names) {
  return (subject: Subject, chosen: string[]): Option[] => {
    const { items = [], groups = [] } = lists[subject] ?? {}
    const options = subject === "operation" ? OPERATIONS.map((id) => ({ value: `i:${id}`, label: operation(id) })) : [
      ...groups.filter(({ id }) => nameable(id)).map(({ id, name }) => ({ value: `g:${id}`, label: text("group", { name: name || id }) })),
      ...items.map(({ id, name }) => ({ value: `i:${id}`, label: name || id })),
    ]
    const known = new Set(options.map(({ value }) => value))
    return [...options, ...chosen.filter((value) => !known.has(value)).map((value) => ({ value, label: name(subject, value) }))]
  }
}

/** An expression that the fields cannot show is edited as it is. */
type Source = { terms: Term[] } | { raw: string }
const sourceOf = (expression: string | undefined): Source => {
  const terms = parseTerms(expression)
  return terms ? { terms } : { raw: expression ?? "" }
}
const expressionOf = (source: Source) => ("raw" in source ? source.raw.trim() || undefined : formatTerms(source.terms))
const unfinished = (source: Source) => "terms" in source && source.terms.some(({ subject, values }) => subject !== "streaming" && !values.length)

export function RuleForm({ document, rule, isNew, asks, onSave, onClose }: {
  document: ConfigDocument
  rule: SchedulingRule
  isNew: boolean
  /** Starts with a choice of people and of providers. */
  asks?: boolean
  onSave: (rule: SchedulingRule) => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const names = useNames(document)
  const { text } = names
  const options = useOptions(names)
  const [value, setValue] = useState(rule)
  const [when, setWhen] = useState<Source>(() => (asks ? { terms: [{ subject: "user", not: false, values: [] }] } : sourceOf(rule.when)))
  const [providers, setProviders] = useState<Source>(() => (asks ? { terms: [{ subject: "provider", not: false, values: [] }] } : sourceOf(rule.providers.filter)))
  const [checked, setChecked] = useState(false)
  const set = (next: Partial<SchedulingRule>) => setValue({ ...value, ...next })
  const selection = (order: Order[] | undefined, filter: string | undefined) => ({ ...(filter && { filter }), ...(order?.length && { order }) })

  const { when: _, on_failure, on_capacity, prefer_session, ...rest } = value
  const condition = expressionOf(when)
  const result: SchedulingRule = {
    ...rest, ...(condition && { when: condition }), ...(on_failure && { on_failure }), ...(on_capacity && { on_capacity }), ...(prefer_session !== undefined && { prefer_session }),
    providers: selection(value.providers.order, expressionOf(providers)),
  }
  const missing = unfinished(when) || unfinished(providers)
  const wait = typeof on_capacity === "object" ? on_capacity.WaitMillis : null

  const order = (level: Level) => {
    const key = `${level}s` as const
    return <Picks label={text(`order_${level}`)} value={(value[key].order ?? []).map((item) => JSON.stringify(item))} free={text("formula")}
      fromFree={(formula) => JSON.stringify({ desc: formula })}
      options={[...MEASURE_NAMES.map((measure) => ({ value: JSON.stringify(measureOrder(level, measure)), label: text(`measure_${measure}`) })),
        ...(value[key].order ?? []).filter((item) => !measureOf(level, item)).map((item) => ({ value: JSON.stringify(item), label: "asc" in item ? `${item.asc} ↑` : `${item.desc} ↓` }))]}
      onChange={(next) => set({ [key]: selection(next.map((item) => JSON.parse(item) as Order), value[key].filter) })} />
  }
  const single = "terms" in providers && providers.terms.length < 2 ? providers.terms[0] : undefined
  const mode = !single ? "all" : single.not ? "avoid" : "only"

  return (
    <Dialog wide title={text(isNew ? "rule_new" : "rule_edit")} onClose={onClose}
      onSubmit={() => {
        setChecked(true)
        if (missing) return
        onSave({ ...result, name: value.name.trim() })
        onClose()
      }}
      footer={<>
        <Button onClick={onClose}>{t("action.cancel")}</Button>
        <Button type="submit" variant="primary">{t("action.save")}</Button>
      </>}>
      <div className="grid grid-cols-[minmax(0,1fr)] gap-6">
        <div className="rounded-md bg-muted px-4 py-3" aria-live="polite"><Sentence document={document} rule={result} /></div>
        <section className="grid gap-3" aria-label={text("conditions")}>
          <h3>{text("conditions")}</h3>
          {"raw" in when
            ? <Raw text={text("expression")} value={when.raw} onChange={(raw) => setWhen({ raw })} back={text("use_fields")} onBack={() => setWhen({ terms: parseTerms(when.raw) ?? [] })} />
            : <>
                {!when.terms.length && <p className="text-muted-foreground">{text("conditions_none")}</p>}
                {when.terms.map((term, index) => {
                  const change = (next: Partial<Term>) => setWhen({ terms: when.terms.map((item, i) => (i === index ? { ...item, ...next } : item)) })
                  const subjects = REQUEST_SUBJECTS.includes(term.subject) ? REQUEST_SUBJECTS : [...REQUEST_SUBJECTS, term.subject]
                  return (
                    <div key={index} role="group" className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_var(--control)] items-start gap-2 sm:grid-cols-[9rem_7rem_minmax(0,1fr)_var(--control)]">
                      <SelectField label={text("subject")} value={term.subject} options={subjects.map((subject) => ({ value: subject, label: text(`subject_${subject}`) }))}
                        onChange={(subject) => change({ subject: subject as Subject, values: [] })} />
                      <SelectField label={text("relation")} value={term.not ? "not" : "is"} onChange={(next) => change({ not: next === "not" })}
                        options={[{ value: "is", label: text("yes") }, { value: "not", label: text("no") }]} />
                      <div className="max-sm:col-span-2 max-sm:row-start-2">
                        {term.subject !== "streaming" && <Picks label={text("any_of")} value={term.values} options={options(term.subject, term.values)}
                          error={checked && !term.values.length ? text("choose") : undefined}
                          free={term.subject === "organization" || term.subject === "user" || term.subject === "model" ? text("type_id") : undefined} fromFree={(id) => `i:${id}`}
                          onChange={(values) => change({ values })} />}
                      </div>
                      <div className="self-end max-sm:col-start-3 max-sm:row-start-1"><IconButton icon={Trash2} label={text("condition_remove", { number: index + 1 })} onClick={() => setWhen({ terms: when.terms.filter((_, i) => i !== index) })} /></div>
                    </div>
                  )
                })}
                <div className="flex flex-wrap gap-2">
                  <Button onClick={() => setWhen({ terms: [...when.terms, { subject: REQUEST_SUBJECTS.find((subject) => !when.terms.some((term) => term.subject === subject)) ?? "user", not: false, values: [] }] })}>
                    <Plus aria-hidden data-icon="inline-start" />{text("condition_add")}
                  </Button>
                  <Button variant="quiet" onClick={() => setWhen({ raw: formatTerms(when.terms) ?? "" })}>{text("use_expression")}</Button>
                </div>
              </>}
        </section>
        <section className="grid gap-3" aria-label={text("choice")}>
          <h3>{text("choice")}</h3>
          {"raw" in providers || providers.terms.length > 1
            ? <Raw text={text("provider_filter")} value={expressionOf(providers) ?? ""} onChange={(raw) => setProviders({ raw })} back={text("use_fields")} onBack={() => setProviders({ terms: [] })} />
            : <div className="grid items-start gap-x-6 gap-y-4 sm:grid-cols-2">
                <SelectField label={text("subject_provider")} value={mode} onChange={(next) => setProviders({ terms: next === "all" ? [] : [{ subject: "provider", not: next === "avoid", values: single?.values ?? [] }] })}
                  options={(["all", "only", "avoid"] as const).map((item) => ({ value: item, label: text(`mode_${item}`) }))} />
                {single && <Picks label={text("which")} value={single.values} options={options("provider", single.values)} error={checked && !single.values.length ? text("choose") : undefined}
                  onChange={(values) => setProviders({ terms: [{ ...single, values }] })} />}
              </div>}
          <div className="grid items-start gap-x-6 gap-y-4 sm:grid-cols-2">{order("provider")}{order("credential")}</div>
          <p className="hint">{text("order_hint")}</p>
        </section>
        <section className="grid gap-3" aria-label={text("overrides")}>
          <h3>{text("overrides")}</h3>
          <div className="grid items-start gap-x-6 gap-y-4 sm:grid-cols-2">
            <SelectField label={t("scheduling.on_failure")} value={on_failure ?? ""} onChange={(next) => set({ on_failure: (next || undefined) as Fallback | undefined })}
              options={[{ value: "", label: text("inherit") }, ...FallbackValues.map((item) => ({ value: item, label: t(`scheduling.failure_${item}`) }))]} />
            <SelectField label={t("scheduling.on_capacity")} value={on_capacity === undefined ? "" : wait === null ? "stop" : "wait"}
              onChange={(next) => set({ on_capacity: !next ? undefined : next === "wait" ? { WaitMillis: 5000 } : "Stop" })}
              options={[{ value: "", label: text("inherit") }, ...(["stop", "wait"] as const).map((item) => ({ value: item, label: t(`scheduling.capacity_${item}`) }))]} />
            {wait !== null && <NumberField label={t("scheduling.wait")} min={1} value={wait} onChange={(next) => next && set({ on_capacity: { WaitMillis: next } })} />}
            <SelectField label={t("scheduling.prefer_session")} value={prefer_session === undefined ? "" : String(prefer_session)} onChange={(next) => set({ prefer_session: next ? next === "true" : undefined })}
              options={[{ value: "", label: text("inherit") }, { value: "true", label: text("yes") }, { value: "false", label: text("no") }]} />
          </div>
        </section>
        <div className="max-w-md"><TextField label={text("rule_name")} value={value.name} onChange={(name) => set({ name })} /></div>
        {checked && missing && <p role="alert" className="error-text"><Status tone="fault">{text("choose_missing")}</Status></p>}
      </div>
    </Dialog>
  )
}

function Raw({ text, value, onChange, back, onBack }: { text: string; value: string; onChange: (value: string) => void; back: string; onBack: () => void }) {
  return (
    <div className="grid gap-2">
      <TextField code label={text} value={value} onChange={onChange} />
      <div><Button variant="quiet" className="-ml-2.5" onClick={onBack}>{back}</Button></div>
    </div>
  )
}
