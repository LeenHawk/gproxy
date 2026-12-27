import { Check, ChevronDown, Copy, MoreHorizontal, Plus, type LucideIcon } from "lucide-react"
import { Button as UiButton } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { Field as UiField, FieldLabel } from "@/components/ui/field"
import { Label } from "@/components/ui/label"
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu"
import { cn } from "@/lib/utils"
import { Fragment, useEffect, useId, useRef, useState, type ComponentProps, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { SearchableSelect, type Option } from "./searchable-select"
import { announce, toast } from "./toast"

type Variant = "primary" | "outline" | "quiet" | "danger"

const variants = { primary: "default", outline: "outline", quiet: "ghost", danger: "destructive" } as const

interface ButtonProps extends ComponentProps<"button"> {
  variant?: Variant
  busy?: boolean
}

/** A busy button keeps the keyboard focus, which `disabled` would drop. */
export function Button({ variant = "outline", busy, onClick, className = "", children, ...props }: ButtonProps) {
  return (
    <UiButton
      type="button"
      {...props}
      variant={variants[variant]}
      className={cn("button", variant, className)}
      aria-disabled={busy || undefined}
      aria-busy={busy || undefined}
      onClick={busy ? (event) => event.preventDefault() : onClick}
    >
      {children}
    </UiButton>
  )
}

export function Link({ to, className = "link", ...props }: { to: string } & Omit<ComponentProps<"a">, "href">) {
  return <a {...props} className={className} href={`#${to}`} />
}

export function IconButton({ icon: Icon, label, ...props }: { icon: LucideIcon; label: string } & ComponentProps<"button">) {
  return (
    <UiButton type="button" className="icon-button" variant="ghost" size="icon" aria-label={label} title={label} {...props}>
      <Icon aria-hidden />
    </UiButton>
  )
}

export function CopyButton({ value, label }: { value: string; label?: string }) {
  const { t } = useTranslation()
  const [copied, setCopied] = useState(false)
  useEffect(() => {
    if (!copied) return
    const timer = setTimeout(() => setCopied(false), 2000)
    return () => clearTimeout(timer)
  }, [copied])
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value)
      setCopied(true)
      announce(t("copy.done"))
    } catch {
      // Plain HTTP beyond loopback has no clipboard access.
      toast(t("copy.failed"), "fault")
    }
  }
  const Icon = copied ? Check : Copy
  return label
    ? <Button onClick={copy}><Icon data-icon="inline-start" aria-hidden />{copied ? t("copy.done") : label}</Button>
    : <IconButton icon={Icon} label={copied ? t("copy.done") : t("copy.action")} onClick={copy} />
}

export interface MenuItem {
  icon?: LucideIcon
  label: string
  onSelect: () => void
  danger?: boolean
  disabled?: boolean
  /** Starts a new part of the menu. */
  apart?: boolean
}

/** The choice runs once the menu is closed, so a dialog it opens can return the focus to the trigger. */
export function Menu({ label, items, named = false, adds, defaultOpen }: {
  label: string
  items: MenuItem[]
  named?: boolean
  /** A small "+" button named by this text. */
  adds?: string
  defaultOpen?: boolean
}) {
  const trigger = useRef<HTMLButtonElement>(null)
  const chosen = useRef<(() => void) | null>(null)
  const run = (event: Event) => {
    const action = chosen.current
    if (!action) return
    event.preventDefault()
    chosen.current = null
    trigger.current?.focus()
    action()
  }
  return (
    <DropdownMenu modal={false} defaultOpen={defaultOpen}>
      <DropdownMenuTrigger asChild>
        {adds ? <button type="button" ref={trigger} aria-label={label} className="chip-add"><Plus size={14} aria-hidden />{adds}</button> : <UiButton type="button" ref={trigger} variant={named ? "outline" : "ghost"} size={named ? "default" : "icon"}
          aria-label={label} title={label} className={named ? undefined : "icon-button"}>
          {named ? <>{label}<ChevronDown data-icon="inline-end" aria-hidden /></> : <MoreHorizontal aria-hidden />}
        </UiButton>}
      </DropdownMenuTrigger>
      <DropdownMenuContent align={adds ? "start" : "end"} sideOffset={4} collisionPadding={8} onCloseAutoFocus={run}>
        <DropdownMenuGroup>
          {items.map(({ label, onSelect, danger, disabled, apart, icon: Icon }) => (
            <Fragment key={label}>
            {apart && <DropdownMenuSeparator />}
            <DropdownMenuItem variant={danger ? "destructive" : "default"} disabled={disabled}
              onSelect={() => { chosen.current = onSelect }}>
              {Icon && <Icon aria-hidden />}{label}
            </DropdownMenuItem>
            </Fragment>
          ))}
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/** Actions with an icon are buttons, the others wait in a menu. A phone keeps a longer row in the menu. */
export function Actions({ label, items }: { label: string; items: MenuItem[] }) {
  const buttons = items.filter((item) => item.icon)
  const rest = items.filter((item) => !item.icon)
  const long = items.length > 3
  return (
    <div className="row-actions flex items-center justify-end">
      <span className={cn("flex items-center", long && "max-sm:hidden")}>
        {buttons.map(({ icon, label, onSelect, danger, disabled }) => (
          <IconButton key={label} icon={icon!} label={label} disabled={disabled} className={cn("icon-button", danger && "remove")} onClick={onSelect} />
        ))}
        {rest.length > 0 && <Menu label={label} items={rest} />}
      </span>
      {long && <span className="flex sm:hidden"><Menu label={label} items={items} /></span>}
    </div>
  )
}

interface FieldProps {
  label: string
  hint?: ReactNode
  error?: string
  children: (props: { id: string; "aria-describedby"?: string; "aria-invalid"?: boolean }) => ReactNode
}

export function Field({ label, hint, error, children }: FieldProps) {
  const id = useId()
  const described = [hint && `${id}-hint`, error && `${id}-error`].filter(Boolean).join(" ")
  return (
    <UiField className="field" data-invalid={error ? true : undefined}>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      {children({ id, "aria-describedby": described || undefined, "aria-invalid": error ? true : undefined })}
      {hint && <p id={`${id}-hint`} className="hint">{hint}</p>}
      {error && <p id={`${id}-error`} className="error">{error}</p>}
    </UiField>
  )
}

interface TextFieldProps extends Omit<ComponentProps<"input">, "onChange" | "value"> {
  label: string
  hint?: ReactNode
  error?: string
  value: string
  onChange: (value: string) => void
  /** Identifiers use the monospaced face and no spelling help. */
  code?: boolean
  suggestions?: string[]
}

export function TextField({ label, hint, error, value, onChange, code, suggestions, ...props }: TextFieldProps) {
  const list = useId()
  return (
    <Field label={label} hint={hint} error={error}>
      {(field) => (
        <>
          <Input
            {...(code ? { spellCheck: false, autoCapitalize: "none", autoCorrect: "off", autoComplete: "off" } : {})}
            {...props}
            {...field}
            className={code ? "code" : undefined}
            list={suggestions ? list : undefined}
            value={value}
            onChange={(event) => onChange(event.target.value)}
          />
          {suggestions && <datalist id={list}>{suggestions.map((item) => <option key={item} value={item} />)}</datalist>}
        </>
      )}
    </Field>
  )
}

/** An empty input means "not set". */
export function NumberField({ value, onChange, ...props }: Omit<TextFieldProps, "value" | "onChange" | "type"> & {
  value: number | null
  onChange: (value: number | null) => void
}) {
  const change = (text: string) => {
    const number = Number(text)
    onChange(text === "" || !Number.isSafeInteger(number) ? null : number)
  }
  return <TextField type="number" inputMode="numeric" min={0} step={1} {...props} value={value?.toString() ?? ""} onChange={change} />
}

export type { Option }

export function SelectField({ label, hint, value, options, onChange, searchable = options.length > 7, ...props }: {
  searchable?: boolean
  label: string
  hint?: ReactNode
  value: string
  options: Option[]
  onChange: (value: string) => void
} & Omit<ComponentProps<"select">, "onChange" | "value">) {
  return (
    <Field label={label} hint={hint}>
      {(field) => searchable && !props.required
        ? <SearchableSelect {...field} label={label} value={value} options={options} onChange={onChange} disabled={props.disabled} />
        : <select {...props} {...field} value={value} onChange={(event) => onChange(event.target.value)}>
          {options.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
        </select>}
    </Field>
  )
}

export function Toggle({ label, hint, checked, onChange, disabled }: {
  label: string
  hint?: string
  checked: boolean
  onChange: (checked: boolean) => void
  disabled?: boolean
}) {
  const id = useId()
  return (
    <div className="toggle">
      <Switch
        id={id}
        checked={checked}
        disabled={disabled}
        aria-describedby={hint && `${id}-hint`}
        onCheckedChange={onChange}
      />
      <Label htmlFor={id}>{label}</Label>
      {hint && <p id={`${id}-hint`} className="hint">{hint}</p>}
    </div>
  )
}

/** One choice out of a few, all visible. */
export function Segments<T extends string>({ label, value, options, onChange }: {
  label: string
  value: T
  options: { value: T; label: string }[]
  onChange: (value: T) => void
}) {
  const name = useId()
  return (
    <fieldset className="segments">
      <legend className="visually-hidden">{label}</legend>
      {options.map((option) => (
        <label key={option.value}>
          <input type="radio" name={name} checked={option.value === value} onChange={() => onChange(option.value)} />
          <span>{option.label}</span>
        </label>
      ))}
    </fieldset>
  )
}
