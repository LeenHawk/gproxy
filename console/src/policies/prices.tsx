import { useState } from "react"
import type { ConfigDocument, PolicyRules, PriceAdjustment, PriceBook, Priced, PricePlan } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { SelectField } from "@/ui/controls"
import { RadioEntries } from "@/ui/entries"
import { Section } from "@/ui/page"
import { BookForm, useBookText } from "./books"
import { ConditionFields, useConditionText, type Part } from "./condition"
import { AddButton, AmountField, CurrencyField, FactorField, Form, IdField, Kept, Notice, Rows, type Row } from "./fields"
import {
  always, anyRequest, currencies, editAccounting, editRules, exactSettlement, freeId, fromNanos, idTaken, isAlways, move, nativeModels, neverMatches, put,
} from "./model"
import { useText } from "./text"

type PriceRule = PolicyRules["prices"][number]
interface Props { document: ConfigDocument; edit: Edit }

const PLANS = ["book", "per_request", "free", "statistics_only"] as const
type PlanKind = (typeof PLANS)[number]
const planKind = (plan: PricePlan): PlanKind | undefined => PLANS.find((kind) => plan === kind || (typeof plan === "object" && kind in plan))

/** The one adjustment that applies to every price, which the form shows as a single factor. */
const isPlainFactor = ({ when, metrics }: PriceAdjustment) => metrics === null && isAlways(when)

export function Prices({ document, edit }: Props) {
  const { say } = useText()
  const describe = useConditionText(document)
  const { adjustment, price } = useBookText()
  const [book, setBook] = useState<{ item: Priced<PriceBook>; isNew: boolean } | null>(null)
  const [plan, setPlan] = useState<{ item: Priced<PricePlan>; isNew: boolean } | null>(null)
  const [rule, setRule] = useState<{ rule: PriceRule; isNew: boolean } | null>(null)
  const { books, plans, rules } = document.accounting
  const models = nativeModels(document)

  const bookRows = books.map((item): Row => {
    const { id, terms: { currency, cards, subscription } } = item
    const users = [...new Set(plans.filter(({ terms }) => typeof terms === "object" && "book" in terms && terms.book.book === id).map((plan) => plan.id))]
    return {
      id,
      title: id,
      details: [
        say("currency_is", { currency }),
        say("book_cards", { count: cards.length, list: cards.slice(0, 3).map(({ models: names }) => (names ? names.slice(0, 3).join(", ") + (names.length > 3 ? " …" : "") : say("every_model"))).join(" · ") + (cards.length > 3 ? " …" : "") }),
        ...(subscription ? [say("subscription")] : []),
      ],
      edit: () => setBook({ item, isNew: false }),
      items: [],
      remove: {
        body: say("book_delete"),
        blocked: users.length ? say("book_used", { list: users.join(", ") }) : undefined,
        run: () => editAccounting(edit, (accounting) => ({ books: accounting.books.filter((other) => other.id !== id) })),
      },
    }
  })

  const planText = (terms: PricePlan): string[] => {
    if (terms === "free" || terms === "statistics_only") return [say(`plan_${terms}_hint`)]
    if (typeof terms !== "object") return [say("newer")]
    if ("per_request" in terms) return [say("plan_text_request", { amount: `${fromNanos(terms.per_request.nanos)} ${terms.per_request.currency}` })]
    if (!("book" in terms)) return [say("newer")]
    const { book: from, adjustments, overrides, minimum } = terms.book
    const currency = books.find(({ id }) => id === from)?.terms.currency ?? ""
    return [
      say("plan_text_book", { book: from }),
      ...adjustments.map(adjustment),
      ...overrides.map((item) => say("override", { price: price(item, currency) })),
      ...(minimum === null ? [] : [say("minimum_is", { amount: `${fromNanos(minimum)} ${currency}` })]),
    ]
  }
  const planRows = plans.map((item): Row => {
    const { id, terms } = item
    const users = rules.prices.filter(({ then }) => then === id).map((rule) => rule.id)
    return {
      id,
      title: id,
      details: [planText(terms).join(" · ")],
      edit: planKind(terms) ? () => setPlan({ item, isNew: false }) : undefined,
      items: [],
      remove: {
        body: say("plan_delete"),
        blocked: users.length ? say("plan_used", { list: users.join(", ") }) : undefined,
        run: () => editAccounting(edit, (accounting) => ({ plans: accounting.plans.filter((other) => other.id !== id) })),
      },
    }
  })

  /** Configured models that the price book of a plan leaves out. */
  const uncovered = (id: string, names: string[]): string[] => {
    const terms = plans.find((item) => item.id === id)?.terms
    if (typeof terms !== "object" || !("book" in terms)) return []
    const cards = books.find((item) => item.id === terms.book.book)?.terms.cards
    return cards ? names.filter((name) => !cards.some((card) => !card.models || card.models.includes(name))) : []
  }
  const ruleRows = rules.prices.map((item, index): Row => {
    const { ids, groups } = item.when.upstream_models
    const missing = !groups && !item.disabled ? uncovered(item.then, ids ? [...new Set(ids.map(({ model }) => model))] : models) : []
    return {
      id: item.id,
      title: item.then,
      details: [describe.all(item.when).join(" · ") || say("every_request")],
      notes: [
        ...(neverMatches(item.when) ? [say("never_matches")] : []),
        ...(missing.length ? [say("uncovered", { list: missing.slice(0, 6).join(", ") + (missing.length > 6 ? " …" : "") })] : []),
      ],
      disabled: item.disabled,
      managedBy: item.managed_by,
      edit: item.managed_by ? undefined : () => setRule({ rule: item, isNew: false }),
      items: [
        { label: say("up"), disabled: index === 0, onSelect: () => editRules(edit, "prices", (list) => move(list, index, -1)) },
        { label: say("down"), disabled: index === rules.prices.length - 1, onSelect: () => editRules(edit, "prices", (list) => move(list, index, 1)) },
        ...(item.managed_by ? [] : [{
          label: say(item.disabled ? "enable" : "disable"),
          onSelect: () => editRules(edit, "prices", (list) => put(list, { ...item, disabled: !item.disabled })),
        }]),
      ],
      remove: item.managed_by ? undefined : {
        body: say("price_rule_delete"),
        run: () => editRules(edit, "prices", (list) => list.filter(({ id }) => id !== item.id)),
      },
    }
  })
  const first = plans[0]?.id
  return (
    <>
      <Section title={say("books")} note={say("books_note")} tools={<AddButton onClick={() => setBook({
        isNew: true, item: { id: "", terms: { currency: currencies(document)[0] ?? "USD", settlement: exactSettlement(), subscription: false, cards: [] } },
      })}>{say("book_add")}</AddButton>}>
        {bookRows.length ? <Rows label={say("books")} rows={bookRows} /> : <p className="hint">{say("books_none")}</p>}
      </Section>
      <Section title={say("plans")} note={say("plans_note")} tools={<AddButton onClick={() => setPlan({
        isNew: true, item: { id: "", terms: books[0] ? { book: { book: books[0].id, adjustments: [], overrides: [], minimum: null } } : "statistics_only" },
      })}>{say("plan_add")}</AddButton>}>
        {planRows.length ? <Rows label={say("plans")} rows={planRows} /> : <p className="hint">{say("plans_none")}</p>}
      </Section>
      <Section title={say("price_rules")} note={say("price_rules_note")} tools={first && <AddButton onClick={() => setRule({
        isNew: true, rule: { id: freeId(document, "price"), disabled: false, when: anyRequest(), then: first },
      })}>{say("price_rule_add")}</AddButton>}>
        {!rules.prices.some(({ disabled }) => !disabled) && <Notice>{say("price_rules_none")}</Notice>}
        {ruleRows.length > 0 && <Rows numbered label={say("price_rules")} rows={ruleRows} />}
        {!first && <p className="hint">{say("plan_first")}</p>}
      </Section>
      {book && <BookForm {...book} document={document} edit={edit} onClose={() => setBook(null)} />}
      {plan && <PlanForm {...plan} document={document} edit={edit} onClose={() => setPlan(null)} />}
      {rule && <PriceRuleForm {...rule} document={document} edit={edit} onClose={() => setRule(null)} />}
    </>
  )
}

const RULE_PARTS: Part[] = ["providers", "upstream_models", "credentials", "operations", "public_models", "scope", "users", "keys"]

function PriceRuleForm({ document, edit, rule, isNew, onClose }: Props & { rule: PriceRule; isNew: boolean; onClose: () => void }) {
  const { say } = useText()
  const [value, setValue] = useState(rule)
  const plans = [...new Set([...document.accounting.plans.map(({ id }) => id), value.then])]
  return (
    <Form title={say(isNew ? "price_rule_add" : "price_rule_edit")} onClose={onClose} problem={neverMatches(value.when) ? say("choose_missing") : undefined}
      onSave={() => editRules(edit, "prices", (rules) => put(rules, value))}>
      <SelectField label={say("plan")} value={value.then} options={plans.map((id) => ({ value: id, label: id }))} onChange={(then) => setValue({ ...value, then })} />
      <h3>{say("applies_to")}</h3>
      <ConditionFields document={document} value={value.when} onChange={(when) => setValue({ ...value, when })} parts={RULE_PARTS} />
      <IdField value={value.id} isNew={isNew} taken={idTaken(document, value.id)} onChange={(id) => setValue({ ...value, id })} />
    </Form>
  )
}

function PlanForm({ document, edit, item, isNew, onClose }: Props & { item: Priced<PricePlan>; isNew: boolean; onClose: () => void }) {
  const { say } = useText()
  const { adjustment, price } = useBookText()
  const { books, plans } = document.accounting
  const [id, setId] = useState(item.id)
  const [terms, setTerms] = useState(item.terms)
  const kind = planKind(terms)!
  const known = currencies(document)
  const currency = known[0] ?? "USD"
  const setKind = (next: PlanKind) => setTerms(next === "free" || next === "statistics_only" ? next
    : next === "per_request" ? { per_request: { currency, nanos: 10_000_000 } }
      : { book: { book: books[0]!.id, adjustments: [], overrides: [], minimum: null } })
  const book = typeof terms === "object" && "book" in terms ? terms.book : null
  const request = typeof terms === "object" && "per_request" in terms ? terms.per_request : null
  const setBook = (next: Partial<NonNullable<typeof book>>) => book && setTerms({ book: { ...book, ...next } })
  const plain = book?.adjustments.filter(isPlainFactor) ?? []
  const factor = plain.length === 1 ? plain[0]!.multiplier : "1"
  const setFactor = (multiplier: string) => {
    if (!book) return
    const others = book.adjustments.filter((item) => item !== plain[0])
    setBook({ adjustments: /^1(\.0*)?$/.test(multiplier) ? others : [{ when: always(), metrics: null, multiplier }, ...others] })
  }
  const bookCurrency = books.find((item) => item.id === book?.book)?.terms.currency ?? ""
  return (
    <Form title={isNew ? say("plan_add") : say("plan_edit", { id: item.id })} onClose={onClose}
      onSave={() => editAccounting(edit, (accounting) => ({ plans: put(accounting.plans, { id, terms }) }))}>
      <IdField value={id} isNew={isNew} taken={plans.some((other) => other.id === id)} hint={say("plan_id_hint")} onChange={setId} />
      <RadioEntries label={say("plan_kind")} value={kind} onChange={(next) => setKind(next as PlanKind)}
        options={PLANS.filter((item) => item !== "book" || books.length > 0).map((item) => ({ value: item, label: say(`plan_${item}`), hint: say(`plan_${item}_hint`) }))} />
      {book && <>
        <div className="form-grid">
          <SelectField label={say("book")} value={book.book} onChange={(next) => setBook({ book: next })}
            options={[...new Set([...books.map((item) => item.id), book.book])].map((item) => ({ value: item, label: item }))} />
          {plain.length < 2 && <FactorField label={say("factor")} hint={say("factor_hint")} value={factor} onChange={setFactor} />}
          <AmountField key={bookCurrency} optional label={say("plan_minimum")} hint={say("plan_minimum_hint")} currency={bookCurrency} value={book.minimum} onChange={(minimum) => setBook({ minimum })} />
        </div>
        <Kept items={[
          ...book.adjustments.filter((item) => plain.length > 1 || !isPlainFactor(item)).map(adjustment),
          ...book.overrides.map((item) => say("override", { price: price(item, bookCurrency) })),
        ]} />
      </>}
      {request && <div className="form-grid">
        <CurrencyField value={request.currency} known={known} onChange={(next) => setTerms({ per_request: { ...request, currency: next } })} />
        <AmountField label={say("request_price")} currency={request.currency} value={request.nanos} onChange={(nanos) => setTerms({ per_request: { ...request, nanos: nanos ?? 0 } })} />
      </div>}
    </Form>
  )
}
