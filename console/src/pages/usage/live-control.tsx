import { useTranslation } from "react-i18next"
import { useFormat } from "@/lib/format"
import type { Live } from "@/lib/live"
import { Toggle } from "@/ui/controls"
import { WindowControl } from "@/ui/window-control"

export function LiveControl({ live, busy }: { live: Live; busy: boolean }) {
  const { t } = useTranslation()
  const format = useFormat()
  return (
    <>
      {live.toggle && <Toggle label={t("usage.live")} checked={live.on} onChange={live.toggle} />}
      {live.toggle && <span className="faint">{t("usage.asOf", { time: format.seconds(live.window.until) })}</span>}
      {/* A refresh by itself must not disable the button under the focus. */}
      <WindowControl window={live.window} busy={busy && !live.on} />
    </>
  )
}
