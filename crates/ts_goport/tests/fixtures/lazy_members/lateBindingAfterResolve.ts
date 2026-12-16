// @strict: true
// @noEmit: true
// @filename: first.d.ts
interface G1<T> { b: T; c: string; }
interface G2<T> { b: T; c: string; }
interface G3<T> { b: T; c: string; }
declare const g1: G1<string>;
declare const g2: G2<string>;
declare const g3: G3<string>;
declare function pick<K extends string>(x: string, k: K): K;
type P<X> = X extends { c: string } ? "b" : "b";
type Q<X> = X extends { c: string; b: string } ? "b" : "b";
// @filename: second.d.ts
// Two files declare `b`, so a merge changes its symbol in place.
interface G1<T> { b: T; }
interface G2<T> { b: T; }
interface G3<T> { b: T; }
// @filename: lateBindingAfterResolve.ts
// The type of each name reads the interface that gets the name.
interface G1<T> { [k1]?: T; }
const k1 = pick(g1.c, "b");
interface G2<T> { [N.k2]?: T; }
declare namespace N { const k2: P<G2<string>>; }
interface G3<T> { [k3]?: T; }
declare const k3: Q<G3<string>>;
const required1: { b: string } = g1;
const required2: { b: string } = g2;
const required3: { b: string } = g3;
const missing1: G1<string> = { c: "" };
const missing2: G2<string> = { c: "" };
const missing3: G3<string> = { c: "" };
const later1: G1<number> = { c: "" };
const later2: G2<number> = { c: "" };
const later3: G3<number> = { c: "" };
