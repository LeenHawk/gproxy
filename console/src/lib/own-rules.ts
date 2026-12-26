import type { ConfigDocument, OrganizationChoices, OrganizationRules, Versioned } from "@/api/types"
import { createStore } from "./store"

// The rules an organization maintains itself, in the shape of the platform's
// document, so that the same forms edit both.

/** Unpublished changes of one organization, kept in this tab. */
export const ownDraft = createStore<{ organization: string; base: Versioned<OrganizationRules>; value: OrganizationRules } | null>(
  null, "gpmux.organization-draft", sessionStorage)

export function asDocument(rules: OrganizationRules, { models, currencies }: OrganizationChoices): ConfigDocument {
  const all = { exclude: { ids: [], groups: [] } }
  const when = { scope: "any", users: all, public_models: all, providers: all, upstream_models: all }
  const shown = {
    providers: [{ id: "", name: "", models: Object.fromEntries(models.map((model) => [model, model])), model_routes: {}, credentials: [] }],
    rewrites: [], strategies: {}, offers: {},
    accounting: {
      constraints: rules.constraints,
      books: currencies.map((currency) => ({ id: currency, terms: { currency, subscription: false, cards: [] } })),
      rules: {
        groups: { users: [], public_models: [], providers: [], upstream_models: [] }, delegations: [], ceilings: {},
        prices: currencies.map((currency) => ({ id: `price:${currency}`, disabled: false, when, then: { book: currency } })),
        permissions: rules.permissions ?? [], management: rules.management ?? [], limits: rules.limits ?? [],
        strategies: rules.strategies ?? [], rewrites: rules.rewrites ?? [],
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
    ...(before.strategies && { strategies: rules.strategies }),
    ...(before.rewrites && { rewrites: rules.rewrites }),
    ...(before.limits && { limits: rules.limits }),
    constraints,
  }
}
