import type { ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { optionSource } from "@/api/options"
import { connectionProfiles } from "@/api/configuration"
import type { CredentialDto } from "@/generated/sdk"
import { useConsoleContext } from "@/capability/session"
import type { CollectionProps } from "@/pages/identity/collection"
import { credentialFields } from "@/pages/providers/fields"
import { parsePlaygroundCookie } from "./cookie-import"
import { RecordDialog, RecordEditor, type FormField } from "@/components/record-form"
import { ErrorNotice } from "@/components/state"
import { ownerColumns, ownerValue, useOwnerChoices } from "./ownership"
import { FederationPanel } from "./federation"
import { FEDERATION_KIND, FEDERATION_LAST_FIELD, applyFederation, federationFacts, federationFields, federationValues } from "./federation-secret"

type FormProps = Parameters<NonNullable<CollectionProps<CredentialDto, unknown, unknown>["renderForm"]>>[0] & { providerId: string; channel: string; credentialKinds: string[]; paidUsage: boolean; quotaCap?: boolean; inline?: boolean; secretActions?: ReactNode }
export function CredentialForm({ providerId, channel, credentialKinds, paidUsage, quotaCap = false, inline = false, secretActions, ...props }: FormProps) {
  const { t } = useTranslation()
  const context = useConsoleContext()
  const ownership = useOwnerChoices()
  const original = props.original
  const fixedKind = credentialKinds.length === 1 ? credentialKinds[0] : undefined
  const choicesForKinds = credentialKinds.map(value => ({ value, label: t(`credentialKinds.${value}`, { defaultValue: value }) }))
  const supportsRegion = channel === "vertex" || channel === "vertexexpress"
  const supportsPaidUsage = paidUsage
  const metadata = (original?.metadata ?? {}) as Record<string, unknown>
  const allowPaidUsage = metadata.allow_paid_usage === true
  const formMetadata = { ...metadata }
  if (supportsPaidUsage) delete formMetadata.allow_paid_usage
  if (supportsRegion) delete formMetadata.location
  const capPercent = typeof metadata.cap_percent === "number" ? metadata.cap_percent : null
  if (quotaCap) delete formMetadata.cap_percent
  // Workload Identity Federation: named fields instead of one secret box, and
  // the public values the server derived shown apart from the free metadata.
  const offersFederation = channel === "claudeapi" && (credentialKinds.includes(FEDERATION_KIND) || original?.authKind === FEDERATION_KIND)
  const facts = offersFederation && original?.authKind === FEDERATION_KIND ? federationFacts(metadata) : null
  if (facts) delete formMetadata.federation
  const selectedOwner = original ? ownerValue(original) : ownership.defaultOwner
  const choices = ownership.choices.some(row => row.value === selectedOwner) ? ownership.choices : [...ownership.choices, { value: selectedOwner, label: selectedOwner }]
  const fields: FormField[] = credentialFields.filter(field => context.scope?.kind === "instance" || !["connectionProfileId", "proxy"].includes(field.name)).map(field => field.name === "secret" ? { ...field, description: t("form.credentialSecretHint") } : field.name === "connectionProfileId" ? { ...field, kind: "searchable" as const, emptyLabel: t("form.unset"), source: context.has("configuration.connection-profiles") ? optionSource(connectionProfiles, row => ({ value: row.id, label: row.name })) : undefined } : field.name === "proxy" ? { ...field, proxyScope: () => original ? { scope: "credential" as const, credential_id: original.id } : { scope: "provider" as const, provider_id: providerId, parent: true } } : { ...field })
  const authField = fields.find(field => field.name === "authKind")
  if (authField) authField.choices = choicesForKinds
  if (fixedKind) fields.splice(fields.findIndex(field => field.name === "authKind"), 1)
  const secretField = fields.find(field => field.name === "secret")!
  const parseSecret = secretField.parse!
  const kindOf = (values: Record<string, unknown>) => String(fixedKind ?? original?.authKind ?? values.authKind)
  secretField.parse = (text, values) => parseSecret(text, { ...values, authKind: kindOf(values) })
  const federated = (values: Record<string, unknown>) => offersFederation && kindOf(values) === FEDERATION_KIND
  // The details panel adds the secret to the row once it has been revealed.
  const revealed = (original as { secret?: unknown } | undefined)?.secret !== undefined
  // A credential of kind `none` signs nothing: its secret is the empty object.
  // A federation secret is edited through its own fields unless it was revealed.
  secretField.hidden = values => kindOf(values) === "none" || (federated(values) && !revealed)
  if (offersFederation) fields.splice(fields.indexOf(secretField) + 1, 0, ...federationFields(t, !!original, values => !federated(values)))
  if (channel === "vertex") secretField.description = t("form.vertexSecretHint")
  if (channel === "aws_bedrock") secretField.description = t("form.awsSecretHint")
  if (channel === "claudecode") secretField.description = t("form.claudecodeSecretHint")
  if (channel === "playground") {
    secretField.description = t("form.playgroundSecretHint")
    secretField.parse = parsePlaygroundCookie
  }
  if (supportsPaidUsage) fields.splice(1, 0, {
    name: "allowPaidUsage", kind: "switch", defaultChecked: false,
    label: t("management.allowPaidUsage"), description: t(channel === "claudecode" ? "management.claudePaidUsageHint" : channel === "codex" ? "management.codexPaidUsageHint" : "management.paidUsageHint"),
  })
  if (supportsRegion) fields.splice(1, 0, {
    name: "location", kind: "text", nullable: true,
    label: t("providerConfig.region"), description: t("management.credentialRegionHint"),
  })
  if (quotaCap) fields.splice(1, 0, {
    name: "capPercent", kind: "number", nullable: true,
    label: t("management.quotaCap"), description: t("management.quotaCapHint"),
  })
  const Form = inline ? RecordEditor : RecordDialog
  const federationEdit = !!original && federated({})
  return <>{ownership.error ? <ErrorNotice error={ownership.error} /> : null}{facts ? <FederationPanel facts={facts} /> : null}<Form {...props} extra={secretActions} extraAfter={federationEdit && !revealed ? FEDERATION_LAST_FIELD : "secret"} submitDisabled={!original && !credentialKinds.length} mode={original ? "edit" : "create"} title={t(original ? "edit.credentials" : "create.credentials")} original={{ ...original, expiresAtMs: original?.expiresAtMs === 0 ? null : original?.expiresAtMs, authKind: original?.authKind ?? credentialKinds[0], metadata: formMetadata, location: metadata.location ?? null, capPercent, allowPaidUsage, owner: selectedOwner, ...(offersFederation ? federationValues(facts) : {}) }} fields={[...fields, { name: "owner", label: t("management.owner"), kind: "select", required: true, choices }]}
    onSubmit={body => {
      const { owner, location, capPercent: cap, allowPaidUsage: paid, ...rest } = body
      if (federated(rest)) applyFederation(rest, facts, !!original)
      const editedMetadata = rest.metadata ?? metadata
      if (supportsPaidUsage && (paid !== undefined || rest.metadata !== undefined) && typeof editedMetadata === "object" && !Array.isArray(editedMetadata)) {
        rest.metadata = { ...(editedMetadata as Record<string, unknown>), allow_paid_usage: paid ?? allowPaidUsage }
      }
      if (supportsRegion && (location !== undefined || rest.metadata !== undefined)) {
        const updated = { ...(rest.metadata ?? metadata) as Record<string, unknown> }
        const region = String(location !== undefined ? location ?? "" : metadata.location ?? "").trim()
        if (region) updated.location = region
        else delete updated.location
        rest.metadata = updated
      }
      if (quotaCap && (cap !== undefined || rest.metadata !== undefined)) {
        const updated = { ...(rest.metadata ?? metadata) as Record<string, unknown> }
        const value = cap !== undefined ? cap : capPercent
        if (typeof value === "number") updated.cap_percent = value
        else delete updated.cap_percent
        rest.metadata = updated
      }
      // The server owns `metadata.federation`; an edit of the rest keeps it.
      if (facts && rest.metadata !== undefined && typeof rest.metadata === "object" && rest.metadata !== null && !Array.isArray(rest.metadata)) {
        rest.metadata = { ...(rest.metadata as Record<string, unknown>), federation: metadata.federation }
      }
      props.onSubmit({ ...rest, ...(!original && fixedKind ? { authKind: fixedKind } : {}), ...(!original && kindOf(rest) === "none" ? { secret: {} } : {}), ...(owner !== undefined || !original ? ownerColumns(String(owner ?? selectedOwner)) : {}) })
    }}
  /></>
}
