import { useFormat } from "@/lib/format"

/** Used share of an allowance, 0 to 1. */
export function Meter({ share, label }: { share: number; label: string }) {
  const format = useFormat()
  const used = Math.min(1, Math.max(0, share))
  return (
    <div
      className={used >= 1 ? "meter spent" : "meter"}
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(used * 100)}
      aria-valuetext={format.percent(used)}
    >
      <i style={{ width: `${used * 100}%` }} />
    </div>
  )
}
