// @strict: true
// @noEmit: true
// @filename: foo.d.ts
export interface Foo<T> { looked: T; changed: T; other(): T; }
export declare const foo: Foo<string>;
// @filename: bar.d.ts
import { foo } from "./foo";
export = foo.looked;
// @filename: first.d.ts
// The merge makes a copy of Foo, `changed` and `other`.
declare module "./foo" { interface Foo<T> { changed: T; other(): T; } }
export {};
// @filename: second.d.ts
// The merge looks up `looked` in Foo<string>, so its members are resolved.
declare module "./bar" {}
export {};
// @filename: mergeAfterResolve.ts
import { Foo, foo } from "./foo";
// The merge makes the two copies optional. Foo<string> makes its members after it.
declare module "./foo" { interface Foo<T> { changed?: T; other?(): T; } }
const before: typeof foo = { looked: "" };
const after: Foo<number> = { looked: 1 };
const changed: { changed: string } = foo;
const other: { other(): string } = foo;
const spread: never = { ...foo };
const required: { looked: string; changed: string; other(): string } = foo as Required<typeof foo>;
