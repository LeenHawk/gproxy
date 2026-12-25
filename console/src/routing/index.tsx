import { Suspense, use, useState, type ReactNode } from "react"
import { useQuery } from "@tanstack/react-query"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import { useChannels } from "@/api/queries"
import type { Provider } from "@/api/types"
import { upstreamModels } from "@/lib/model-routes"
import { editProvider, useDraft } from "@/lib/draft"
import { NO_EDITS, savePatch, useProfiles } from "@/lib/profiles"
import { ErrorState, ErrorText, Loading } from "@/ui/states"
import { withRoutes } from "./model"
import { Operations } from "./operations"
import { loadTexts, TextContext } from "./text"
import { Unused } from "./unused"
import { Upstream } from "./upstream"

export interface ProviderRoutingProps {
  provider: Provider
  change: (patch: Partial<Provider>) => void
}

/** What the upstream of a provider accepts, and what happens to every other request. */
export function ProviderRouting(props: ProviderRoutingProps) {
  const { i18n } = useTranslation()
  return <Suspense fallback={<Loading rows={8} />}><Texts language={i18n.language}><Routing {...props} /></Texts></Suspense>
}

function Texts({ language, children }: { language: string; children: ReactNode }) {
  return <TextContext value={use(loadTexts(language))}>{children}</TextContext>
}

/** The gateway compiles the routes of the draft. `model` is the native name, including a fallback model. */
function useRoutes(provider: Provider, model: string | null) {
  return useQuery({
    queryKey: ["routing", provider, model] as const,
    queryFn: ({ signal }) => call("POST /operator/routing", { body: { provider, model }, signal }),
    // Rows of the same view stay while a change is compiled.
    placeholderData: (previous, query) =>
      query?.queryKey[1].id === provider.id && query.queryKey[2] === model ? previous : undefined,
  })
}

function Routing({ provider, change }: ProviderRoutingProps) {
  const { edit, readOnly } = useDraft()
  const profiles = useProfiles()
  const channels = useChannels()
  const [product, setProduct] = useState("")
  const models = upstreamModels(provider).sort((a, b) => a.localeCompare(b))
  const model = models.includes(product) ? product : null
  const scoped = useRoutes(provider, model)
  const view = profiles.data?.find((item) => item.name === provider.profile)
  const channel = channels.data?.find((item) => item.id === provider.channel)
  const connection = view && channel && { view, channel }
  const update = (changes: Parameters<typeof withRoutes>[1], profile?: string) =>
    editProvider(edit, provider.id, (current) => withRoutes(profile ? { ...current, profile } : current, changes))
  const removeAll = () => update(Object.fromEntries(Object.keys(provider.operation_routes ?? {}).map((key) => [key, undefined])))
  const failed = scoped.error

  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-4">
      {connection && <Upstream provider={provider} {...connection} readOnly={readOnly} change={change} />}
      <ErrorText error={profiles.error ?? channels.error} />
      {scoped.data
        ? <>
            <ErrorText error={failed} />
            <Operations provider={provider} connection={connection} readOnly={readOnly} update={update} onReset={removeAll}
              rows={scoped.data} settling={scoped.isPlaceholderData}
              models={models} product={model ?? ""} onProduct={setProduct} />
            {!scoped.isPlaceholderData && <Unused provider={provider} view={view} rows={scoped.data} readOnly={readOnly}
              onRoute={(key) => update({ [key]: undefined })}
              onEndpoint={connection && (async (key) =>
                change({ profile: await savePatch(provider, connection.channel, connection.view, { ...NO_EDITS, endpoints: { [key]: undefined } }) }))} />}
          </>
        : failed
          ? <ErrorState error={failed} permission="manage_credentials" retry={() => void scoped.refetch()} />
          : <Loading rows={8} />}
    </div>
  )
}
