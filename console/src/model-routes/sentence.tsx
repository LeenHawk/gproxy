import { Fragment, use, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { useOrganizations, useUsers } from "@/api/queries"
import type { ConfigDocument, SchedulingRule, Selection } from "@/api/types"
import { spoken } from "@/lib/label"
import { loadTexts as loadPolicyTexts } from "@/policies/text"
import { measureOf, parseTerms, type Level, type Subject, type Term } from "./expression"
import { loadTexts, say } from "./text"

/** Names of everything a rule can mention. */
export function useNames(document: ConfigDocument) {
  const { i18n } = useTranslation()
  const text = say(use(loadTexts(i18n.language)))
  const policy: Record<string, string> = use(loadPolicyTexts(i18n.language))
  const { groups } = document.accounting.rules
  const users = useUsers().data?.map(({ id, username }) => ({ id, name: username })) ?? []
  const organizations = useOrganizations().data?.pages.flatMap((page) => page.items) ?? []
  const lists: Partial<Record<Subject, { items: { id: string; name: string }[]; groups?: { id: string; name: string }[] }>> = {
    user: { items: users, groups: groups.users },
    organization: { items: organizations },
    model: { items: [...new Set(document.providers.flatMap(({ models }) => Object.keys(models)))].sort().map((id) => ({ id, name: id })), groups: groups.public_models },
    provider: { items: document.providers, groups: groups.providers },
    credential: { items: document.providers.flatMap((provider) => provider.credentials.map(({ id, label }) => ({ id, name: `${provider.name || provider.id} · ${label || id}` }))) },
  }
  const operation = (id: string) => policy[`operation_${id}`] ?? spoken(id)
  const name = (subject: Subject, value: string) => {
    const [group, id] = [value.startsWith("g:"), value.slice(2)]
    if (subject === "operation") return operation(id)
    const found = (group ? lists[subject]?.groups : lists[subject]?.items)?.find((item) => item.id === id)
    if (group) return text("group", { name: found?.name || id })
    if (!found && subject === "provider") return text("gone", { name: id })
    return found?.name || id
  }
  return { text, lists, name, operation }
}

/** A text whose `list` stands out. */
function phrase(template: string, list: ReactNode): ReactNode {
  const [before, after] = template.split("\u0000")
  return <>{before}<b className="font-semibold text-foreground [overflow-wrap:anywhere]">{list}</b>{after}</>
}

const joined = (parts: ReactNode[], between: string) => parts.map((part, index) => <Fragment key={index}>{index > 0 && between}{part}</Fragment>)

/** A rule as one sentence. */
export function Sentence({ document, rule }: { document: ConfigDocument; rule: SchedulingRule }) {
  const { t } = useTranslation()
  const { text, name } = useNames(document)
  const mark = { list: "\u0000" }
  const term = ({ subject, not, values }: Term): ReactNode => {
    if (subject === "streaming") return phrase("\u0000", text(not ? "not_streaming" : "streaming"))
    const target = subject === "provider" || subject === "credential"
    const list = values.map((value) => name(subject, value)).join(text(target ? "list_separator" : "or"))
    if (target) return phrase(text(not ? "avoid" : "only", mark), list)
    return phrase(text(not ? "is_not" : "is", { ...mark, subject: text(`subject_${subject}`) }), list)
  }
  const conditions = (source: string | undefined, raw: "when_raw" | "only") => {
    const terms = parseTerms(source)
    return terms ? terms.map(term) : [phrase(text(raw, mark), <code>{source}</code>)]
  }
  const order = (level: Level, { order = [] }: Selection) => !order.length ? [] : [phrase(text(`prefer_${level}`, mark), joined(order.map((item) => {
    const measure = measureOf(level, item)
    return measure ? text(`measure_${measure}`) : <code>{"asc" in item ? `${item.asc} ↑` : `${item.desc} ↓`}</code>
  }), text("then")))]
  const { providers, credentials, prefer_session: session, on_failure: failure, on_capacity: capacity } = rule
  const effects = [
    ...conditions(providers.filter, "only"), ...order("provider", providers),
    ...conditions(credentials.filter, "only"), ...order("credential", credentials),
    ...(failure ? [phrase(text("on_failure", mark), t(`scheduling.failure_${failure}`))] : []),
    ...(capacity ? [phrase(text("on_capacity", mark), typeof capacity === "object" ? text("waits", { seconds: capacity.WaitMillis / 1000 }) : t("scheduling.capacity_stop"))] : []),
    ...(session === undefined ? [] : [phrase("\u0000", text(session ? "session_on" : "session_off"))]),
  ]
  const when = conditions(rule.when, "when_raw")
  return (
    <p className="text-muted-foreground">
      {when.length ? <>{text("when")}{joined(when, ` ${text("and")} `)}</> : phrase("\u0000", text("every"))}
      {text("comma")}{effects.length ? joined(effects, text("semicolon")) : text("no_effect")}{text("period")}
    </p>
  )
}
