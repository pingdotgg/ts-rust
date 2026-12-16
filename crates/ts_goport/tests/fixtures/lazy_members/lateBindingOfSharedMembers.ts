// @strict: true
// @noEmit: true
// @filename: typed.d.ts
declare const ka: "x";
export interface Typed<T> { x: T; [ka]: T; c: string; }
export interface Box<T> { inner: Typed<T>; }
export declare const box: Box<string>;
// @filename: typedValue.d.ts
import { box } from "./typed";
export = box.inner.c;
// @filename: typedValueAugmentation.d.ts
// Typed has a type before it is merged.
declare module "./typedValue" {}
export {};
// @filename: two.d.ts
export interface Two<T> { x: T; c: string; }
// @filename: twoA.d.ts
export { Two } from "./two";
// @filename: twoB.d.ts
export { Two } from "./twoA";
// @filename: twoAugmentation.d.ts
// This merge and the one in the last file make two copies of Two.
declare module "./twoB" { const ka: "x"; interface Two<T> { [ka]: T; } }
export {};
// @filename: again.d.ts
export interface Again<T> { x: T; c: string; }
// @filename: againA.d.ts
export { Again } from "./again";
// @filename: againAugmentation1.d.ts
declare module "./again" { interface Again<T> { x: T; } }
export {};
// @filename: againAugmentation2.d.ts
// This merge makes a copy, and the last file merges into the first symbol.
declare module "./againA" { interface Again<T> { other?: T; } }
export {};
// @filename: pattern.d.ts
declare module "*.foo" { export interface Pattern<T> { x: T; c: string; } }
// @filename: patternAugmentation.d.ts
// This merge does not change the module of the pattern.
declare module "./a.foo" { const ka: "x"; interface Pattern<T> { [ka]: T; } }
export {};
// @filename: lateBindingOfSharedMembers.ts
import { Box } from "./typed";
import { Two as TwoA } from "./twoA";
import { Two as TwoB } from "./twoB";
import { Again } from "./againA";
import { Pattern as PatternA } from "./a.foo";
import { Pattern as PatternB } from "./b.foo";
declare const typed: Box<number>;
declare const two: TwoB<string, string>;
declare const again: Again<string>;
declare const pattern: PatternA<string, string>;
const seen: string[] = [typed.inner.c, two.c, again.c, pattern.c];
// Each late bound name makes `x` optional, also in the types above: they make `x` later.
declare module "./typed" { const kb: "x"; interface Typed<T> { [kb]?: T; } }
declare module "./twoA" { const kb: "x"; interface Two<T> { [kb]?: T; } }
declare module "./again" { const kb: "x"; interface Again<T> { [kb]?: T; } }
declare module "./b.foo" { const kb: "x"; interface Pattern<T> { [kb]?: T; } }
declare const last: [TwoA<string>, PatternB<string, string>];
const bound: string[] = [last[0].c, last[1].c];
const required: { x: string }[] = [two, again, pattern];
const missing1: Box<number> = { inner: { c: "" } };
const missing2: typeof two = { c: "" };
const missing3: typeof again = { c: "" };
const missing4: typeof pattern = { c: "" };
const optional: { x: string }[] = [last[0], last[1]];
interface Derived extends TwoB<string, string> { d: string; }
const derived: Derived = { c: "", d: "" };
