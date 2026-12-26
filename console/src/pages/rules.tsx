import { lazy, Suspense } from "react"
import { useTranslation } from "react-i18next"
import { useDraft } from "@/lib/draft"
import { Page } from "@/ui/page"
import { Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"

const Routes = lazy(() => import("@/model-routes").then(({ ModelRoutes }) => ({ default: ModelRoutes })))
const Rules = lazy(() => import("@/policies").then(({ RulesPage }) => ({ default: RulesPage })))

function ReadOnly() {
  const { t } = useTranslation()
  return useDraft().readOnly && <p><Status tone="caution">{t("draft.readOnly")}</Status></p>
}

export function RoutesPage() {
  const { t } = useTranslation()
  const { config, document, edit, readOnly } = useDraft()
  return (
    <Page title={t("nav.routes")}>
      <ReadOnly />
      {document
        ? <fieldset className="plain" disabled={readOnly}><Suspense fallback={<Loading rows={6} />}><Routes document={document} edit={edit} /></Suspense></fieldset>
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
