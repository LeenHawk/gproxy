import { useTranslation } from "react-i18next"
import { useUpstreams } from "@/api/queries"
import type { Provider, Upstream } from "@/api/types"
import { usableCredential } from "@/lib/model-routes"
import { Status } from "@/ui/status"

export const canServe = (provider: Provider | undefined, upstreams?: Upstream[]) => !!provider?.enabled && !!usableCredential(provider, upstreams)

/** Whether a provider can take requests now. */
export function MemberState({ provider }: { provider?: Provider }) {
  const { t } = useTranslation()
  const upstreams = useUpstreams()
  if (!provider?.enabled) return <Status tone="caution">{t("models.providerOff")}</Status>
  if (!canServe(provider, upstreams.data)) return <Status tone="fault">{t("models.noCredential")}</Status>
  return <Status tone="clear">{t("models.ready")}</Status>
}
