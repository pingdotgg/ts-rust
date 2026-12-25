// rules: deterministicKeys
import { Context, Schema } from "effect"
export class Wrong extends Context.Service<Wrong, { readonly a: number }>()("Wrong") {}
export class Right extends Context.Service<Right, { readonly a: number }>()("main/Right") {}
export class NoPattern extends Schema.TaggedClass<NoPattern>("X")("Y", { a: Schema.String }) {}
