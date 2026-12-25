import { lazy, Suspense, useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAction, useConfigHistory, useConfigStatus } from "@/api/queries"
import type { ConfigDocument, ConfigRevision, Execution, Retention, SideCapture } from "@/api/types"
import { advanced } from "@/lib/advanced"
import { useDraft, type Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { to } from "@/lib/router"
import { useStore } from "@/lib/store"
import { AdvancedToggle } from "@/ui/advanced"
import { Button, CopyButton, Link, NumberField, SelectField, TextField, Toggle } from "@/ui/controls"
import { Page, Section, Tabs } from "@/ui/page"
import { SchedulingForm } from "@/ui/scheduling"
import { ErrorText, Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"

import { Quantity } from "@/ui/quantity"

const Policies = lazy(() => import("@/policies").then(({ PolicySections }) => ({ default: PolicySections })))
const Rules = lazy(() => import("@/policies").then(({ RulesPage }) => ({ default: RulesPage })))
const Network = lazy(() => import("@/network").then(({ NetworkSettings }) => ({ default: NetworkSettings })))
const Limits = lazy(() => import("@/policies").then(({ LimitSettings }) => ({ default: LimitSettings })))
const OAuth = lazy(() => import("@/oauth").then(({ OAuthApps }) => ({ default: OAuthApps })))
const TABS = ["settings", "network", "scheduling", "limits", "rules", "policies", "pricing", "oauth", "logs", "document", "history"] as const
const sections = { rules: Rules, network: Network, limits: Limits, oauth: OAuth }

export function ConfigurationPage({ tab: asked }: { tab: string }) {
  const { t } = useTranslation()
  const { config, document, edit, readOnly } = useDraft()
  const raw = useStore(advanced)
  const tabs = TABS.filter((name) => raw || name !== "document")
  const tab = tabs.find((name) => name === asked) ?? "settings"
  const page = () => {
    if (tab === "history") return <History />
    if (tab === "rules" || tab === "network" || tab === "limits" || tab === "oauth") {
      const SectionPage = sections[tab]
      return <SectionPage />
    }
    if (!document) return <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
    if (tab === "document") return <DocumentEditor document={document} edit={edit} readOnly={readOnly} />
    const props = { document, edit }
    return (
      <fieldset className="plain" disabled={readOnly}>
        {tab === "scheduling" ? <SchedulingForm {...props} />
          : tab === "policies" || tab === "pricing" ? <Policies {...props} pricing={tab === "pricing"} />
            : tab === "logs" ? <LogSettings {...props} /> : <Settings {...props} />}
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
  if (rejected === null && active === stored) return t("configuration.active", { revision: active })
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
  const { execution } = document
  const setExecution = (next: Partial<Execution>) => edit((current) => ({ ...current, execution: { ...current.execution, ...next } }))
  const required = (name: Exclude<keyof Execution, "upload_base_url">) => ({
    label: t(`settings.${name}`), value: execution[name],
    onChange: (value: number | null) => { if (value) setExecution({ [name]: value }) },
  })
  return (
    <Section title={t("settings.execution")}>
      <div className="form-grid">
        <Quantity kind="time" {...required("deadline_secs")} />
        <Quantity kind="time" {...required("stream_idle_secs")} />
        <NumberField min={1} {...required("attempts")} />
        <NumberField min={1} {...required("max_exchanges")} />
        <Quantity kind="bytes" {...required("event_limit")} />
        <Quantity kind="bytes" {...required("document_limit")} />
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
  )
}

/** Sections without a form, by path. The gateway checks them in the review. */
const SECTIONS = [
  "accounting.rules", "accounting.constraints", "accounting.books", "accounting.plans", "accounting.credentials",
  "default_strategy", "strategies", "rewrites", "rule_sets", "provider_rule_sets", "offers", "providers", "tokenizers",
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
    <Section title={t("configuration.document")} note={t("document.note")}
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

function History() {
  const { t } = useTranslation()
  const format = useFormat()
  const result = useConfigHistory()
  const status = useConfigStatus()
  const columns: Column<ConfigRevision>[] = [
    {
      id: "revision", label: t("history.number"), primary: true,
      cell: (item) => <><Link to={to("configuration", "history", String(item.revision))}>{item.revision}</Link>
        {status.data?.active_revision === item.revision && <em className="edited">{t("history.active")}</em>}</>,
    },
    { id: "reason", label: t("review.reason"), cell: (item) => <span className="wrap">{item.reason || "–"}</span> },
    { id: "author", label: t("history.author"), cell: (item) => item.author || "–" },
    { id: "time", label: t("history.time"), numeric: true, aside: true, cell: (item) => <time title={format.dateTime(item.created_at_ms)}>{format.minute(item.created_at_ms)}</time> },
  ]
  return (
    <Loaded result={result} permission="view_configuration" rows={6}>
      {(data) => <>
        <ErrorText error={status.error} />
        <Table label={t("history.title")} columns={columns} rows={data.pages.flatMap((page) => page.items)} rowKey={(item) => String(item.revision)}
          busy={result.isFetchingNextPage} more={result.hasNextPage ? () => void result.fetchNextPage() : undefined} />
      </>}
    </Loaded>
  )
}
