import { useTranslation } from "react-i18next"
import type { LogRecord } from "@/api/types"
import { http } from "@/lib/exchange"
import { Status, type Tone } from "./status"

export const OUTCOME_TONES: Record<LogRecord["outcome"], Tone> = {
  succeeded: "clear", failed: "fault", cancelled: "caution", in_progress: "idle",
}

/** Success is the plain case and stays quiet. */
export function OutcomeText({ record }: { record: LogRecord }) {
  const { t } = useTranslation()
  const status = http(record)?.status
  const text = [t(`outcome.${record.outcome}`), status].filter(Boolean).join(" ")
  return record.outcome === "succeeded" ? <span>{text}</span> : <Status tone={OUTCOME_TONES[record.outcome]}>{text}</Status>
}
