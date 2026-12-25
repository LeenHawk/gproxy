import { useState } from "react"
import { useTranslation } from "react-i18next"
import { useChannels, useUpstreams } from "@/api/queries"
import type { ConfigDocument, CredentialRef, Provider, Upstream } from "@/api/types"
import { Meter } from "@/charts/meter"
import { Input } from "@/components/ui/input"
import { editProvider, type Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { isOutdated, resetsAt, usedShare } from "@/lib/upstream"
import { Limits as ReportedLimits, Policy as CredentialPolicyForm, withoutAccount } from "@/pages/credential"
import { Button } from "@/ui/controls"
import { Dialog } from "@/ui/dialog"
import { Section } from "@/ui/page"
import { Panel } from "@/ui/provider-parts"
import { Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { limitsOf } from "./applies"
import { AddButton, Notice, Rows } from "./fields"
import { LimitForm, newLimit, useLimitRows, type Editing } from "./limits"
import { useText } from "./text"

interface Props { document: ConfigDocument; edit: Edit; readOnly: boolean; provider: Provider }

/** The limits that reach one provider. New ones never leave it. */
export function ProviderRules({ document, edit, readOnly, provider }: Props) {
  const { t } = useTranslation()
  const { say } = useText()
  const upstreams = useUpstreams()
  const [editing, setEditing] = useState<Editing | null>(null)
  const row = useLimitRows({ document, edit }, setEditing, provider)
  const { own, broader } = limitsOf(document, provider)
  const unknown = withoutAccount(document, provider, upstreams.data)
  const isBroader = editing !== null && broader.some(({ id }) => id === editing.rule.id)
  return (
    <Panel title={say("limits_provider")} count={own.length} tools={
      <AddButton disabled={readOnly} onClick={() => setEditing(newLimit(document, "upstream", provider))}>{say("limit_add")}</AddButton>
    }>
      {unknown.length > 0 && <Notice>{t("policy.accountMissing", { list: unknown.join(", ") })}</Notice>}
      <fieldset disabled={readOnly}>
        {own.length
          ? <Rows label={say("limits_provider")} rows={own.map((rule) => row(rule, rule.then === "upstream" ? provider : undefined))} />
          : <p className="border-y border-border py-6 text-muted-foreground">{say("limits_provider_none")}</p>}
        {broader.length > 0 && <div className="mt-6">
          <h3 className="border-b border-border pb-2 text-muted-foreground">{say("limits_broader")}</h3>
          <Rows label={say("limits_broader")} rows={broader.map((rule) => row(rule))} />
        </div>}
      </fieldset>
      {editing && <LimitForm {...editing} document={document} edit={edit} notice={isBroader ? say("limit_broader") : undefined} onClose={() => setEditing(null)} />}
    </Panel>
  )
}

/** How the accounts share the load, and how much of each may be used up. */
export function ProviderAccounts({ document, edit, readOnly, provider }: Props) {
  const { t } = useTranslation()
  const { say } = useText()
  const upstreams = useUpstreams()
  const [opened, setOpened] = useState<string | null>(null)
  const { credentials } = provider
  const unknown = withoutAccount(document, provider, upstreams.data)
  const set = (id: string, next: Partial<CredentialRef>) => editProvider(edit, provider.id, (current) => ({
    ...current, credentials: current.credentials.map((item) => (item.id === id ? { ...item, ...next } : item)),
  }))
  const { rules, default: strategy } = document.default_strategy
  // Other strategies and expressions may read the weight as well.
  const plain = !rules.length && !Object.keys(document.strategies).length && !strategy.credentials.order.length && !strategy.credentials.filter
  const unweighted = plain && strategy.credentials.select !== "weighted_random" && credentials.some(({ weight }) => weight !== null)
  return (
    <Panel title={t("nav.credentials")} count={credentials.length}>
      {credentials.length === 0
        ? <p className="border-y border-border py-6 text-muted-foreground">{t("provider.noCredentials")}</p>
        : <>
            <ul className="border-y border-border">
              {credentials.map(({ id, weight, slots }) => (
                <li key={id} className="grid grid-cols-[minmax(0,1fr)_auto] items-start gap-x-4 gap-y-2 border-b border-border py-3 last:border-b-0 @2xl:grid-cols-[minmax(0,1fr)_auto_auto]">
                  <div className="min-w-0">
                    <h3 className="[overflow-wrap:anywhere]">{id}</h3>
                    <Account id={document.accounting.credentials[id]?.account} missing={unknown.includes(id)} />
                    <Allowances id={id} document={document} upstream={upstreams.data?.find((item) => item.credential_id === id)} now={upstreams.dataUpdatedAt} />
                  </div>
                  <fieldset disabled={readOnly} className="col-span-2 row-start-2 flex flex-wrap gap-x-4 gap-y-2 @2xl:col-span-1 @2xl:col-start-2 @2xl:row-start-1">
                    <Count label={t("providers.weight")} name={id} min={0} value={weight} onChange={(next) => set(id, { weight: next })} />
                    <Count label={t("provider.slots")} name={id} min={1} value={slots} onChange={(next) => set(id, { slots: next })} />
                  </fieldset>
                  <Button aria-label={say("allowance_of", { id })} onClick={() => setOpened(id)}>{say("allowance")}</Button>
                </li>
              ))}
            </ul>
            <p className="hint mt-2">{say("slots_note")}</p>
            {unweighted && <p className="hint mt-1">{say("weights_unused")}</p>}
          </>}
      {opened !== null && <AllowanceDialog id={opened} provider={provider} onClose={() => setOpened(null)} />}
    </Panel>
  )
}

function Account({ id, missing }: { id?: string; missing: boolean }) {
  const { t } = useTranslation()
  if (missing) return <Status tone="caution">{t("policy.accountUnknown")}</Status>
  return id ? <p className="text-[13px] text-muted-foreground">{t("policy.account")}: <code className="[overflow-wrap:anywhere]">{id}</code></p> : null
}

/** An empty one is not set. */
function Count({ label, name, min, value, onChange }: {
  label: string
  /** Of the credential, for screen readers. */
  name: string
  min: number
  value: number | null
  onChange: (value: number | null) => void
}) {
  return (
    <label className="flex items-center gap-2 text-xs text-muted-foreground">
      {label}
      <Input type="number" inputMode="numeric" min={min} step={1} className="w-20 text-foreground tabular-nums" placeholder="–" aria-label={`${label}: ${name}`}
        value={value?.toString() ?? ""} onChange={(event) => {
          const number = Number(event.target.value)
          onChange(event.target.value === "" || !Number.isSafeInteger(number) || number < min ? null : number)
        }} />
    </label>
  )
}

/** What the vendor last reported, next to where the operator wants to stop. */
function Allowances({ id, document, upstream, now }: { id: string; document: ConfigDocument; upstream?: Upstream; now: number }) {
  const { t } = useTranslation()
  const { say } = useText()
  const format = useFormat()
  const policy = document.accounting.credentials[id]
  const current = (upstream?.limits ?? []).map(({ reading }) => reading).filter((reading) => reading.kind === "allowance" && !isOutdated(reading, now))
  const ceilings = Object.entries(policy?.max_used ?? {})
  const names = [...new Set([...current.map(({ dimension }) => dimension), ...ceilings.map(([name]) => name)])]
  if (!names.length && !policy?.allow_paid_usage) return null
  return (
    <ul className="mt-1.5 grid gap-1 text-[13px] text-muted-foreground">
      {names.map((name) => {
        const reading = current.find(({ dimension }) => dimension === name)
        const share = reading ? usedShare(reading) : null
        const reset = reading ? resetsAt(reading) : null
        const ceiling = policy?.max_used[name]
        return (
          <li key={name} className="flex flex-wrap items-center gap-x-3">
            <code className="[overflow-wrap:anywhere]">{name}</code>
            {share !== null && <span className="limit-share text-foreground"><Meter share={share} label={name} />{format.percent(share)}</span>}
            {ceiling !== undefined && <span>{say("allowance_stop", { share: format.percent(ceiling / 1e6) })}</span>}
            {reset !== null && <time title={format.dateTime(reset)}>{t("allowance.resets", { time: format.relative(reset) })}</time>}
          </li>
        )
      })}
      {policy?.allow_paid_usage && <li>{say("allowance_paid")}</li>}
    </ul>
  )
}

function AllowanceDialog({ id, provider, onClose }: { id: string; provider: Provider; onClose: () => void }) {
  const { t } = useTranslation()
  const { say } = useText()
  const upstreams = useUpstreams()
  const channels = useChannels()
  const paid = channels.data?.find((item) => item.id === provider.channel)?.capabilities.paidUsage ?? false
  const limits = upstreams.data?.find((item) => item.credential_id === id)?.limits ?? []
  const dimensions = limits.filter(({ reading }) => reading.kind === "allowance").map(({ reading }) => reading.dimension)
  return (
    <Dialog wide title={say("allowance_of", { id })} onClose={onClose} footer={<Button onClick={onClose}>{t("action.close")}</Button>}>
      <Section title={t("credential.limits")}>
        <Loaded result={upstreams} permission="manage_credentials">
          {() => limits.length ? <ReportedLimits limits={limits} now={upstreams.dataUpdatedAt} /> : <p className="hint">{t("credential.noLimits")}</p>}
        </Loaded>
      </Section>
      <CredentialPolicyForm id={id} paid={paid} dimensions={dimensions} />
    </Dialog>
  )
}
