import { useQuery } from "@tanstack/react-query"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAction } from "@/api/queries"
import type { Issuer } from "@/api/types"
import { useFormat } from "@/lib/format"
import { useLabel } from "@/lib/label"
import { Button, CopyButton, TextField } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { Facts, Section } from "@/ui/page"
import { ErrorText } from "@/ui/states"
import { Status } from "@/ui/status"
import { toast } from "@/ui/toast"

interface Target { id: string; version: number; channel: string }

/** What Anthropic has to know about a credential that this gateway signs for. */
export function Federation(target: Target) {
  const { id, version } = target
  const issuer = useQuery({
    queryKey: ["credentials", id, "issuer", version],
    queryFn: ({ signal }) => call("GET /operator/credentials/{id}/issuer", { path: { id }, signal }),
  })
  if (issuer.error) return <ErrorText error={issuer.error} />
  return issuer.data ? <Registration key={version} {...target} issuer={issuer.data} /> : null
}

const IDS = ["federation_rule_id", "organization_id", "service_account_id", "workspace_id"] as const

function Registration({ id, version, channel, issuer }: Target & { issuer: Issuer }) {
  const { t } = useTranslation()
  const text = useLabel()
  const format = useFormat()
  const [ids, setIds] = useState<Record<string, string>>(issuer.ids)
  const [asking, setAsking] = useState(false)
  const save = useAction(() => call("PUT /operator/credentials/{id}", {
    path: { id },
    body: { channel, auth_kind: "federation", fields: Object.fromEntries(IDS.map((name) => [name, ids[name]?.trim() ?? ""])), expected_version: version },
  }), ["credentials", "upstreams"])
  const renew = useAction(() => call("POST /operator/credentials/{id}/issuer/key", { path: { id }, body: { channel, expected_version: version } }), ["credentials"])
  const finished = issuer.ids.federation_rule_id && issuer.ids.organization_id
  const copied = (value: string) => <span className="stored"><code>{value}</code><CopyButton value={value} label={t("federation.copy")} /></span>
  return (
    <Section title={t("federation.title")} tools={<Button onClick={() => setAsking(true)}>{t("federation.renew")}</Button>}>
      <div className="stack">
        {!finished && <p role="status"><Status tone="caution">{t("federation.unfinished")}</Status></p>}
        <Facts items={[
          [t("federation.issuer"), copied(issuer.issuer)],
          [t("federation.subject"), copied(issuer.subject)],
          [t("federation.audience"), copied(issuer.audience)],
          [t("federation.keys"), issuer.discovery_url ? t("federation.discovery") : <CopyButton key="keys" value={issuer.jwks} label={t("federation.copy")} />],
        ]} />
        {!issuer.discovery_url && <p className="hint">{t("federation.inline")}</p>}
        {issuer.next_key_at_ms !== null && <p className="hint">{t("federation.next", { time: format.dateTime(issuer.next_key_at_ms) })}</p>}
        <h3>{t("federation.ids")}</h3>
        <div className="form-grid">
          {IDS.map((name) => <TextField key={name} code label={text(`part.${name}`, name)} value={ids[name] ?? ""} onChange={(value) => setIds({ ...ids, [name]: value })} />)}
        </div>
        <ErrorText error={save.error} />
        <div className="actions">
          <Button variant="primary" busy={save.isPending} disabled={IDS.every((name) => (ids[name] ?? "").trim() === (issuer.ids[name] ?? ""))}
            onClick={() => save.mutate(undefined, { onSuccess: () => toast(t("credential.stored", { id })) })}>{t("federation.save")}</Button>
        </div>
      </div>
      {asking && <Confirm title={t("federation.renewTitle")} action={t("federation.renew")} onClose={() => setAsking(false)} run={() => renew.mutateAsync()}>
        <p>{t(issuer.discovery_url ? "federation.renewBody" : "federation.renewInline")}</p>
      </Confirm>}
    </Section>
  )
}
