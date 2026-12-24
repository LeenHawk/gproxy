import { useState } from "react"
import { useTranslation } from "react-i18next"
import { ApiError, request } from "@/api/client"
import { useAction, useChannels, useConfig, useCredentials, useUpstreams } from "@/api/queries"
import type { CredentialPolicy, CredentialVersion, CredentialView, QuotaSnapshot, UpstreamLimit } from "@/api/types"
import { Meter } from "@/charts/meter"
import { useDraft } from "@/lib/draft"
import { useFormat, type Format } from "@/lib/format"
import { navigate, to } from "@/lib/router"
import { isOutdated, resetsAt, usedShare } from "@/lib/upstream"
import { Button, Link, NumberField, Toggle } from "@/ui/controls"
import { Confirm, Dialog, useSubmit } from "@/ui/dialog"
import { Facts, Page, Section } from "@/ui/page"
import { Empty, ErrorText, Loaded } from "@/ui/states"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"
import { accountPath, SignInDialog } from "./credential-sign-in"
import { CredentialState, SecretFields } from "./credentials"

type DialogName = "replace" | "sign-in" | "disable" | "remove"

export function CredentialPage({ id }: { id: string }) {
  const { t } = useTranslation()
  const credentials = useCredentials()
  const upstreams = useUpstreams()
  const config = useConfig()
  const channels = useChannels()
  const [dialog, setDialog] = useState<DialogName | null>(null)
  const item = credentials.data?.find((credential) => credential.id === id)
  const upstream = upstreams.data?.find((state) => state.credential_id === id)
  const provider = config.data?.value.providers.find((entry) => entry.credentials.some((credential) => credential.id === id))
  const channel = channels.data?.find((entry) => entry.id === provider?.channel)
  const path = `/operator/credentials/${encodeURIComponent(id)}`

  const enable = useAction((enabled: boolean) => request<CredentialVersion>("PUT", `${path}/enabled`, { body: { enabled } }),
    ["credentials", "upstreams", "config"])
  const remove = useAction(() => request<void>("DELETE", path), ["credentials", "upstreams"])
  const close = () => setDialog(null)

  return (
    <Page
      title={id}
      back={{ to: "/credentials", label: t("nav.credentials") }}
      note={item && <CredentialState item={item} upstream={upstream} now={upstreams.dataUpdatedAt} />}
      tools={item && <>
        {item.version !== null && (item.enabled
          ? <Button onClick={() => setDialog("disable")}>{t("credential.disable")}</Button>
          : <Button busy={enable.isPending} onClick={() => enable.mutate(true, {
              onSuccess: () => toast(t("credential.enabled", { id })),
              onError: (error) => toast(error.message, "fault"),
            })}>{t("credential.enable")}</Button>)}
        <Button onClick={() => setDialog("sign-in")}>{t("login.open")}</Button>
        {item.version !== null && <>
          <Button onClick={() => setDialog("replace")}>{t("credential.replace")}</Button>
          <Button variant="danger" onClick={() => setDialog("remove")}>{t("credential.remove")}</Button>
        </>}
      </>}
    >
      <Loaded result={credentials} permission="manage_credentials">
        {() => item ? <>
          <Facts items={[
            [t("nav.providers"), item.providers.length
              ? <span key="p" className="list">{item.providers.map((name) => <Link key={name} to={to("providers", name)}>{name}</Link>)}</span>
              : t("credentials.unbound")],
            [t("credentials.version"), String(item.version ?? "–")],
            [t("nav.requests"), <Link key="r" to={`/requests?side=upstream&credential_id=${encodeURIComponent(id)}`}>{t("credential.openRequests")}</Link>],
          ]} />
          <Section title={t("credential.limits")} note={t("credential.limitsNote")}>
            {upstream?.limits.length
              ? <Limits limits={upstream.limits} now={upstreams.dataUpdatedAt} />
              : <Empty title={t("credential.noLimits")}><p>{t(item.providers.length ? "credential.noLimitsBody" : "credential.noLimitsUnbound")}</p></Empty>}
          </Section>
          {(channel?.capabilities.quotaQuery ?? !provider) && <Quota id={id} profile={provider?.profile ?? undefined} />}
          {upstream && upstream.failures.length > 0 && <Section title={t("credential.failures")}><Failures failures={upstream.failures} /></Section>}
          <Policy id={id} dimensions={(upstream?.limits ?? []).filter((limit) => limit.reading.kind === "allowance").map((limit) => limit.reading.dimension)} />
        </> : <Empty title={t("credential.missing")}><Link to="/credentials">{t("nav.credentials")}</Link></Empty>}
      </Loaded>
      {dialog === "sign-in" && <SignInDialog credential={id} onClose={close} />}
      {/* The ID "openai" also names the generic profile, whose secret is plain text. */}
      {dialog === "replace" && item && <Replace item={item} path={path} channel={channel && channel.id !== "openai" ? channel.id : ""} onClose={close} />}
      {dialog === "disable" && (
        <Confirm title={t("credential.disableTitle", { id })} action={t("credential.disable")} onClose={close}
          run={async () => {
            await enable.mutateAsync(false)
            toast(t("credential.disabled", { id }))
          }}>
          <p>{t("credential.disableBody")}</p>
        </Confirm>
      )}
      {dialog === "remove" && (
        <Confirm danger title={t("credential.removeTitle", { id })} action={t("credential.remove")} onClose={close}
          run={async () => {
            await remove.mutateAsync()
            toast(t("credential.removed", { id }))
            navigate("/credentials")
          }}>
          <p>{t("credential.removeBody")}</p>
        </Confirm>
      )}
    </Page>
  )
}

function levelText({ reading }: UpstreamLimit, format: Format): string {
  const { level } = reading
  if (level === "unknown") return "–"
  if ("used" in level) return format.percent(level.used / 1e6)
  // Quantities are millionths of the unit.
  if ("quota" in level) return `${format.decimal(level.quota.remaining / 1e6)} / ${format.decimal(level.quota.limit / 1e6)} ${level.quota.unit}`
  return `${format.decimal(level.balance.remaining / 1e6)} ${level.balance.unit}`
}

function Limits({ limits, now }: { limits: UpstreamLimit[]; now: number }) {
  const { t } = useTranslation()
  const format = useFormat()
  const scope = ({ reading: { scope: { models } } }: UpstreamLimit) => {
    if (models === "all") return t("limit.allModels")
    if ("only" in models) return models.only.join(", ")
    if ("families" in models) return models.families.map((name) => `${name}*`).join(", ")
    return t("limit.except", { models: models.except.join(", ") })
  }
  const columns: Column<UpstreamLimit>[] = [
    { id: "dimension", label: t("limit.name"), primary: true, cell: ({ reading }) => <code>{reading.dimension}</code>, sort: ({ reading }) => reading.dimension },
    {
      id: "used", label: t("limit.used"),
      cell: (limit) => {
        const share = usedShare(limit.reading)
        return share === null ? "–" : <span className="limit-share">
          <Meter share={share} label={limit.reading.dimension} />{format.percent(share)}
        </span>
      },
      sort: (limit) => usedShare(limit.reading),
    },
    { id: "level", label: t("limit.reported"), numeric: true, cell: (limit) => levelText(limit, format) },
    { id: "scope", label: t("providers.models"), cell: scope },
    { id: "kind", label: t("limit.kind"), cell: ({ reading, shared }) => t(`limitKind.${reading.kind}`) + (shared ? `, ${t("limit.shared")}` : "") },
    {
      id: "reset", label: t("limit.reset"),
      cell: ({ reading }) => {
        if (isOutdated(reading, now)) return <span className="faint">{t("limit.outdated")}</span>
        const at = resetsAt(reading) ?? (reading.end && "expires" in reading.end ? reading.end.expires : null)
        return at ? <time title={format.dateTime(at)}>{format.relative(at)}</time> : "–"
      },
      sort: ({ reading }) => resetsAt(reading),
    },
    {
      id: "seen", label: t("limit.seen"), sort: ({ reading }) => reading.received_at_ms,
      cell: ({ reading }) => <time title={format.dateTime(reading.received_at_ms)}>{format.relative(reading.received_at_ms)}</time>,
    },
  ]
  return <Table label={t("credential.limits")} columns={columns} rows={limits} rowKey={({ reading, shared }) => `${reading.kind} ${reading.dimension} ${shared}`} />
}

type Failure = { operation: string; model: string | null; streak: number; failed_at_ms: number }

function Failures({ failures }: { failures: Failure[] }) {
  const { t } = useTranslation()
  const format = useFormat()
  const columns: Column<Failure>[] = [
    { id: "operation", label: t("filter.operation"), primary: true, cell: (item) => <code>{item.operation}</code> },
    { id: "model", label: t("filter.model"), cell: (item) => item.model ?? "–" },
    { id: "streak", label: t("credential.streak"), numeric: true, cell: (item) => format.number(item.streak) },
    { id: "at", label: t("credential.failedAt"), cell: (item) => format.dateTime(item.failed_at_ms) },
  ]
  return <Table label={t("credential.failures")} columns={columns} rows={failures} rowKey={(item) => `${item.operation} ${item.model}`} />
}

/** Asked on demand, because it is a request to the vendor. */
function Quota({ id, profile: known }: { id: string; profile?: string }) {
  const { t } = useTranslation()
  const format = useFormat()
  const [typed, setTyped] = useState("")
  const profile = known ?? typed.trim()
  const query = useAction(() => request<QuotaSnapshot>("POST", accountPath({ profile, credential: id }, "quota")), [])
  const number = (value: number | string | null) => (value === null ? null : Number(value))
  return (
    <Section title={t("quota.title")} note={t("quota.note")}>
      <form className="inline-form" onSubmit={(event) => {
        event.preventDefault()
        query.mutate()
      }}>
        {!known && (
          <div className="field">
            <label htmlFor="quota-profile">{t("providers.profile")}</label>
            <input id="quota-profile" className="code" required value={typed} onChange={(event) => setTyped(event.target.value)} />
          </div>
        )}
        <Button type="submit" busy={query.isPending}>{t("quota.query")}</Button>
      </form>
      {query.error instanceof ApiError && query.error.kind === "notFound"
        ? <p className="hint">{t("quota.unsupported")}</p>
        : <ErrorText error={query.error} />}
      {query.data && <>
        <p className="coverage">{t("quota.observed", { time: format.dateTime(query.data.observed_at_ms) })}</p>
        {!query.data.entries.length && <p>{t("quota.empty")}</p>}
        <ul className="allowances">
          {query.data.entries.map(({ id: entry, label, value }) => {
            const name = label ?? entry
            if (value.kind === "breakdown") {
              return <li key={entry}><span>{name}</span><small>{value.rows.map((row) => `${row.label ?? row.key} ${format.decimal(number(row.percent))}%`).join(", ")}</small></li>
            }
            const unit = value.unit ?? ""
            if (value.kind === "balance") return <li key={entry}><span>{name}</span><span>{format.decimal(number(value.remaining))} {unit}</span></li>
            const [used, limit, remaining, percent] = [value.used, value.limit, value.remaining, value.used_percent].map(number) as (number | null)[]
            const share = percent != null ? percent / 100 : used != null && limit ? used / limit : remaining != null && limit ? 1 - remaining / limit : null
            const amounts = value.unlimited ? t("quota.unlimited")
              : used != null && limit != null ? `${format.decimal(used)} / ${format.decimal(limit)} ${unit}`
                : remaining != null ? t("quota.remaining", { amount: `${format.decimal(remaining)} ${unit}` }) : ""
            return (
              <li key={entry}>
                <span>{name}</span><span>{format.percent(share)}</span>
                {share !== null && <Meter share={share} label={name} />}
                <small>{amounts}</small>
                <small>{value.period_end_ms && t("allowance.resets", { time: format.relative(value.period_end_ms) })}</small>
              </li>
            )
          })}
        </ul>
      </>}
    </Section>
  )
}

const NO_POLICY: CredentialPolicy = { disabled: false, allow_paid_usage: false, max_used: {} }

function Policy({ id, dimensions }: { id: string; dimensions: string[] }) {
  const { t } = useTranslation()
  const { document, edit, readOnly } = useDraft()
  // A policy may only name credentials of a configured provider.
  const bound = document?.providers.some((provider) => provider.credentials.some((item) => item.id === id))
  if (!document || !bound) return null
  const policy = document.accounting.credentials[id] ?? NO_POLICY
  const change = (next: Partial<CredentialPolicy>) => edit((current) => ({
    ...current,
    accounting: {
      ...current.accounting,
      credentials: { ...current.accounting.credentials, [id]: { ...(current.accounting.credentials[id] ?? NO_POLICY), ...next } },
    },
  }))
  const names = [...new Set([...dimensions, ...Object.keys(policy.max_used)])]
  return (
    <Section title={t("policy.title")} note={t("policy.note")}>
      <fieldset className="plain" disabled={readOnly}>
        <Toggle label={t("policy.paid")} hint={t("policy.paidHint")} checked={policy.allow_paid_usage} onChange={(allow_paid_usage) => change({ allow_paid_usage })} />
        {names.length > 0 && <div className="form-grid">
          {names.map((name) => (
            <NumberField key={name} label={t("policy.ceiling", { name })} hint={t("policy.ceilingHint")} max={100}
              value={policy.max_used[name] === undefined ? null : Math.round(policy.max_used[name] / 10_000)}
              onChange={(value) => {
                const { [name]: _, ...others } = policy.max_used
                change({ max_used: value === null ? others : { ...others, [name]: Math.min(100, value) * 10_000 } })
              }} />
          ))}
        </div>}
      </fieldset>
    </Section>
  )
}

function Replace({ item, path, channel: initial, onClose }: { item: CredentialView; path: string; channel: string; onClose: () => void }) {
  const { t } = useTranslation()
  const [channel, setChannel] = useState(initial)
  const [secret, setSecret] = useState("")
  const replace = useAction(() => request<CredentialVersion>("PUT", path, {
    body: { channel: channel || null, secret: secret.trim(), expected_version: item.version },
  }), ["credentials", "upstreams"])
  const { busy, error, submit } = useSubmit(() => replace.mutateAsync(), () => {
    toast(t("credential.replaced", { id: item.id }))
    onClose()
  })
  return (
    <Dialog title={t("credential.replaceTitle", { id: item.id })} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t("credential.replace")}</Button>
    </>}>
      <p>{t("credential.replaceBody")}</p>
      <SecretFields channel={channel} setChannel={setChannel} secret={secret} setSecret={setSecret} />
      <ErrorText error={error} />
    </Dialog>
  )
}
