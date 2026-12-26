import type { ConfigDocument, JsonValue, Provider, RewriteAction, RewriteGroup, RewriteRule, RewriteTarget } from "@/api/types"
import { equal } from "@/lib/document"
import { publicModels, rewriteEdit } from "./model"

// Ready rewrites. They become ordinary groups of a rule set that can be edited later.

export type Section = "clients" | "general" | "claude" | "gemini" | "openai" | "openrouter" | "vercel"
type GeneralId = "sampling" | "effort" | "store" | "identity" | "tier"

export interface PresetGroup { name?: string; rewrites: RewriteRule[] }
export interface Preset {
  id: string
  /** The general ones are translated. */
  name: string | { general: GeneralId }
  section: Section
  /** Values to choose from. With `many`, several of them or others. */
  choices?: string[]
  many?: boolean
  /** Ends the suggested name of a model that has these settings. */
  suffix?: string
  groups: (choice: string[]) => PresetGroup[]
}

const CLAUDE = ["claudeapi", "claudecode", "claudeweb"]
const GEMINI = ["aistudio", "vertex", "vertexexpress", "geminicli", "antigravity", "playground"]

/** The presets made for the format or the vendor of a channel. */
export function dedicated(preset: Preset, { channel }: Provider): boolean {
  if (preset.section === "clients" || preset.section === "general") return false
  const format = CLAUDE.includes(channel) ? "claude" : GEMINI.includes(channel) ? "gemini" : "openai"
  return preset.section === format || preset.section === channel
}

const json = (path: string, event: string | null = null): RewriteTarget => ({ json: { path, event } })
const request = (name: string, paths: string[], action: RewriteAction, when?: string): RewriteRule =>
  ({ name, request: { targets: paths.map((path) => json(path)), action, ...(when ? { when } : {}) } })

const GENERATION = 'request.operation == "generate_content"'
const speaking = (dialect: string) => `${GENERATION} && request.dialect == "${dialect}"`
const from = (agent: string) => `request.headers.user_agent =~ "(?i)^${agent}/" && ${GENERATION}`

const TEXTS = [
  "system", "system.*.text", "instructions", "messages.*.content", "messages.*.content.*.text", "messages.*.content.*.content.*.text",
  "input", "input.*.content", "input.*.content.*.text", "contents.*.parts.*.text", "systemInstruction.parts.*.text",
]

/** Words by which a client names itself. */
const words = (id: string, name: string, pairs: [string, string][], when = GENERATION): Preset => ({
  id, name, section: "clients",
  groups: () => [{ rewrites: pairs.map(([pattern, next], index) =>
    request(pairs.length > 1 ? `${id}_text_${index + 1}` : `${id}_text`, TEXTS, { replace_match: { pattern: `\\b${pattern}\\b`, with: next } }, when)) }],
})

const OPENCODE = from("opencode")
const OPENCODE_SYSTEM: [string, string, string][] = [
  ["environment", "(?s)Here is some useful information about the environment you are running in:\\s*<env>.*?</env>\\n?", ""],
  ["repository", "(?i)https://github\\.com/anomalyco/opencode(?:/[^\\s)]*)?", "the project issue tracker"],
  ["documentation", "(?i)https://opencode\\.ai/docs(?:/[^\\s)]*)?", "the documentation"],
  ["config", "(?i)(?:~/)?\\.config/opencode/|\\.opencode/", "the assistant config directory/"],
  ["temporary", "(?i)/tmp/opencode\\b", "/tmp/coding-agent"],
  ["name", "(?i)\\bopencode\\b", "the coding assistant"],
  ["git", "\\bgit repo\\b", "git repository"],
]
const OPENCODE_TOOLS = [
  "Bash", "Read", "Write", "Edit", "Glob", "Grep", "Task", "WebFetch", "TodoWrite", "Question", "Skill", "LS", "TodoRead", "NotebookEdit",
]
/** Where Claude messages and Responses name a tool. */
const TOOLS_SENT = [
  "tools.*.name", "tool_choice.name", "messages.*.content.*.name", "messages.*.content.*.tool_name", "messages.*.content.*.content.*.tool_name", "input.*.name",
].map((path) => json(path))
const TOOLS_RECEIVED = [
  ...["content.*.name", "content.*.tool_name", "message.content.*.name", "message.content.*.tool_name", "content_block.name", "content_block.tool_name",
    "output.*.name", "response.output.*.name", "item.name"].map((path) => json(path)),
  json("name", "response.function_call_arguments.done"),
]

const opencode: Preset = {
  id: "opencode", name: "OpenCode", section: "clients",
  groups: () => [
    { name: "OpenCode system prompt", rewrites: OPENCODE_SYSTEM.map(([name, pattern, next]) =>
      request(`opencode_system_${name}`, ["system", "system.*.text"], { replace_match: { pattern, with: next } }, OPENCODE)) },
    { name: "OpenCode request tools", rewrites: [
      ...OPENCODE_TOOLS.map((tool): RewriteRule => ({
        name: `opencode_send_${tool.toLowerCase()}`,
        request: { when: OPENCODE, targets: TOOLS_SENT, action: { replace: { from: tool.toLowerCase(), to: tool } } },
      })),
      { name: "opencode_send_mcp", request: { when: OPENCODE, targets: TOOLS_SENT, action: { replace_match: { pattern: "^mcp_([^_].*)$", with: "mcp__$1" } } } },
    ] },
    { name: "OpenCode response tools", rewrites: [
      ...OPENCODE_TOOLS.map((tool): RewriteRule => ({
        name: `opencode_return_${tool.toLowerCase()}`,
        response: { when: OPENCODE, targets: TOOLS_RECEIVED, action: { replace: { from: tool, to: tool.toLowerCase() } } },
      })),
      { name: "opencode_return_mcp", response: { when: OPENCODE, targets: TOOLS_RECEIVED, action: { replace_match: { pattern: "^mcp__([^_].*)$", with: "mcp_$1" } } } },
    ] },
  ],
}

const general = (id: GeneralId, rewrites: RewriteRule[]): Preset => ({ id, name: { general: id }, section: "general", groups: () => [{ rewrites }] })

const word = (text: string) => text.replace(/\W+/g, "_")

/** One field set to the chosen value. */
const setting = (id: string, name: string, section: Section, suffix: string, choices: string[], fields: (choice: string) => [name: string, path: string, value: JsonValue, when: string][]): Preset => ({
  id, name, section, suffix, choices,
  groups: ([choice = ""]) => [{ rewrites: fields(choice).map(([rewrite, path, value, when]) => request(`${rewrite}_${word(choice)}`, [path], { set: value }, when)) }],
})

const source = (id: string, name: string, section: Section, path: string, choices: string[]): Preset => ({
  id, name, section, suffix: "via", choices, many: true,
  groups: (choice) => [{ rewrites: [request(id, [path], { set: choice }, GENERATION)] }],
})

const THINKING: Record<string, JsonValue> = {
  none: { type: "disabled" },
  low: { type: "enabled", budget_tokens: 1024, display: "summarized" },
  medium: { type: "enabled", budget_tokens: 10240, display: "summarized" },
  high: { type: "enabled", budget_tokens: 32768, display: "summarized" },
  adaptive: { type: "adaptive", display: "summarized" },
  "adaptive-omitted": { type: "adaptive", display: "omitted" },
  "adaptive-updates": { type: "adaptive", display: "updates" },
}
const LEVELS: Record<string, string> = { none: "MINIMAL", low: "LOW", medium: "MEDIUM", high: "HIGH", xhigh: "XHIGH" }
const TOOLS: Record<string, JsonValue> = {
  "image-generate": { type: "image_generation", action: "generate" },
  "image-edit": { type: "image_generation", action: "edit" },
  search: { type: "web_search_preview" },
  "deep-research": { type: "deep_research" },
}

export const PRESETS: Preset[] = [
  setting("claude_thinking", "Claude thinking", "claude", "thinking", Object.keys(THINKING), (choice) => [["claude_thinking", "thinking", THINKING[choice]!, speaking("claude")]]),
  setting("claude_effort", "Claude effort", "claude", "effort", ["low", "medium", "high", "xhigh", "max"], (choice) => [["claude_effort", "output_config.effort", choice, speaking("claude")]]),
  setting("gemini_thinking", "Gemini thinkingLevel", "gemini", "thinking", Object.keys(LEVELS), (choice) => [["gemini_thinking", "generationConfig.thinkingConfig", { thinkingLevel: LEVELS[choice]! }, speaking("gemini")]]),
  source("openrouter_source", "OpenRouter provider.only", "openrouter", "provider.only",
    ["openai", "anthropic", "google-vertex", "google-ai-studio", "amazon-bedrock", "azure", "deepseek", "deepinfra", "together", "fireworks", "groq", "cerebras", "mistral", "xai", "novita"]),
  source("vercel_source", "Vercel gateway.only", "vercel", "providerOptions.gateway.only",
    ["openai", "anthropic", "google", "vertex", "bedrock", "groq", "deepseek", "xai", "mistral", "cohere", "perplexity"]),
  setting("openai_reasoning", "OpenAI reasoning effort", "openai", "thinking", ["none", "minimal", "low", "medium", "high", "xhigh", "max"], (choice) => [
    ["responses_reasoning", "reasoning.effort", choice, speaking("openai_responses")],
    ["chat_reasoning", "reasoning_effort", choice, speaking("openai_chat")],
  ]),
  setting("openai_tier", "OpenAI service_tier", "openai", "tier", ["auto", "default", "flex", "scale", "priority", "fast", "ultrafast"], (choice) => [
    ["responses_tier", "service_tier", choice, speaking("openai_responses")],
    ["chat_tier", "service_tier", choice, speaking("openai_chat")],
  ]),
  setting("openai_verbosity", "OpenAI verbosity", "openai", "verbosity", ["low", "medium", "high"], (choice) => [
    ["responses_verbosity", "text.verbosity", choice, speaking("openai_responses")],
    ["chat_verbosity", "verbosity", choice, speaking("openai_chat")],
  ]),
  setting("openai_tool", "OpenAI tool_choice (Responses)", "openai", "", Object.keys(TOOLS), (choice) => [
    ["responses_tools", "tools", [TOOLS[choice]!], speaking("openai_responses")],
    ["responses_tool_choice", "tool_choice", { type: (TOOLS[choice] as { type: string }).type }, speaking("openai_responses")],
  ]),
  opencode,
  words("pi", "pi-mono", [
    ["Pi documentation", "Harness documentation"], ["inside the agent, a coding", "inside the coding"], ["pi packages", "harness packages"],
    ["pi topics", "harness topics"], ["pi \\.md files", "the harness .md files"], ["pi itself", "the harness itself"],
    ["pi", "the agent"], ["Pi", "The agent"], ["PI", "AGENT"],
  ]),
  words("aider", "Aider", [["Aider", "The assistant"], ["aider", "the assistant"]], from("litellm")),
  words("cline", "Cline", [["Cline", "Assistant"]],
    `(request.headers.user_agent =~ "(?i)^cline/" || request.headers.x_title =~ "(?i)^cline$" || request.headers.http_referer =~ "(?i)^https://cline\\\\.bot") && ${GENERATION}`),
  words("continue", "Continue", [["Continue", "Assistant"]], from("continue")),
  words("cursor", "Cursor", [["Cursor", "Assistant"]], from("cursor")),
  general("sampling", [
    request("remove_sampling", ["temperature", "top_p", "top_k", "generationConfig.temperature", "generationConfig.topP", "generationConfig.topK"], "remove"),
  ]),
  general("effort", ["max", "xhigh"].map((level) =>
    request(`effort_${level}_to_high`, ["reasoning.effort", "reasoning_effort", "output_config.effort"], { replace: { from: level, to: "high" } }))),
  general("store", [
    request("responses_no_store", ["store"], { set: false }, 'request.dialect == "openai_responses" && request.operation == "generate_content"'),
    request("chat_no_store", ["store"], { replace: { from: true, to: false } }, 'request.dialect == "openai_chat"'),
  ]),
  general("identity", [request("remove_identity", ["user", "safety_identifier", "metadata.user_id"], "remove")]),
  general("tier", [request("remove_service_tier", ["service_tier"], "remove")]),
]

export const suggested = (preset: Preset, model: string, choice: string[]) =>
  [model, preset.suffix, ...choice.map((item) => item.replace(/[^\w.-]+/g, "-"))].filter(Boolean).join("-")

/** What to add to a rule set, with the name of each group. */
export interface Picked {
  name: string
  groups: { name: string; rewrites: RewriteRule[] }[]
  /** Only requests for this public model. With `like`, a new one that `provider` serves as it serves that one. */
  model?: { name: string; like?: string; provider: string }
}

/** A group with one public model, so that a condition can name it. */
export function withModelGroup(document: ConfigDocument, name: string): { document: ConfigDocument; id: string } {
  const { groups } = document.accounting.rules
  const base = word(name).replace(/^_+|_+$/g, "") || "model"
  let id = base
  for (let number = 2; groups.public_models.some((group) => group.id === id); number += 1) id = `${base}_${number}`
  const next = { ...groups, public_models: [...groups.public_models, { id, name, description: "", members: [{ id: name }] }] }
  return { id, document: { ...document, accounting: { ...document.accounting, rules: { ...document.accounting.rules, groups: next } } } }
}

export const modelTaken = (document: ConfigDocument, name: string) => publicModels(document).includes(name)

/** A further public model, served and listed next to `like`. */
export const withModel = (document: ConfigDocument, provider: string, name: string, like: string): ConfigDocument => ({
  ...document,
  providers: document.providers.map((item) => (item.id !== provider ? item : {
    ...item,
    models: Object.fromEntries(Object.entries(item.models).flatMap(([key, native]) => (key === like ? [[key, native], [name, native]] : [[key, native]]))),
    ...(item.model_routes?.[like] && { model_routes: { ...item.model_routes, [name]: item.model_routes[like] } }),
  })),
})

/** Use the rewrites that already say the same, and add only the others. */
export function place(document: ConfigDocument, rules: RewriteRule[], only?: string): { document: ConfigDocument; names: string[] } {
  const rewrites = [...document.rewrites]
  const names = rules.map((preset) => {
    const edit = rewriteEdit(preset)
    const when = [only, edit.when].filter(Boolean).join(" && ")
    const content = when ? { ...edit, when } : edit
    const wanted: RewriteRule = "request" in preset ? { name: preset.name, request: content } : { name: preset.name, response: content }
    const same = rewrites.find((rule) => equal({ ...rule, name: "" }, { ...wanted, name: "" }))
    if (same) return same.name
    let name = wanted.name
    for (let number = 2; rewrites.some((rule) => rule.name === name); number += 1) name = `${wanted.name}_${number}`
    rewrites.push({ ...wanted, name })
    return name
  })
  return { document: { ...document, rewrites }, names }
}

export function adopt(document: ConfigDocument, { groups, model }: Picked): { document: ConfigDocument; groups: RewriteGroup[] } {
  let current = document
  let only: string | undefined
  if (model) {
    const { name, like, provider } = model
    if (like !== undefined) current = withModel(current, provider, name, like)
    let id = current.accounting.rules.groups.public_models.find((group) => /^\w+$/.test(group.id) && equal(group.members, [{ id: name }]))?.id
    if (!id) ({ document: current, id } = withModelGroup(current, name))
    only = `model.groups.${id}`
  }
  const placed = groups.map(({ name, rewrites }) => {
    const { document: next, names } = place(current, rewrites, only)
    current = next
    return { name, rewrites: names }
  })
  return { document: current, groups: placed }
}
