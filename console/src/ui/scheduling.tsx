import { useTranslation } from "react-i18next"
import { FallbackValues, SelectValues, type ConfigDocument, type Fallback, type Select, type Strategy } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { Field, Link, NumberField, SelectField, Toggle } from "./controls"
import { FormSection } from "./provider-parts"
import { SearchableSelect } from "./searchable-select"

/** The default strategy. Rules and expressions stay in the document. */
export function SchedulingForm({ document, edit }: { document: ConfigDocument; edit: Edit }) {
  const { t } = useTranslation()
  const { rules, default: strategy } = document.default_strategy
  const change = (next: Partial<Strategy>) => edit((current) => ({
    ...current, default_strategy: { ...current.default_strategy, default: { ...current.default_strategy.default, ...next } },
  }))
  const pools = [...new Set(document.providers.map((provider) => provider.pool))]
  const wait = typeof strategy.on_capacity === "object" ? strategy.on_capacity.WaitMillis : null
  const refined = [strategy.providers, strategy.credentials].some((item) => item.filter !== null || item.order.length > 0)
  const special = rules.length + Object.keys(document.strategies).length
  const select = (level: "providers" | "credentials") => (
    <SelectField label={t(`scheduling.${level}`)} hint={t(`scheduling.${level}Hint`)} value={strategy[level].select}
      onChange={(value) => change({ [level]: { ...strategy[level], select: value as Select } })}
      options={SelectValues.map((value) => ({ value, label: t(`scheduling.select_${value}`) }))} />
  )
  return (
    <div className="max-w-4xl">
      <FormSection title={t("scheduling.choice")}>
        <p className="hint mb-4">{t("scheduling.choiceNote")}</p>
        {(refined || special > 0) && <p className="hint mb-4">{t("scheduling.refined")} <Link to="/configuration/document">{t("review.openDocument")}</Link></p>}
        <div className="grid items-start gap-x-6 gap-y-5 sm:grid-cols-2">
          {select("providers")}
          {select("credentials")}
          <Toggle label={t("scheduling.prefer_session")} hint={t("scheduling.prefer_sessionHint")} checked={strategy.prefer_session}
            onChange={(prefer_session) => change({ prefer_session })} />
        </div>
      </FormSection>
      <FormSection title={t("scheduling.trouble")}>
        <div className="grid items-start gap-x-6 gap-y-5 sm:grid-cols-2">
          <SelectField label={t("scheduling.on_failure")} hint={t("scheduling.on_failureHint")} value={strategy.on_failure}
            onChange={(value) => change({ on_failure: value as Fallback })}
            options={FallbackValues.map((value) => ({ value, label: t(`scheduling.failure_${value}`) }))} />
          <SelectField label={t("scheduling.on_capacity")} value={wait === null ? "stop" : "wait"}
            onChange={(value) => change({ on_capacity: value === "wait" ? { WaitMillis: 5000 } : "Stop" })}
            options={(["stop", "wait"] as const).map((value) => ({ value, label: t(`scheduling.capacity_${value}`) }))} />
          {wait !== null && <NumberField label={t("scheduling.wait")} min={1} value={wait} onChange={(value) => value && change({ on_capacity: { WaitMillis: value } })} />}
        </div>
      </FormSection>
      <FormSection title={t("scheduling.pools")}>
        <p className="hint mb-4">{t("scheduling.poolsNote")}</p>
        <Field label={t("scheduling.poolOrder")} hint={t("scheduling.poolsHint")}>
          {(field) => <SearchableSelect {...field} multiple label={t("scheduling.poolOrder")} value={strategy.pools}
            options={pools.map((pool) => ({ value: pool, label: pool }))} onChange={(next) => change({ pools: next })} />}
        </Field>
      </FormSection>
    </div>
  )
}
