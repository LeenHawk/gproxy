import { useTranslation } from "react-i18next"
import { FallbackValues, SelectValues, type ConfigDocument, type Fallback, type Select, type Strategy } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { Link, NumberField, SelectField, Toggle } from "./controls"
import { FieldSet, ListEntries } from "./entries"
import { Section } from "./page"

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
    <>
      <Section title={t("scheduling.choice")} note={t("scheduling.choiceNote")}>
        {(refined || special > 0) && <p className="hint">{t("scheduling.refined")} <Link to="/configuration/document">{t("review.openDocument")}</Link></p>}
        <div className="form-grid">
          {select("providers")}
          {select("credentials")}
          <Toggle label={t("scheduling.prefer_session")} hint={t("scheduling.prefer_sessionHint")} checked={strategy.prefer_session}
            onChange={(prefer_session) => change({ prefer_session })} />
        </div>
      </Section>
      <Section title={t("scheduling.trouble")}>
        <div className="form-grid">
          <SelectField label={t("scheduling.on_failure")} hint={t("scheduling.on_failureHint")} value={strategy.on_failure}
            onChange={(value) => change({ on_failure: value as Fallback })}
            options={FallbackValues.map((value) => ({ value, label: t(`scheduling.failure_${value}`) }))} />
          <SelectField label={t("scheduling.on_capacity")} value={wait === null ? "stop" : "wait"}
            onChange={(value) => change({ on_capacity: value === "wait" ? { WaitMillis: 5000 } : "Stop" })}
            options={(["stop", "wait"] as const).map((value) => ({ value, label: t(`scheduling.capacity_${value}`) }))} />
          {wait !== null && <NumberField label={t("scheduling.wait")} min={1} value={wait} onChange={(value) => value && change({ on_capacity: { WaitMillis: value } })} />}
        </div>
      </Section>
      <Section title={t("scheduling.pools")} note={t("scheduling.poolsNote")}>
        <FieldSet label={t("scheduling.poolOrder")} hint={t("scheduling.poolsHint", { list: pools.join(", ") || "–" })}>
          <ListEntries label={t("scheduling.poolOrder")} value={strategy.pools} onChange={(next) => change({ pools: next ?? [] })} />
        </FieldSet>
      </Section>
    </>
  )
}
