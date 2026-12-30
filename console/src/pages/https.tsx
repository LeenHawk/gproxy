import { useQuery } from "@tanstack/react-query"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import type { HttpsChallenge, HttpsChange, HttpsState } from "@/api/generated"
import { useAction } from "@/api/queries"
import { useFormat } from "@/lib/format"
import { Button, Field, Segments, SelectField, TextField, Toggle } from "@/ui/controls"
import { Dialog } from "@/ui/dialog"
import { Facts, Section } from "@/ui/page"
import { ErrorText } from "@/ui/states"
import { Status } from "@/ui/status"
import { toast } from "@/ui/toast"

type Source = HttpsChange["source"]

export function Https() {
  const { t } = useTranslation()
  const format = useFormat()
  const [editing, setEditing] = useState(false)
  const result = useQuery({
    queryKey: ["https"],
    queryFn: ({ signal }) => call("GET /operator/https", { signal }),
    refetchInterval: (query) => query.state.data && query.state.data.settings.source !== "off" ? 5000 : false,
  })
  const retry = useAction(() => call("POST /operator/https/retry"), ["https"])
  const state = result.data
  if (!state) return result.error ? <Section title="HTTPS"><ErrorText error={result.error} /></Section> : null
  const { settings, certificate } = state
  const names = settings.source === "request" ? settings.names : certificate?.names ?? []
  const host = names.find((name) => !name.startsWith("*"))
  const url = host && `https://${host.includes(":") ? `[${host}]` : host}${state.port === 443 ? "" : `:${state.port}`}`
  // The port stopped accepting the scheme of this page.
  if (result.error && window.location.protocol === "http:" && settings.source !== "off") {
    const target = url ?? `https://${window.location.host}`
    return <Section title="HTTPS"><p role="status">{t("https.moved")} <a className="link" href={`${target}/console/`}>{target}</a></p></Section>
  }
  return (
    <Section title="HTTPS" tools={<>
      {settings.source === "request" && (state.error || !certificate) && !state.requesting &&
        <Button busy={retry.isPending} onClick={() => retry.mutate()}>{t("https.retry")}</Button>}
      {!state.fixed && <Button onClick={() => setEditing(true)}>{t("https.change")}</Button>}
    </>}>
      {settings.source === "off" ? <p className="hint">{t("https.offBody")}</p> : <div className="stack">
        <Facts items={[
          [t("https.source"), t(`https.source_${settings.source}`)],
          [t("https.names"), names.join(", ")],
          [t("https.state"), <State key="state" state={state} />],
          ...(certificate ? [
            [t("https.issuer"), certificate.issuer],
            [t("https.expires"), format.dateTime(certificate.not_after_ms)],
          ] as [string, string][] : []),
          ...(certificate && url ? [[t("https.address"), <a key="url" className="link" href={`${url}/console/`}>{url}</a>] as [string, React.ReactNode]] : []),
        ]} />
        {state.error && <p className="error">{state.error}{state.retry_at_ms && <> {t("https.retryAt", { time: format.dateTime(state.retry_at_ms) })}</>}</p>}
        {!certificate && !state.fixed && <p className="hint">{t("https.plain")}</p>}
      </div>}
      {state.fixed && <p className="hint">{t("https.fixed")}</p>}
      <ErrorText error={result.error ?? retry.error} />
      {editing && <Editor state={state} onClose={() => setEditing(false)} />}
    </Section>
  )
}

function State({ state }: { state: HttpsState }) {
  const { t } = useTranslation()
  if (state.requesting) return <Status tone="caution">{t("https.requesting")}</Status>
  if (state.error) return <Status tone="fault">{t("https.failed")}</Status>
  return state.certificate
    ? <Status tone="clear">{t("https.ready")}</Status>
    : <Status tone="caution">{t("https.waiting")}</Status>
}

const lines = (text: string) => text.split(/[\s,]+/).filter(Boolean)

function Editor({ state, onClose }: { state: HttpsState; onClose: () => void }) {
  const { t } = useTranslation()
  const { settings } = state
  const current = settings.source === "request" ? settings : null
  const [source, setSource] = useState<Source>(settings.source === "files" ? "off" : settings.source)
  const [names, setNames] = useState(current?.names.join("\n") ?? "")
  const [challenge, setChallenge] = useState<HttpsChallenge>(current?.challenge ?? "http")
  const [cloudflare, setCloudflare] = useState(current?.cloudflare ?? false)
  const [token, setToken] = useState("")
  const [staging, setStaging] = useState(current?.staging ?? false)
  const [chain, setChain] = useState("")
  const [key, setKey] = useState("")
  const save = useAction((body: HttpsChange) => call("PUT /operator/https", { body }), ["https"])
  const change = (): HttpsChange => {
    if (source === "upload") return { source, chain, key }
    if (source === "off") return { source }
    return { source, names: lines(names), challenge, staging, cloudflare_token: cloudflare ? token || null : "" }
  }
  return (
    <Dialog title="HTTPS" onClose={onClose}
      onSubmit={() => save.mutate(change(), { onSuccess: () => { toast(t("https.saved")); onClose() } })}
      footer={<Button type="submit" variant="primary" busy={save.isPending}>{t("https.save")}</Button>}>
      <Segments<Source> label={t("https.source")} value={source} onChange={setSource} options={
        (["off", "request", "upload"] as const).map((value) => ({ value, label: t(`https.source_${value}`) }))} />
      {source === "off" && <p className="hint">{t("https.offBody")}</p>}
      {source === "request" && <>
        <Field label={t("https.names")} hint={t("https.namesHint")}>
          {(field) => <textarea {...field} className="code" rows={3} required spellCheck={false} autoCapitalize="none"
            value={names} onChange={(event) => setNames(event.target.value)} />}
        </Field>
        <SelectField label={t("https.challenge")} value={challenge} onChange={(value) => setChallenge(value as HttpsChallenge)}
          hint={t(`https.challengeHint_${challenge}`, { port: challenge === "http" ? state.http_port : state.port })}
          options={[{ value: "http", label: t("https.challenge_http") }, { value: "tls", label: t("https.challenge_tls") }]} />
        <Toggle label={t("https.cloudflare")} hint={t(state.dns_command ? "https.dnsCommand" : "https.cloudflareHint")} checked={cloudflare} onChange={setCloudflare} />
        {cloudflare && <TextField code type="password" label={t("https.token")} hint={t("https.tokenHint")} value={token} onChange={setToken}
          required={!current?.cloudflare} placeholder={current?.cloudflare ? t("https.tokenKept") : undefined} />}
        <Toggle label={t("https.staging")} hint={t("https.stagingHint")} checked={staging} onChange={setStaging} />
        <p className="hint">{t("https.terms")}</p>
      </>}
      {source === "upload" && <>
        <Field label={t("https.chain")} hint={t("https.chainHint")}>
          {(field) => <textarea {...field} className="code" rows={5} required spellCheck={false} placeholder="-----BEGIN CERTIFICATE-----"
            value={chain} onChange={(event) => setChain(event.target.value)} />}
        </Field>
        <Field label={t("https.key")}>
          {(field) => <textarea {...field} className="code" rows={5} required spellCheck={false} autoComplete="off" placeholder="-----BEGIN PRIVATE KEY-----"
            value={key} onChange={(event) => setKey(event.target.value)} />}
        </Field>
      </>}
      <ErrorText error={save.error} />
    </Dialog>
  )
}
