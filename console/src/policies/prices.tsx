import { useState } from "react"
import { AllocationValues } from "@/api/generated"
import type { Allocation, ConfigDocument, Edition, PolicyRules, PriceAdjustment, PriceBook, PricePlan } from "@/api/types"
import { useDraft, type Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { SelectField } from "@/ui/controls"
import { RadioEntries } from "@/ui/entries"
import { Section } from "@/ui/page"
import { BookForm, useBookText } from "./books"
import { ConditionFields, useConditionText, type Part } from "./condition"
import { AddButton, AmountField, CurrencyField, FactorField, Form, IdField, Kept, Notice, Picks, Rows, type Row } from "./fields"
import {
  always, anyRequest, currencies, editAccounting, editRules, exactSettlement, freeId, fromNanos, hasEdition, idTaken, isAlways, move, neverMatches,
  publicModels, put, putEdition, versions,
} from "./model"
import { anchors } from "./rewrites"
import { useText } from "./text"
import { useNextVersion } from "./version"

type PriceRule = PolicyRules["sell"][number]
type Side = "sell" | "cost"
interface Props { document: ConfigDocument; edit: Edit }

const PLANS = ["book", "per_request", "resale", "free", "statistics_only"] as const
type PlanKind = (typeof PLANS)[number]
const planKind = (plan: PricePlan): PlanKind | undefined => PLANS.find((kind) => plan === kind || (typeof plan === "object" && kind in plan))

/** The one adjustment that applies to every price, which the form shows as a single factor. */
const isPlainFactor = ({ when, metrics }: PriceAdjustment) => metrics === null && isAlways(when)

export function Prices({ document, edit }: Props) {
  const { say } = useText()
  const { base } = useDraft()
  const describe = useConditionText(document)
  const { adjustment, price } = useBookText()
  const [now] = useState(() => Date.now())
  const [book, setBook] = useState<Edition<PriceBook> | null>(null)
  const [plan, setPlan] = useState<Edition<PricePlan> | null>(null)
  const [rule, setRule] = useState<{ side: Side; rule: PriceRule; isNew: boolean } | null>(null)
  const format = useFormat()
  const { books, plans, rules } = document.accounting
  const published = base?.value.accounting
  const bookVersions = versions(books, now)
  const planVersions = versions(plans, now)
  const models = publicModels(document)

  const inEffect = ({ latest, current }: { latest: Edition<unknown>; current: Edition<unknown> | undefined }, isPublished: boolean) => [
    current ? current.from_ms ? say("version_now", { version: current.version, time: format.dateTime(current.from_ms) }) : say("version_always", { version: current.version }) : say("version_none"),
    ...(latest !== current && latest.from_ms > now ? [say("version_next", { version: latest.version, time: format.dateTime(latest.from_ms) })] : []),
    ...(isPublished ? [] : [say("version_draft", { version: latest.version })]),
  ].join(" · ")
  const discard = (list: "books" | "plans", latest: Edition<unknown>, isPublished: boolean) =>
    !isPublished && latest.version > 1 ? [{
      label: say("version_discard", { version: latest.version }),
      onSelect: () => editAccounting(edit, (accounting) => ({
        [list]: (accounting[list] as Edition<unknown>[]).filter((item) => item.id !== latest.id || item.version !== latest.version),
      })),
    }] : []

  const bookRows = bookVersions.map(({ id, latest, current }): Row => {
    const { currency, cards, subscription } = latest.terms
    const users = [...new Set(plans.filter(({ terms }) => typeof terms === "object" && "book" in terms && terms.book.book === id).map((item) => item.id))]
    const isPublished = hasEdition(published?.books, latest)
    return {
      id,
      title: id,
      details: [
        say("currency_is", { currency }),
        say("book_cards", { count: cards.length, list: cards.slice(0, 3).map(({ models: names }) => (names ? names.slice(0, 3).join(", ") + (names.length > 3 ? " …" : "") : say("every_model"))).join(" · ") + (cards.length > 3 ? " …" : "") }),
        ...(subscription ? [say("subscription")] : []),
        inEffect({ latest, current }, isPublished),
      ],
      edit: () => setBook(latest),
      items: discard("books", latest, isPublished),
      remove: {
        body: say("book_delete"),
        blocked: users.length ? say("book_used", { list: users.join(", ") }) : undefined,
        run: () => editAccounting(edit, (accounting) => ({ books: accounting.books.filter((item) => item.id !== id) })),
      },
    }
  })

  const planText = (terms: PricePlan): string[] => {
    if (terms === "free" || terms === "statistics_only") return [say(`plan_${terms}_hint`)]
    if (typeof terms !== "object") return [say("newer")]
    if ("per_request" in terms) return [say("plan_text_request", { amount: `${fromNanos(terms.per_request.nanos)} ${terms.per_request.currency}` })]
    if ("resale" in terms) {
      const { currency, multiplier, request_fee: fee } = terms.resale
      return [say("plan_text_resale", { factor: multiplier }) + (fee ? ` + ${fromNanos(fee)} ${currency}` : "")]
    }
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
  const planRows = planVersions.map(({ id, latest, current }): Row => {
    const isPublished = hasEdition(published?.plans, latest)
    const users = [
      ...[...rules.sell, ...rules.cost].filter(({ then }) => then === id).map((item) => item.id),
      ...Object.entries(document.offers).filter(([, offer]) => offer.sell.includes(id)).map(([organization]) => organization),
    ]
    return {
      id,
      title: id,
      details: [planText(latest.terms).join(" · "), inEffect({ latest, current }, isPublished)],
      edit: planKind(latest.terms) ? () => setPlan(latest) : undefined,
      items: discard("plans", latest, isPublished),
      remove: {
        body: say("plan_delete"),
        blocked: users.length ? say("plan_used", { list: users.join(", ") }) : undefined,
        run: () => editAccounting(edit, (accounting) => ({ plans: accounting.plans.filter((item) => item.id !== id) })),
      },
    }
  })

  /** Configured models that the price book of a plan leaves out. */
  const uncovered = (id: string, names: string[]): string[] => {
    const terms = planVersions.find((item) => item.id === id)?.current?.terms
    if (typeof terms !== "object" || !("book" in terms)) return []
    const cards = bookVersions.find((item) => item.id === terms.book.book)?.current?.terms.cards
    return cards ? names.filter((name) => !cards.some((card) => !card.models || card.models.includes(name))) : []
  }
  const ruleRows = (side: Side) => rules[side].map((item, index): Row => {
    const missing = side === "sell" && !item.when.public_models.groups && !item.disabled ? uncovered(item.then, item.when.public_models.ids ?? models) : []
    return {
      id: item.id,
      title: item.then,
      details: [describe.all(item.when).join(" · ") || say("every_request")],
      notes: [
        ...(neverMatches(item.when) ? [say("never_matches")] : []),
        ...(planVersions.some(({ id, current }) => id === item.then && current) ? [] : [say("plan_inactive")]),
        ...(missing.length ? [say("uncovered", { list: missing.slice(0, 6).join(", ") + (missing.length > 6 ? " …" : "") })] : []),
      ],
      disabled: item.disabled,
      managedBy: item.managed_by,
      edit: item.managed_by ? undefined : () => setRule({ side, rule: item, isNew: false }),
      items: [
        { label: say("up"), disabled: index === 0, onSelect: () => editRules(edit, side, (list) => move(list, index, -1)) },
        { label: say("down"), disabled: index === rules[side].length - 1, onSelect: () => editRules(edit, side, (list) => move(list, index, 1)) },
        ...(item.managed_by ? [] : [{
          label: say(item.disabled ? "enable" : "disable"),
          onSelect: () => editRules(edit, side, (list) => put(list, { ...item, disabled: !item.disabled })),
        }]),
      ],
      remove: item.managed_by ? undefined : {
        body: say(`${side}_delete`),
        blocked: side === "sell" ? anchors(document, "before_sell", item.id, say) : undefined,
        run: () => editRules(edit, side, (list) => list.filter(({ id }) => id !== item.id)),
      },
    }
  })
  const first = plans[0]?.id
  return (
    <>
      <Section title={say("books")} note={say("books_note")} tools={<AddButton onClick={() => setBook({
        id: "", version: 0, from_ms: now, until_ms: null,
        terms: { currency: currencies(document)[0] ?? "USD", settlement: exactSettlement(), subscription: false, cards: [] },
      })}>{say("book_add")}</AddButton>}>
        {bookRows.length ? <Rows label={say("books")} rows={bookRows} /> : <p className="hint">{say("books_none")}</p>}
      </Section>
      <Section title={say("plans")} note={say("plans_note")} tools={<AddButton onClick={() => setPlan({
        id: "", version: 0, from_ms: now, until_ms: null,
        terms: books[0] ? { book: { book: books[0].id, adjustments: [], overrides: [], minimum: null } } : "statistics_only",
      })}>{say("plan_add")}</AddButton>}>
        {planRows.length ? <Rows label={say("plans")} rows={planRows} /> : <p className="hint">{say("plans_none")}</p>}
      </Section>
      {(["sell", "cost"] as const).map((side) => (
        <Section key={side} title={say(side)} note={say(`${side}_note`)} tools={first && <AddButton onClick={() => setRule({
          side, isNew: true, rule: { id: freeId(document, side), disabled: false, when: anyRequest(), then: first },
        })}>{say("price_rule_add")}</AddButton>}>
          {side === "sell" && !rules.sell.some(({ disabled }) => !disabled) && <Notice tone="fault">{say("sell_none")}</Notice>}
          {rules[side].length > 0 ? <Rows numbered label={say(side)} rows={ruleRows(side)} /> : side === "cost" && <p className="hint">{say("cost_none")}</p>}
          {!first && <p className="hint">{say("plan_first")}</p>}
        </Section>
      ))}
      {book && <BookForm document={document} edit={edit} edition={book} published={hasEdition(published?.books, book)} onClose={() => setBook(null)} />}
      {plan && <PlanForm document={document} edit={edit} edition={plan} published={hasEdition(published?.plans, plan)} onClose={() => setPlan(null)} />}
      {rule && <PriceRuleForm {...rule} document={document} edit={edit} onClose={() => setRule(null)} />}
    </>
  )
}

const RULE_PARTS: Record<Side, Part[]> = {
  sell: ["scope", "users", "keys", "public_models", "operations", "providers"],
  cost: ["providers", "upstream_models", "credentials", "operations"],
}

function PriceRuleForm({ document, edit, side, rule, isNew, onClose }: Props & { side: Side; rule: PriceRule; isNew: boolean; onClose: () => void }) {
  const { say } = useText()
  const [value, setValue] = useState(rule)
  const plans = [...new Set([...document.accounting.plans.map(({ id }) => id), value.then])]
  return (
    <Form title={say(isNew ? `${side}_add` : `${side}_edit`)} onClose={onClose} problem={neverMatches(value.when) ? say("choose_missing") : undefined}
      onSave={() => editRules(edit, side, (rules) => put(rules, value))}>
      <SelectField label={say("plan")} value={value.then} options={plans.map((id) => ({ value: id, label: id }))} onChange={(then) => setValue({ ...value, then })} />
      <h3>{say("applies_to")}</h3>
      <ConditionFields document={document} value={value.when} onChange={(when) => setValue({ ...value, when })} parts={RULE_PARTS[side]} />
      <IdField value={value.id} isNew={isNew} taken={idTaken(document, value.id)} onChange={(id) => setValue({ ...value, id })} />
    </Form>
  )
}

function PlanForm({ document, edit, edition, published, onClose }: Props & {
  edition: Edition<PricePlan>
  published: boolean
  onClose: () => void
}) {
  const { say, word } = useText()
  const { adjustment, price } = useBookText()
  const { books, plans } = document.accounting
  const [id, setId] = useState(edition.id)
  const [terms, setTerms] = useState(edition.terms)
  const version = useNextVersion(plans, edition, published)
  const isNew = edition.version === 0
  const kind = planKind(terms)!
  const known = currencies(document)
  const currency = known[0] ?? "USD"
  const setKind = (next: PlanKind) => setTerms(next === "free" || next === "statistics_only" ? next
    : next === "per_request" ? { per_request: { currency, nanos: 10_000_000 } }
      : next === "book" ? { book: { book: books[0]!.id, adjustments: [], overrides: [], minimum: null } }
        : { resale: { currency, settlement: exactSettlement(), includes: ["primary"], allocation: "full", multiplier: "1", request_fee: 0 } })
  const book = typeof terms === "object" && "book" in terms ? terms.book : null
  const resale = typeof terms === "object" && "resale" in terms ? terms.resale : null
  const request = typeof terms === "object" && "per_request" in terms ? terms.per_request : null
  const setBook = (next: Partial<NonNullable<typeof book>>) => book && setTerms({ book: { ...book, ...next } })
  const setResale = (next: Partial<NonNullable<typeof resale>>) => resale && setTerms({ resale: { ...resale, ...next } })
  const plain = book?.adjustments.filter(isPlainFactor) ?? []
  const factor = plain.length === 1 ? plain[0]!.multiplier : "1"
  const setFactor = (multiplier: string) => {
    if (!book) return
    const others = book.adjustments.filter((item) => item !== plain[0])
    setBook({ adjustments: /^1(\.0*)?$/.test(multiplier) ? others : [{ when: always(), metrics: null, multiplier }, ...others] })
  }
  const bookCurrency = books.find((item) => item.id === book?.book)?.terms.currency ?? ""
  const problem = version.problem ?? (resale && !resale.includes.length ? say("choose_missing") : undefined)
  return (
    <Form title={isNew ? say("plan_add") : say("plan_edit", { id: edition.id })} onClose={onClose} problem={problem}
      onSave={() => version.unchanged(terms) || editAccounting(edit, (accounting) => ({ plans: putEdition(accounting.plans, version.finish(id, terms)) }))}>
      <IdField value={id} isNew={isNew} taken={plans.some((item) => item.id === id)} hint={say("plan_id_hint")} onChange={setId} />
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
      {resale && <>
        <div className="form-grid">
          <CurrencyField value={resale.currency} known={known} hint={say("resale_currency_hint")} onChange={(next) => setResale({ currency: next })} />
          <FactorField label={say("factor")} hint={say("resale_factor_hint")} value={resale.multiplier} onChange={(multiplier) => setResale({ multiplier })} />
          <AmountField label={say("request_fee")} currency={resale.currency} value={resale.request_fee} onChange={(fee) => setResale({ request_fee: fee ?? 0 })} />
        </div>
        <Picks label={say("includes")} hint={say("includes_hint")} value={resale.includes} onChange={(includes) => setResale({ includes })} error={resale.includes.length ? undefined : say("choose_one")}
          options={["primary", "retry", "candidate", "session"].map((item) => ({ value: item, label: word(`work_${item}`, item) }))} />
        <RadioEntries label={say("allocation")} value={resale.allocation} onChange={(next) => setResale({ allocation: next as Allocation })}
          options={AllocationValues.map((item) => ({ value: item, label: say(`allocation_${item}`) }))} />
      </>}
      {version.fields}
      {version.problem && <Notice>{version.problem}</Notice>}
    </Form>
  )
}
