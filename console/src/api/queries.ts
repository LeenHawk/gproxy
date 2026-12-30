import {
  QueryClient, useInfiniteQuery, useMutation, useQueries, useQuery, useQueryClient,
} from "@tanstack/react-query"
import { hosted } from "./transport"
import { useEffect } from "react"
import { ApiError, call, session } from "./client"
import { hasRoundedNumber } from "@/lib/document"
import { rebase } from "@/lib/draft"
import { createStore } from "@/lib/store"
import type {
  BillingReport, Direction, LedgerUnit, LogEntry, LogFilter, OwnRequest, OwnRequestFilter, PendingFilter, UsageFilter,
  UsageRecord,
} from "./types"

export const PAGE = 500
/** Pages of records loaded without asking. */
const EAGER_PAGES = 4

const transient = (error: Error) =>
  error instanceof ApiError && (error.kind === "network" || error.kind === "unavailable")

export const queryClient = new QueryClient({
  defaultOptions: {
    queries: { retry: (count, error) => count < 1 && transient(error), staleTime: 10_000 },
  },
})

interface Context {
  signal: AbortSignal
}

// Configuration

/** Whether the browser cannot hold every number of the current configuration. */
export const configRounded = createStore(false)

export const configQuery = {
  queryKey: ["config", "current"],
  queryFn: async () => {
    const stored = await call("GET /config", { inspect: (body) => configRounded.set(hasRoundedNumber(body)) })
    rebase(stored)
    return stored
  },
}

export const useConfig = () => useQuery({ ...configQuery, enabled: hosted || !!session.get()?.administrator })

export const useConfigStatus = () =>
  useQuery({ queryKey: ["config", "status"], queryFn: ({ signal }: Context) => call("GET /config/status", { signal }), refetchInterval: 15_000 })

export const useProviderList = (enabled: boolean) =>
  useQuery({ queryKey: ["providers"], queryFn: ({ signal }: Context) => call("GET /providers", { query: { limit: 200 }, signal }), enabled })

// Upstream accounts

export const useChannels = () =>
  useQuery({ queryKey: ["channels"], queryFn: ({ signal }: Context) => call("GET /operator/channels", { signal }), staleTime: Infinity })

export const useCredentials = () =>
  useQuery({ queryKey: ["credentials"], queryFn: ({ signal }: Context) => call("GET /operator/credentials", { signal }) })

export const useUpstreams = () =>
  useQuery({ queryKey: ["upstreams"], queryFn: ({ signal }: Context) => call("GET /operator/upstreams", { signal }), refetchInterval: 30_000 })

/** Those of the chosen account itself. */
export const useOwnCredentials = (organization: string | null) =>
  useQuery({ queryKey: ["credentials", "own", organization], queryFn: ({ signal }: Context) => call("GET /account/credentials", { organization, signal }) })

/** The providers that take credentials of the chosen account. */
export const useOpenProviders = (organization: string | null) =>
  useQuery({ queryKey: ["providers", "own", organization], queryFn: ({ signal }: Context) => call("GET /account/credentials/providers", { organization, signal }) })

// Accounts

export const useAccount = () =>
  useQuery({ queryKey: ["account"], queryFn: ({ signal }: Context) => call("GET /account", { signal }) })

export const useUsers = () =>
  useQuery({
    queryKey: ["users"],
    enabled: hosted || !!session.get()?.administrator,
    queryFn: ({ signal }: Context) => call("GET /operator/users", { signal }),
  })

/** What the signed-in user may use as the chosen account. */
export const useOwnAccess = (organization: string | null) =>
  useQuery({ queryKey: ["access", "own", organization], queryFn: ({ signal }: Context) => call("GET /account/access", { organization, signal }) })

/** The same for any user or organization. */
export const useAccess = (whose: { user_id?: string; organization_id?: string }) =>
  useQuery({ queryKey: ["access", whose], queryFn: ({ signal }: Context) => call("GET /operator/access", { query: whose, signal }) })

export const useKeys = (organization: string | null, allMembers: boolean) =>
  useInfiniteQuery({
    queryKey: ["keys", organization, allMembers],
    queryFn: ({ pageParam, signal }) =>
      call("GET /keys", { query: { all_members: allMembers, limit: 100, cursor: pageParam }, organization, signal }),
    initialPageParam: null as string | null,
    getNextPageParam: (page) => page.next_cursor,
  })

export const useOrganizations = () =>
  useInfiniteQuery({
    queryKey: ["organizations"],
    queryFn: ({ pageParam, signal }) => call("GET /organizations", { query: { limit: 100, cursor: pageParam }, signal }),
    initialPageParam: null as string | null,
    getNextPageParam: (page) => page.next_cursor,
  })

/** `organization` asks as an administrator of the organization instead of the platform. */
export const useMembers = (id: string, organization?: string) =>
  useQuery({ queryKey: ["members", id], queryFn: ({ signal }: Context) => call("GET /organizations/{id}/members", { path: { id }, organization, signal }) })

// Records. The gateway has no totals across users, so pages are read newest
// first and views state how far back they reach.

interface Cursor {
  before_ms: number
  before_id: string
}

function useRecords<T>(
  key: string,
  filter: object,
  read: (page: Partial<Cursor> & { limit: number }, signal: AbortSignal) => Promise<T[]>,
  cursor: (last: T) => Cursor,
  enabled: boolean,
) {
  const result = useInfiniteQuery({
    queryKey: [key, filter],
    queryFn: ({ pageParam, signal }) => read({ limit: PAGE, ...pageParam }, signal),
    initialPageParam: null as Cursor | null,
    getNextPageParam: (page: T[]) => {
      const last = page.at(-1)
      return page.length === PAGE && last ? cursor(last) : null
    },
    enabled,
    staleTime: Infinity,
    placeholderData: (previous) => previous,
  })
  const { data, hasNextPage, isFetching, isError, fetchNextPage } = result
  const pages = data?.pages.length ?? 0
  const eager = hasNextPage && pages < EAGER_PAGES
  useEffect(() => {
    if (eager && !isFetching && !isError) void fetchNextPage()
  }, [eager, isFetching, isError, fetchNextPage, pages])
  return result
}

export const useLogs = (filter: LogFilter, enabled = true) =>
  useRecords<LogEntry>("logs", filter,
    (page, signal) => call("GET /operator/logs", { query: { ...filter, ...page }, signal }),
    ({ record }) => ({ before_ms: record.started_at_ms, before_id: record.id }), enabled)

export const useOwnRequests = (organization: string | null, filter: OwnRequestFilter) =>
  useRecords<OwnRequest>("own-requests", { organization, ...filter },
    (page, signal) => call("GET /account/requests", { query: { ...filter, ...page }, organization, signal }),
    (request) => ({ before_ms: request.started_at_ms, before_id: request.id }), true)

export const useUsage = (filter: UsageFilter, enabled = true) =>
  useRecords<UsageRecord>("usage", filter,
    (page, signal) => call("GET /operator/usage", { query: { ...filter, ...page }, signal }),
    (record) => ({ before_ms: record.ended_at_ms, before_id: record.id }), enabled)

export const usePending = (filter: PendingFilter) =>
  useRecords<LedgerUnit>("pending", filter,
    (page, signal) => call("GET /operator/billing/pending", { query: { ...filter, ...page }, signal }),
    (unit) => ({ before_ms: unit.opened_at_ms, before_id: unit.id }), true)

const logDetail = (id: string) => ({
  queryKey: ["log", id],
  queryFn: ({ signal }: Context) => call("GET /operator/logs/{id}", { path: { id }, signal }),
})

export const useLog = (id: string) => useQuery(logDetail(id))
export const useLinkedLogs = (ids: string[]) => useQueries({ queries: ids.map(logDetail) })

export const useLogBody = (id: string, direction: Direction, turn: number, enabled: boolean) =>
  useQuery({
    queryKey: ["body", id, direction, turn],
    queryFn: ({ signal }: Context) =>
      call("GET /operator/logs/{id}/bodies/{direction}", { path: { id, direction }, query: { turn }, signal }),
    enabled,
    staleTime: Infinity,
  })

export const useBilling = (organization: string | null, body: BillingReport) =>
  useQuery({
    queryKey: ["billing", organization, body],
    queryFn: ({ signal }) => call("POST /billing/stats", { body, organization, signal }),
    placeholderData: (previous) => previous,
  })

// Changes

/** Run one request and refresh the named lists, also after a conflict. */
export function useAction<T = void, V = void>(run: (input: V) => Promise<T>, refresh: string[]) {
  const client = useQueryClient()
  return useMutation({
    mutationFn: run,
    onSettled: () => Promise.all(refresh.map((key) => client.invalidateQueries({ queryKey: [key] }))),
  })
}
