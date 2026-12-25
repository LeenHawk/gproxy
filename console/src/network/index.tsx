import { Suspense, use, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import type { NetworkBinding } from "@/api/types"
import { useDraft } from "@/lib/draft"
import { BindingField } from "./binding-field"
import { defined } from "./model"
import { Loading } from "@/ui/states"
import { ProviderConnection, type ProviderNetworkProps } from "./provider"
import { Settings } from "./settings"
import { loadTexts, TextContext } from "./text"

/** Proxies, client profiles and the defaults of every provider. */
export function NetworkSettings() {
  return <Localized><Settings /></Localized>
}

/** The proxy, client profile and limits of one provider and its credentials. */
export function ProviderNetwork(props: ProviderNetworkProps) {
  return <Localized><ProviderConnection {...props} /></Localized>
}

function Localized({ children }: { children: ReactNode }) {
  const { i18n } = useTranslation()
  return <Suspense fallback={<Loading rows={8} />}><Texts language={i18n.language}>{children}</Texts></Suspense>
}

function Texts({ language, children }: { language: string; children: ReactNode }) {
  return <TextContext value={use(loadTexts(language))}>{children}</TextContext>
}

/** Login and model discovery use the published catalogue before the first save. */
export function SetupNetwork({ value, onChange }: { value?: NetworkBinding; onChange: (value: NetworkBinding) => void }) {
  const { base } = useDraft()
  const network = base?.value.network
  if (!network) return null
  return (
    <Localized>
      <div className="form-grid">
        {(["proxy", "profile"] as const).map(axis => (
          <BindingField key={axis} publishedOnly axis={axis} network={network} binding={value} above={[network.defaults]}
            onChange={next => onChange(defined({ ...value, [axis]: next }))} />
        ))}
      </div>
    </Localized>
  )
}
