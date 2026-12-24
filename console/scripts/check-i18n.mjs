import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'

const root = join(import.meta.dirname, '../src')
const plural = /_(zero|one|two|few|many|other)$/

const flatten = (node, prefix = '') =>
  Object.entries(node).flatMap(([name, value]) =>
    typeof value === 'string' ? [[prefix + name, value]] : flatten(value, `${prefix}${name}.`),
  )
const variables = (text) => [...text.matchAll(/{{\s*(\w+)/g)].map((match) => match[1])

const problems = []
const locales = readdirSync(join(root, 'i18n'))
  .filter((name) => name.endsWith('.json'))
  .map((name) => {
    const entries = flatten(JSON.parse(readFileSync(join(root, 'i18n', name), 'utf8')))
    const keys = new Map()
    for (const [key, text] of entries) {
      const base = key.replace(plural, '')
      const entry = keys.get(base) ?? { forms: new Set(), variables: new Set() }
      if (base !== key) entry.forms.add(key.slice(base.length + 1))
      for (const variable of variables(text)) entry.variables.add(variable)
      keys.set(base, entry)
    }
    return { language: name.replace('.json', ''), keys }
  })

const reference = locales.find(({ language }) => language === 'en').keys
for (const { language, keys } of locales) {
  const forms = new Intl.PluralRules(language).resolvedOptions().pluralCategories
  for (const key of new Set([...reference.keys(), ...keys.keys()])) {
    const expected = reference.get(key)
    const actual = keys.get(key)
    if (!expected || !actual) {
      problems.push(`${language}: ${key} is ${actual ? 'not in en' : 'missing'}`)
      continue
    }
    if ([...expected.variables].sort().join() !== [...actual.variables].sort().join())
      problems.push(`${language}: ${key} uses other variables than en`)
    if (expected.forms.size)
      for (const form of forms) if (!actual.forms.has(form)) problems.push(`${language}: ${key}_${form} is missing`)
  }
}

const source = readdirSync(root, { recursive: true })
  .filter((name) => /\.tsx?$/.test(name))
  .map((name) => readFileSync(join(root, name), 'utf8'))
  .join('\n')
const literals = new Set([...source.matchAll(/['"`]([a-zA-Z]+(?:\.\w+)+)['"`]/g)].map((match) => match[1]))
const prefixes = [...source.matchAll(/`([a-zA-Z]+\.\w*)\$\{/g)].map((match) => match[1])

for (const [, key] of source.matchAll(/\bt\(\s*['"]([\w.]+)['"]/g))
  if (!reference.has(key)) problems.push(`source: ${key} has no text`)
for (const key of reference.keys())
  if (!literals.has(key) && !prefixes.some((prefix) => key.startsWith(prefix))) problems.push(`en: ${key} is not used`)

if (problems.length) {
  console.error(problems.join('\n'))
  process.exit(1)
}
console.log(`${locales.length} languages, ${reference.size} texts`)
