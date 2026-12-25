// rules: preferNamespaceImport
// options: "namespaceImportPackages":["effect","@Scope/Kit"]
import { Effect, pipe, type Option as O } from "effect"
import type { Layer } from "effect"
import { identity, dual as Dual } from "effect/Function"
import type { LazyArg } from "effect/Function"
import * as Schema from "effect/Schema"
import Kit, { make, other, "a name" as named, Sub } from "@scope/kit"
import { deep, away } from "@scope/kit/deep"
import { missing } from "effect"
import { mine } from "mine"
import {} from "effect"
import { local } from "./main.js"
export const local = [Effect, pipe, identity, Dual, Schema, Kit, make, other, named, Sub, deep, away, mine, missing]
export type { Layer, LazyArg, O }
#### file node_modules/@scope/kit/package.json
{ "name": "@scope/kit", "version": "1.0.0", "exports": { ".": "./index.d.ts", "./deep": "./deep/main.d.ts" } }
#### file node_modules/@scope/kit/index.d.ts
declare const make: number
export { make }
export { make as "a name" }
export default make
export { other } from "./other.js"
export * as Sub from "./deep/main.js"
#### file node_modules/@scope/kit/other.d.ts
export declare const other: number
#### file node_modules/@scope/kit/deep/main.d.ts
export * from "../other.js"
export * as away from "../other.js"
declare function deep(): void
declare namespace deep { const x: number }
export { deep }
#### file node_modules/mine/package.json
{ "name": "mine", "version": "1.0.0", "types": "index.d.ts" }
#### file node_modules/mine/index.d.ts
export declare const mine: number
