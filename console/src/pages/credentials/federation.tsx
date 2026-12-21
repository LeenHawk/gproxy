//! The read-only panel of a Workload Identity Federation credential: what the
//! operator registers in the Claude Console, each value with a copy button.

import { BookOpenIcon, Copy, ExternalLinkIcon } from "lucide-react"
import { useTranslation } from "react-i18next"
import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import { Field, FieldDescription, FieldGroup, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Textarea } from "@/components/ui/textarea"
import { copyText } from "@/lib/copy-text"
import { DOCS_URL } from "@/lib/project-links"
import { text, type FederationFacts } from "./federation-secret"

function Row({ id, label, value, multiline = false }: { id: string; label: string; value: string; multiline?: boolean }) {
  const { t } = useTranslation()
  const copy = async () => {
    try { await copyText(value); toast.success(t("keys.copied")) }
    catch { toast.error(t("keys.copyFailed")) }
  }
  return <Field>
    <FieldLabel htmlFor={id}>{label}</FieldLabel>
    {multiline
      ? <Textarea id={id} readOnly rows={9} spellCheck={false} className="font-mono text-xs" value={value} onFocus={event => event.currentTarget.select()} />
      : <Input id={id} readOnly className="font-mono text-xs" value={value} onFocus={event => event.currentTarget.select()} />}
    <Button className="self-start" variant="outline" size="sm" aria-label={`${t("actions.copy")}: ${label}`} onClick={() => void copy()}><Copy data-icon="inline-start" />{t("actions.copy")}</Button>
  </Field>
}

/**
 * The values to register in the Claude Console. None of them is secret.
 *
 * With `discovery_url` the instance serves the issuer's keys, so the Console
 * is given only the issuer URL; the keys stay available for an `inline`
 * registration. Without it the keys have to be pasted.
 */
export function FederationPanel({ facts }: { facts: FederationFacts }) {
  const { t, i18n } = useTranslation()
  const docs = `${DOCS_URL}${i18n.language === "en" ? "" : `/${i18n.language.toLowerCase()}`}/guides/providers`
  const issuer = text(facts.issuer), subject = text(facts.subject), audience = text(facts.audience)
  const discovery = text(facts.discovery_url)
  // Every key a verifier may meet; an entry written before the list existed names its one key.
  const keys = Array.isArray(facts.jwks) && facts.jwks.length ? facts.jwks : facts.jwk ? [facts.jwk] : []
  const inline = keys.length ? <Row id="federation-jwks" label={t("federation.jwks")} value={JSON.stringify(keys, null, 2)} multiline /> : null
  const pendingAt = typeof facts.next_key_at_ms === "number" ? facts.next_key_at_ms : null
  return <section className="mb-4 flex flex-col gap-3 border-b pb-4" aria-label={t("federation.register")}>
    <h3 className="text-sm font-medium">{t("federation.register")}</h3>
    <div className="flex flex-wrap gap-2">
      <Button asChild variant="outline" size="sm"><a href="https://platform.claude.com/keys/workload-identity" target="_blank" rel="noopener noreferrer"><ExternalLinkIcon data-icon="inline-start" aria-hidden />{t("federation.openConsole")}</a></Button>
      <Button asChild variant="ghost" size="sm"><a href={docs} target="_blank" rel="noopener noreferrer"><BookOpenIcon data-icon="inline-start" aria-hidden />{t("federation.docs")}</a></Button>
    </div>
    {pendingAt !== null ? <FieldDescription>{t("federation.pendingKey", { kid: text(facts.jwk?.kid) ?? "", signing: text(facts.signing_key_id) ?? "", time: new Date(pendingAt).toLocaleString() })}</FieldDescription> : null}
    <FieldGroup className="sm:grid-cols-1">
      {issuer ? <Row id="federation-issuer" label={t("federation.issuer")} value={issuer} /> : null}
      {discovery ? <Row id="federation-discovery" label={t("federation.discoveryUrl")} value={discovery} /> : inline}
      {subject ? <Row id="federation-subject" label={t("federation.subject")} value={subject} /> : null}
      {audience ? <Row id="federation-audience" label={t("federation.audience")} value={audience} /> : null}
    </FieldGroup>
    {discovery
      ? <details className="group"><summary className="cursor-pointer text-sm font-medium text-muted-foreground hover:text-foreground">{t("federation.inlineInstead")}</summary><FieldGroup className="pt-3 sm:grid-cols-1">{inline}</FieldGroup></details>
      : null}
  </section>
}
