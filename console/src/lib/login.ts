import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import type { Channel, LoginProgress, LoginRequest, LoginStarted } from "@/api/types"
import { useLabel } from "./label"
import { refreshCredentials } from "./profiles"

export interface Target {
  profile: string
  credential: string
}

export type Login = LoginStarted & { target: Target }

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

export async function startLogin(target: Target, flow: string, version: number | null): Promise<Login> {
  const [mode, variant] = flow.split("/", 2)
  const started = await call("POST /operator/profiles/{name}/credentials/{id}/login", {
    path: accountPath(target),
    body: { flow: { mode, ...(variant ? { variant } : {}) } as LoginRequest, expected_version: version },
  })
  return { ...started, target }
}

export async function finishLogin(target: Target, session: string, callback_url?: string): Promise<LoginProgress> {
  const progress = await call("POST /operator/profiles/{name}/credentials/{id}/finish", {
    path: accountPath(target), body: { session, ...(callback_url ? { callback_url } : {}) },
  })
  if (progress.status === "ready") refreshCredentials()
  return progress
}
