import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import type { Channel, LoginProgress, LoginRequest, LoginStarted } from "@/api/types"
import { useLabel } from "./label"
import { refreshCredentials } from "./profiles"

export interface Target {
  profile: string
  credential: string
}

export type Login = LoginStarted & {
  /** What the console calls the credential. */
  name: string
  finish: (callback_url?: string) => Promise<LoginProgress>
  restart: () => Promise<Login>
}

/** For the account endpoints, which all name both. */
export const accountPath = ({ profile, credential }: Target) => ({ name: profile, id: credential })

/** The sign-in flows of a channel. `value` is what `startLogin` takes. */
export function useFlows(channel: Channel | null): { value: string; label: string }[] {
  const { t } = useTranslation()
  const text = useLabel()
  if (channel?.loginVariants.length) {
    return channel.loginVariants.map((item) => ({ value: `${item.mode}/${item.id}`, label: text(`flow.${channel.id}_${item.id}`, item.label) }))
  }
  return (channel?.loginModes ?? []).filter((mode) => mode !== "api_key").map((mode) => ({ value: `${mode}/`, label: t(`loginMode.${mode}`) }))
}

function requested(flow: string): LoginRequest {
  const [mode, variant] = flow.split("/", 2)
  return { mode, ...(variant ? { variant } : {}) } as LoginRequest
}

export async function startLogin(target: Target, flow: string, version: number | null): Promise<Login> {
  const path = accountPath(target)
  const started = await call("POST /operator/profiles/{name}/credentials/{id}/login", { path, body: { flow: requested(flow), expected_version: version } })
  return {
    ...started,
    name: target.credential,
    restart: () => startLogin(target, flow, version),
    finish: async (callback_url) => {
      const progress = await call("POST /operator/profiles/{name}/credentials/{id}/finish", { path, body: { session: started.session, callback_url } })
      if (progress.status === "ready") refreshCredentials()
      return progress
    },
  }
}

/** Adds a credential to the chosen account once it is finished. */
export async function startOwnLogin(organization: string | null, provider: string, label: string, flow: string): Promise<Login> {
  const started = await call("POST /account/credentials/login", { organization, body: { provider, label, flow: requested(flow) } })
  return {
    ...started,
    name: label || provider,
    restart: () => startOwnLogin(organization, provider, label, flow),
    finish: async (callback_url) => {
      const progress = await call("POST /account/credentials/finish", { organization, body: { session: started.session, callback_url } })
      if (progress.status === "ready") refreshCredentials()
      return progress
    },
  }
}
