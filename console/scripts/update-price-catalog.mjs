// Writes the prices that OpenRouter publishes to src/policies/price-catalog.json.
// node scripts/update-price-catalog.mjs [saved response of its model list]
import { readFile, writeFile } from "node:fs/promises"
import { fileURLToPath } from "node:url"

const MODELS_URL = "https://openrouter.ai/api/v1/models?limit=1000&output_modalities=all"
const SITE = "https://openrouter.ai/"
const OUTPUT = fileURLToPath(new URL("../src/policies/price-catalog.json", import.meta.url))
const DECIMAL = /^(?:0|[1-9]\d*)(?:\.\d+)?$/
const OUTPUTS = ["text", "image", "embeddings", "rerank"]

/** Moves the decimal point and rounds to nine places, ties to even. */
function scaled(value, shift) {
  if (!DECIMAL.test(value)) throw new Error(`invalid price: ${value}`)
  const [integer, fraction = ""] = value.split(".")
  let digits = BigInt(integer + fraction)
  let scale = fraction.length - shift
  if (scale > 9) {
    const divisor = 10n ** BigInt(scale - 9)
    const rest = digits % divisor
    digits /= divisor
    if (rest * 2n > divisor || (rest * 2n === divisor && digits % 2n)) digits += 1n
    scale = 9
  }
  if (scale <= 0) return (digits * 10n ** BigInt(-scale)).toString()
  const text = digits.toString().padStart(scale + 1, "0")
  return `${text.slice(0, -scale)}.${text.slice(-scale)}`.replace(/\.?0+$/, "")
}

/** Our quantity for each field. OpenAI does not say how long a cache entry stays. */
const fields = (author) => [
  ["prompt", "input_tokens"],
  ["completion", "output_tokens"],
  ["input_cache_read", "cache_read_tokens"],
  ["input_cache_write", author === "openai" ? "cache_write_tokens" : "cache_write5m_tokens"],
  ["input_cache_write_1h", "cache_write1h_tokens"],
  ["image_output", "image_output_tokens"],
  ["audio", "audio_input_tokens"],
  ["audio_output", "audio_output_tokens"],
  ["input_audio_cache", "cached_audio_input_tokens"],
]

/** Rows of quantity, USD per million (per search) and smallest prompt. The first match counts. */
export function rowsOf(pricing, author) {
  const known = fields(author)
  const rows = []
  const add = (source, context) => {
    for (const [field, metric] of known) {
      const value = source[field]
        ?? (field === "input_cache_read" && pricing.input_cache_read === undefined ? source.prompt : undefined)
      if (value !== undefined && value !== null) rows.push([metric, scaled(value, 6), ...(context ? [context] : [])])
    }
  }
  const overrides = [...(pricing.overrides ?? [])].sort((a, b) => b.min_prompt_tokens - a.min_prompt_tokens)
  for (const override of overrides) add(override, override.min_prompt_tokens)
  add(pricing)
  if (pricing.web_search !== undefined) rows.push(["web_searches", scaled(pricing.web_search, 0)])
  return rows
}

/** Router models have no price of their own, and some prices depend on more than the prompt. */
function fixed({ pricing, architecture }) {
  return architecture.output_modalities.some((kind) => OUTPUTS.includes(kind))
    && !Object.values(pricing).some((value) => typeof value === "string" && value.startsWith("-"))
    && (pricing.overrides ?? []).every(({ min_prompt_tokens: from }) => Number.isInteger(from) && from > 0)
}

async function main() {
  const [input] = process.argv.slice(2)
  const reply = input ? null : await fetch(MODELS_URL)
  if (reply && !reply.ok) throw new Error(`OpenRouter answered HTTP ${reply.status}`)
  const { data } = reply ? await reply.json() : JSON.parse(await readFile(input, "utf8"))
  const previous = JSON.parse(await readFile(OUTPUT, "utf8"))
  const models = {}
  for (const model of data.filter(fixed)) {
    const name = model.id.slice(model.id.lastIndexOf("/") + 1)
    if (models[name]) throw new Error(`two models are called ${name}`)
    models[name] = { source: SITE + model.id, prices: rowsOf(model.pricing, model.id.replace(/^~/, "").split("/")[0]) }
  }
  // Entries from a vendor's own price list are kept.
  for (const [name, entry] of Object.entries(previous.models)) if (!entry.source.startsWith(SITE)) models[name] = entry
  await write(models, new Date().toISOString())
}

export async function write(models, fetched_at) {
  const lines = Object.keys(models).sort().map((name) => `${JSON.stringify(name)}:${JSON.stringify(models[name])}`)
  await writeFile(OUTPUT, `{"fetched_at":${JSON.stringify(fetched_at)},"models":{\n${lines.join(",\n")}\n}}\n`)
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main()
