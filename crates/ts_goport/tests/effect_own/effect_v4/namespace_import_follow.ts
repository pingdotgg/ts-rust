// rules: preferNamespaceImport
// options: "namespaceImportPackages":["effect"],"topLevelNamedReexports":"follow","overrides":[{"include":["other.ts"],"options":{"namespaceImportPackages":["kit"],"topLevelNamedReexports":"ignore"}},{"include":["none.ts"],"options":{"namespaceImportPackages":[]}}]
import { Effect, pipe, flow as compose } from "effect"
import type { LazyArg } from "effect"
import { a, b } from "kit"
import * as other from "./other.js"
import * as none from "./none.js"
export const all = [Effect, pipe, compose, a, b, other, none]
export type { LazyArg }
#### file other.ts
import { Effect, pipe } from "effect"
import { a, b, C } from "kit"
export const other = [Effect, pipe, a, b, C]
#### file none.ts
import { Effect } from "effect"
import { a } from "kit"
export const none = [Effect, a]
#### file node_modules/kit/package.json
{ "name": "kit", "version": "1.0.0", "types": "index.d.ts" }
#### file node_modules/kit/index.d.ts
export { a } from "./a.js"
export declare const b: number
export * as C from "./a.js"
#### file node_modules/kit/a.d.ts
export declare const a: number
