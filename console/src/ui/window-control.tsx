import { RefreshCw } from "lucide-react"
import { useTranslation } from "react-i18next"
import { useFormat } from "@/lib/format"
import { RANGES, type Range, type Window } from "@/lib/window"
import { Button, IconButton, Segments } from "./controls"

export function WindowControl({ window, busy }: { window: Window; busy: boolean }) {
  const { t } = useTranslation()
  const format = useFormat()
  const options = (Object.keys(RANGES) as Range[]).map((value) => ({ value, label: format.duration(RANGES[value]) }))
  return (
    <>
      {window.range === null
        ? <Button onClick={() => window.setRange("24h")}>
            {format.minute(window.from)} – {format.minute(window.until)} <span aria-hidden>×</span>
            <span className="visually-hidden">{t("window.clear")}</span>
          </Button>
        : <Segments label={t("window.label")} value={window.range} options={options} onChange={window.setRange} />}
      <IconButton icon={RefreshCw} label={t("action.refresh")} disabled={busy || window.range === null} onClick={window.refresh} />
    </>
  )
}
