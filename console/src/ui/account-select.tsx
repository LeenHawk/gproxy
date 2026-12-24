import { useEffect } from "react"
import { useTranslation } from "react-i18next"
import { useAccount } from "@/api/queries"
import { organization } from "@/lib/preferences"
import { useStore } from "@/lib/store"
import { SelectField } from "./controls"

/** The personal account or one of the user's organizations. */
export function AccountSelect() {
  const { t } = useTranslation()
  const account = useAccount()
  const chosen = useStore(organization)
  const memberships = account.data?.organizations ?? []
  const lost = chosen !== null && account.data !== undefined && !memberships.some((item) => item.organization.id === chosen)
  useEffect(() => {
    if (lost) organization.set(null)
  }, [lost])
  return (
    <SelectField
      label={t("account.actAs")}
      value={chosen ?? ""}
      options={[
        { value: "", label: t("account.personal", { user: account.data?.account.user_id ?? "" }) },
        ...memberships.map((item) => ({ value: item.organization.id, label: `${item.organization.name} (${t(`role.${item.role}`)})` })),
      ]}
      onChange={(value) => organization.set(value || null)}
    />
  )
}
