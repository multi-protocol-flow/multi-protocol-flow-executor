// typesafe-i18n 5.x still imports the TypeScript 5 JS compiler API
// (ts.createProgram) from 'typescript', which TypeScript 7 no longer ships.
// Run the CLI with 'typescript' redirected to the 'typescript5' npm alias.
import { register, createRequire } from 'node:module'
import { pathToFileURL } from 'node:url'

register('./i18n-codegen-ts5-resolve.mjs', import.meta.url)

const require = createRequire(import.meta.url)
const pkgPath = require.resolve('typesafe-i18n/package.json')
const cliPath = new URL('./cli/typesafe-i18n.mjs', pathToFileURL(pkgPath))

process.argv = [process.argv[0], 'typesafe-i18n', ...process.argv.slice(2)]
await import(cliPath.href)
