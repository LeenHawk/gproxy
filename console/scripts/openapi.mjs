// The Rust handlers already define Api. Resolve its DTOs once, during the web build.
import { mkdirSync, writeFileSync } from "node:fs"
import { fileURLToPath } from "node:url"
import { createGenerator } from "ts-json-schema-generator"
import { API_PREFIX, ORGANIZATION_HEADER } from "../src/api/generated.ts"

const generator = createGenerator({
  path: fileURLToPath(new URL("../src/api/generated.ts", import.meta.url)),
  skipTypeCheck: true, // tsc runs before the web build
})
const definitions = {}
try {
  for (const name of ["Api", "ManagementError"]) {
    Object.assign(definitions, generator.createSchema(name).definitions)
  }
} finally {
  generator.dispose()
}

// OpenAPI component keys exclude angle brackets and commas in generic type names.
const component = name => name.replaceAll("[]", "Array").replace(/[^a-zA-Z0-9._-]+/g, "_")
const schemas = {}
const { Api, ...types } = definitions
for (const [name, schema] of Object.entries(types)) {
  const key = component(name)
  if (Object.hasOwn(schemas, key)) throw new Error(`Duplicate component ${key}`)
  schemas[key] = schema
}

// Convert draft-07 references and positional tuples to OpenAPI 3.1 / JSON Schema 2020-12.
function convert(_key, value) {
  if (value?.$ref) {
    const name = decodeURIComponent(value.$ref.slice("#/definitions/".length))
    const key = component(name)
    if (!Object.hasOwn(schemas, key)) throw new Error(`Unknown component ${name}`)
    return { ...value, $ref: `#/components/schemas/${key}` }
  }
  if (Array.isArray(value?.items)) {
    const { items, additionalItems, ...rest } = value
    return { ...rest, prefixItems: items, items: additionalItems }
  }
  return value
}

function parameters(location, input) {
  if (!input) return []
  const type = input.$ref ? definitions[decodeURIComponent(input.$ref.split("/").pop())] : input
  return Object.entries(type.properties).map(([name, schema]) => ({
    in: location, name, schema, required: type.required?.includes(name) ?? false,
  }))
}

const json = schema => ({ "application/json": { schema } })
const paths = {}
for (const [endpoint, { properties: fields }] of Object.entries(Api.properties)) {
  const [method, path] = endpoint.split(" ")
  const params = [...parameters("path", fields.path), ...parameters("query", fields.query)]
  if (fields.organization) {
    params.push({
      in: "header", name: ORGANIZATION_HEADER, schema: { type: "string" },
      description: "Organization ID. Omit for the personal account.",
    })
  }
  const status = fields.status.const
  const success = { description: { 200: "OK", 201: "Created", 204: "No content" }[status] }
  if (fields.response.type !== "null") success.content = json(fields.response)
  const operation = {
    tags: [path.split("/")[1]],
    parameters: params,
    responses: {
      [status]: success,
      401: { description: "Missing or invalid bearer token." },
      default: {
        description: "Management failure. Authentication and malformed requests may return an empty or plain text response.",
        content: { ...json({ $ref: "#/definitions/ManagementError" }), "text/plain": { schema: { type: "string" } } },
      },
    },
  }
  if (fields.body) operation.requestBody = { required: true, content: json(fields.body) }
  if (path === "/operator/login") operation.security = []
  if (path === "/operator/setup") operation.security = method === "GET" ? [] : [{ bootstrap: [] }]
  if (path === "/operator/logout") operation.security = [{ session: [] }]
  const resource = paths[API_PREFIX + path] ??= {}
  resource[method.toLowerCase()] = operation
}

const spec = {
  openapi: "3.1.0",
  info: { title: "gyrcora management API", version: "5" },
  security: [{ session: [] }, { bootstrap: [] }],
  paths,
  components: {
    securitySchemes: {
      bootstrap: { type: "http", scheme: "bearer", description: "Operator bootstrap token." },
      session: { type: "http", scheme: "bearer", description: "Session token from POST /admin/api/operator/login." },
    },
    schemas,
  },
}
const dist = new URL("../dist/", import.meta.url)
mkdirSync(dist, { recursive: true })
writeFileSync(new URL("openapi.json", dist), JSON.stringify(spec, convert, 2) + "\n")
