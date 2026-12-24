import { useState } from "react"
import { useTranslation } from "react-i18next"
import { request } from "@/api/client"
import { useAction, useConfigHistory, useConfigStatus } from "@/api/queries"
import type { ConfigDocument, ConfigRevision, Execution, Retention, SideCapture } from "@/api/types"
import { useDraft, type Edit } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { to } from "@/lib/router"
import { Button, CopyButton, Link, NumberField, SelectField, TextField, Toggle } from "@/ui/controls"
import { Page, Section, Tabs } from "@/ui/page"
import { ErrorText, Loaded } from "@/ui/states"
import { Status } from "@/ui/status"
import { Table, type Column } from "@/ui/table"
import { toast } from "@/ui/toast"

const TABS = ["settings", "document", "history"] as const

export function ConfigurationPage({ tab: asked }: { tab: string }) {
  const { t } = useTranslation()
  const tab = TABS.find((name) => name === asked) ?? "settings"
  const { config, document, edit, readOnly } = useDraft()
  return (
    <Page title={t("nav.configuration")} note={<Revision />}>
      <Tabs label={t("nav.configuration")} value={tab}
        items={TABS.map((value) => ({ value, label: t(`configuration.${value}`), to: `/configuration/${value}` }))} />
      {readOnly && <p><Status tone="caution">{t("draft.readOnly")}</Status></p>}
      {tab === "history" ? <History />
        : document
          ? tab === "settings"
            ? <fieldset className="plain" disabled={readOnly}><Settings document={document} edit={edit} /></fieldset>
            : <DocumentEditor document={document} edit={edit} readOnly={readOnly} />
          : <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>}
    </Page>
  )
}

function Revision() {
  const { t } = useTranslation()
  const status = useConfigStatus()
  const refresh = useAction(() => request<number>("POST", "/config/refresh"), ["config"])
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

function Settings({ document, edit }: { document: ConfigDocument; edit: Edit }) {
  const { t } = useTranslation()
  const { execution, capture, retention } = document
  const setExecution = (next: Partial<Execution>) => edit((current) => ({ ...current, execution: { ...current.execution, ...next } }))
  const setRetention = (next: Partial<Retention>) => edit((current) => ({ ...current, retention: { ...current.retention, ...next } }))
  const setCapture = (side: "downstream" | "upstream", next: Partial<SideCapture>) =>
    edit((current) => ({ ...current, capture: { ...current.capture, [side]: { ...current.capture[side], ...next } } }))
  /** Limits the gateway requires to be positive ignore an empty input. */
  const required = (name: "deadline_secs" | "stream_idle_secs" | "attempts" | "document_limit" | "resource_ttl_secs", scale = 1) => ({
    label: t(`settings.${name}`),
    min: 1,
    value: Math.round(execution[name] / scale),
    onChange: (value: number | null) => value && setExecution({ [name]: value * scale }),
  })
  const days = (name: "bodies_secs" | "records_secs" | "usage_secs") => ({
    label: t(`settings.${name}`),
    min: 1,
    hint: t("settings.daysHint"),
    value: retention[name] === null ? null : Math.round(retention[name] / 86_400),
    onChange: (value: number | null) => setRetention({ [name]: value === null ? null : Math.max(1, value) * 86_400 }),
  })
  return (
    <>
      <Section title={t("settings.capture")} note={t("settings.captureNote")}>
        <div className="form-grid">
          {(["downstream", "upstream"] as const).map((side) => (
            <div key={side} className="stack">
              <h3>{t(`side.${side}`)}</h3>
              <Toggle label={t("settings.metadata")} checked={capture[side].metadata} onChange={(metadata) => setCapture(side, { metadata })} />
              <Toggle label={t("settings.body")} hint={t("settings.bodyHint")} checked={capture[side].body} onChange={(body) => setCapture(side, { body })} />
            </div>
          ))}
          <Toggle label={t("settings.trace")} hint={t("settings.traceHint")} checked={document.trace} onChange={(trace) => edit((current) => ({ ...current, trace }))} />
        </div>
      </Section>
      <Section title={t("settings.retention")} note={t("settings.retentionNote")}>
        <div className="form-grid">
          <NumberField {...days("records_secs")} />
          <NumberField {...days("bodies_secs")} />
          <NumberField {...days("usage_secs")} />
          <NumberField label={t("settings.max_body_bytes")} hint={t("settings.unlimitedHint")} min={1}
            value={retention.max_body_bytes === null ? null : Math.round(retention.max_body_bytes / 2 ** 20)}
            onChange={(value) => setRetention({ max_body_bytes: value === null ? null : value * 2 ** 20 })} />
        </div>
      </Section>
      <Section title={t("settings.execution")}>
        <div className="form-grid">
          <NumberField {...required("deadline_secs")} />
          <NumberField {...required("stream_idle_secs")} />
          <NumberField {...required("attempts")} hint={t("settings.attemptsHint")} />
          <NumberField {...required("document_limit", 2 ** 20)} />
          <NumberField {...required("resource_ttl_secs", 3600)} />
          <NumberField label={t("settings.session_ttl_secs")} hint={t("settings.sessionHint")} min={1} value={Math.round(document.session_ttl_secs / 60)}
            onChange={(value) => value && edit((current) => ({ ...current, session_ttl_secs: value * 60 }))} />
          <TextField code type="url" label={t("settings.upload_base_url")} hint={t("settings.uploadHint")} value={execution.upload_base_url ?? ""}
            onChange={(value) => edit((current) => {
              const { upload_base_url: _, ...rest } = current.execution
              return { ...current, execution: value ? { ...rest, upload_base_url: value } : rest }
            })} />
        </div>
      </Section>
    </>
  )
}

/** Sections without a form, by path. The gateway checks them in the review. */
const SECTIONS = [
  "accounting.rules", "accounting.constraints", "accounting.books", "accounting.plans", "accounting.credentials",
  "default_strategy", "strategies", "rewrites", "offers", "providers", "tokenizers",
] as const

function readSection(document: ConfigDocument, section: string): unknown {
  const [head = "", key] = section.split(".")
  return key ? (document[head] as Record<string, unknown>)[key] : document[head]
}

function writeSection(document: ConfigDocument, section: string, value: unknown): ConfigDocument {
  const [head = "", key] = section.split(".")
  return { ...document, [head]: key ? { ...(document[head] as object), [key]: value } : value }
}

function DocumentEditor({ document, edit, readOnly }: { document: ConfigDocument; edit: Edit; readOnly: boolean }) {
  const { t } = useTranslation()
  const [section, setSection] = useState<string>(SECTIONS[0])
  const text = JSON.stringify(readSection(document, section), null, 2)
  return (
    <Section title={t("configuration.document")} note={t("document.note")}
      tools={<CopyButton value={JSON.stringify(document, null, 2)} label={t("document.copyAll")} />}>
      <SelectField label={t("document.section")} value={section} onChange={setSection}
        options={SECTIONS.map((value) => ({ value, label: `${t(`document.${value.replace(".", "_")}` as "document.providers")} (${value})` }))} />
      <SectionEditor key={section} text={text} readOnly={readOnly} apply={(value) => edit((current) => writeSection(current, section, value))} />
    </Section>
  )
}

function SectionEditor({ text, readOnly, apply }: { text: string; readOnly: boolean; apply: (value: unknown) => void }) {
  const { t } = useTranslation()
  /** What was typed, and the text it started from. */
  const [typed, setTyped] = useState<{ value: string; from: string } | null>(null)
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
