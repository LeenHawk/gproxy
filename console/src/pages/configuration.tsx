import { lazy, Suspense, useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAction, useConfigStatus } from "@/api/queries"
import { FallbackValues, type ConfigDocument, type Execution, type Fallback, type Retention, type Scheduling, type SideCapture } from "@/api/types"
import { advanced } from "@/lib/advanced"
import { useDraft, type Edit } from "@/lib/draft"
import { useStore } from "@/lib/store"
import { AdvancedToggle } from "@/ui/advanced"
import { Button, CopyButton, NumberField, SelectField, TextField, Toggle } from "@/ui/controls"
import { Page, Section, Tabs } from "@/ui/page"
import { Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"
import { toast } from "@/ui/toast"
import { ClientAccess, LogRedaction } from "./client-settings"
import { InstanceSection } from "./instance-settings"
import { TokenizerSettings } from "./tokenizers"

import { Quantity } from "@/ui/quantity"

const Policies = lazy(() => import("@/policies").then(({ PolicySections }) => ({ default: PolicySections })))
const Network = lazy(() => import("@/network").then(({ NetworkSettings }) => ({ default: NetworkSettings })))
const Limits = lazy(() => import("@/policies").then(({ LimitSettings }) => ({ default: LimitSettings })))
const OAuth = lazy(() => import("@/oauth").then(({ OAuthApps }) => ({ default: OAuthApps })))
const Transfer = lazy(() => import("./transfer").then(({ TransferSettings }) => ({ default: TransferSettings })))
const TABS = ["settings", "network", "limits", "policies", "pricing", "oauth", "logs", "tokenizers", "transfer", "document"] as const
const sections = { network: Network, limits: Limits, oauth: OAuth, transfer: Transfer }

export function ConfigurationPage({ tab: asked }: { tab: string }) {
  const { t } = useTranslation()
  const { config, document, edit, readOnly } = useDraft()
  const raw = useStore(advanced)
  const tabs = TABS.filter((name) => raw || name !== "document")
  const tab = tabs.find((name) => name === asked) ?? "settings"
  const page = () => {
    if (tab === "network" || tab === "limits" || tab === "oauth" || tab === "transfer") {
      const SectionPage = sections[tab]
      return <SectionPage />
    }
    if (!document) return <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
    if (tab === "document") return <DocumentEditor document={document} edit={edit} readOnly={readOnly} />
    const props = { document, edit }
    return (
      <fieldset className="plain" disabled={readOnly}>
        {tab === "policies" || tab === "pricing" ? <Policies {...props} pricing={tab === "pricing"} />
            : tab === "tokenizers" ? <TokenizerSettings {...props} />
            : tab === "logs" ? <><LogSettings {...props} /><LogRedaction {...props} /></> : <><InstanceSection {...props} /><Settings {...props} /><ClientAccess {...props} /></>}
      </fieldset>
    )
  }
  return (
    <Page title={t("nav.configuration")} note={tab !== "oauth" && <Revision />} tools={<AdvancedToggle />}>
      <div className="settings-tabs">
        <Tabs label={t("nav.configuration")} value={tab}
          items={tabs.map((value) => ({ value, label: t(`configuration.${value}`), to: `/configuration/${value}` }))} />
      </div>
      {readOnly && tab !== "oauth" && <p><Status tone="caution">{t("draft.readOnly")}</Status></p>}
      <Suspense fallback={<Loading rows={6} />}>{page()}</Suspense>
    </Page>
  )
}

function Revision() {
  const { t } = useTranslation()
  const status = useConfigStatus()
  const refresh = useAction(() => call("POST /config/refresh"), ["config"])
  if (!status.data) return null
  const { active_revision: active, stored_revision: stored, rejected_revision: rejected } = status.data
  if (rejected === null && active === stored) return null
  return (
    <>
      <Status tone={rejected === null ? "caution" : "fault"}>
        {rejected === null ? t("configuration.behind", { active, stored }) : t("attention.rejected", { revision: rejected, active })}
      </Status>{" "}
      <Button variant="quiet" busy={refresh.isPending} onClick={() => refresh.mutate(undefined, {
        onError: (error) => toast(error.message, "fault"),
      })}>{t("configuration.refresh")}</Button>
    </>
  )
}

function LogSettings({ document, edit }: { document: ConfigDocument; edit: Edit }) {
  const { t } = useTranslation()
  const { capture, retention } = document
  const setRetention = (next: Partial<Retention>) => edit((current) => ({ ...current, retention: { ...current.retention, ...next } }))
  const setCapture = (side: "downstream" | "upstream", next: Partial<SideCapture>) =>
    edit((current) => ({ ...current, capture: { ...current.capture, [side]: { ...current.capture[side], ...next } } }))
  const retentionField = (name: keyof Retention) => ({
    label: t(`settings.${name}`), value: retention[name], optional: true,
    onChange: (value: number | null) => setRetention({ [name]: value }),
  })
  return (
    <>
      <Section title={t("settings.capture")}>
        <div className="grid items-start gap-x-6 gap-y-4 sm:grid-cols-2">
          {(["downstream", "upstream"] as const).map((side) => (
            <div key={side} className="stack">
              <h3>{t(`side.${side}`)}</h3>
              <Toggle label={t("settings.metadata")} checked={capture[side].metadata} onChange={(metadata) => setCapture(side, { metadata })} />
              <Toggle label={t("settings.body")} hint={capture[side].body ? t("settings.bodyHint") : undefined} checked={capture[side].body} onChange={(body) => setCapture(side, { body })} />
            </div>
          ))}
        </div>
        <div className="mt-4 border-t border-border pt-3">
          <Toggle label={t("settings.trace")} checked={document.trace} onChange={(trace) => edit((current) => ({ ...current, trace }))} />
        </div>
      </Section>
      <Section title={t("settings.retention")}>
        <div className="form-grid">
          <Quantity kind="time" {...retentionField("records_secs")} />
          <Quantity kind="time" {...retentionField("bodies_secs")} />
          <Quantity kind="time" {...retentionField("usage_secs")} />
          <Quantity kind="time" {...retentionField("abandoned_after_secs")} />
          <Quantity kind="bytes" {...retentionField("max_body_bytes")} />
        </div>
      </Section>
    </>
  )
}

function Settings({ document, edit }: { document: ConfigDocument; edit: Edit }) {
  const { t } = useTranslation()
  const { execution, scheduling } = document
  const wait = typeof scheduling.on_capacity === "object" ? scheduling.on_capacity.WaitMillis : null
  const setScheduling = (next: Partial<Scheduling>) => edit((current) => ({ ...current, scheduling: { ...current.scheduling, ...next } }))
  const setExecution = (next: Partial<Execution>) => edit((current) => ({ ...current, execution: { ...current.execution, ...next } }))
  const required = (name: Exclude<keyof Execution, "upload_base_url">) => ({
    label: t(`settings.${name}`), value: execution[name],
    onChange: (value: number | null) => { if (value) setExecution({ [name]: value }) },
  })
  return (
    <>
    <Section title={t("settings.execution")}>
      <div className="form-grid">
        <Quantity kind="time" {...required("deadline_secs")} />
        <Quantity kind="time" {...required("stream_idle_secs")} />
        <NumberField min={1} {...required("attempts")} />
        <NumberField min={1} {...required("max_exchanges")} />
        <Quantity kind="bytes" {...required("event_limit")} />
        <Quantity kind="bytes" {...required("document_limit")} />
        <Quantity kind="bytes" {...required("upload_limit")} />
        <Quantity kind="bytes" {...required("response_limit")} />
        <Quantity kind="time" {...required("resource_ttl_secs")} />
        <Quantity kind="time" label={t("settings.session_ttl_secs")} value={document.session_ttl_secs}
          onChange={(value) => value && edit((current) => ({ ...current, session_ttl_secs: value }))} />
        <TextField code type="url" label={t("settings.upload_base_url")} hint={t("settings.uploadHint")} value={execution.upload_base_url ?? ""}
          onChange={(value) => edit((current) => {
            const { upload_base_url: _, ...rest } = current.execution
            return { ...current, execution: value ? { ...rest, upload_base_url: value } : rest }
          })} />
      </div>
    </Section>
    <Section title={t("scheduling.title")}>
      <div className="form-grid">
        <SelectField label={t("scheduling.on_failure")} value={scheduling.on_failure}
          onChange={(value) => setScheduling({ on_failure: value as Fallback })}
          options={FallbackValues.map((value) => ({ value, label: t(`scheduling.failure_${value}`) }))} />
        <SelectField label={t("scheduling.on_capacity")} value={wait === null ? "stop" : "wait"}
          onChange={(value) => setScheduling({ on_capacity: value === "wait" ? { WaitMillis: 5000 } : "Stop" })}
          options={(["stop", "wait"] as const).map((value) => ({ value, label: t(`scheduling.capacity_${value}`) }))} />
        {wait !== null && <NumberField label={t("scheduling.wait")} min={1} value={wait} onChange={(value) => value && setScheduling({ on_capacity: { WaitMillis: value } })} />}
      </div>
      <div className="mt-4">
        <Toggle label={t("scheduling.prefer_session")} checked={scheduling.prefer_session} onChange={(prefer_session) => setScheduling({ prefer_session })} />
      </div>
    </Section>
    </>
  )
}

/** Sections without a form, by path. The gateway checks them in the review. */
const SECTIONS = [
  "accounting.rules", "accounting.constraints", "accounting.books", "accounting.credentials",
  "scheduling", "rewrites", "rule_sets", "provider_rule_sets", "offers", "providers", "tokenizers", "instance",
] as const

function readSection(document: ConfigDocument, section: string): unknown {
  const [head = "", key] = section.split(".")
  const value = document[head as keyof ConfigDocument]
  return key ? (value as unknown as Record<string, unknown> | undefined)?.[key] : value
}

function writeSection(document: ConfigDocument, section: string, value: unknown): ConfigDocument {
  const [head = "", key] = section.split(".")
  return { ...document, [head]: key ? { ...(document[head as keyof ConfigDocument] as object), [key]: value } : value }
}

function DocumentEditor({ document, edit, readOnly }: { document: ConfigDocument; edit: Edit; readOnly: boolean }) {
  const { t } = useTranslation()
  const [section, setSection] = useState<string>(SECTIONS[0])
  const [edits, setEdits] = useState<Record<string, { value: string; from: string }>>({})
  const text = JSON.stringify(readSection(document, section), null, 2)
  return (
    <Section title={t("configuration.document")}
      tools={<CopyButton value={JSON.stringify(document, null, 2)} label={t("document.copyAll")} />}>
      <SelectField label={t("document.section")} value={section} onChange={setSection}
        options={SECTIONS.map((value) => ({ value, label: `${edits[value] ? "• " : ""}${t(`document.${value.replace(".", "_")}` as "document.providers")} (${value})` }))} />
      <SectionEditor key={section} text={text} readOnly={readOnly} typed={edits[section] ?? null}
        setTyped={(typed) => setEdits(({ [section]: _, ...rest }) => typed ? { ...rest, [section]: typed } : rest)}
        apply={(value) => edit((current) => writeSection(current, section, value))} />
    </Section>
  )
}

type RawEdit = { value: string; from: string } | null

function SectionEditor({ text, readOnly, apply, typed, setTyped }: {
  text: string; readOnly: boolean; apply: (value: unknown) => void; typed: RawEdit; setTyped: (value: RawEdit) => void
}) {
  const { t } = useTranslation()
  const [error, setError] = useState<Error | null>(null)
  const value = typed?.value ?? text
  const changed = value !== text
  const submit = () => {
    try {
      const parsed: unknown = JSON.parse(value)
      apply(parsed)
      setTyped(null)
      setError(null)
      toast(t("document.applied"))
    } catch (reason) {
      setError(reason as Error)
    }
  }
  return (
    <form className="editor" onSubmit={(event) => {
      event.preventDefault()
      submit()
    }}>
      <textarea className="code" aria-label={t("document.section")} spellCheck={false} autoCapitalize="none" readOnly={readOnly}
        rows={Math.min(32, Math.max(8, value.split("\n").length + 1))} value={value} onChange={(event) => setTyped({ value: event.target.value, from: typed?.from ?? text })} />
      {changed && typed && typed.from !== text && <p><Status tone="caution">{t("document.stale")}</Status></p>}
      {error && <p role="alert" className="error-text"><Status tone="fault">{t("document.syntax", { reason: error.message })}</Status></p>}
      <div className="actions">
        <Button type="submit" variant="primary" disabled={!changed || readOnly}>{t("document.apply")}</Button>
        {changed && <Button onClick={() => {
          setTyped(null)
          setError(null)
        }}>{t("document.reset")}</Button>}
      </div>
    </form>
  )
}
