import { useTranslation } from "react-i18next"
import type { Execution, Provider } from "@/api/types"
import { editProvider, useDraft } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { NumberField } from "@/ui/controls"
import { FormSection } from "@/ui/provider-parts"
import { Quantity } from "@/ui/quantity"
import { Loaded } from "@/ui/states"
import { BindingField } from "./binding-field"
import { withBinding } from "./model"
import { useSay } from "./text"

export interface ProviderNetworkProps {
  provider: Provider
  change: (patch: Partial<Provider>) => void
}

type Timeouts = NonNullable<Provider["timeouts"]>

export function ProviderConnection({ provider, change }: ProviderNetworkProps) {
  const { config, document, edit, readOnly } = useDraft()
  const say = useSay()
  if (!document) return <Loaded result={config} permission="view_configuration" rows={6}>{() => null}</Loaded>
  const { network, execution } = document
  // A patch cannot remove `network` or `timeouts` once they are empty.
  const update = (next: (current: Provider) => Provider) => editProvider(edit, provider.id, next)
  return (
    <fieldset disabled={readOnly}>
      <FormSection title={say("connection")} className="border-t-0 pt-0">
        <BindingField network={network} value={provider.network?.profile} inherited={network.defaults.profile}
          onChange={value => update(current => withBinding(current, value))} />
      </FormSection>
      <FormSection title={say("limits")}>
        <Limits timeouts={provider.timeouts ?? {}} execution={execution} onChange={(timeouts) => {
          if (Object.keys(timeouts).length) change({ timeouts })
          else update(({ timeouts: _, ...rest }) => rest)
        }} />
      </FormSection>
      {provider.credentials.length > 0 && <FormSection title={say("credentials")}>
        <ul>
          {provider.credentials.map(credential => (
            <li key={credential.id} className="border-b border-border py-3 first:pt-0">
              <BindingField label={credential.id} network={network} value={credential.network?.profile}
                inherited={provider.network?.profile ?? network.defaults.profile}
                onChange={value => update(current => ({
                  ...current,
                  credentials: current.credentials.map(item => item.id === credential.id ? withBinding(item, value) : item),
                }))} />
            </li>
          ))}
        </ul>
      </FormSection>}
    </fieldset>
  )
}

/** They can only lower the limits of the system. */
function Limits({ timeouts, execution, onChange }: { timeouts: Timeouts; execution: Execution; onChange: (timeouts: Timeouts) => void }) {
  const { t } = useTranslation()
  const say = useSay()
  const format = useFormat()
  const field = (key: keyof Timeouts, shown: string) => {
    const value = timeouts[key]
    return {
      value: value ?? null,
      hint: say(value !== undefined && value > execution[key] ? "cap_over" : "cap", { value: shown }),
      onChange: (next: number | null) => {
        const { [key]: _, ...rest } = timeouts
        onChange(next ? { ...rest, [key]: next } : rest)
      },
    }
  }
  return (
    <div className="form-grid">
      <Quantity kind="time" initialUnit={1} optional label={t("settings.deadline_secs")} {...field("deadline_secs", format.duration(execution.deadline_secs * 1000))} />
      <Quantity kind="time" initialUnit={1} optional label={t("settings.stream_idle_secs")} {...field("stream_idle_secs", format.duration(execution.stream_idle_secs * 1000))} />
      <NumberField min={1} label={t("settings.attempts")} {...field("attempts", format.number(execution.attempts))} />
    </div>
  )
}
