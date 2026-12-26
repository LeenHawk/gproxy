import { Pencil, Plus } from "lucide-react"
import { useState } from "react"
import type { NetworkSettings } from "@/api/types"
import { useFormat } from "@/lib/format"
import { Field, IconButton } from "@/ui/controls"
import { SearchableSelect } from "@/ui/searchable-select"
import { effectiveProxy, useExits } from "./exit"
import { CHANNEL, describeProfile, sortedNames } from "./model"
import { ProfileDialog } from "./profile-dialog"
import { useSay } from "./text"

interface Props {
  network: NetworkSettings
  value?: string
  inherited?: string
  label?: string
  publishedOnly?: boolean
  onChange: (profile?: string) => void
}

/** A credential inherits the whole client, including its proxy. */
export function BindingField({ network, value, inherited, label, publishedOnly, onChange }: Props) {
  const say = useSay()
  const format = useFormat()
  const [editor, setEditor] = useState<{ name?: string } | null>(null)
  const { profiles } = network
  const current = value || inherited
  const name = current || CHANNEL
  const profile = Object.hasOwn(profiles, name) ? profiles[name] : undefined
  const missing = name !== CHANNEL && !profile
  const channel = say("default_client")
  const options = [
    { value: "", label: say("inherit", { value: inherited && inherited !== CHANNEL ? inherited : channel }) },
    ...(value === CHANNEL || (inherited && inherited !== CHANNEL) ? [{ value: CHANNEL, label: channel }] : []),
    ...sortedNames(profiles).map(name => ({ value: name, label: name })),
  ]
  const exits = useExits(effectiveProxy(network, current))
  const title = label ?? say("profile")
  return <div className="stack">
    <Field label={title} hint={profile && describeProfile(profile, say, format)} error={missing ? say("missing_hint") : undefined}>
      {field => <div className="with-action">
        <SearchableSelect {...field} label={title} value={value ?? ""} options={options} onChange={next => onChange(next || undefined)} />
        {!missing && exits.button}
        {!publishedOnly && value && !missing && <IconButton icon={Pencil} label={say("edit_named", { name: value === CHANNEL ? channel : value })} onClick={() => setEditor({ name: value })} />}
        {!publishedOnly && <IconButton icon={Plus} label={say("add_profile")} onClick={() => setEditor({})} />}
        {editor && <ProfileDialog name={editor.name} onClose={() => setEditor(null)} onSaved={editor.name ? undefined : onChange} />}
      </div>}
    </Field>
    {exits.result}
  </div>
}
