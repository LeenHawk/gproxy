import { Check, ChevronsUpDown, Plus, Search } from "lucide-react"
import { Popover } from "radix-ui"
import { useEffect, useId, useRef, useState, type AriaAttributes, type KeyboardEvent, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { cn } from "@/lib/utils"

export interface Option {
  value: string
  label: string
  icon?: ReactNode
}

type Selection =
  | { multiple?: false; value: string; onChange: (value: string) => void }
  | { multiple: true; value: string[]; onChange: (value: string[]) => void; free?: string; fromFree?: (text: string) => string }

type Props = Selection & Pick<AriaAttributes, "aria-describedby" | "aria-invalid"> & {
  id: string
  label: string
  disabled?: boolean
  /** What nothing chosen means. */
  empty?: string
  options: Option[]
}

/** Search and selection live separately so narrowing the list never drops a pick. */
export function SearchableSelect(props: Props) {
  const { t } = useTranslation()
  const { id, label, options, disabled, empty } = props
  const trigger = useRef<HTMLButtonElement>(null)
  const [container, setContainer] = useState<HTMLElement | null>(null)
  const labels = new Map(options.map(item => [item.value, item]))
  const picked = props.multiple ? props.value : [props.value]
  const summary = picked.map(value => labels.get(value)?.label ?? value).join(", ")
  const close = () => setContainer(null)

  return (
    <Popover.Root open={!!container} onOpenChange={open => {
      // Portalling outside a native modal would make the search field inert.
      setContainer(open ? trigger.current?.closest("dialog") ?? document.body : null)
    }}>
      <Popover.Trigger asChild>
        <Button ref={trigger} id={id} type="button" variant="outline" disabled={disabled}
          aria-describedby={props["aria-describedby"]} aria-invalid={props["aria-invalid"]}
          aria-label={`${label} · ${summary || t("picker.choose")}`} title={summary}
          className="w-full min-w-0 justify-start border-input px-3 text-start font-normal">
          {!props.multiple && labels.get(props.value)?.icon}
          <span className={cn("flex-1 truncate", !summary && "text-muted-foreground")}>{summary || empty || t("picker.choose")}</span>
          {props.multiple && picked.length > 1 && <span className="text-muted-foreground tabular-nums">{picked.length}</span>}
          <ChevronsUpDown aria-hidden className="text-muted-foreground" />
        </Button>
      </Popover.Trigger>
      {container && <Popover.Portal container={container}>
        <Popover.Content align="start" sideOffset={5} collisionPadding={10} aria-label={label}
          data-slot="picker" className="z-50 flex max-h-[min(23rem,var(--radix-popover-content-available-height))] w-[max(16rem,var(--radix-popover-trigger-width))] max-w-[calc(100vw-20px)] flex-col overflow-hidden rounded-lg border border-border bg-popover text-popover-foreground shadow-lg">
          <OptionList {...props} close={close} />
        </Popover.Content>
      </Popover.Portal>}
    </Popover.Root>
  )
}

/** The list alone, for a popover that holds more than the list. */
export function OptionList(props: Selection & Pick<Props, "label" | "options"> & { close: () => void }) {
  const { t } = useTranslation()
  const list = useId()
  const input = useRef<HTMLInputElement>(null)
  const [query, setQuery] = useState("")
  const [onlySelected, setOnlySelected] = useState(false)
  const [cursor, setCursor] = useState<string | undefined>(props.multiple ? undefined : props.value)
  const selected = new Set(props.multiple ? props.value : [props.value])
  const all = new Map(props.options.map(item => [item.value, item]))
  // Rules can refer to an ID that has since disappeared from the catalogue.
  if (props.multiple) {
    for (const value of selected) if (!all.has(value)) all.set(value, { value, label: value })
  }
  const text = query.trim()
  const needle = text.toLowerCase()
  const items = onlySelected ? [...selected].map(value => all.get(value)!) : [...all.values()]
  const results = items.filter(item => !needle || `${item.label}\n${item.value}`.toLowerCase().includes(needle))
  const free = props.multiple && props.free
  const custom = free && text ? props.fromFree?.(text) ?? text : undefined
  if (!onlySelected && custom && !all.has(custom)) results.push({ value: custom, label: text, icon: <Plus size={16} aria-hidden /> })
  const index = Math.max(0, results.findIndex(item => item.value === cursor))
  const active = results[index] && `${list}-${index}`

  useEffect(() => {
    if (active) document.getElementById(active)?.scrollIntoView({ block: "nearest" })
  }, [active, query, onlySelected])

  const choose = (value: string) => {
    if (!props.multiple) {
      if (props.value !== value) props.onChange(value)
      props.close()
      return
    }
    props.onChange(selected.has(value) ? props.value.filter(item => item !== value) : [...props.value, value])
    if (selected.size === 1 && selected.has(value)) setOnlySelected(false)
    if (value === custom) setQuery("")
    setCursor(value)
    input.current?.focus({ preventScroll: true })
  }
  const keyDown = (event: KeyboardEvent) => {
    if (event.nativeEvent.isComposing) return
    if (event.key === "Enter") {
      event.preventDefault()
      if (results[index]) choose(results[index].value)
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault()
      if (!results.length) return
      const next = index + (event.key === "ArrowDown" ? 1 : -1)
      setCursor(results[(next + results.length) % results.length]?.value)
    }
  }
  return <>
    <div className="relative shrink-0 border-b border-border">
      <Search size={16} aria-hidden className="absolute top-1/2 left-3 -translate-y-1/2 text-muted-foreground" />
      <Input ref={input} role="combobox" aria-label={props.label} aria-expanded aria-controls={list} aria-activedescendant={active}
        aria-autocomplete="list" autoComplete="off" autoCapitalize="none" spellCheck={false}
        className="h-11 rounded-none border-0 pl-9 shadow-none focus-visible:ring-0"
        placeholder={free || t("picker.search")} value={query} onKeyDown={keyDown}
        onChange={event => { setQuery(event.target.value); setCursor(undefined) }} />
    </div>
    <div role="listbox" id={list} aria-label={props.label} aria-multiselectable={props.multiple || undefined}
      className="min-h-0 overflow-y-auto overscroll-contain p-1">
      {results.map(({ value, label, icon }, i) => (
        <div key={value} role="option" id={`${list}-${i}`} aria-selected={selected.has(value)}
          data-highlighted={index === i || undefined}
          onMouseDown={event => event.preventDefault()} onClick={() => choose(value)}
          className={cn("flex min-h-(--control) cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-sm hover:bg-accent",
            index === i && "bg-accent")}>
          {icon}
          <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{label}</span>
          {selected.has(value) && <Check size={16} aria-hidden className="shrink-0" />}
        </div>
      ))}
    </div>
    {!results.length && <p role="status" className="px-3 py-4 text-center text-sm text-muted-foreground">{t("picker.empty")}</p>}
    {props.multiple && <div className="flex shrink-0 flex-wrap items-center border-t border-border p-1 [&_button]:px-2">
      <Button type="button" variant="ghost" disabled={!selected.size} aria-pressed={onlySelected}
        onClick={() => {
          setOnlySelected(!onlySelected)
          setQuery("")
          setCursor(undefined)
          input.current?.focus()
        }}>{t("picker.selected")} · {selected.size}</Button>
      <Button type="button" variant="ghost" className="ml-auto text-muted-foreground" disabled={!selected.size} onClick={() => {
        props.onChange([])
        setOnlySelected(false)
        input.current?.focus()
      }}>{t("picker.clear")}</Button>
      <Button type="button" variant="ghost" onClick={props.close}>{t("picker.done")}</Button>
    </div>}
  </>
}
