import { ChevronDown } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument, Scheduling } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { Button, SelectField } from "@/ui/controls"
import { Panel } from "@/ui/provider-parts"
import { Bubble, CapacityChoices, FailureChoices, SessionChoices } from "./chip"
import { MEASURE_NAMES, measureOf, measureOrder, type Level, type Measure } from "./expression"
import { orderText, useNames } from "./names"

/** What applies to a request unless a rule says otherwise. */
export function DefaultPolicy({ document, edit }: { document: ConfigDocument; edit: Edit }) {
  const { t } = useTranslation()
  const { text } = useNames(document)
  const [open, setOpen] = useState(false)
  const { scheduling } = document
  const set = (next: Partial<Scheduling>) => edit((current) => ({ ...current, scheduling: { ...current.scheduling, ...next } }))

  const prefer = (level: Level) => {
    const key = `${level}s` as const
    const { order = [], ...rest } = scheduling[key]
    const measure = order.length > 1 ? undefined : order[0] ? measureOf(level, order[0]) : "weight"
    return <div className="w-52 max-sm:w-[calc(50%-0.5rem)]">
      <SelectField label={text(`order_${level}`)} value={measure ?? "custom"}
        onChange={(next) => set({ [key]: next === "weight" ? rest : { ...rest, order: [measureOrder(level, next as Measure)] } })}
        options={[...MEASURE_NAMES.map((item) => ({ value: item as string, label: text(`measure_${item}`) })),
          ...(measure ? [] : [{ value: "custom", label: orderText(text, level, order) }])]} />
    </div>
  }
  return (
    <Panel className="mt-10" title={text("defaults")}>
      <div className="flex flex-wrap items-end gap-x-4 gap-y-3">
        {prefer("provider")}
        {prefer("credential")}
        <Bubble label={text("more")} open={open} onOpenChange={setOpen} trigger={<Button>{text("more")}<ChevronDown data-icon="inline-end" aria-hidden /></Button>}>
          <h3 className="px-3 pt-3">{t("scheduling.on_failure")}</h3>
          <FailureChoices value={scheduling.on_failure} onChange={(on_failure) => set({ on_failure })} />
          <h3 className="border-t border-border px-3 pt-3">{t("scheduling.on_capacity")}</h3>
          <CapacityChoices value={scheduling.on_capacity} onChange={(on_capacity) => set({ on_capacity })} />
          <h3 className="border-t border-border px-3 pt-3">{text("session")}</h3>
          <SessionChoices text={text} value={scheduling.prefer_session} onChange={(prefer_session) => set({ prefer_session })} />
        </Bubble>
      </div>
    </Panel>
  )
}
