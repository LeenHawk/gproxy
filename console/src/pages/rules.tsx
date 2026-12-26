import { lazy, Suspense } from "react"
import { useTranslation } from "react-i18next"
import { useDraft } from "@/lib/draft"
import { useParams } from "@/lib/router"
import { Segments } from "@/ui/controls"
import { Page } from "@/ui/page"
import { Loaded, Loading } from "@/ui/states"
import { Status } from "@/ui/status"

const Routes = lazy(() => import("@/model-routes").then(({ ModelRoutes }) => ({ default: ModelRoutes })))
const Access = lazy(() => import("@/policies").then(({ AccessSettings }) => ({ default: AccessSettings })))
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

const VIEWS = ["callers", "upstream", "management"] as const

/** Who may call what, and how much of it. */
export function AccessPage() {
  const { t } = useTranslation()
  const [params, update] = useParams()
  const view = VIEWS.find((name) => name === params.get("view")) ?? "callers"
  return (
    <Page title={t("nav.permissions")}>
      <ReadOnly />
      <div className="mb-6 flex">
        <Segments label={t("nav.permissions")} value={view} onChange={(next) => update({ view: next === "callers" ? null : next })}
          options={VIEWS.map((value) => ({ value, label: t(`access.${value}`) }))} />
      </div>
      <Suspense fallback={<Loading rows={6} />}><Access view={view} /></Suspense>
    </Page>
  )
}
