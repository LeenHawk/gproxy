import { X } from "lucide-react"
import { Popover } from "radix-ui"
import { useId, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { FallbackValues, type Capacity, type Fallback } from "@/api/types"
import { NumberField } from "@/ui/controls"
import type { Names } from "./names"

export function Bubble({ label, open, onOpenChange, trigger, children }: {
  label: string
  open: boolean
  onOpenChange: (open: boolean) => void
  trigger: ReactNode
  children: ReactNode
}) {
  return (
    <Popover.Root open={open} onOpenChange={onOpenChange}>
      <Popover.Trigger asChild>{trigger}</Popover.Trigger>
      <Popover.Portal>
        <Popover.Content align="start" sideOffset={5} collisionPadding={10} aria-label={label} data-slot="picker"
          onOpenAutoFocus={(event) => {
            const content = event.currentTarget as HTMLElement
            const field = content.querySelector<HTMLElement>("[role=combobox]") ?? content.querySelector<HTMLElement>("input:checked")
            if (!field) return
            event.preventDefault()
            field.focus()
          }}
          className="z-50 flex max-h-[min(32rem,var(--radix-popover-content-available-height))] w-[18rem] max-w-[calc(100vw-20px)] flex-col overflow-y-auto rounded-lg border border-border bg-popover text-popover-foreground shadow-lg">
          {children}
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  )
}

export function Chip({ label, value, removeLabel, onRemove, open, onOpenChange, children }: {
  label?: string
  value: ReactNode
  removeLabel: string
  onRemove: () => void
  open: boolean
  onOpenChange: (open: boolean) => void
  children: ReactNode
}) {
  return (
    <span className="chip">
      <Bubble label={label ?? removeLabel} open={open} onOpenChange={onOpenChange} trigger={<button type="button">{label && <span>{label}</span>}<b>{value}</b></button>}>
        {children}
      </Bubble>
      <button type="button" aria-label={removeLabel} title={removeLabel} onClick={onRemove}><X size={14} aria-hidden /></button>
    </span>
  )
}

/** One of a few, all visible. */
function Choices<T extends string>({ label, value, options, onChange }: { label: string; value: T; options: { value: T; label: string }[]; onChange: (value: T) => void }) {
  const name = useId()
  return (
    <fieldset className="p-1">
      <legend className="visually-hidden">{label}</legend>
      {options.map((option) => (
        <label key={option.value} className="flex min-h-(--control) cursor-pointer items-center gap-2.5 rounded-md px-2 py-1.5 text-sm hover:bg-accent">
          <input type="radio" name={name} className="size-4 shrink-0 accent-foreground" checked={option.value === value} onChange={() => onChange(option.value)} />
          {option.label}
        </label>
      ))}
    </fieldset>
  )
}

export function FailureChoices({ value, onChange }: { value: Fallback; onChange: (value: Fallback) => void }) {
  const { t } = useTranslation()
  return <Choices label={t("scheduling.on_failure")} value={value} onChange={onChange}
    options={FallbackValues.map((item) => ({ value: item, label: t(`scheduling.failure_${item}`) }))} />
}

export function CapacityChoices({ value, onChange }: { value: Capacity; onChange: (value: Capacity) => void }) {
  const { t } = useTranslation()
  const wait = typeof value === "object" ? value.WaitMillis : null
  return <>
    <Choices label={t("scheduling.on_capacity")} value={wait === null ? "stop" : "wait"} onChange={(next) => onChange(next === "wait" ? { WaitMillis: 5000 } : "Stop")}
      options={(["stop", "wait"] as const).map((item) => ({ value: item, label: t(`scheduling.capacity_${item}`) }))} />
    {wait !== null && <div className="px-3 pb-3"><NumberField label={t("scheduling.wait")} min={1} value={wait} onChange={(next) => next && onChange({ WaitMillis: next })} /></div>}
  </>
}

export function SessionChoices({ text, value, onChange }: { text: Names["text"]; value: boolean; onChange: (value: boolean) => void }) {
  return <Choices label={text("session")} value={value ? "on" : "off"} onChange={(next) => onChange(next === "on")}
    options={[{ value: "on", label: text("session_on") }, { value: "off", label: text("session_off") }]} />
}
