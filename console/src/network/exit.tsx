import { LoaderCircle, Radar } from "lucide-react"
import { useMutation } from "@tanstack/react-query"
import { useState } from "react"
import { useTranslation } from "react-i18next"
import { call } from "@/api/client"
import type { ClientProxy, NetworkSettings, ProbeProxy, ProxyExit } from "@/api/types"
import { useFormat } from "@/lib/format"
import { IconButton } from "@/ui/controls"
import { ErrorText } from "@/ui/states"
import { useSay } from "./text"

/** The proxy of a client. Its profile may leave it to the global one. */
export const effectiveProxy = (network: NetworkSettings, profile?: string): ProbeProxy =>
  ({ proxy: (profile && profile !== "channel" && network.profiles[profile]?.proxy) || network.proxy })

/** A button and, once it was used, the addresses upstreams see. They vanish when the proxy changes. */
export function useExits(probe: ProbeProxy) {
  const say = useSay()
  const check = useMutation({ mutationFn: (body: ProbeProxy) => call("POST /operator/proxies/exits", { body }) })
  const [checked, setChecked] = useState("")
  const same = checked === JSON.stringify(probe)
  const busy = same && check.isPending
  return {
    button: <IconButton icon={busy ? LoaderCircle : Radar} label={say("check_exit")} disabled={busy || ("url" in probe && !probe.url)}
      className={busy ? "icon-button [&_svg]:animate-spin" : "icon-button"} onClick={() => {
        setChecked(JSON.stringify(probe))
        check.mutate(probe)
      }} />,
    /** Keeps the result of an address that was saved in the meantime. */
    saved: (url: string, proxy: ClientProxy) =>
      setChecked(current => current === JSON.stringify({ url }) ? JSON.stringify({ proxy }) : current),
    result: same && !busy && (check.data || check.error) ? <div role="status" className="exits">
      <ErrorText error={check.error} />
      {check.data && <dl>
        <Exit name="IPv4" exit={check.data.ipv4} />
        <Exit name="IPv6" exit={check.data.ipv6} />
      </dl>}
    </div> : null,
  }
}

function Exit({ name, exit }: { name: string; exit: ProxyExit }) {
  const { i18n } = useTranslation()
  const say = useSay()
  const format = useFormat()
  const country = (code: string) => {
    try {
      return new Intl.DisplayNames(i18n.language, { type: "region" }).of(code) ?? code
    } catch {
      return code
    }
  }
  return (
    <div>
      <dt>{name}</dt>
      {"reached" in exit
        ? <dd><code>{exit.reached.ip}</code> <span className="hint">{[exit.reached.country && country(exit.reached.country), format.duration(exit.reached.latency_ms)].filter(Boolean).join(" · ")}</span></dd>
        : <dd className="hint">{say(`exit_${exit.failed}`)}</dd>}
    </div>
  )
}
