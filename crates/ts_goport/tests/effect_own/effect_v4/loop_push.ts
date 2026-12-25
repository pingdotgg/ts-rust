// rules: forLoopPushToForEach
import { Effect } from "effect"
declare const ids: ReadonlyArray<number>
declare const pairs: ReadonlyMap<string, number>
declare const load: (id: number) => Effect.Effect<string>
declare const loadAll: (seen: ReadonlyArray<string>) => Effect.Effect<string>
declare const own: { push(value: string): void }
export const found = Effect.gen(function* () {
  const names: Array<string> = []
  for (const id of ids) {
    names.push(yield* load(id))
  }
  const more: Array<string> = [], other = 1
  const rest: Array<string> = []
  const later = other
  for (const [, id] of pairs) rest.push((yield* load(id + later)))
  return [names, more, rest]
})
export const inFn = Effect.fn("inFn")(function* (offset: number) {
  const nested: Array<Array<string>> = []
  for (const id of ids) nested.push(yield* Effect.gen(function* () {
    const inner: Array<string> = []
    for (const other of ids) inner.push(yield* load(id + other + offset))
    return inner
  }))
  return nested
})
// The loop does more, or the list is used or made in another way.
export const more = Effect.gen(function* () {
  const a: Array<string> = []
  for (const id of ids) {
    a.push(yield* load(id))
    yield* Effect.log(id)
  }
  const b = ["first"]
  for (const id of ids) b.push(yield* load(id))
  let c: Array<string> = []
  for (const id of ids) c.push(yield* load(id))
  const d: Array<string> = []
  for (const _ of ids) d.push(yield* loadAll(d))
  const e: Array<string> = []
  yield* Effect.void
  for (const id of ids) e.push(yield* load(id))
  const f: Array<string> = []
  const size = f.length
  for (const id of ids) f.push(yield* load(id + size))
  const g: Array<string> = []
  for (let id of ids) g.push(yield* load(id++))
  const h: Array<string> = []
  for (const id of ids) h.push(yield* load(id), "")
  const i: Array<string> = []
  for (const id of ids) i.unshift(yield* load(id))
  const j: Array<string> = []
  for (const id of ids) if (id > 1) j.push(yield* load(id))
  const k: Array<string> = []
  for (const id of ids) own.push(yield* load(id))
  const l: Array<string> = []
  for (const id of ids) { { l.push(yield* load(id)) } }
  const m: Array<string> = []
  for (const id of ids) (m.push(yield* load(id)))
  const n: Array<string> = []
  for (const id of ids) n?.push(yield* load(id))
  return [a, b, c, d, e, f, g, h, i, j, k, l, m, n]
})
export function* plain() {
  const values: Array<string> = []
  for (const id of ids) values.push(yield* load(id))
  return values
}
