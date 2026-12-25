// rules: schemaOpaqueInstanceMember
import { Schema } from "effect"
interface Brand { readonly brand: "User" }
export class User extends Schema.Opaque<User, Brand>()(Schema.Struct({ name: Schema.String })) {
  greet() { return "hi" }
}
