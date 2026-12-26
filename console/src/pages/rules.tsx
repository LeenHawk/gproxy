import { lazy, Suspense } from "react"
import { useTranslation } from "react-i18next"
import { useDraft } from "@/lib/draft"
import { Page } from "@/ui/page"
import { SchedulingForm } from "@/ui/scheduling"
import { Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"

const Rules = lazy(() => import("@/policies").then(({ RulesPage }) => ({ default: RulesPage })))

function ReadOnly() {
  const { t } = useTranslation()
  return useDraft().readOnly && <p><Status tone="caution">{t("draft.readOnly")}</Status></p>
}

export function SchedulingPage() {
  const { t } = useTranslation()
  const { config, document, edit, readOnly } = useDraft()
  return (
    <Page title={t("nav.scheduling")}>
      <ReadOnly />
      {document
        ? <fieldset className="plain" disabled={readOnly}><SchedulingForm document={document} edit={edit} /></fieldset>
        : <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>}
    </Page>
  )
}

export function RewritesPage() {
  const { t } = useTranslation()
  return (
    <Page title={t("nav.rewrites")}>
      <ReadOnly />
      <Suspense fallback={<Loading rows={6} />}><Rules /></Suspense>
    </Page>
  )
}
