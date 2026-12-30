import { useState } from "react"
import { useTranslation } from "react-i18next"
import { ApiError, call } from "@/api/client"
import { useAction, useChannels, useConfig, useCredentials, useUpstreams } from "@/api/queries"
import type { ConfigDocument, CredentialPolicy, CredentialView, Provider, Upstream, UpstreamFailure, UpstreamLimit } from "@/api/types"
import { Meter } from "@/charts/meter"
import { useCredentialNames, useNames, withoutCredential } from "@/lib/credentials"
import { editProvider, useDraft } from "@/lib/draft"
import { useFormat, type Format } from "@/lib/format"
import { accountPath } from "@/lib/login"
import { navigate, to } from "@/lib/router"
import { health, problems, isOutdated, resetsAt, usedShare } from "@/lib/upstream"
import { limitsOf } from "@/policies/applies"
import { Button, Link, NumberField, TextField, Toggle } from "@/ui/controls"
import { Confirm, Dialog, SecretDialog } from "@/ui/dialog"
import { Facts, Page, Section } from "@/ui/page"
import { ProblemText } from "@/ui/problem"
import { Status } from "@/ui/status"
import { Empty, ErrorText, Loaded } from "@/ui/states"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"
import { CredentialDialog } from "./credential-dialog"
import { Resets } from "./credential-resets"
import { CredentialTest } from "./credential-test"
import { Cycles } from "./cycles"
import { Federation } from "./federation"

export function CredentialState({ item, upstream, now }: { item: CredentialView; upstream?: Upstream; now: number }) {
  const { t } = useTranslation()
  if (item.version === null) return <Status tone="fault">{t("credentials.notStored")}</Status>
  if (!item.enabled) return <Status tone="idle">{t("state.disabled")}</Status>
  const found = upstream ? problems(upstream, now) : []
  if (!upstream || !found.length) return <Status tone="clear">{t("state.enabled")}</Status>
  return (
    <Status tone={health(upstream, now)}>
      <ProblemText problem={found[0]!} />{found.length > 1 && ` ${t("providers.others", { count: found.length - 1 })}`}
    </Status>
  )
}

type DialogName = "secret" | "test" | "replace" | "disable" | "remove"

export function CredentialPage({ id, onClose }: { id: string; onClose?: () => void }) {
  const { t } = useTranslation()
  const names = useNames()
  const credentials = useCredentials()
  const upstreams = useUpstreams()
  const config = useConfig()
  const { edit } = useDraft()
  const channels = useChannels()
  const [dialog, setDialog] = useState<DialogName | null>(null)
  const item = credentials.data?.find((credential) => credential.id === id)
  const upstream = upstreams.data?.find((state) => state.credential_id === id)
  const provider = config.data?.value.providers.find((entry) => entry.credentials.some((credential) => credential.id === id))
  const owner = provider?.credentials.find((credential) => credential.id === id)?.owner
  const channel = channels.data?.find((entry) => entry.id === provider?.channel)

  const enable = useAction((enabled: boolean) => call("PUT /operator/credentials/{id}/enabled", { path: { id }, body: { enabled } }),
    ["credentials", "upstreams", "config"])
  const remove = useAction(() => call("DELETE /operator/credentials/{id}", { path: { id } }), ["credentials", "upstreams"])
  const unblock = useAction(() => call("POST /operator/credentials/{id}/unblock", { path: { id } }), ["upstreams"])
  const refresh = useAction((name: string) => call("POST /operator/profiles/{name}/credentials/{id}/refresh", { path: { name, id } }), ["credentials", "upstreams"])
  const reveal = useAction(() => call("POST /operator/credentials/{id}/secret", { path: { id } }), [])
  const failed = (error: Error) => toast(error.message, "fault")
  const faulty = upstream && (upstream.failures.length > 0 || problems(upstream, upstreams.dataUpdatedAt).length > 0)
  const title = useCredentialNames().get(id) ?? id
  const close = () => setDialog(null)

  const note = item && <CredentialState item={item} upstream={upstream} now={upstreams.dataUpdatedAt} />
  const actions = item && <>
    {faulty && <Button variant="primary" busy={unblock.isPending} onClick={() => unblock.mutate(undefined, {
      onSuccess: () => toast(t("credential.unblocked", { id })), onError: failed,
    })}>{t("credential.unblock")}</Button>}
    {channel?.capabilities.refresh && provider?.profile && item.version !== null &&
      <Button busy={refresh.isPending} onClick={() => refresh.mutate(provider.profile!, {
        onSuccess: () => toast(t("credential.refreshed", { id: title })), onError: failed,
      })}>{t("credential.refresh")}</Button>}
    {item.version !== null && <Button onClick={() => setDialog("test")}>{t("credentialTest.open")}</Button>}
    {item.version !== null && (item.enabled
      ? <Button onClick={() => setDialog("disable")}>{t("credential.disable")}</Button>
      : <Button busy={enable.isPending} onClick={() => enable.mutate(true, {
          onSuccess: () => toast(t("credential.enabled", { id })),
          onError: failed,
        })}>{t("credential.enable")}</Button>)}
    {item.version !== null && <Button busy={reveal.isPending} onClick={() => reveal.mutate(undefined, {
      onSuccess: () => setDialog("secret"), onError: failed,
    })}>{t("credential.show")}</Button>}
    <Button onClick={() => setDialog("replace")}>{t(item.version === null ? "credential.add" : "credential.replace")}</Button>
    {item.version !== null && <Button variant="danger" onClick={() => setDialog("remove")}>{t("credential.remove")}</Button>}
  </>
  const details = (
    <>
      <Loaded result={credentials} permission="manage_credentials">
        {() => item ? <>
          <Facts items={[
            [t("nav.providers"), item.providers.length
              ? <span key="p" className="list">{item.providers.map((name) => <Link key={name} onClick={onClose} to={to("providers", name)}>{names.provider(name)}</Link>)}</span>
              : "–"],
            ...(owner ? [[t("credentials.owner"), t(`credentials.owner_${"user" in owner ? "user" : "organization"}`, { id: "user" in owner ? owner.user : owner.organization })] as [string, string]] : []),
            ...(channel ? [[t("providers.channel"), channel.displayName] as [string, string]] : []),
            ...(title === id ? [] : [[t("filter.credential_id"), id] as [string, string]]),
            [t("credentials.version"), String(item.version ?? "–")],
            [t("nav.requests"), <Link key="r" to={`/requests?side=upstream&credential_id=${encodeURIComponent(id)}`}>{t("credential.openRequests")}</Link>],
          ]} />
          {channel?.id === "claudeapi" && item.version !== null && <Federation id={id} version={item.version} channel={channel.id} />}
          <Section title={t("credential.limits")}>
            {upstream?.limits.length
              ? <Limits limits={upstream.limits} now={upstreams.dataUpdatedAt} />
              : <p className="hint">{t("credential.noLimits")}</p>}
          </Section>
          {channel?.capabilities.quotaQuery && provider?.profile && <Quota id={id} profile={provider.profile} />}
          {channel?.capabilities.quotaReset && provider?.profile && item.version !== null && <Resets target={{ profile: provider.profile, credential: id }} />}
          <Cycles credential={id} />
          {upstream && upstream.failures.length > 0 && <Section title={t("credential.failures")}><Failures failures={upstream.failures} /></Section>}
          <Policy id={id} paid={channel?.capabilities.paidUsage ?? false} dimensions={(upstream?.limits ?? []).filter((limit) => limit.reading.kind === "allowance").map((limit) => limit.reading.dimension)} />
        </> : <Empty title={t("credential.missing")}><Link to="/credentials">{t("nav.credentials")}</Link></Empty>}
      </Loaded>
      {dialog === "secret" && reveal.data && <SecretDialog title={title} secret={reveal.data.secret} onClose={() => {
        close()
        reveal.reset()
      }} />}
      {dialog === "test" && <CredentialTest credentials={[id]} onClose={close} />}
      {dialog === "replace" && item && <CredentialDialog provider={provider} stored={item} onClose={close} />}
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
        <Confirm danger title={t("credential.removeTitle", { name: title })} action={t("credential.remove")} onClose={close}
          run={async () => {
            if (provider) edit((current) => withoutCredential(current, id))
            else await remove.mutateAsync()
            toast(t("credential.removed", { name: title }))
            if (onClose) onClose()
            else navigate("/credentials")
          }}>
          <p>{t("credential.removeBody")}</p>
        </Confirm>
      )}
    </>
  )
  return onClose
    ? <Dialog wide title={title} onClose={onClose} footer={actions}>{note}{details}</Dialog>
    : <Page title={title} back={{ to: "/credentials", label: t("nav.credentials") }} note={note} tools={actions}>{details}</Page>
}

function levelText({ reading }: UpstreamLimit, format: Format): string {
  const { level } = reading
  if (level === "unknown") return "–"
  if ("used" in level) return format.percent(level.used / 1e6)
  // Quantities are millionths of the unit.
  if ("quota" in level) return `${format.decimal(level.quota.remaining / 1e6)} / ${format.decimal(level.quota.limit / 1e6)} ${level.quota.unit}`
  return `${format.decimal(level.balance.remaining / 1e6)} ${level.balance.unit}`
}

export function Limits({ limits, now }: { limits: UpstreamLimit[]; now: number }) {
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
    { id: "kind", label: t("limit.kind"), cell: ({ reading }) => t(`limitKind.${reading.kind}`) },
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
  return <Table label={t("credential.limits")} columns={columns} rows={limits} rowKey={({ reading }) => `${reading.kind} ${reading.dimension}`} />
}

function Failures({ failures }: { failures: UpstreamFailure[] }) {
  const { t } = useTranslation()
  const format = useFormat()
  const columns: Column<UpstreamFailure>[] = [
    { id: "operation", label: t("filter.operation"), primary: true, cell: (item) => <code>{item.operation}</code> },
    { id: "model", label: t("filter.model"), cell: (item) => item.model ?? "–" },
    { id: "streak", label: t("credential.streak"), numeric: true, cell: (item) => format.number(item.streak) },
    { id: "at", label: t("credential.failedAt"), cell: (item) => format.dateTime(item.failed_at_ms) },
  ]
  return <Table label={t("credential.failures")} columns={columns} rows={failures} rowKey={(item) => `${item.operation} ${item.model}`} />
}

/** Asked on demand, because it is a request to the vendor. */
function Quota({ id, profile }: { id: string; profile: string }) {
  const { t } = useTranslation()
  const format = useFormat()
  const query = useAction(() => call("POST /operator/profiles/{name}/credentials/{id}/quota", { path: accountPath({ profile, credential: id }) }), [])
  const number = (value: number | string | null) => (value === null ? null : Number(value))
  return (
    <Section title={t("quota.title")}
      tools={<Button busy={query.isPending} onClick={() => query.mutate()}>{t("quota.query")}</Button>}>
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

/** Credentials that a limit per upstream account would refuse, because theirs is not known. */
export function withoutAccount(document: ConfigDocument, provider: Provider): string[] {
  const { constraints, credentials } = document.accounting
  const { own, broader } = limitsOf(document, provider)
  const rules = [...own, ...broader].filter((rule) => !rule.disabled && constraints[rule.id]?.scope === "account")
  return provider.credentials.map(({ id }) => id).filter((id) =>
    !credentials[id]?.account && !credentials[id]?.disabled
    && rules.some(({ when }) => !when.credentials || when.credentials.includes(id)))
}

export function Policy({ id, dimensions, paid }: { id: string; dimensions: string[]; paid: boolean }) {
  const { t } = useTranslation()
  const { document, edit, readOnly } = useDraft()
  const [asking, setAsking] = useState(false)
  // A policy may only name credentials of a configured provider.
  const provider = document?.providers.find((entry) => entry.credentials.some((item) => item.id === id))
  if (!document || !provider) return null
  const policy = document.accounting.credentials[id] ?? NO_POLICY
  const change = (next: Partial<CredentialPolicy>) => edit((current) => {
    const { credentials } = current.accounting
    const { account, ...others } = { ...(credentials[id] ?? NO_POLICY), ...next }
    return {
      ...current,
      accounting: { ...current.accounting, credentials: { ...credentials, [id]: account ? { ...others, account } : others } },
    }
  })
  // Accounts are told apart within a channel.
  const accounts = document.providers.filter(({ channel }) => channel === provider.channel)
    .flatMap(({ credentials }) => credentials.flatMap((item) => document.accounting.credentials[item.id]?.account ?? []))
  const names = [...new Set([...dimensions, ...Object.keys(policy.max_used)])]
  const cooldown = policy.cooldown ?? { threshold: 3, step_secs: 30, maximum_secs: 600 }
  return (
    <Section title={t("policy.title")}>
      <fieldset className="plain" disabled={readOnly}>
        <div className="mb-4">
          <TextField maxLength={128} label={t("credential.label")} value={provider.credentials.find((item) => item.id === id)?.label ?? ""}
            onChange={(label) => editProvider(edit, provider.id, (current) => ({
              ...current,
              credentials: current.credentials.map((item) => {
                if (item.id !== id) return item
                const { label: _, ...rest } = item
                return label ? { ...rest, label } : rest
              }),
            }))} />
        </div>
        <div className="mb-4">
          <TextField code maxLength={128} label={t("policy.account")} hint={t("policy.accountHint")} suggestions={[...new Set(accounts)]}
            error={withoutAccount(document, provider).includes(id) ? t("policy.accountNeeded") : undefined}
            value={policy.account ?? ""} onChange={(account) => change({ account })}
            onBlur={() => {
              const account = policy.account?.trim()
              if (account !== policy.account) change({ account })
            }} />
        </div>
        <div className="form-grid mb-4">
          {(["threshold", "step_secs", "maximum_secs"] as const).map(key =>
            <NumberField key={key} label={t(`policy.${key}`)} value={cooldown[key]} min={key === "threshold" ? 1 : 0}
              max={key === "threshold" ? 65535 : undefined}
              onChange={value => {
                if (value !== null && value >= (key === "threshold" ? 1 : 0)) change({ cooldown: { ...cooldown, [key]: value } })
              }} />)}
        </div>
        {(paid || policy.allow_paid_usage) && <Toggle label={t("policy.paid")} hint={t("policy.paidHint")} checked={policy.allow_paid_usage}
          onChange={(allowed) => (allowed ? setAsking(true) : change({ allow_paid_usage: false }))} />}
        {names.length > 0 && <div className="form-grid">
          {names.map((name) => (
            <NumberField key={name} label={t("policy.ceiling", { name })} max={100}
              value={policy.max_used[name] === undefined ? null : Math.round(policy.max_used[name] / 10_000)}
              onChange={(value) => {
                const { [name]: _, ...others } = policy.max_used
                change({ max_used: value === null ? others : { ...others, [name]: Math.min(100, value) * 10_000 } })
              }} />
          ))}
        </div>}
      </fieldset>
      {asking && <Confirm title={t("policy.paidTitle", { id })} action={t("policy.paidConfirm")} onClose={() => setAsking(false)}
        run={() => Promise.resolve(change({ allow_paid_usage: true }))}>
        <p>{t("policy.paidBody")}</p>
      </Confirm>}
    </Section>
  )
}
