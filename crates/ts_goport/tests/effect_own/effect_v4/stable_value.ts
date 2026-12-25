// rules: syncToSucceed
import { Effect } from "effect"
declare const ambient: number
enum Color { Red }
export const a = Effect.sync(() => -1)
export const b = Effect.sync(() => ambient)
export const c = Effect.sync(() => Color.Red)
export const d = Effect.sync(() => later)
export const e = Effect.sync(() => +1)
let changes = 1
export const f = Effect.sync(() => changes++)
export const g = Effect.sync(() => changes)
const later = 1
