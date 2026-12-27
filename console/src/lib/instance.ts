import { useQuery } from "@tanstack/react-query"
import { call } from "@/api/client"

/** Name and footer of the gateway, also readable before the sign-in. */
export const useInstance = () =>
  useQuery({
    queryKey: ["config", "instance"],
    queryFn: ({ signal }: { signal: AbortSignal }) => call("GET /operator/instance", { signal }),
    staleTime: 60_000,
  })

export const useInstanceName = () => useInstance().data?.name || "tokmux"

export const isWebLink = (url: string) => /^https?:\/\//i.test(url)

export const REPOSITORY = "https://github.com/aetherhan/tokmux"
export const SPONSORS = "https://github.com/sponsors/LeenHawk"
