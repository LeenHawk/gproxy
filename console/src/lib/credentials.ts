import { useMemo } from "react"
import type { ConfigDocument, CredentialRef } from "@/api/types"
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

export function without<T>(entries: Record<string, T>, ids: string[]): Record<string, T> {
  return Object.fromEntries(Object.entries(entries).filter(([id]) => !ids.includes(id)))
}

/** Leaves out what the configuration says about credentials and their providers elsewhere. */
export function forget(document: ConfigDocument, credentials: string[], providers: string[] = []): ConfigDocument {
  const { accounting } = document
  const { rules } = accounting
  return {
    ...document,
    accounting: {
      ...accounting,
      credentials: without(accounting.credentials, credentials),
      rules: {
        ...rules,
        visibility: {
          ...rules.visibility,
          credentials: without(rules.visibility.credentials, credentials),
          providers: without(rules.visibility.providers, providers),
        },
      },
    },
  }
}

/** Takes a credential from its provider. The gateway erases its secret once this is saved. */
export function withoutCredential(document: ConfigDocument, id: string): ConfigDocument {
  const providers = document.providers.map((provider) => (
    provider.credentials.some((item) => item.id === id) ? { ...provider, credentials: provider.credentials.filter((item) => item.id !== id) } : provider))
  return forget({ ...document, providers }, [id])
}
