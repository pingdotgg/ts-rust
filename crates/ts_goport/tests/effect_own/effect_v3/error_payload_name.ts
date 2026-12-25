// rules: errorPayloadShadowsName, preferSchemaTaggedError, schemaClassObjectLiteral
import { Data, Schema } from "effect"
export class A extends Data.TaggedError("A")<{ readonly name: string }> {}
export class B extends Schema.TaggedError<B>("app/B")("B", { name: Schema.Literal("B") }) {}
export class C extends Schema.TaggedError<C>("app/C")("C", { name: Schema.Literal("app/C") }) {}
export class D extends Schema.Class<D>("D")({ c: Schema.Array(B) }) {}
export const d = D.make({ c: [{} as never] })
export const e: D = { c: [] }
export const f = new D({ c: [{ ...new B({ name: "B" }), message: "" }] })
