// rules: preferSchemaTaggedError
import { Data } from "effect"
import * as D from "effect/Data"
const { TaggedError } = D
export class A extends Data.TaggedError("A")<{ readonly reason: string }> {}
export class B extends D.TaggedError("B") {}
export class C extends TaggedError("C") {}
const make = Data.TaggedError
export class E extends make("E") {}
export const F = class extends Data.TaggedError("F") {}
export class G extends Data.Error<{ readonly reason: string }> {}
export class H extends A {}
export default class extends Data.TaggedError("I") {}
