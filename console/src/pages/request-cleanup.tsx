import { useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useAction } from "@/api/queries"
import type { DeleteLogs, LogFilter, LogRecord } from "@/api/types"
import { Button } from "@/ui/controls"
import { Confirm } from "@/ui/dialog"
import { toast } from "@/ui/toast"

/** Deletes request records by selection, or everything that matches the filter. */
export function RequestCleanup({ records, filter, selected, onSelect }: {
  records: LogRecord[]
  /** Absent while the shown records do not match the current filter. */
  filter?: LogFilter
  selected: Set<string>
  /** Null ends the selection. */
  onSelect: (ids: Set<string> | null) => void
}) {
  const { t } = useTranslation()
  const [asked, setAsked] = useState<{ body: DeleteLogs; all: boolean } | null>(null)
  const remove = useAction((body: DeleteLogs) => call("POST /operator/logs/delete", { body }), ["logs"])
  const ids = records.filter((record) => selected.has(record.id)).map((record) => record.id)
  const whole = ids.length === records.length
  return (
    <div className="filter-bar" role="group" aria-label={t("requestCleanup.start")}>
      <Button onClick={() => onSelect(new Set(whole ? [] : records.map((record) => record.id)))}>
        {t(whole ? "requestCleanup.selectNone" : "requestCleanup.selectLoaded")}
      </Button>
      <Button variant="danger" disabled={!ids.length} onClick={() => setAsked({ body: { ids }, all: false })}>
        {t("requestCleanup.selected", { count: ids.length })}
      </Button>
      <Button variant="danger" disabled={!filter} onClick={() => filter && setAsked({ body: { filter }, all: true })}>
        {t("requestCleanup.all")}
      </Button>
      <Button variant="quiet" onClick={() => onSelect(null)}>{t("action.cancel")}</Button>
      {asked && (
        <Confirm danger
          title={asked.all ? t("requestCleanup.allTitle") : t("requestCleanup.selectedTitle", { count: asked.body.ids?.length ?? 0 })}
          action={t("requestCleanup.confirm")}
          onClose={() => setAsked(null)}
          run={async () => {
            const count = await remove.mutateAsync(asked.body)
            toast(t("requestCleanup.done", { count }))
            onSelect(null)
          }}>
          <p>{t("requestCleanup.body")}</p>
          <p>{t("requestCleanup.kept")}</p>
        </Confirm>
      )}
    </div>
  )
}
