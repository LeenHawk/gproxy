import { Suspense, use, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument, Provider } from "@/api/types"
import { useDraft, type Edit } from "@/lib/draft"
import { useParams } from "@/lib/router"
import { Segments } from "@/ui/controls"
import { Loaded, Loading } from "@/ui/states"
import { KeyRestrictions } from "./ceilings"
import { UserGroupList } from "./groups"
import { OwnRules, PlatformRules, UserRules } from "./organization"
import { Management } from "./permissions"
import { McpAccess, type McpAccessProps } from "./mcp"
import { ModelPriceForm } from "./model-price"
import { Prices } from "./prices"
import { ProviderAccounts, ProviderRules } from "./provider"
import { Rewrites } from "./rewrites"
import { ProviderSets, RuleSets } from "./rule-sets"
import { Callers, Upstreams } from "./subjects"
import { loadTexts, TextContext, useText } from "./text"
import { VariantForm } from "./variant-form"
import "./policies.css"

function Texts({ children }: { children: ReactNode }) {
  const { i18n } = useTranslation()
  return <Suspense fallback={<Loading rows={8} />}><Translated language={i18n.language}>{children}</Translated></Suspense>
}

function Translated({ language, children }: { language: string; children: ReactNode }) {
  return <TextContext value={use(loadTexts(language))}>{children}</TextContext>
}

/** Who may use and manage what, and how much. */
export function AccessSettings({ view }: { view: "callers" | "upstream" | "management" }) {
  const { config, document, edit, readOnly } = useDraft()
  if (!document) return <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
  const props = { document, edit }
  return (
    <Texts>
      <fieldset className="plain policies" disabled={readOnly}>
        {view === "callers" ? <Callers {...props} /> : view === "upstream" ? <Upstreams {...props} /> : <><Management {...props} /><KeyRestrictions {...props} /></>}
      </fieldset>
    </Texts>
  )
}

export function PriceSettings() {
  const { config, document, edit, readOnly } = useDraft()
  if (!document) return <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
  return <Texts><fieldset className="plain policies" disabled={readOnly}><Prices document={document} edit={edit} /></fieldset></Texts>
}

/** Limits and rights of one organization, set by the platform or by its own administrators. */
export function OrganizationRules({ id, own }: { id: string; own?: boolean }) {
  return <Texts>{own ? <OwnRules key={id} id={id} /> : <PlatformRules id={id} />}</Texts>
}

/** Limits and rights of one user. */
export function AccountRules({ id }: { id: string }) {
  return <Texts><UserRules id={id} /></Texts>
}

export function UserGroups() {
  const { config, document, edit, readOnly } = useDraft()
  if (!document) return <Loaded result={config} permission="view_configuration" rows={3}>{() => null}</Loaded>
  return <Texts><fieldset className="plain policies" disabled={readOnly}><UserGroupList document={document} edit={edit} /></fieldset></Texts>
}

/** The limits of one provider and its accounts. */
export function ProviderLimits({ provider }: { provider: Provider }) {
  const { config, document, edit, readOnly } = useDraft()
  if (!document) return <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
  const props = { document, edit, readOnly, provider }
  return (
    <Texts>
      <div className="policies @container grid max-w-5xl gap-10">
        <ProviderRules {...props} />
        <ProviderAccounts {...props} />
      </div>
    </Texts>
  )
}

/** Every rule set, the rewrites they are made of, and where rewrites apply without a set. */
export function RulesPage() {
  const { config, document, edit, readOnly } = useDraft()
  if (!document) return <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
  return (
    <Texts><div className="policies"><RuleViews document={document} edit={edit} readOnly={readOnly} /></div></Texts>
  )
}

function RuleViews(props: { document: ConfigDocument; edit: Edit; readOnly: boolean }) {
  const { say } = useText()
  const [params, update] = useParams()
  const view = params.get("view") === "all" ? "all" : "sets"
  const views = <Segments label={say("rewrites")} value={view} onChange={(next) => update({ view: next === "all" ? next : null })}
    options={[{ value: "sets", label: say("sets") }, { value: "all", label: say("rewrites_all") }]} />
  return view === "all" ? <Rewrites {...props} views={views} /> : <RuleSets {...props} views={views} />
}

/** The rule sets one provider uses, in order. */
export function ProviderRulesTab({ provider }: { provider: Provider }) {
  const { config, document, edit, readOnly } = useDraft()
  if (!document) return <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
  return (
    <Texts>
      <div className="policies"><ProviderSets key={provider.id} document={document} edit={edit} readOnly={readOnly} provider={provider} /></div>
    </Texts>
  )
}

export function ModelPrice({ provider, model, onClose }: { provider: Provider; model: string; onClose: () => void }) {
  const { document, edit } = useDraft()
  if (!document) return null
  return <Texts><ModelPriceForm document={document} edit={edit} provider={provider} model={model} onClose={onClose} /></Texts>
}

/** Adds a variant of a model, or changes one. */
export function ModelVariant({ provider, name, onClose }: { provider: Provider; name: string; onClose: () => void }) {
  const { document, edit } = useDraft()
  if (!document) return null
  return <Texts><VariantForm document={document} edit={edit} provider={provider} name={name} onClose={onClose} /></Texts>
}

/** Who may use one MCP server and which of its tools. */
export function McpServerAccess(props: McpAccessProps) {
  return <Texts><div className="policies grid gap-10"><McpAccess {...props} /></div></Texts>
}
