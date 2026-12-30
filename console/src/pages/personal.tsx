import { useTranslation } from "react-i18next"
import { useOwnAccess } from "@/api/queries"
import { organization } from "@/lib/preferences"
import { useStore } from "@/lib/store"
import { AccountSelect } from "@/ui/account-select"
import { Budgets, CallableModels } from "@/ui/account-access"
import { Page } from "@/ui/page"
import { OwnCredentials } from "./own-credentials"

/** The start page of users who do not manage the platform. */
export function PersonalPage() {
  const { t } = useTranslation()
  const chosen = useStore(organization)
  const access = useOwnAccess(chosen)
  return (
    <Page title={t("nav.overview")}>
      <div className="filter-bar"><AccountSelect /></div>
      <Budgets result={access} />
      <OwnCredentials key={chosen} organization={chosen} />
      <CallableModels result={access} />
    </Page>
  )
}
