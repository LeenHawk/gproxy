//! Workload Identity Federation credentials of the `claudeapi` channel.
//!
//! The secret is a key pair and a handful of identifiers rather than one
//! pasted string, so it gets named fields. An empty private key asks the
//! server to generate one on a create and to keep the stored one on an edit;
//! an edit sends only the settings that changed. The values the operator
//! registers in the Claude Console come back as `metadata.federation`.

import type { TFunction } from "i18next"
import type { FormField } from "@/components/record-form"
import type { FormValues } from "@/components/record-form-values"

export const FEDERATION_KIND = "federation"

/** Form field name to secret field name, in the order the form lists them. */
const SECRET_NAMES = {
  fedIssuer: "issuer",
  fedSubject: "subject",
  fedAudience: "audience",
  fedPrivateKey: "private_key",
  fedRuleId: "federation_rule_id",
  fedOrganizationId: "organization_id",
  fedWorkspaceId: "workspace_id",
  fedServiceAccountId: "service_account_id",
} as const
type FieldName = keyof typeof SECRET_NAMES
const FIELD_NAMES = Object.keys(SECRET_NAMES) as FieldName[]
/** The field the secret actions follow while the raw secret is not shown. */
export const FEDERATION_LAST_FIELD: FieldName = FIELD_NAMES[FIELD_NAMES.length - 1]

export type FederationFacts = Record<string, unknown> & { jwk?: Record<string, unknown>; jwks?: Array<Record<string, unknown>> }

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null
}
export const text = (value: unknown) => typeof value === "string" && value ? value : null

export function federationFacts(metadata: Record<string, unknown>): FederationFacts | null {
  return record(metadata.federation) as FederationFacts | null
}

/** The stored settings as form values; the private key is never read back. */
export function federationValues(facts: FederationFacts | null): Record<string, unknown> {
  const values: Record<string, unknown> = {}
  for (const name of FIELD_NAMES) if (name !== "fedPrivateKey") values[name] = text(facts?.[SECRET_NAMES[name]])
  return values
}

/** Claude Console pages the identifiers are read from. */
const CONSOLE = "https://platform.claude.com"
const LINKS: Partial<Record<FieldName, string>> = {
  fedRuleId: `${CONSOLE}/keys/workload-identity`,
  fedOrganizationId: `${CONSOLE}/settings/organization`,
  fedWorkspaceId: `${CONSOLE}/settings/workspaces`,
  fedServiceAccountId: `${CONSOLE}/keys/service-accounts`,
}
/** Everything but the rule and the organization can be left empty. */
const REQUIRED: ReadonlyArray<FieldName> = ["fedRuleId", "fedOrganizationId"]

export function federationFields(t: TFunction, hidden: (values: FormValues) => boolean): FormField[] {
  const labels: Record<FieldName, string> = {
    fedIssuer: t("federation.issuer"),
    fedSubject: t("federation.subject"),
    fedAudience: t("federation.audience"),
    fedPrivateKey: t("federation.privateKey"),
    fedRuleId: t("federation.ruleId"),
    fedOrganizationId: t("federation.organizationId"),
    fedWorkspaceId: t("federation.workspaceId"),
    fedServiceAccountId: t("federation.serviceAccountId"),
  }
  return FIELD_NAMES.map(name => ({
    name, hidden, nullable: true,
    label: REQUIRED.includes(name) ? labels[name] : t("federation.optional", { label: labels[name] }),
    ...(LINKS[name] ? { link: { href: LINKS[name], label: t("federation.openConsole") } } : {}),
    // A PEM spans lines, so it takes the multi-line control and is kept as text.
    ...(name === "fedPrivateKey" ? { kind: "json" as const, parse: (value: string) => value.trim() } : { kind: "text" as const }),
  }))
}

/**
 * Move the federation fields of a form body into its `secret`. A create sends
 * what was filled in. An edit sends the changed settings only, which the
 * server applies to the stored secret; a new private key replaces the whole
 * secret, so the unchanged settings go with it.
 */
export function applyFederation(body: Record<string, unknown>, facts: FederationFacts | null, editing: boolean) {
  const patch: Record<string, unknown> = {}
  for (const name of FIELD_NAMES) {
    if (!(name in body)) continue
    patch[SECRET_NAMES[name]] = body[name]
    delete body[name]
  }
  if (!editing) {
    body.secret = patch
    return
  }
  if (!Object.keys(patch).length) return
  if (text(patch.private_key)) {
    for (const name of FIELD_NAMES) {
      const key = SECRET_NAMES[name]
      if (!(key in patch) && text(facts?.[key])) patch[key] = facts?.[key]
    }
  }
  body.secret = { ...record(body.secret), ...patch }
}

