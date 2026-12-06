import { toast } from "sonner"
import i18n from "@/i18n"
import { refreshCredential } from "@/api/credentials"
import { credentials } from "@/api/configuration"
import type { CredentialDto } from "@/generated/sdk"

export async function initializeCredentials(rows: Array<CredentialDto | null>) {
  const pending = rows.filter((row): row is CredentialDto => row !== null && row.expiresAtMs === 0)
  const results = await Promise.allSettled(pending.map(row => refreshCredential(row.id, false)))
  for (const [index, result] of results.entries()) {
    if (result.status === "rejected") {
      toast.error(i18n.t("management.savedRefreshFailed", { label: pending[index].label ?? pending[index].id }), {
        description: result.reason instanceof Error ? result.reason.message : String(result.reason),
      })
    }
  }
}

type Imported = { row: CredentialDto | null; secret: unknown; labelled: boolean }

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null
}

/** Name a credential after the account and plan its refresh reported. */
async function labelByAccount(id: string): Promise<CredentialDto | null> {
  const row = await credentials.get(id).catch(() => null)
  const metadata = record(row?.metadata)
  const email = metadata?.user_email
  if (!row || typeof email !== "string" || !email) return row
  const plan = metadata?.plan
  return credentials.update(id, { label: typeof plan === "string" && plan ? `${email} ${plan}` : email })
}

/**
 * A Google browser session holds every account signed in to it, and the first
 * refresh reports them. Name each imported credential after its account, and
 * add one credential per further account of a session imported without a
 * login index. Returns the credentials added.
 */
export async function expandSessionAccounts(imported: Imported[]): Promise<CredentialDto[]> {
  const added: CredentialDto[] = []
  for (const { row, secret, labelled } of imported) {
    if (!row) continue
    const fresh = labelled ? await credentials.get(row.id).catch(() => null) : await labelByAccount(row.id)
    const metadata = record(fresh?.metadata)
    const session = record(secret)
    if (!fresh || !metadata || !session || "auth_user" in session || !Array.isArray(metadata.session_accounts)) continue
    // The plan belongs to the first account; each further one reports its own.
    const { session_accounts: accounts, ...rest } = metadata
    delete rest.plan
    delete rest.benefit_tier
    for (const [index, account] of (accounts as unknown[]).entries()) {
      if (index === 0 || typeof account !== "string" || !account) continue
      added.push(await credentials.create({
        id: null, providerId: fresh.providerId, label: account, authKind: fresh.authKind,
        secret: { ...session, auth_user: String(index) }, enabled: fresh.enabled,
        metadata: { ...rest, user_email: account }, connectionProfileId: fresh.connectionProfileId, proxy: fresh.proxy, expiresAtMs: null,
        organizationId: fresh.organizationId, teamId: fresh.teamId, userId: fresh.userId,
      }))
    }
  }
  await initializeCredentials(added)
  // Each account has its own plan, known only after its first refresh.
  await Promise.all(added.map(row => labelByAccount(row.id)))
  return added
}
