import { useState } from "react"
import { useTranslation } from "react-i18next"
import { Field } from "./controls"

const time = [["days", 86400], ["hours", 3600], ["minutes", 60], ["seconds", 1]] as const
const bytes = [["GiB", 2 ** 30], ["MiB", 2 ** 20], ["KiB", 1024], ["B", 1]] as const

interface Props {
  label: string
  hint?: string
  kind: "time" | "bytes"
  value: number | null
  onChange: (next: number | null) => void
  optional?: boolean
  initialUnit?: number
}

/** Display the largest exact unit. A change of display unit never edits the draft. */
export function Quantity({ label, hint, kind, value, onChange, optional, initialUnit }: Props) {
  const { t } = useTranslation()
  const units = kind === "time" ? time : bytes
  const [selected, select] = useState<number | null>(null)
  const fits = (factor: number) => value === null || value % factor === 0
  const preferred = value === null ? initialUnit ?? (kind === "time" ? 86400 : 2 ** 20) : units.find(([, factor]) => fits(factor))?.[1] ?? 1
  const scale = selected && fits(selected) ? selected : preferred
  return (
    <Field label={label} hint={hint}>
      {(field) => (
        <div className="quantity">
          <input {...field} type="number" min={1} step={1} inputMode="numeric" required={!optional}
            value={value === null ? "" : value / scale}
            onChange={(event) => {
              const next = event.target.valueAsNumber * scale
              select(scale)
              if (!event.target.value && optional) onChange(null)
              else if (Number.isSafeInteger(next) && next > 0) onChange(next)
            }} />
          <select aria-label={t("units.label", { name: label })} value={scale} onChange={(event) => select(Number(event.target.value))}>
            {units.map(([name, factor]) =>
              <option key={name} value={factor} disabled={!fits(factor)}>{t(`units.${name}`)}</option>)}
          </select>
        </div>
      )}
    </Field>
  )
}
