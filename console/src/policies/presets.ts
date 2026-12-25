import type { ConfigDocument, RewriteAction, RewriteRule } from "@/api/types"
import { equal } from "@/lib/document"

// Ready rule sets. Each one becomes ordinary rewrites that can be edited later.

const request = (name: string, path: string, action: RewriteAction, when?: string): RewriteRule =>
  ({ name, request: { target: { json: { path, event: null } }, action, ...(when ? { when } : {}) } })
const remove = (name: string, path: string) => request(name, path, "remove")
const cap = (name: string, path: string) =>
  ["max", "xhigh"].map((from) => request(`${name}_${from}_to_high`, path, { replace: { from, to: "high" } }))

export interface Preset {
  id: "sampling" | "effort" | "store" | "identity" | "tier"
  rewrites: RewriteRule[]
}

export const PRESETS: Preset[] = [
  { id: "sampling", rewrites: [
    remove("remove_temperature", "temperature"), remove("remove_top_p", "top_p"), remove("remove_top_k", "top_k"),
    remove("remove_gemini_temperature", "generationConfig.temperature"), remove("remove_gemini_top_p", "generationConfig.topP"),
    remove("remove_gemini_top_k", "generationConfig.topK"),
  ] },
  { id: "effort", rewrites: [
    ...cap("responses_effort", "reasoning.effort"), ...cap("chat_effort", "reasoning_effort"), ...cap("claude_effort", "output_config.effort"),
  ] },
  { id: "store", rewrites: [
    request("responses_no_store", "store", { set: false }, 'request.dialect == "openai_responses" && request.operation == "generate_content"'),
    request("chat_no_store", "store", { replace: { from: true, to: false } }, 'request.dialect == "openai_chat"'),
  ] },
  { id: "identity", rewrites: [
    remove("remove_user", "user"), remove("remove_safety_identifier", "safety_identifier"), remove("remove_metadata_user_id", "metadata.user_id"),
  ] },
  { id: "tier", rewrites: [remove("remove_service_tier", "service_tier")] },
]

/** Use the rewrites that already say the same, and add only the others. */
export function adopt(document: ConfigDocument, preset: Preset): { rewrites: RewriteRule[]; names: string[] } {
  const rewrites = [...document.rewrites]
  const names = preset.rewrites.map((wanted) => {
    const same = rewrites.find((rule) => equal({ ...rule, name: "" }, { ...wanted, name: "" }))
    if (same) return same.name
    let name = wanted.name
    for (let number = 2; rewrites.some((rule) => rule.name === name); number += 1) name = `${wanted.name}_${number}`
    rewrites.push({ ...wanted, name })
    return name
  })
  return { rewrites, names }
}
