import { Suspense, use, type ReactNode } from "react"
import { useTranslation } from "react-i18next"
import type { ConfigDocument, Provider } from "@/api/types"
import { useDraft, type Edit } from "@/lib/draft"
import { Loaded, Loading } from "@/ui/states"
import { AllLimits } from "./limits"
import { UserGroupList } from "./groups"
import { OwnRules, PlatformRules, UserRules } from "./organization"
import { Management, Permissions } from "./permissions"
import { McpAccess, type McpAccessProps } from "./mcp"
import { Prices } from "./prices"
import { ProviderAccounts, ProviderRules } from "./provider"
import { Rewrites } from "./rewrites"
import { ProviderSets, RuleSets } from "./rule-sets"
import { loadTexts, TextContext } from "./text"
import "./policies.css"

function Texts({ children }: { children: ReactNode }) {
  const { i18n } = useTranslation()
  return <Suspense fallback={<Loading rows={8} />}><Translated language={i18n.language}>{children}</Translated></Suspense>
}

function Translated({ language, children }: { language: string; children: ReactNode }) {
  return <TextContext value={use(loadTexts(language))}>{children}</TextContext>
}

/** Forms for who may call what, and at which price. */
export function PolicySections({ pricing, ...props }: { document: ConfigDocument; edit: Edit; pricing: boolean }) {
  return (
    <Texts>
      <div className="policies">
        {pricing ? <Prices {...props} /> : <>
          <Permissions {...props} />
          <Management {...props} />
        </>}
      </div>
    </Texts>
  )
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

/** Rates, budgets and concurrency for every caller and provider. */
export function LimitSettings() {
  const { config, document, edit, readOnly } = useDraft()
  if (!document) return <Loaded result={config} permission="view_configuration" rows={8}>{() => null}</Loaded>
  return (
    <Texts>
      <fieldset className="plain policies" disabled={readOnly}><AllLimits document={document} edit={edit} /></fieldset>
    </Texts>
  )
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
    <Texts>
      <div className="policies grid grid-cols-[minmax(0,1fr)] gap-10">
        <RuleSets document={document} edit={edit} readOnly={readOnly} />
        <fieldset className="plain" disabled={readOnly}><Rewrites document={document} edit={edit} /></fieldset>
      </div>
    </Texts>
  )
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

/** Who may use one MCP server and which of its tools. */
export function McpServerAccess(props: McpAccessProps) {
  return <Texts><div className="policies grid gap-10"><McpAccess {...props} /></div></Texts>
}
