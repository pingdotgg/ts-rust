// rules: errorPayloadShadowsName
import { Data, Schema } from "effect"
import { TaggedError as Tagged } from "effect/Data"
export class A extends Data.TaggedError("A")<{ readonly name: string; readonly "name2": string }> {}
export class B extends Data.TaggedError("B")<{ name: "B" }> {}
export class C extends Data.TaggedError("C")<{ name: "B"; "name"?: string }> {}
export class D extends Tagged("D")<{ "name": string; name(): void; readonly names: string }> {}
export const E = class extends Data.TaggedError("E")<{ ["name"]: string }> {}
export class F extends Data.Error<{ name: "F" }> {}
interface Payload { name: string }
export class G extends Data.TaggedError("G")<Payload> {}
export class H extends Data.TaggedClass("H")<{ name: string }> {}
export class I extends Schema.TaggedError<I>("app/I")("I", { name: Schema.String, "reason": Schema.String }) {}
export class J extends Schema.TaggedError<J>("app/J")("J", { name: Schema.Literal("J") }) {}
export class K extends Schema.TaggedError<K>("app/K")("K", { name: Schema.Literal("app/K") }) {}
export class L extends Schema.TaggedError<L>()("L", { name: Schema.tag("L") }) {}
export class M extends Schema.TaggedError<M>()("M", { name: Schema.tagDefaultOmit("M") }) {}
export class N extends Schema.Error<N>("N")({ name: Schema.Literal("N") }) {}
const name = Schema.String
export class O extends Schema.Error<O>("O")({ name }) {}
const fields = { name: Schema.String }
export class P extends Schema.Error<P>("P")({ ...fields }) {}
export class Q extends Schema.Class<Q>("Q")({ name: Schema.String }) {}
{
  const Data = { Error: class<T> { value?: T } }
  class R extends Data.Error<{ name: string }> {}
  new R()
}
