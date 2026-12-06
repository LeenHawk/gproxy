import { fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { beforeEach, expect, it, vi } from "vitest"
import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import "@/i18n"
import { UpstreamQuota } from "./upstream"
import { credentialQuota, probeQuota, quotaResetCredits, resetUpstreamQuota } from "@/api/credentials"
import type { CredentialProviderDto } from "@/generated/app"
import type { CredentialCycleDto, QuotaSnapshotDto } from "@/generated/sdk"

vi.mock("@/api/credentials", () => ({ credentialQuota: vi.fn(), probeQuota: vi.fn(), quotaResetCredits: vi.fn(), resetUpstreamQuota: vi.fn() }))
const provider: CredentialProviderDto = { displayName: null, id: "p", name: "Codex", channel: "codex", enabled: true, credentialKinds: ["oauth"], loginModes: [], loginVariants: [], capabilities: { refresh: true, quotaQuery: true, quotaReset: true, services: true, websocket: true, paidUsage: true } }
const snapshot: QuotaSnapshotDto = { observedAtMs: 1_790_330_400_000, entries: [
  { id: "codex_primary", sourceId: "codex_primary", label: null, kind: "window", breakdown: null, subject: "account", modelScope: "all", balance: null, allowance: { used: "96", limit: "100", remaining: "4", usedPercent: "96", unlimited: null, unit: "percent", periodStartMs: 1_789_807_204_000, periodEndMs: 1_790_412_004_000, resetBehavior: "periodic" } },
  { id: "codex_credits", sourceId: "codex_credits", label: "credits", kind: "balance", breakdown: null, subject: "account", modelScope: "all", allowance: null, balance: { remaining: "0", unit: "credits" } },
] }
function mount(channel = "codex") {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } })
  return render(<QueryClientProvider client={client}><UpstreamQuota id="c" provider={{ ...provider, channel }} /></QueryClientProvider>)
}
beforeEach(() => {
  vi.resetAllMocks()
  vi.mocked(credentialQuota).mockResolvedValue({ cycles: [], blocks: [] })
  vi.mocked(probeQuota).mockResolvedValue(snapshot)
  vi.mocked(quotaResetCredits).mockResolvedValue({ creditExpirationsMs: [], options: [], availableCount: 2, expiresAtMs: 1_800_000_000_000 })
  vi.mocked(resetUpstreamQuota).mockResolvedValue({ outcome: "reset", windowsReset: 1, reason: null })
})
it("renders the reported period and percent without exposing internal keys or epoch dates", async () => {
  mount()
  expect(await screen.findByRole("progressbar", { name: "7 days quota" })).toHaveAttribute("aria-valuenow", "96")
  expect(screen.getByText("96%")).toBeInTheDocument()
  expect(screen.queryByText("4%")).not.toBeInTheDocument()
  expect(screen.queryByText(/Remaining|Last observed/)).not.toBeInTheDocument()
  expect(screen.getByText("Extra credits")).toBeInTheDocument()
  expect(screen.queryByText(/codex_primary|percent|1970/)).not.toBeInTheDocument()
  expect(screen.getByTitle(/^Next reset:/)).toHaveAttribute("datetime", new Date(snapshot.entries[0].allowance!.periodEndMs!).toISOString())
  expect(resetUpstreamQuota).not.toHaveBeenCalled()
})
it("keeps reset-card queries independent from usage and does not hide usage on card failure", async () => {
  vi.mocked(quotaResetCredits).mockRejectedValue(new Error("Reset cards unavailable"))
  mount()
  await screen.findByText("Reset cards unavailable")
  expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "96")
  expect(screen.getByRole("button", { name: "Reset upstream quota" })).toBeDisabled()
  fireEvent.click(screen.getByRole("button", { name: "Refresh reset credits" }))
  await waitFor(() => expect(quotaResetCredits).toHaveBeenCalledTimes(2))
  expect(probeQuota).toHaveBeenCalledTimes(1)
  fireEvent.click(screen.getByRole("button", { name: "Query upstream quota" }))
  await waitFor(() => expect(probeQuota).toHaveBeenCalledTimes(2))
  expect(quotaResetCredits).toHaveBeenCalledTimes(2)
})
it("requires confirmation and refreshes usage and cards after a mocked reset", async () => {
  mount()
  const button = await screen.findByRole("button", { name: "Reset upstream quota" })
  await waitFor(() => expect(button).toBeEnabled())
  fireEvent.click(button)
  const dialog = screen.getByRole("alertdialog")
  expect(resetUpstreamQuota).not.toHaveBeenCalled()
  vi.mocked(quotaResetCredits).mockResolvedValue({ creditExpirationsMs: [], options: [], availableCount: 0, expiresAtMs: null })
  fireEvent.click(within(dialog).getByRole("button", { name: "Reset upstream quota" }))
  await waitFor(() => expect(resetUpstreamQuota).toHaveBeenCalledOnce())
  await waitFor(() => expect(quotaResetCredits).toHaveBeenCalledTimes(2))
  expect(probeQuota).toHaveBeenCalledTimes(2)
  await waitFor(() => expect(screen.getByRole("button", { name: "Reset upstream quota" })).toBeDisabled())
  expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument()
})

it("shows Claude eligibility separately and preserves the selected grant and request id on retry", async () => {
  vi.mocked(quotaResetCredits).mockResolvedValue({ creditExpirationsMs: [], availableCount: null, expiresAtMs: null, options: [
    { program: "juniper_tide", title: "5-hour reset (once a week)", description: "Resets the 5-hour limit once a week. Usage still counts toward the weekly limit.", scopeLabels: ["5-hour quota"], grantId: null, label: null, availableCount: null, expiresAtMs: null, nextAvailableAtMs: null, usable: false, ineligibleReason: "cli_version", clears: ["five_hour"] },
    { program: "cedar_ember", title: "Full reset", description: null, scopeLabels: ["5-hour quota", "7-day quota"], grantId: "gift-1", label: "Gift reset", availableCount: 2, expiresAtMs: 2_000_000_000_000, nextAvailableAtMs: null, usable: true, ineligibleReason: null, clears: ["five_hour", "seven_day"] },
  ] })
  vi.mocked(resetUpstreamQuota).mockRejectedValueOnce(new Error("Uncertain reply"))
    .mockResolvedValue({ outcome: "reset", windowsReset: 2, reason: null })
  mount("claudecode")
  expect(await screen.findByText(/client version is not eligible/)).toBeInTheDocument()
  expect(within(screen.getByRole("region", { name: "5-hour reset (once a week)" })).getByRole("button")).toBeDisabled()
  const gift = screen.getByRole("region", { name: "Full reset" })
  await waitFor(() => expect(within(gift).getByRole("button")).toBeEnabled())
  fireEvent.click(within(gift).getByRole("button"))
  const dialog = screen.getByRole("alertdialog")
  expect(within(dialog).getByText("Resets: 5-hour quota, 7-day quota")).toBeInTheDocument()
  expect(resetUpstreamQuota).not.toHaveBeenCalled()
  fireEvent.click(within(dialog).getByRole("button", { name: "Reset upstream quota" }))
  await screen.findByText("Uncertain reply")
  const first = vi.mocked(resetUpstreamQuota).mock.calls[0]
  expect(first[1]).toMatchObject({ program: "cedar_ember", grantId: "gift-1", requestId: expect.any(String) })
  fireEvent.click(within(dialog).getByRole("button", { name: "Reset upstream quota" }))
  await waitFor(() => expect(resetUpstreamQuota).toHaveBeenCalledTimes(2))
  expect(vi.mocked(resetUpstreamQuota).mock.calls[1]).toEqual(first)
})

it("renders weekly composition separately and labels Fable as a weekly quota", async () => {
  const rows = [{ key: "claude_code", label: "Claude Code", percent: "70" }, { key: "chat", label: "Chats", percent: "20" }, { key: "cowork", label: "Cowork", percent: "10" }, { key: "other", label: "Other", percent: "0" }]
  vi.mocked(probeQuota).mockResolvedValue({ ...snapshot, entries: [
    { ...snapshot.entries[0], id: "seven_day", sourceId: "seven_day" },
    { ...snapshot.entries[0], id: "seven_day_breakdown", sourceId: "seven_day_breakdown", kind: "breakdown", allowance: null, breakdown: rows },
    { ...snapshot.entries[0], id: "weekly_model:fable", sourceId: "weekly_model:fable", label: "Fable" },
  ] })
  mount("claudecode")
  const bar = await screen.findByRole("img", { name: /Weekly usage breakdown: Claude Code 70%/ })
  expect(bar.children).toHaveLength(3)
  expect(screen.getAllByRole("progressbar")).toHaveLength(2)
  expect(screen.getByRole("heading", { name: "Fable · 7-day quota" })).toBeInTheDocument()
  expect(screen.queryByText("breakdown · 7-day quota")).not.toBeInTheDocument()
})

it("shows each window's cycle spend, estimate and recent cycles from saved cycles without summing windows", async () => {
  vi.mocked(probeQuota).mockRejectedValue(new Error("Offline"))
  const cycle = (id: string, windowId: string, extra: Partial<CredentialCycleDto>): CredentialCycleDto => ({
    id, credentialId: "c", windowId, dimensionId: windowId, scope: "all", startsAtMs: 1_790_300_000_000, endsAtMs: 1_790_318_000_000,
    boundary: "observed", openedBy: "rollover", closedAtMs: null, costUsd: "0", sample: null, estimatedAllowanceUsd: null, balance: null, ...extra,
  })
  vi.mocked(credentialQuota).mockResolvedValue({ blocks: [], cycles: [
    cycle("open-5h", "codex_primary", { costUsd: "2.5", estimatedAllowanceUsd: "5", sample: { usedPercent: "40", used: null, limit: null, costUsd: "2", atMs: 1_790_310_000_000 } }),
    cycle("month", "month", { costUsd: "1.25", endsAtMs: null }),
    cycle("closed-5h", "codex_primary", { costUsd: "3.2", closedAtMs: 1_790_282_000_000, startsAtMs: 1_790_264_000_000, endsAtMs: 1_790_282_000_000, sample: { usedPercent: "90", used: null, limit: null, costUsd: "3", atMs: 1_790_281_000_000 } }),
  ] })
  mount()
  await screen.findByText("Offline")
  expect(await screen.findByText("$2.50")).toBeInTheDocument()
  expect(screen.getByText("≈ $5.00")).toBeInTheDocument()
  expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "40")
  expect(screen.getByRole("heading", { name: "Calendar month" })).toBeInTheDocument()
  expect(screen.getByText("$1.25")).toBeInTheDocument()
  expect(screen.getAllByText(/Only usage through gproxy/).length).toBeGreaterThan(0)
  expect(screen.queryByText("$3.75")).not.toBeInTheDocument()
  fireEvent.click(screen.getByRole("button", { name: /Recent cycles \(1\)/ }))
  expect(await screen.findByText("$3.20")).toBeInTheDocument()
  expect(screen.getByText("90%")).toBeInTheDocument()
})

it("shows a separate expiry for each available reset card", async () => {
  const expirations = [Date.parse("2026-10-04T02:24:54Z"), Date.parse("2026-10-05T04:19:45Z"), Date.parse("2026-10-22T20:44:53Z")]
  vi.mocked(quotaResetCredits).mockResolvedValue({ options: [], availableCount: 3, expiresAtMs: expirations[0], creditExpirationsMs: expirations })
  mount()
  await screen.findByText("Card 3")
  for (const [index, expiry] of expirations.entries()) {
    const card = screen.getByText(`Card ${index + 1}`).parentElement!
    expect(card.querySelector("time")).toHaveAttribute("datetime", new Date(expiry).toISOString())
  }
  expect(resetUpstreamQuota).not.toHaveBeenCalled()
})

it("shows all four reset kinds and explains Fable refunds before confirmation", async () => {
  vi.mocked(quotaResetCredits).mockResolvedValue({ creditExpirationsMs: [], availableCount: null, expiresAtMs: null, options: [
    ...["5-hour reset", "Weekly reset", "Full reset", "Fable reset"].map((title, index) => ({ program: "plugin-reset", title, description: index === 3 ? "Resets the Fable limit and returns this week's Fable usage to your weekly allowance. Other usage and your weekly reset date stay unchanged." : null, scopeLabels: [["5-hour quota"], ["7-day quota"], ["5-hour quota", "7-day quota", "Fable · 7-day quota"], ["Fable · 7-day quota"]][index], grantId: index === 3 ? "fable" : String(index), label: null, availableCount: 1, expiresAtMs: null, nextAvailableAtMs: null, usable: true, ineligibleReason: null, clears: [["five_hour"], ["seven_day"], ["five_hour", "seven_day", "seven_day_fable"], ["seven_day_fable"]][index] })),
    { program: "plugin-reset", title: "Fable reset", description: null, scopeLabels: ["Fable · 7-day quota"], grantId: "blocked", label: "Unavailable grant", availableCount: 1, expiresAtMs: null, nextAvailableAtMs: null, usable: false, ineligibleReason: "no_fable_usage", clears: [] },
  ] })
  mount("custom")
  await screen.findByRole("region", { name: "5-hour reset" })
  expect(screen.getByRole("region", { name: "Weekly reset" })).toBeInTheDocument()
  expect(screen.getByRole("region", { name: "Full reset" })).toBeInTheDocument()
  const fable = screen.getAllByRole("region", { name: "Fable reset" })
  expect(within(fable[1]).getByRole("button")).toBeDisabled()
  expect(within(fable[1]).getByText("There is no Fable usage this week to give back.")).toBeInTheDocument()
  expect(resetUpstreamQuota).not.toHaveBeenCalled()
  fireEvent.click(within(fable[0]).getByRole("button"))
  const dialog = screen.getByRole("alertdialog")
  expect(within(dialog).getByText(/Resets the Fable limit/)).toBeInTheDocument()
  expect(within(dialog).getByText(/Other usage and your weekly reset date stay unchanged/)).toBeInTheDocument()
  expect(within(dialog).getByText("Resets: Fable · 7-day quota")).toBeInTheDocument()
  expect(resetUpstreamQuota).not.toHaveBeenCalled()
  fireEvent.click(within(dialog).getByRole("button", { name: "Reset upstream quota" }))
  await waitFor(() => expect(resetUpstreamQuota).toHaveBeenCalledWith("c", { program: "plugin-reset", grantId: "fable", requestId: expect.any(String) }))
})
