import { useEffect, useMemo, useState } from "react"
import { useTranslation } from "react-i18next"
import { invalidRows } from "@/lib/model-rows"
import { advanced } from "@/lib/advanced"
import { ApiError, call } from "@/api/client"
import { useAction, useConfig, useConfigPreview, useConfigRevision } from "@/api/queries"
import type { ConfigDocument, ConfigPreview, Publish } from "@/api/types"
import { diff } from "@/lib/document"
import { draft, resolveConflict, useDraft } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { navigate } from "@/lib/router"
import { useStore } from "@/lib/store"
import { Button, Link, TextField } from "@/ui/controls"
import { ChangeList, pathText, ValueText } from "@/ui/changes"
import { Dialog, useSubmit } from "@/ui/dialog"
import { Facts, Page, Section } from "@/ui/page"
import { Empty, ErrorText, Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"
import { toast } from "@/ui/toast"

const AFFECTED = ["config", "credentials", "upstreams", "providers"]

export function ReviewPage() {
  const { t } = useTranslation()
  const { config, changes, conflicts, discard } = useDraft()
  const current = useStore(draft)
  const candidate = useMemo(
    () => (current ? { revision: current.base.revision, value: current.value } : undefined), [current])
  const invalid = useStore(invalidRows)
  const blocked = candidate?.value.providers.filter((provider) => Object.hasOwn(invalid, provider.id)) ?? []
  const preview = useConfigPreview(candidate, !blocked.length && !conflicts.length)
  const { refetch } = config
  const outdated = preview.error instanceof ApiError && preview.error.kind === "conflict"
  useEffect(() => {
    // Loading the newer revision merges it into the draft.
    if (outdated) void refetch()
  }, [outdated, refetch])
  const [reason, setReason] = useState("")
  const publish = useAction((body: Publish<ConfigDocument>) => call("PUT /config", { body }), AFFECTED)
  const { busy, error, submit } = useSubmit(async () => {
    if (!candidate || blocked.length || conflicts.length) return
    const revision = await publish.mutateAsync({ expected_revision: candidate.revision, value: candidate.value, reason: reason.trim() })
    draft.set(null)
    toast(t("review.published", { revision }))
    navigate("/configuration/history")
  }, () => {})
  const back = { to: "/configuration", label: t("nav.configuration") }

  if (!candidate) {
    return <Page title={t("review.title")} back={back}><Empty title={t("review.empty")}><p>{t("review.emptyBody")}</p></Empty></Page>
  }
  return (
    <Page title={t("review.title")} back={back} note={t("review.base", { revision: candidate.revision })}
      tools={<Button onClick={discard}>{t("draft.discard")}</Button>}>
      {conflicts.length > 0 && (
        <Section title={t("review.conflicts")} note={t("review.conflictsNote")}>
          <ul className="changes">
            {conflicts.map((conflict) => (
              <li key={pathText(conflict.path)}>
                <h3>{pathText(conflict.path)}</h3>
                <div className="choices">
                  <div><h4>{t("review.mine")}</h4><ValueText value={conflict.mine} />
                    <Button onClick={() => resolveConflict(conflict.path, false)}>{t("review.keepMine")}</Button></div>
                  <div><h4>{t("review.theirs")}</h4><ValueText value={conflict.theirs} />
                    <Button onClick={() => resolveConflict(conflict.path, true)}>{t("review.useTheirs")}</Button></div>
                </div>
              </li>
            ))}
          </ul>
        </Section>
      )}
      <Section title={t("review.changes", { count: changes.length })}><ChangeList changes={changes} /></Section>
      <Section title={t("review.effect")} note={t("review.effectNote")}>
        {blocked.length > 0 ? blocked.map(({ id, name }) => (
          <p key={id}><Status tone="fault">{t("review.resolveFirst")}</Status>{" "}
            <Link to={`/providers/${encodeURIComponent(id)}`}>{t("review.openProvider", { name: name || id })}</Link></p>
        )) : conflicts.length > 0 ? <p className="hint">{t("review.resolveFirst")}</p>
          : preview.error && !outdated ? <PreviewError error={preview.error} />
            : preview.data ? <Effect preview={preview.data} /> : <Loading rows={2} />}
      </Section>
      <form className="publish" onSubmit={(event) => {
        event.preventDefault()
        submit()
      }}>
        <TextField required label={t("review.reason")} hint={t("review.reasonHint")} value={reason} onChange={setReason} />
        <Button type="submit" variant="primary" busy={busy} disabled={!preview.data || blocked.length > 0 || conflicts.length > 0}>{t("review.publish")}</Button>
        <ErrorText error={error} />
        {error instanceof ApiError && error.kind === "conflict" && (
          <Button onClick={() => void config.refetch()}>{t("review.update")}</Button>
        )}
      </form>
    </Page>
  )
}

/** Fields are document paths with IDs for list items. Point at the form that holds them. */
function PreviewError({ error }: { error: Error }) {
  const { t } = useTranslation()
  const { document } = useDraft()
  const field = error instanceof ApiError ? error.field : ""
  const provider = document?.providers.find((item) => `${field}.`.startsWith(`providers.${item.id}.`))
  return (
    <>
      <ErrorText error={error} />
      {provider
        ? <Link to={`/providers/${encodeURIComponent(provider.id)}`}>{t("review.openProvider", { name: provider.name || provider.id })}</Link>
        : <Link to="/configuration/document" onClick={() => advanced.set(true)}>{t("review.openDocument")}</Link>}
    </>
  )
}

function Effect({ preview }: { preview: ConfigPreview }) {
  const { t } = useTranslation()
  const format = useFormat()
  const list = (items: string[]) => items.join(", ") || "–"
  return (
    <>
      <p><Status tone="clear">{t("review.valid")}</Status></p>
      <Facts items={[
        [t("review.sections"), <code key="s">{list(preview.changed_sections)}</code>],
        [t("review.scope"), preview.global ? t("review.everyone") : t("review.organizations", { list: list(preview.affected_organizations) })],
        [t("review.enabledProviders"), format.number(preview.enabled_providers)],
        [t("nav.credentials"), format.number(preview.credentials)],
        ...(preview.removed.length ? [[t("changes.removed"), list(preview.removed)] as [string, string]] : []),
      ]} />
    </>
  )
}

export function RevisionPage({ revision }: { revision: number }) {
  const { t } = useTranslation()
  const chosen = useConfigRevision(revision)
  const previous = useConfigRevision(revision - 1)
  const config = useConfig()
  const [restoring, setRestoring] = useState(false)
  const changes = useMemo(() => {
    if (!chosen.data || !previous.data) return []
    // Every publication stamps its own number into the rules.
    return diff(previous.data.value, chosen.data.value).filter((change) => pathText(change.path) !== "accounting / rules / revision")
  }, [chosen.data, previous.data])
  const active = config.data?.revision === revision
  return (
    <Page title={t("history.revision", { revision })} back={{ to: "/configuration/history", label: t("history.title") }}
      note={active && t("history.active")}
      tools={chosen.data && config.data && !active && <Button variant="primary" onClick={() => setRestoring(true)}>{t("history.restore")}</Button>}>
      <Loaded result={chosen} permission="view_configuration">
        {() => revision === 1 ? <p>{t("history.first")}</p>
          : <Section title={t("history.changes")}>
              <Loaded result={previous} permission="view_configuration">
                {() => changes.length ? <ChangeList changes={changes} /> : <p>{t("history.same")}</p>}
              </Loaded>
            </Section>}
      </Loaded>
      {restoring && config.data && <Restore revision={revision} expected={config.data.revision} onClose={() => setRestoring(false)} />}
    </Page>
  )
}

function Restore({ revision, expected, onClose }: { revision: number; expected: number; onClose: () => void }) {
  const { t } = useTranslation()
  const [reason, setReason] = useState("")
  const restore = useAction(() => call("POST /config/rollback", {
    body: { expected_revision: expected, source_revision: revision, reason: reason.trim() },
  }), AFFECTED)
  const { busy, error, submit } = useSubmit(async () => {
    toast(t("review.published", { revision: await restore.mutateAsync() }))
    navigate("/configuration/history")
  }, () => {})
  return (
    <Dialog title={t("history.restoreTitle", { revision })} onClose={onClose} onSubmit={submit} footer={<>
      <Button onClick={onClose}>{t("action.cancel")}</Button>
      <Button type="submit" variant="primary" busy={busy}>{t("history.restore")}</Button>
    </>}>
      <p>{t("history.restoreBody", { revision })}</p>
      <TextField required label={t("review.reason")} value={reason} onChange={setReason} />
      <ErrorText error={error} />
    </Dialog>
  )
}
