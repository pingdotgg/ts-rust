// @strict: true
// @noEmit: true
// @filename: foo.d.ts
export interface Foo<T> { looked: T; changed: T; }
export declare const foo: Foo<string>;
// @filename: bar.d.ts
import { foo } from "./foo";
export = foo.looked;
// @filename: first.ts
// The merge makes a copy of the symbol of Foo.
declare module "./foo" { interface Foo<T> { first: T; } }
export {};
// @filename: second.ts
// The merge looks up `looked` in Foo<string>, so its members are resolved.
declare module "./bar" {}
export {};
// @filename: augmentationAfterLayout.ts
// The merge puts another symbol in the place of `changed` in the copy.
import { Foo, foo } from "./foo";
declare module "./foo" { interface Foo<T> { changed?: T; } }
const before: typeof foo = { looked: "", first: "" };
const after: Foo<number> = { looked: 1, first: 1 };
