// rules: schemaClassObjectLiteral
import { Schema } from "effect"
export class Point extends Schema.Class<Point>("Point")({ x: Schema.Number }) {}
export class Deep extends Point {}
export class Fault extends Schema.TaggedError<Fault>()("Fault", { x: Schema.Number }) {}
export class Mapped extends Schema.Opaque<Mapped>()(Schema.Struct({ x: Schema.Number })) {}
export class Box extends Schema.Class<Box>("Box")({ points: Schema.Array(Point), top: Point }) {}
class Plain { x = 1 }
export const a: Point = { x: 1 }
export const b: Deep | undefined = { x: 1 }
export const c: Point | Plain = { x: 1 }
export const d: Point | null | undefined = ({ x: 1 })
export const e: Mapped = { x: 1 }
export const f: Plain = { x: 1 }
export const g: { readonly at: Point } = { at: { x: 1 } }
export const h: ReadonlyArray<Point> = [{ x: 1 }, new Point({ x: 1 })]
export const i = new Box({ points: [{ x: 1 }], top: { x: 1 } })
export const j = Box.make({ points: [({ x: 1 })], top: { x: 1 } })
export const k = Box["make"]({ points: [], top: { x: 1 } })
export const l = Box.makeOption?.({ points: [], top: { x: 1 } })
const other = { make: (point: Point) => point, of: (point: Point) => point }
export const m = other.make({ x: 1 })
export const n = other.of({ x: 1 })
export const o: Omit<Point, never> = { x: 1 }
export const p: Partial<Point> = { x: 1 }
export function q(): Point { return { x: 1 } }
export const r = { x: 1 } satisfies Point
export const s = { x: 1 } as Point
export const Anonymous = Schema.Class<Point>("Anonymous")({ x: Schema.Number })
export class Self extends Schema.Class<Self>("Self")({ next: Schema.optional(Point) }) {
  make(point: Point): Point { return this.make({ x: point.x }) }
}
class Loop extends Round {}
class Round extends Loop {}
export const t: Loop = {}
interface Both extends Twice {}
class Both { x = 1 }
class Twice extends Both {}
export const u: Both = { x: 1 }
