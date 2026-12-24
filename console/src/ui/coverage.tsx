import { useTranslation } from "react-i18next"
import { useFormat } from "@/lib/format"
import { Button } from "./controls"

/** Says how far back the loaded records reach, since there are no totals. */
export function Coverage({ count, oldest, more, busy }: {
  count: number
  oldest: number | undefined
  /** Present if older records of the period are not loaded. */
  more?: () => void
  busy: boolean
}) {
  const { t } = useTranslation()
  const format = useFormat()
  if (busy && !count) return <p className="coverage">{t("state.loading")}</p>
  const values = { count, value: format.number(count), since: format.minute(oldest) }
  return (
    <p className="coverage">
      {more ? t("coverage.partial", values) : t("coverage.complete", values)}{" "}
      {more && <Button variant="quiet" busy={busy} onClick={more}>{t("coverage.more")}</Button>}
    </p>
  )
}
