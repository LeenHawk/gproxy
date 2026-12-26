import { ChevronRight } from "lucide-react"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument, Provider } from "@/api/types"
import { Button, SelectField, TextField } from "@/ui/controls"
import { Dialog } from "@/ui/dialog"
import { Form, Picks } from "./fields"
import { rewriteEdit } from "./model"
import { dedicated, modelTaken, PRESETS, suggested, type Picked, type Preset, type Section } from "./presets"
import { RewriteLine, useClauseText } from "./rewrites"
import { useText, type Say } from "./text"

interface Props {
  document: ConfigDocument
  /** Those that will use the rewrites. Their own presets come first. */
  providers: Provider[]
  onPick: (picked: Picked) => void
  onClose: () => void
}

const SECTIONS: Section[] = ["clients", "general", "claude", "gemini", "openai", "openrouter", "vercel"]
const FORMATS = { claude: "Claude", gemini: "Gemini", openai: "OpenAI", openrouter: "OpenRouter", vercel: "Vercel AI Gateway" }

const nameOf = ({ name }: Preset, say: Say) => (typeof name === "string" ? name : say(`preset_${name.general}`))

export function PresetPicker(props: Props) {
  const [preset, setPreset] = useState<Preset | null>(null)
  return preset
    ? <PresetForm key={preset.id} {...props} preset={preset} onBack={() => setPreset(null)} />
    : <PresetList providers={props.providers} onPick={setPreset} onClose={props.onClose} />
}

function PresetList({ providers, onPick, onClose }: Pick<Props, "providers" | "onClose"> & { onPick: (preset: Preset) => void }) {
  const { t } = useTranslation()
  const { say } = useText()
  const own = PRESETS.filter((preset) => providers.some((provider) => dedicated(preset, provider)))
  const sections = SECTIONS.map((section) => ({ title: section === "clients" || section === "general" ? say(`presets_${section}`) : FORMATS[section], presets: PRESETS.filter((preset) => preset.section === section && !own.includes(preset)) }))
  const shown = [
    ...(own.length ? [{ title: say("presets_own", { list: [...new Set(providers.map(({ name, id }) => name || id))].join(", ") }), presets: own }] : []),
    ...sections.filter(({ presets }) => presets.length > 0),
  ]
  return (
    <Dialog wide title={say("preset_add")} onClose={onClose} footer={<Button onClick={onClose}>{t("action.cancel")}</Button>}>
      <div className="grid gap-5">
        {shown.map(({ title, presets }) => (
          <section key={title}>
            <h3 className="border-b border-border pb-1 [overflow-wrap:anywhere]">{title}</h3>
            <ul className="m-0 list-none p-0">
              {presets.map((preset) => (
                <li key={preset.id} className="border-b border-border last:border-b-0">
                  <button type="button" onClick={() => onPick(preset)}
                    className="flex min-h-(--control) w-full cursor-pointer items-center gap-2 border-0 bg-transparent p-0 text-start text-foreground hover:underline">
                    <span className="min-w-0 flex-1">{nameOf(preset, say)}</span>
                    <ChevronRight size={16} aria-hidden className="shrink-0 text-muted-foreground" />
                  </button>
                </li>
              ))}
            </ul>
          </section>
        ))}
      </div>
    </Dialog>
  )
}

function PresetForm({ document, providers, preset, onPick, onBack, onClose }: Props & { preset: Preset; onBack: () => void }) {
  const { say } = useText()
  const clauseText = useClauseText()
  const { choices, many, suffix } = preset
  const [choice, setChoice] = useState<string[]>(choices && !many ? [choices[0]!] : [])
  const [model, setModel] = useState("")
  const [alias, setAlias] = useState<string | null>(null)
  const provider = choices && providers.length === 1 ? providers[0] : undefined
  const missing = !!choices && !choice.length
  const title = nameOf(preset, say)
  const name = choices ? `${title}: ${choice.join(", ")}` : title
  const groups = missing ? [] : preset.groups(choice).map((group) => ({ name, ...group }))
  const conditions = new Set(groups.flatMap(({ rewrites }) => rewrites.map((rule) => rewriteEdit(rule).when)))
  const shared = conditions.size === 1 ? [...conditions][0] : undefined
  const added = alias?.trim() ?? ""
  const taken = alias !== null && modelTaken(document, added)
  const save = () => onPick({
    name, groups,
    ...(provider && model && { model: alias === null ? { name: model, provider: provider.id } : { name: added, like: model, provider: provider.id } }),
  })
  return (
    <Form title={title} action={say("add")} onClose={onClose} onSave={save} back={onBack} problem={missing ? say("choose_one") : undefined}>
      {choices && (many
        ? <Picks label={say("value")} value={choice} options={choices.map((value) => ({ value, label: value }))} onChange={setChoice} free={say("preset_other")} />
        : <SelectField label={say("value")} value={choice[0] ?? ""} options={choices.map((value) => ({ value, label: value }))} onChange={(value) => setChoice([value])} />)}
      {provider && <SelectField label={say("preset_model")} value={model}
        options={[{ value: "", label: say("preset_every_model") }, ...Object.keys(provider.models).map((value) => ({ value, label: value }))]}
        onChange={(next) => {
          setModel(next)
          if (!next) setAlias(null)
        }} />}
      {provider && model && <SelectField label={say("preset_reach")} value={alias === null ? "same" : "new"}
        options={[{ value: "same", label: say("preset_reach_same", { model }) }, { value: "new", label: say("preset_reach_new") }]}
        onChange={(next) => setAlias(next === "new" ? suggested({ ...preset, suffix }, model, choice) : null)} />}
      {alias !== null && <TextField code required label={say("preset_alias")} hint={say("preset_alias_hint", { model })} value={alias} error={taken ? say("id_taken") : undefined} onChange={setAlias} />}
      {groups.length > 0 && <div className="grid gap-3">
        <div>
          <h3>{say("preset_content")}</h3>
          {shared && <p className="text-[13px] text-muted-foreground [overflow-wrap:anywhere]">{say("if")} {clauseText(shared)}</p>}
        </div>
        {groups.map((group) => (
          <section key={group.name}>
            {groups.length > 1 && <h4 className="m-0 text-[13px] font-medium">{group.name}</h4>}
            <ul className="policy-rows" aria-label={group.name}>{group.rewrites.map((rule) => <li key={rule.name}><RewriteLine rule={rule} shared={shared} /></li>)}</ul>
          </section>
        ))}
      </div>}
    </Form>
  )
}
