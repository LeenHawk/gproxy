//! The read-only panel of a Workload Identity Federation credential: what the
//! operator registers in the Claude Console, each value with a copy button.

import { Copy } from "lucide-react"
import { useTranslation } from "react-i18next"
import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import { Field, FieldDescription, FieldGroup, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Textarea } from "@/components/ui/textarea"
import { copyText } from "@/lib/copy-text"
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

/** The values to register in the Claude Console. None of them is secret. */
export function FederationPanel({ facts }: { facts: FederationFacts }) {
  const { t } = useTranslation()
  const issuer = text(facts.issuer), subject = text(facts.subject), audience = text(facts.audience)
  return <section className="mb-4 flex flex-col gap-3 border-b pb-4" aria-label={t("federation.register")}>
    <h3 className="text-sm font-medium">{t("federation.register")}</h3>
    <FieldDescription>{t("federation.registerHint")}</FieldDescription>
    <FieldGroup className="sm:grid-cols-1">
      {issuer ? <Row id="federation-issuer" label={t("federation.issuer")} value={issuer} /> : null}
      {facts.jwk ? <Row id="federation-jwk" label={t("federation.jwk")} value={JSON.stringify(facts.jwk, null, 2)} multiline /> : null}
      {subject ? <Row id="federation-subject" label={t("federation.subject")} value={subject} /> : null}
      {audience ? <Row id="federation-audience" label={t("federation.audience")} value={audience} /> : null}
    </FieldGroup>
  </section>
}
