import { use } from "react"
import { useTranslation } from "react-i18next"
import { useOrganizations, useUsers } from "@/api/queries"
import type { ConfigDocument, Order } from "@/api/types"
import { spoken } from "@/lib/label"
import { loadTexts as loadPolicyTexts } from "@/policies/text"
import type { Option } from "@/ui/searchable-select"
import { OPERATIONS } from "@/policies/model"
import { measureOf, nameable, type Level, type Subject } from "./expression"
import { loadTexts, say } from "./text"

export type Names = ReturnType<typeof useNames>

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
  const options = (subject: Subject, chosen: string[]): Option[] => {
    const { items = [], groups = [] } = lists[subject] ?? {}
    const known = subject === "operation" ? OPERATIONS.map((id) => ({ value: `i:${id}`, label: operation(id) })) : [
      ...groups.filter(({ id }) => nameable(id)).map(({ id, name }) => ({ value: `g:${id}`, label: text("group", { name: name || id }) })),
      ...items.map(({ id, name }) => ({ value: `i:${id}`, label: name || id })),
    ]
    const values = new Set(known.map(({ value }) => value))
    return [...known, ...chosen.filter((value) => !values.has(value)).map((value) => ({ value, label: name(subject, value) }))]
  }
  return { text, name, options }
}

export const orderText = (text: Names["text"], level: Level, order: Order[]) => order.map((item) => {
  const measure = measureOf(level, item)
  return measure ? text(`measure_${measure}`) : "asc" in item ? `${item.asc} ↑` : `${item.desc} ↓`
}).join(" › ")
