import { useId, useState, type FormEvent } from "react"
import { RotateCcw } from "lucide-react"
import { useTranslation } from "react-i18next"
import type { ChannelDescriptor, ProviderDto, ProviderWrite } from "@/generated/sdk"
import { MCP_CHANNEL } from "@/api/mcp"
import { SearchableSelect } from "@/components/searchable-select"
import { optionSource } from "@/api/options"
import { connectionProfiles } from "@/api/configuration"
import { ProxyControl, type ProxySettings } from "@/components/proxy-control"
import { DocsLink } from "@/components/docs-link"
import { ErrorNotice } from "@/components/state"
import { Button } from "@/components/ui/button"
import { Field, FieldGroup, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { ConfigControl } from "@/pages/providers/config-controls"
import { controlFor, setConfigValue, configPlaceholder, type ConfigObject } from "@/pages/providers/config-schema"

export type ProviderFormProps = {
  catalog: Array<ChannelDescriptor>
  provider?: ProviderDto
  onSubmit: (body: Partial<ProviderWrite>) => void
  pending?: boolean
  error?: unknown
  onCancel?: () => void
}

/** The anchor of a channel's section in the generated channel reference: its heading is the display name and the id. */
function channelAnchor(channel: ChannelDescriptor) {
  return `${channel.displayName} ${channel.id}`.toLowerCase().replace(/[^a-z0-9_/]+/g, "-").replace(/^-|-$/g, "")
}

export function ProviderForm({ catalog, provider, onSubmit, pending, error, onCancel }: ProviderFormProps) {
  const { t } = useTranslation()
  const id = useId()
  const [channel, setChannel] = useState(provider?.channel ?? catalog[0]?.id ?? "")
  const [name, setName] = useState(provider?.name ?? channel.toLowerCase().replaceAll("_", ""))
  const [displayName, setDisplayName] = useState(provider?.displayName ?? (provider ? "" : catalog[0]?.displayName ?? ""))
  const changeChannel = (next: string) => {
    setName(current => !current || current === channel.toLowerCase().replaceAll("_", "") ? next.toLowerCase().replaceAll("_", "") : current)
    setDisplayName(current => !current || current === catalog.find(item => item.id === channel)?.displayName ? catalog.find(item => item.id === next)?.displayName ?? "" : current)
    setChannel(next)
  }
  const [baseUrl, setBaseUrl] = useState(provider?.baseUrl ?? "")
  const [profile, setProfile] = useState(provider?.connectionProfileId ?? "__default")
  const [timeouts, setTimeouts] = useState({
    requestTimeoutMs: provider?.requestTimeoutMs == null ? "" : String(provider.requestTimeoutMs),
    streamIdleTimeoutMs: provider?.streamIdleTimeoutMs == null ? "" : String(provider.streamIdleTimeoutMs),
  })
  const [proxy, setProxy] = useState<ProxySettings>(provider?.proxy ?? null)
  const [configs, setConfigs] = useState<Record<string, ConfigObject>>({
    [channel]: (provider?.config ?? {}) as ConfigObject,
  })
  const [resets, setResets] = useState<Record<string, number>>({})
  const mcp = channel === MCP_CHANNEL
  const descriptor = catalog.find((item) => item.id === channel)
  const configKeys = descriptor?.configKeys ?? []
  const baseUrlKey = configKeys.find((field) => field.name === "base_url")
  const hiddenKeys = ["user_agent", "client_id", "client_secret", "oauth_client_id", "sso_client_id", "sso_client_secret", ...(["antigravity", "geminicli"].includes(channel) ? ["project_id"] : [])]
  const config = Object.fromEntries(Object.entries(configs[channel] ?? {}).filter(([key]) => !hiddenKeys.includes(key)))
  const fields = configKeys.filter((field) => field.name !== "base_url" && !hiddenKeys.includes(field.name))
  const change = (key: string, value: unknown) =>
    setConfigs((previous) => ({
      ...previous,
      [channel]: setConfigValue(previous[channel] ?? {}, key, value),
    }))
  const submit = (event: FormEvent) => {
    event.preventDefault()
    onSubmit({
      name: name.trim(),
      displayName: displayName.trim() || null,
      ...(provider ? {} : { channel }),
      baseUrl: baseUrl.trim() || null,
      connectionProfileId: profile === "__default" ? null : profile,
      requestTimeoutMs: timeouts.requestTimeoutMs.trim() === "" ? null : Number(timeouts.requestTimeoutMs),
      streamIdleTimeoutMs: timeouts.streamIdleTimeoutMs.trim() === "" ? null : Number(timeouts.streamIdleTimeoutMs),
      proxy,
      enabled: provider?.enabled ?? true,
      config,
    })
  }
  return (
    <form onSubmit={submit} className="flex min-w-0 flex-col gap-6">
      {error ? <ErrorNotice error={error} /> : null}
      <FieldGroup className="grid gap-5 sm:grid-cols-2">
        <Field>
          <FieldLabel htmlFor={`${id}-name`}>{t("providerForm.routeName")}</FieldLabel>
          <Input id={`${id}-name`} required value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <Field>
          <FieldLabel htmlFor={`${id}-display-name`}>{t("providerForm.displayName")}</FieldLabel>
          <Input id={`${id}-display-name`} value={displayName} placeholder={name} onChange={event => setDisplayName(event.target.value)} />
        </Field>
        <Field>
          <FieldLabel htmlFor={`${id}-channel`}>{t("fields.channel")}{descriptor && !mcp ? <DocsLink path={`reference/channel-catalog#${channelAnchor(descriptor)}`} /> : null}</FieldLabel>
          <SearchableSelect id={`${id}-channel`} label={t("fields.channel")} value={channel} onChange={changeChannel} disabled={Boolean(provider)} options={catalog.map(entry => ({ value: entry.id, label: entry.displayName }))} />
        </Field>
        <Field>
          <FieldLabel htmlFor={`${id}-url`}>{t("fields.baseUrl")}</FieldLabel>
          <Input
            id={`${id}-url`}
            type="url"
            required={baseUrlKey?.required}
            value={baseUrl}
            placeholder={configPlaceholder(baseUrlKey, configKeys, config, baseUrl) ?? (baseUrlKey?.required ? undefined : t("providerForm.dynamicAddress"))}
            onChange={(e) => setBaseUrl(e.target.value)}
          />
        </Field>
        <Field>
          <FieldLabel htmlFor={`${id}-profile`}>{t("providerForm.connection")}</FieldLabel>
          <SearchableSelect id={`${id}-profile`} label={t("providerForm.connection")} value={profile} onChange={setProfile} emptyValue="__default" emptyLabel={t("form.unset")} source={optionSource(connectionProfiles, row => ({ value: row.id, label: row.name }))} />
        </Field>
        <FieldGroup>{([
          ["requestTimeoutMs", t("setting.requestTimeoutMs")],
          ["streamIdleTimeoutMs", t("setting.streamIdleTimeoutMs")],
        ] as const).map(([key, label]) => (
          <Field key={key} data-disabled={pending}>
            <FieldLabel htmlFor={`${id}-${key}`}>{label}</FieldLabel>
            <Input id={`${id}-${key}`} type="number" min={1} max={4294967295} step={1}
              value={timeouts[key]} disabled={pending} placeholder={t("providerForm.inheritGlobalTimeout")}
              onChange={event => setTimeouts(previous => ({ ...previous, [key]: event.target.value }))} />
          </Field>
        ))}</FieldGroup>
        <Field data-field-span="full"><FieldLabel htmlFor={`${id}-proxy`}>{t("proxy.provider")}</FieldLabel><ProxyControl id={`${id}-proxy`} value={proxy} onChange={setProxy} scope={provider ? { scope: "provider", provider_id: provider.id } : { scope: "global", parent: true }} /></Field>
        {mcp ? null : <Field>
          <FieldLabel htmlFor={`${id}-auto-refresh-models`}>{t("providerForm.autoRefreshModels")}</FieldLabel>
          <Switch id={`${id}-auto-refresh-models`} checked={config.auto_refresh_models === true} onCheckedChange={value => change("auto_refresh_models", value)} />
        </Field>}
        {mcp || config.auto_refresh_models !== true ? null : <Field>
          <FieldLabel htmlFor={`${id}-auto-refresh-models-pattern`}>{t("form.optional", { label: t("providerForm.autoRefreshModelsPattern") })}<DocsLink path="guides/models" /></FieldLabel>
          <Input id={`${id}-auto-refresh-models-pattern`} className="font-mono" spellCheck={false}
            value={typeof config.auto_refresh_models_pattern === "string" ? config.auto_refresh_models_pattern : ""}
            placeholder="^(?!.*preview)claude-"
            onChange={event => change("auto_refresh_models_pattern", event.target.value || undefined)} />
        </Field>}
      </FieldGroup>
      <FieldGroup key={channel} className="grid gap-5 border-t pt-6 sm:grid-cols-2">
        {fields.map((field) => (
          <Field
            key={`${field.name}-${resets[field.name] ?? 0}`}
            className={
              ["list", "pairs", "dialects", "routing", "model-routing", "json"].includes(controlFor(field))
                ? "sm:col-span-2"
                : undefined
            }
          >
            <div className="flex items-center justify-between gap-2">
              <FieldLabel htmlFor={`${id}-${field.name}`}>{t(`providerConfig.${field.name}`)}</FieldLabel>
              {!field.required && config[field.name] !== undefined ? (
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  aria-label={t("providerForm.reset", { name: t(`providerConfig.${field.name}`) })}
                  title={t("providerForm.default")}
                  onClick={() => {
                    change(field.name, undefined)
                    setResets((previous) => ({ ...previous, [field.name]: (previous[field.name] ?? 0) + 1 }))
                  }}
                >
                  <RotateCcw />
                </Button>
              ) : null}
            </div>
            <ConfigControl
              id={`${id}-${field.name}`}
              field={field}
              placeholder={configPlaceholder(field, configKeys, config, baseUrl)}
              value={config[field.name]}
              onChange={(value) => change(field.name, value)}
            />
          </Field>
        ))}
      </FieldGroup>
      <div className="sticky bottom-0 flex justify-end gap-2 border-t bg-background py-3">
        {onCancel ? (
          <Button type="button" variant="outline" onClick={onCancel}>
            {t("actions.cancel")}
          </Button>
        ) : null}
        <Button type="submit" disabled={pending}>
          {provider ? t("actions.save") : t("actions.create")}
        </Button>
      </div>
    </form>
  )
}

export function ProviderDialog({
  open,
  onOpenChange,
  ...props
}: ProviderFormProps & { open: boolean; onOpenChange: (open: boolean) => void }) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-3xl" closeLabel={t("actions.close")} aria-describedby={undefined}>
        <DialogHeader>
          <DialogTitle>{props.provider ? t("edit.providers") : t("create.providers")}</DialogTitle>
        </DialogHeader>
        <div className="min-h-0 overflow-y-auto px-4">
          {open ? <ProviderForm {...props} onCancel={() => onOpenChange(false)} /> : null}
        </div>
      </DialogContent>
    </Dialog>
  )
}
