import { Pencil, Plus } from "lucide-react"
import { useState } from "react"
import type { NetworkBinding, NetworkSettings as NetworkConfig } from "@/api/types"
import { useFormat } from "@/lib/format"
import { Field, IconButton } from "@/ui/controls"
import { SearchableSelect } from "@/ui/searchable-select"
import { describeProfile, entriesOf, inherited, RESERVED, sortedNames, type Axis } from "./model"
import { ProfileDialog } from "./profile-dialog"
import { ProxyDialog } from "./proxy-dialog"
import { useSay } from "./text"

interface Props {
  axis: Axis
  network: NetworkConfig
  binding: NetworkBinding | undefined
  /** The levels it inherits from, nearest first. None for the system defaults. */
  above?: NetworkBinding[]
  onChange: (value: string | undefined) => void
  /** For the hidden label in a table-like row. */
  labelClass?: string
  publishedOnly?: boolean
}

/** Selects an entry, or adds or edits one in place. */
export function BindingField({ axis, network, binding, above, onChange, labelClass, publishedOnly }: Props) {
  const say = useSay()
  const format = useFormat()
  const [dialog, setDialog] = useState<{ name?: string } | null>(null)
  const entries = entriesOf(network, axis)
  const value = binding?.[axis]
  const effective = value ?? inherited(axis, above ?? [])
  const reserved: readonly string[] = RESERVED[axis]
  const known = (name: string) => Object.hasOwn(entries, name)
  const missing = value !== undefined && !reserved.includes(value) && !known(value)
  const label = (name: string | undefined) => {
    switch (name) {
      case undefined: return say("channel_default")
      case "direct": case "system": return axis === "proxy" ? say(name) : name
      case "channel": return axis === "profile" ? say("channel_default") : name
      default: return name
    }
  }
  const options = [
    { value: "", label: above ? say("inherit", { value: label(inherited(axis, above)) }) : say("channel_default") },
    // Without a level above, both would say the same.
    ...reserved.filter((name) => above || name !== "channel" || value === name).map((name) => ({ value: name, label: label(name) })),
    ...sortedNames(entries).map((name) => ({ value: name, label: name })),
    ...(missing ? [{ value, label: say("missing", { name: value }) }] : []),
  ]
  const detail = effective === undefined || !known(effective) ? undefined
    : axis === "proxy" ? network.proxies[effective]?.address : describeProfile(network.profiles[effective]!, say, format)
  const Editor = axis === "proxy" ? ProxyDialog : ProfileDialog
  return (
    <div className="min-w-0">
      <div className={labelClass}>
        <Field label={say(axis)} hint={detail} error={missing ? say("missing_hint") : undefined}>
          {(field) => (
            <div className="with-action">
              <SearchableSelect {...field} label={say(axis)} value={value ?? ""} options={options} onChange={(next) => onChange(next || undefined)} />
              {!publishedOnly && value !== undefined && known(value) && <IconButton icon={Pencil} label={say("edit_named", { name: value })} onClick={() => setDialog({ name: value })} />}
              {!publishedOnly && <IconButton icon={Plus} label={say(axis === "proxy" ? "add_proxy" : "add_profile")} onClick={() => setDialog({})} />}
            </div>
          )}
        </Field>
      </div>
      {dialog && <Editor name={dialog.name} onClose={() => setDialog(null)} onSaved={dialog.name === undefined ? onChange : undefined} />}
    </div>
  )
}
