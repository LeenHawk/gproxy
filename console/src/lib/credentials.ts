import { useMemo } from "react"
import type { CredentialRef } from "@/api/types"
import { useDraft } from "./draft"

export const credentialName = ({ id, label }: Pick<CredentialRef, "id" | "label">) => label || id

/** How to show the IDs that records and accounts carry. Unknown IDs stay as they are. */
export function useNames() {
  const { document } = useDraft()
  const credentials = useCredentialNames()
  return useMemo(() => {
    const providers = new Map([...document?.providers ?? [], ...document?.mcp_servers ?? []].map(({ id, name }) => [id, name || id]))
    const provider = (id: string) => providers.get(id) ?? id
    const credential = (id: string) => credentials.get(id) ?? id
    return {
      provider,
      credential,
      /** For a value of the filter `kind`. */
      of: (kind: string, id: string) => kind === "provider" ? provider(id) : kind === "credential_id" ? credential(id) : id,
    }
  }, [document, credentials])
}

/** What to call each credential that a provider uses. */
export function useCredentialNames(): Map<string, string> {
  const { document } = useDraft()
  return useMemo(() => new Map(document?.providers.flatMap(({ credentials }) =>
    credentials.map((item) => [item.id, credentialName(item)] as const))), [document])
}
