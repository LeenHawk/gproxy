import type { ConfigDocument, OrganizationChoices, OrganizationRules, Versioned } from "@/api/types"
import { ApiError, call } from "@/api/client"
import { queryClient } from "@/api/queries"
import { equal, merge } from "./document"
import { drafts } from "./draft"
import { createStore } from "./store"

// The rules an organization maintains itself, in the shape of the platform's
// document, so that the same forms edit both.

/** Unsaved changes of one organization, kept in this tab. */
export const ownDraft = createStore<{ organization: string; base: Versioned<OrganizationRules>; value: OrganizationRules } | null>(
  null, "gyrcora.organization-draft", sessionStorage)

type Rules = Versioned<OrganizationRules>

export async function saveOwnDraft(): Promise<void> {
  for (let attempt = 0; ; attempt++) {
    const current = ownDraft.get()
    if (!current) return
    const { organization, base, value } = current
    // What was typed while saving stays a draft.
    const rebase = (stored: Rules) => {
      const latest = ownDraft.get()
      if (latest?.organization !== organization) return
      const next = merge(base.value, latest.value, stored.value) as OrganizationRules
      ownDraft.set(equal(next, stored.value) ? null : { organization, base: stored, value: next })
    }
    try {
      const revision = await call("PUT /account/rules", { organization, body: { expected_revision: base.revision, value } })
      const stored = { revision, value }
      queryClient.setQueryData<{ rules: Rules }>(["account-rules", organization], (old) => old && { ...old, rules: stored })
      rebase(stored)
      void queryClient.invalidateQueries({ queryKey: ["account-rules"] })
      return
    } catch (reason) {
      if (attempt === 2 || !(reason instanceof ApiError && reason.kind === "conflict")) throw reason
      rebase(await call("GET /account/rules", { organization }))
    }
  }
}

drafts.push({ get: ownDraft.get, restore: (value) => ownDraft.set(value as ReturnType<typeof ownDraft.get>), save: saveOwnDraft })

export function asDocument(rules: OrganizationRules, { models, currencies }: OrganizationChoices): ConfigDocument {
  const all = { exclude: { ids: [], groups: [] } }
  const when = { scope: "any", users: all, public_models: all, providers: all, upstream_models: all }
  const shown = {
    providers: [{ id: "", name: "", models: Object.fromEntries(models.map((model) => [model, model])), model_routes: {}, credentials: [] }],
    rewrites: [], offers: {},
    accounting: {
      constraints: rules.constraints,
      books: currencies.map((currency) => ({ id: currency, terms: { currency, subscription: false, cards: [] } })),
      rules: {
        groups: { users: [], public_models: [], providers: [], upstream_models: [] }, delegations: [], ceilings: {},
        prices: currencies.map((currency) => ({ id: `price:${currency}`, disabled: false, when, then: { book: currency } })),
        permissions: rules.permissions ?? [], management: rules.management ?? [], limits: rules.limits ?? [],
        rewrites: rules.rewrites ?? [],
      },
    },
  }
  return shown as unknown as ConfigDocument
}

/** Sections that are closed to this administrator stay left out. */
export function fromDocument({ accounting: { rules, constraints } }: ConfigDocument, before: OrganizationRules): OrganizationRules {
  return {
    ...(before.permissions && { permissions: rules.permissions }),
    ...(before.management && { management: rules.management }),
    ...(before.rewrites && { rewrites: rules.rewrites }),
    ...(before.limits && { limits: rules.limits }),
    constraints,
  }
}
