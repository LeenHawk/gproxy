// Names the pages use for the generated admin API types. Declare nothing here
// that Rust declares: change the Rust type and run `pnpm generate:api`.
import {
  OutcomeValues, RoleValues,
  type ChannelInfo, type Channels, type LedgerState,
} from "./generated"

export * from "./generated"

export type Channel = ChannelInfo
export type ChannelCapability = keyof Channel["capabilities"]
export type ChannelId = keyof Channels
export type ChannelConfig<Id extends ChannelId> = Channels[Id]["config"]

/** Every capability, in the order of display. */
const capabilities: Record<ChannelCapability, true> = {
  refresh: true, quotaQuery: true, quotaReset: true, services: true, websocket: true, paidUsage: true,
}
export const CHANNEL_CAPABILITIES = Object.keys(capabilities) as ChannelCapability[]

export const ROLES = RoleValues
export const OUTCOMES = OutcomeValues

/** The states that `GET /operator/billing/pending` accepts. */
export type PendingState = Extract<LedgerState, "unknown" | "sent" | "open">
