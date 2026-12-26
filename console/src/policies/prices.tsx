import { useState } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument, PolicyRules, PriceBook, Priced, Tariff } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { Button, SelectField } from "@/ui/controls"
import { Section } from "@/ui/page"
import { BookForm } from "./books"
import { ConditionFields, useConditionText, type Part } from "./condition"
import { AddButton, Form, IdField, Notice, Rows, type Row } from "./fields"
import {
  anyRequest, currencies, editAccounting, editRules, freeId, idTaken, move, nativeModels, neverMatches, put,
} from "./model"
import { PriceCatalog } from "./price-catalog-dialog"
import { useText } from "./text"

type PriceRule = PolicyRules["prices"][number]
interface Props { document: ConfigDocument; edit: Edit }

const bookOf = (tariff: Tariff) => (tariff === "free" ? null : tariff.book)

export function Prices({ document, edit }: Props) {
  const { t } = useTranslation()
  const { say } = useText()
  const [catalog, setCatalog] = useState(false)
  const describe = useConditionText(document)
  const [book, setBook] = useState<{ item: Priced<PriceBook>; isNew: boolean } | null>(null)
  const [rule, setRule] = useState<{ rule: PriceRule; isNew: boolean } | null>(null)
  const { books, rules } = document.accounting
  const models = nativeModels(document)

  const bookRows = books.map((item): Row => {
    const { id, terms: { currency, cards, subscription } } = item
    const users = rules.prices.filter(({ then }) => bookOf(then) === id).map((rule) => rule.id)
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
        blocked: users.length ? say("book_used", { list: users.slice(0, 6).join(", ") + (users.length > 6 ? " …" : "") }) : undefined,
        run: () => editAccounting(edit, (accounting) => ({ books: accounting.books.filter((other) => other.id !== id) })),
      },
    }
  })

  /** Configured models that a price book leaves out. */
  const uncovered = (tariff: Tariff, names: string[]): string[] => {
    const cards = books.find((item) => item.id === bookOf(tariff))?.terms.cards
    return cards ? names.filter((name) => !cards.some((card) => !card.models || card.models.includes(name))) : []
  }
  const ruleRows = rules.prices.map((item, index): Row => {
    const { ids, groups } = item.when.upstream_models
    const missing = !groups && !item.disabled ? uncovered(item.then, ids ? [...new Set(ids.map(({ model }) => model))] : models) : []
    return {
      id: item.id,
      title: bookOf(item.then) ?? say("free"),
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
  return (
    <>
      <Section title={say("books")} note={say("books_note")} tools={<><Button onClick={() => setCatalog(true)}>{t("priceCatalog.open")}</Button><AddButton onClick={() => setBook({
        isNew: true, item: { id: "", terms: { currency: currencies(document)[0] ?? "USD", subscription: false, cards: [] } },
      })}>{say("book_add")}</AddButton></>}>
        {bookRows.length ? <Rows label={say("books")} rows={bookRows} /> : <p className="hint">{say("books_none")}</p>}
      </Section>
      <Section title={say("price_rules")} note={say("price_rules_note")} tools={<AddButton onClick={() => setRule({
        isNew: true, rule: { id: freeId(document, "price"), disabled: false, when: anyRequest(), then: books[0] ? { book: books[0].id } : "free" },
      })}>{say("price_rule_add")}</AddButton>}>
        {!rules.prices.some(({ disabled }) => !disabled) && <Notice>{say("price_rules_none")}</Notice>}
        {ruleRows.length > 0 && <Rows numbered label={say("price_rules")} rows={ruleRows} />}
      </Section>
      {catalog && <PriceCatalog document={document} providers={document.providers} edit={edit} onClose={() => setCatalog(false)} />}
      {book && <BookForm {...book} document={document} edit={edit} onClose={() => setBook(null)} />}
      {rule && <PriceRuleForm {...rule} document={document} edit={edit} onClose={() => setRule(null)} />}
    </>
  )
}

const RULE_PARTS: Part[] = ["providers", "upstream_models", "credentials", "operations", "public_models", "scope", "users", "keys"]

function PriceRuleForm({ document, edit, rule, isNew, onClose }: Props & { rule: PriceRule; isNew: boolean; onClose: () => void }) {
  const { say } = useText()
  const [value, setValue] = useState(rule)
  const chosen = bookOf(value.then)
  const books = [...new Set([...document.accounting.books.map(({ id }) => id), ...(chosen === null ? [] : [chosen])])]
  return (
    <Form title={say(isNew ? "price_rule_add" : "price_rule_edit")} onClose={onClose} problem={neverMatches(value.when) ? say("choose_missing") : undefined}
      onSave={() => editRules(edit, "prices", (rules) => put(rules, value))}>
      <SelectField label={say("price_of")} value={chosen === null ? "" : `b:${chosen}`}
        options={[{ value: "", label: say("free") }, ...books.map((id) => ({ value: `b:${id}`, label: id }))]}
        onChange={(next) => setValue({ ...value, then: next ? { book: next.slice(2) } : "free" })} />
      <h3>{say("applies_to")}</h3>
      <ConditionFields document={document} value={value.when} onChange={(when) => setValue({ ...value, when })} parts={RULE_PARTS} />
      <IdField value={value.id} isNew={isNew} taken={idTaken(document, value.id)} onChange={(id) => setValue({ ...value, id })} />
    </Form>
  )
}
