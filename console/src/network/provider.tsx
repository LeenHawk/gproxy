import { useTranslation } from "react-i18next"
import type { Execution, NetworkBinding, Provider } from "@/api/types"
import { editProvider, useDraft } from "@/lib/draft"
import { useFormat } from "@/lib/format"
import { NumberField } from "@/ui/controls"
import { FormSection } from "@/ui/provider-parts"
import { Quantity } from "@/ui/quantity"
import { Loaded } from "@/ui/states"
import { BindingField } from "./binding-field"
import { withBinding, type Axis } from "./model"
import { useSay } from "./text"

export interface ProviderNetworkProps {
  provider: Provider
  change: (patch: Partial<Provider>) => void
}

type Timeouts = NonNullable<Provider["timeouts"]>
const AXES: Axis[] = ["proxy", "profile"]

export function ProviderConnection({ provider, change }: ProviderNetworkProps) {
  const { config, document, edit, readOnly } = useDraft()
  const say = useSay()
  if (!document) return <Loaded result={config} permission="view_configuration" rows={6}>{() => null}</Loaded>
  const { network, execution } = document
  // A patch cannot remove `network` or `timeouts` once they are empty.
  const update = (next: (current: Provider) => Provider) => editProvider(edit, provider.id, next)
  const above: NetworkBinding[] = [provider.network ?? {}, network.defaults]
  return (
    <fieldset disabled={readOnly}>
      <FormSection title={say("connection")} className="border-t-0 pt-0">
        <div className="grid gap-x-6 gap-y-4 @xl:grid-cols-2">
          {AXES.map((axis) => (
            <BindingField key={axis} axis={axis} network={network} binding={provider.network} above={[network.defaults]}
              onChange={(value) => update((current) => withBinding(current, axis, value))} />
          ))}
        </div>
      </FormSection>
      <FormSection title={say("limits")}>
        <Limits timeouts={provider.timeouts ?? {}} execution={execution} onChange={(timeouts) => {
          if (Object.keys(timeouts).length) change({ timeouts })
          else update(({ timeouts: _, ...rest }) => rest)
        }} />
      </FormSection>
      {provider.credentials.length > 0 && <FormSection title={say("credentials")}>
        <div aria-hidden className="hidden gap-x-4 border-b border-border pb-2 text-[13px] text-muted-foreground @4xl:grid @4xl:grid-cols-[minmax(0,2fr)_minmax(0,3fr)_minmax(0,3fr)]">
          <span>{say("credential")}</span><span>{say("proxy")}</span><span>{say("profile")}</span>
        </div>
        <ul>
          {provider.credentials.map((credential) => (
            <li key={credential.id} aria-label={credential.id}
              className="relative grid gap-x-4 gap-y-3 border-b border-border py-3 @lg:grid-cols-2 @4xl:grid-cols-[minmax(0,2fr)_minmax(0,3fr)_minmax(0,3fr)]">
              <span className="flex items-center font-medium [overflow-wrap:anywhere] @lg:col-span-full @4xl:col-span-1 @4xl:min-h-(--control)">{credential.id}</span>
              {AXES.map((axis) => (
                <BindingField key={axis} axis={axis} network={network} binding={credential.network} above={above} labelClass="@4xl:[&_label]:sr-only"
                  onChange={(value) => update((current) => ({
                    ...current,
                    credentials: current.credentials.map((item) => (item.id === credential.id ? withBinding(item, axis, value) : item)),
                  }))} />
              ))}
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
