import { useEffect, useMemo } from "react"
import { useTranslation } from "react-i18next"
import { invalidRows } from "@/lib/model-rows"
import { advanced } from "@/lib/advanced"
import { ApiError, call } from "@/api/client"
import { useAction, useConfigPreview } from "@/api/queries"
import type { ConfigDocument, ConfigPreview, Publish } from "@/api/types"
import { draft, resolveConflict, useDraft } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { navigate } from "@/lib/router"
import { useStore } from "@/lib/store"
import { Button, Link, } from "@/ui/controls"
import { ChangeList, useChangeCount, pathText, ValueText } from "@/ui/changes"
import { useSubmit } from "@/ui/dialog"
import { Facts, Page, Section } from "@/ui/page"
import { Empty, ErrorText, Loading } from "@/ui/states"
import { Status } from "@/ui/status"
import { toast } from "@/ui/toast"

const AFFECTED = ["access", "users", "config", "credentials", "upstreams", "providers"]

export function ReviewPage() {
  const { t } = useTranslation()
  const { config, changes, conflicts, discard } = useDraft()
  const current = useStore(draft)
  const candidate = useMemo(
    () => (current ? { revision: current.base.revision, value: current.value } : undefined), [current])
  const documents = useMemo(() => (current ? { before: current.base.value, after: current.value } : undefined), [current])
  const count = useChangeCount()
  const invalid = useStore(invalidRows)
  const blocked = candidate?.value.providers.filter((provider) => Object.hasOwn(invalid, provider.id)) ?? []
  const preview = useConfigPreview(candidate, !blocked.length && !conflicts.length)
  const { refetch } = config
  const outdated = preview.error instanceof ApiError && preview.error.kind === "conflict"
  useEffect(() => {
    // Loading the newer revision merges it into the draft.
    if (outdated) void refetch()
  }, [outdated, refetch])
  const publish = useAction((body: Publish<ConfigDocument>) => call("PUT /config", { body }), AFFECTED)
  const { busy, error, submit } = useSubmit(async () => {
    if (!candidate || blocked.length || conflicts.length) return
    await publish.mutateAsync({ expected_revision: candidate.revision, value: candidate.value })
    draft.set(null)
    toast(t("review.published"))
    navigate("/configuration")
  }, () => {})
  const back = { to: "/configuration", label: t("nav.configuration") }

  if (!candidate) {
    return <Page title={t("review.title")} back={back}><Empty title={t("review.empty")}><p>{t("review.emptyBody")}</p></Empty></Page>
  }
  return (
    <Page title={t("review.title")} back={back} tools={<Button onClick={discard}>{t("draft.discard")}</Button>}>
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
      <Section title={t("review.changes", { count })}><ChangeList changes={changes} documents={documents} /></Section>
      <Section title={t("review.effect")}>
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
        [t("review.scope"), preview.global ? t("review.everyone") : !preview.affected_organizations.length ? "–" : t("review.organizations", { list: list(preview.affected_organizations) })],
        [t("review.enabledProviders"), format.number(preview.enabled_providers)],
        [t("nav.credentials"), format.number(preview.credentials)],
        ...(preview.removed.length ? [[t("changes.removed"), list(preview.removed)] as [string, string]] : []),
      ]} />
    </>
  )
}
