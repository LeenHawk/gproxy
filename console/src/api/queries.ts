import {
  QueryClient, useInfiniteQuery, useMutation, useQueries, useQuery, useQueryClient, type QueryKey,
} from "@tanstack/react-query"
import { useEffect } from "react"
import { ApiError, query, request } from "./client"
import type {
  AccountView, BillingStats, Channel, ConfigDocument, ConfigPreview, ConfigRevision, ConfigStatus,
  CredentialView, Dimension, Key, LedgerUnit, LogBody, LogDetail, LogEntry, Member, Organization, Page,
  ProviderSummary, Upstream, UsageRecord, Versioned,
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

const get = <T,>(path: string, organization?: string | null) =>
  ({ signal }: { signal: AbortSignal }) => request<T>("GET", path, { signal, organization })

// Configuration

export const useConfig = () =>
  useQuery({ queryKey: ["config", "current"], queryFn: get<Versioned<ConfigDocument>>("/config") })

export const useConfigStatus = () =>
  useQuery({ queryKey: ["config", "status"], queryFn: get<ConfigStatus>("/config/status"), refetchInterval: 15_000 })

export const useConfigRevision = (revision: number) =>
  useQuery({
    queryKey: ["revision", revision],
    queryFn: get<Versioned<ConfigDocument>>(`/config/history/${revision}`),
    enabled: revision > 0,
    staleTime: Infinity,
  })

export const useConfigHistory = () =>
  useInfiniteQuery({
    queryKey: ["config", "history"],
    queryFn: ({ pageParam, signal }) =>
      request<Page<ConfigRevision>>("GET", `/config/history${query({ limit: 50, before: pageParam })}`, { signal }),
    initialPageParam: null as string | null,
    getNextPageParam: (page) => page.next_cursor,
  })

export const useConfigPreview = (base: Versioned<ConfigDocument> | undefined, enabled: boolean) =>
  useQuery({
    queryKey: ["preview", base],
    queryFn: ({ signal }) => request<ConfigPreview>("POST", "/config/preview", { body: base, signal }),
    enabled: enabled && base !== undefined,
    staleTime: Infinity,
    gcTime: 0,
  })

export const useProviderList = (enabled: boolean) =>
  useQuery({ queryKey: ["providers"], queryFn: get<Page<ProviderSummary>>("/providers?limit=200"), enabled })

// Upstream accounts

export const useChannels = () =>
  useQuery({ queryKey: ["channels"], queryFn: get<Channel[]>("/operator/channels"), staleTime: Infinity })

export const useCredentials = () =>
  useQuery({ queryKey: ["credentials"], queryFn: get<CredentialView[]>("/operator/credentials") })

export const useUpstreams = () =>
  useQuery({ queryKey: ["upstreams"], queryFn: get<Upstream[]>("/operator/upstreams"), refetchInterval: 30_000 })

// Accounts

export const useAccount = () =>
  useQuery({ queryKey: ["account"], queryFn: get<AccountView>("/account") })

const listing = <T,>(key: QueryKey, path: string, params: Record<string, string | boolean>, organization?: string | null) => ({
  queryKey: key,
  queryFn: ({ pageParam, signal }: { pageParam: string | null; signal: AbortSignal }) =>
    request<Page<T>>("GET", path + query({ ...params, limit: 100, cursor: pageParam }), { signal, organization }),
  initialPageParam: null as string | null,
  getNextPageParam: (page: Page<T>) => page.next_cursor,
})

export const useKeys = (organization: string | null, allMembers: boolean) =>
  useInfiniteQuery(listing<Key>(["keys", organization, allMembers], "/keys", { all_members: allMembers }, organization))

export const useOrganizations = () =>
  useInfiniteQuery(listing<Organization>(["organizations"], "/organizations", {}))

export const useMembers = (id: string) =>
  useQuery({ queryKey: ["members", id], queryFn: get<Member[]>(`/organizations/${encodeURIComponent(id)}/members`) })

// Records. The gateway has no totals across users, so pages are read newest
// first and views state how far back they reach.

type Filter = Record<string, string | number | null | undefined>

interface Cursor {
  before_ms: number
  before_id: string
}

function useRecords<T>(key: string, path: string, filter: Filter, cursor: (last: T) => Cursor, enabled: boolean) {
  const result = useInfiniteQuery({
    queryKey: [key, filter],
    queryFn: ({ pageParam, signal }) =>
      request<T[]>("GET", path + query({ ...filter, limit: PAGE, ...pageParam }), { signal }),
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

export const useLogs = (filter: Filter, enabled = true) =>
  useRecords<LogEntry>("logs", "/operator/logs", filter,
    ({ record }) => ({ before_ms: record.started_at_ms, before_id: record.id }), enabled)

export const useUsage = (filter: Filter, enabled = true) =>
  useRecords<UsageRecord>("usage", "/operator/usage", filter,
    (record) => ({ before_ms: record.ended_at_ms, before_id: record.id }), enabled)

export const usePending = (filter: Filter) =>
  useRecords<LedgerUnit>("pending", "/operator/billing/pending", filter,
    (unit) => ({ before_ms: unit.opened_at_ms, before_id: unit.id }), true)

const logDetail = (id: string) => ({
  queryKey: ["log", id],
  queryFn: get<LogDetail>(`/operator/logs/${encodeURIComponent(id)}`),
})

export const useLog = (id: string) => useQuery(logDetail(id))
export const useLinkedLogs = (ids: string[]) => useQueries({ queries: ids.map(logDetail) })

export const useLogBody = (id: string, direction: string, turn: number, enabled: boolean) =>
  useQuery({
    queryKey: ["body", id, direction, turn],
    queryFn: get<LogBody>(`/operator/logs/${encodeURIComponent(id)}/bodies/${direction}?turn=${turn}`),
    enabled,
    staleTime: Infinity,
  })

export const useBilling = (organization: string | null, body: {
  from_ms: number
  until_ms: number
  by: Dimension | null
  all_members: boolean
}) =>
  useQuery({
    queryKey: ["billing", organization, body],
    queryFn: ({ signal }) => request<BillingStats[]>("POST", "/billing/stats", { body, organization, signal }),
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
