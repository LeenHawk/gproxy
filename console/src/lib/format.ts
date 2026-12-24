import { useMemo } from "react"
import { useTranslation } from "react-i18next"

/** Shown for a quantity the gateway does not know. */
export const UNKNOWN = "–"

type Maybe = number | null | undefined

const DAY = 86_400_000

function build(locale: string) {
  const integer = new Intl.NumberFormat(locale)
  const decimal = new Intl.NumberFormat(locale, { maximumFractionDigits: 2 })
  const compact = new Intl.NumberFormat(locale, { notation: "compact", maximumSignificantDigits: 3 })
  const percent = new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: 1 })
  const unit = (name: string, digits = 0) =>
    new Intl.NumberFormat(locale, { style: "unit", unit: name, unitDisplay: "narrow", maximumFractionDigits: digits })
  const units = {
    ms: unit("millisecond"), s: unit("second", 2), min: unit("minute", 1), h: unit("hour", 1), d: unit("day", 1),
    B: unit("byte"), kB: unit("kilobyte", 1), MB: unit("megabyte", 1), GB: unit("gigabyte", 1),
  }
  const short = (name: string, digits: number) =>
    new Intl.NumberFormat(locale, { style: "unit", unit: name, unitDisplay: "short", maximumFractionDigits: digits })
  const shortMs = short("millisecond", 0)
  const shortS = short("second", 2)
  const dateTime = new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "medium" })
  const minute = new Intl.DateTimeFormat(locale, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" })
  const time = new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit" })
  const seconds = new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit", second: "2-digit" })
  const day = new Intl.DateTimeFormat(locale, { month: "short", day: "numeric" })
  const relative = new Intl.RelativeTimeFormat(locale, { numeric: "auto" })

  const known = (format: (value: number) => string) => (value: Maybe) =>
    value === null || value === undefined ? UNKNOWN : format(value)

  return {
    number: known((n) => integer.format(n)),
    decimal: known((n) => decimal.format(n)),
    compact: known((n) => (Math.abs(n) < 10_000 ? integer.format(n) : compact.format(n))),
    percent: known((n) => percent.format(n)),
    duration: known((ms) => {
      if (ms < 1000) return shortMs.format(ms)
      if (ms < 60_000) return shortS.format(ms / 1000)
      if (ms < 3_600_000) return units.min.format(ms / 60_000)
      return ms < 2 * DAY ? units.h.format(ms / 3_600_000) : units.d.format(ms / DAY)
    }),
    bytes: known((n) => {
      const text = n < 1000 ? units.B.format(n)
        : n < 1e6 ? units.kB.format(n / 1e3)
          : n < 1e9 ? units.MB.format(n / 1e6) : units.GB.format(n / 1e9)
      // The narrow style glues the unit on, the short one writes "byte" out.
      return text.replace(/(\d)(?=\p{L})/u, "$1\u00a0")
    }),
    dateTime: known((ms) => dateTime.format(ms)),
    minute: known((ms) => minute.format(ms)),
    seconds: known((ms) => seconds.format(ms)),
    /** Keep neighbouring labels distinct even for sub-minute samples. */
    tick: (ms: number, step: number) => (step >= DAY ? day : step < 60_000 ? seconds : time).format(ms),
    relative: known((ms) => {
      const delta = ms - Date.now()
      const size = Math.abs(delta)
      if (size < 60_000) return relative.format(Math.round(delta / 1000), "second")
      if (size < 3_600_000) return relative.format(Math.round(delta / 60_000), "minute")
      if (size < DAY) return relative.format(Math.round(delta / 3_600_000), "hour")
      return relative.format(Math.round(delta / DAY), "day")
    }),
    /** `nanos` are billionths of the main unit. */
    money(nanos: number, currency: string) {
      const value = nanos / 1e9
      const digits = value !== 0 && Math.abs(value) < 1 ? 6 : 2
      try {
        return new Intl.NumberFormat(locale, {
          style: "currency", currency, minimumFractionDigits: 2, maximumFractionDigits: digits,
        }).format(value)
      } catch {
        // Price books may use a unit that is not an ISO currency.
        return `${new Intl.NumberFormat(locale, { maximumFractionDigits: digits }).format(value)} ${currency}`
      }
    },
  }
}

export type Format = ReturnType<typeof build>

export function useFormat(): Format {
  const { i18n } = useTranslation()
  return useMemo(() => build(i18n.language), [i18n.language])
}
