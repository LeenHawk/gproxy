import { useEffect } from "react"
import { useTranslation } from "react-i18next"
import { session } from "./api/client"
import { queryClient, useConfig, useConfigStatus } from "./api/queries"
import { hosted } from "./api/transport"
import { useInstanceFont } from "./lib/fonts"
import { useRoute } from "./lib/router"
import { useStore } from "./lib/store"
import { AuditPage } from "./pages/audit"
import { AuthorizationsPage } from "./pages/authorizations"
import { AboutPage } from "./pages/about"
import { BillingPage } from "./pages/billing"
import { UserPage, UsersPage } from "./pages/users"
import { ConfigurationPage } from "./pages/configuration"
import { AuthorizePage, DevicePage } from "./pages/consent"
import { CredentialPage } from "./pages/credential"
import { CredentialsPage } from "./pages/credentials"
import { KeysPage } from "./pages/keys"
import { McpPage, McpServerPage } from "./pages/mcp"
import { AccessPage, RewritesPage, RoutesPage } from "./pages/rules"
import { ModelsPage } from "./pages/models"
import { OrganizationPage, OrganizationsPage, OwnOrganizationPage } from "./pages/organizations"
import { OverviewPage } from "./pages/overview"
import { OwnRequestsPage } from "./pages/own-requests"
import { PersonalPage } from "./pages/personal"
import { ProviderPage } from "./pages/provider"
import { ProvidersPage } from "./pages/providers"
import { RequestPage } from "./pages/request"
import { RequestsPage } from "./pages/requests"
import { ReviewPage } from "./pages/review"
import { SignInPage } from "./pages/sign-in"
import { UpdatePage } from "./pages/update"
import { UsagePage } from "./pages/usage"
import { Shell } from "./shell"
import { Link } from "./ui/controls"
import { Page } from "./ui/page"
import { Boundary } from "./ui/boundary"
import { Toasts } from "./ui/toast"

// Whoever signs in next must not see what this session loaded.
session.subscribe(() => {
  if (!session.get()) queryClient.clear()
})

export function App() {
  useInstanceFont()
  const current = useStore(session)
  const signedIn = hosted || current !== null
  const { parts: [page] } = useRoute()
  return (
    <>
      {!signedIn ? <SignInPage /> : page === "authorize" ? <AuthorizePage /> : page === "device" ? <DevicePage /> : hosted || current?.administrator ? <SignedIn /> : <Personal />}
      <Toasts />
    </>
  )
}

function Personal() {
  const { parts: [page] } = useRoute()
  return <Shell personal><Boundary key={page}>{page === "about" ? <AboutPage /> : page === "usage" ? <UsagePage /> : page === "organization" ? <OwnOrganizationPage /> : page === "keys" ? <KeysPage /> : page === "requests" ? <OwnRequestsPage /> : page === "authorizations" ? <AuthorizationsPage /> : <PersonalPage />}</Boundary></Shell>
}

function SignedIn() {
  useRevisions()
  const { parts: [page] } = useRoute()
  return <Shell><Boundary key={page}><CurrentPage /></Boundary></Shell>
}

/** Follow revisions published elsewhere. */
function useRevisions() {
  const config = useConfig()
  const status = useConfigStatus()
  const shown = config.data?.revision
  const active = status.data?.active_revision
  useEffect(() => {
    if (shown !== undefined && active !== undefined && active > shown) {
      for (const key of ["config", "credentials", "upstreams"]) void queryClient.invalidateQueries({ queryKey: [key] })
    }
  }, [shown, active])
}

/** Pages are keyed by their object, so no form state leaks to the next one. */
function CurrentPage() {
  const { parts: [page = "", id] } = useRoute()
  switch (page) {
    case "": return <OverviewPage />
    case "requests": return id ? <RequestPage key={id} id={id} /> : <RequestsPage />
    case "usage": return <UsagePage />
    case "billing": return <BillingPage />
    case "providers": return id ? <ProviderPage key={id} id={id} /> : <ProvidersPage />
    case "credentials": return id ? <CredentialPage key={id} id={id} /> : <CredentialsPage />
    case "models": return <ModelsPage />
    case "mcp": return id ? <McpServerPage key={id} id={id} /> : <McpPage />
    case "routes": return <RoutesPage />
    case "rewrites": return <RewritesPage />
    case "users": return id ? <UserPage key={id} id={id} /> : <UsersPage />
    case "keys": return <KeysPage />
    case "access": return <AccessPage />
    case "authorizations": return <AuthorizationsPage />
    case "audit": return <AuditPage />
    case "organizations": return id ? <OrganizationPage key={id} id={id} /> : <OrganizationsPage />
    case "configuration":
      if (id === "review") return <ReviewPage />
      return <ConfigurationPage tab={id ?? "settings"} />
    case "update": return <UpdatePage />
    case "about": return <AboutPage />
    default: return <NotFound />
  }
}

function NotFound() {
  const { t } = useTranslation()
  return <Page title={t("notFound.title")}><p>{t("notFound.body")} <Link to="/">{t("nav.overview")}</Link></p></Page>
}
