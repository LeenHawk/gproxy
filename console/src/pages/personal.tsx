import { useTranslation } from "react-i18next"
import { useOwnAccess } from "@/api/queries"
import { organization } from "@/lib/preferences"
import { useStore } from "@/lib/store"
import { AccountSelect } from "@/ui/account-select"
import { Budgets, CallableModels } from "@/ui/account-access"
import { Page } from "@/ui/page"

/** The start page of users who do not manage the platform. */
export function PersonalPage() {
  const { t } = useTranslation()
  const access = useOwnAccess(useStore(organization))
  return (
    <Page title={t("nav.overview")}>
      <div className="filter-bar"><AccountSelect /></div>
      <Budgets result={access} />
      <CallableModels result={access} />
    </Page>
  )
}
